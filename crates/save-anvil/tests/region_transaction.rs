extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{
    BlockQuery, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig,
};
use rustcraft_core::streaming::ChunkWindow;
use rustcraft_core::world::{BlockPos, ChunkPos, RegionPos};
use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;
use rustcraft_platform_api::{
    DirectoryEntry, ErrorKind, OpenOptions, Operation, PlatformError, SeekFrom, Storage,
};
use rustcraft_save_anvil::{
    ChunkSaveError, CompactionError, CompressionKind, CompressionLimits, LegacyChunkNbtMetadata,
    LegacyGeneratedChunkData, LegacySectionLightArrays, LegacyWorldData, LegacyWorldPaths,
    NamedTag, NbtLimits, NbtString, RegionFile, RegionLimits, RegionWriteJob, RegionWriteLimits,
    Tag, TransactionError, build_legacy_chunk_nbt, build_legacy_generated_chunk_nbt,
    commit_chunk_block_edit_from_storage, commit_region_write, compact_region, decode, decompress,
    export_chunk_block_arrays, import_region_chunk, legacy_152_block_light_properties,
    prepare_chunk_write, read_region_snapshot_recovering, recover_region_compaction,
    recover_region_write,
};

const SECTOR_BYTES: usize = 4096;
const REGION_PATH: &str = "WORLD/region/r.-2.-1.mca";
const JOURNAL_PATH: &str = "WORLD/region/r.-2.-1.mca.journal";
const JOURNAL_TEMP_PATH: &str = "WORLD/region/r.-2.-1.mca.journal.tmp";
const COMPACT_TEMP_PATH: &str = "WORLD/region/r.-2.-1.mca.compact.tmp";
const COMPACT_BACKUP_PATH: &str = "WORLD/region/r.-2.-1.mca.compact.bak";
const TARGET: ChunkPos = ChunkPos::new(-33, -1);
const NEIGHBOR: ChunkPos = ChunkPos::new(-34, -1);
const JAVA_ZLIB: &[u8] = &[0x78, 0x9c, 0xe3, 0x62, 0x60, 0x60, 0, 0, 0, 0x2c, 0, 0x0b];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    None,
    Write(usize),
    Flush(usize),
    Rename,
    RenameAt(usize),
    Remove,
    RemoveAt(usize),
}

struct MemoryFile {
    path: String,
    bytes: Vec<u8>,
}

struct OpenFile {
    index: usize,
    cursor: usize,
}

struct OpenDirectory {
    path: String,
    next_file: usize,
}

struct MemoryStorage {
    files: Vec<MemoryFile>,
    handles: Vec<OpenFile>,
    directories: Vec<OpenDirectory>,
    failure: Failure,
    max_io: usize,
    max_write_request: usize,
    region_append_start: usize,
    region_append_bytes_this_step: usize,
    writes: usize,
    flushes: usize,
    renames: usize,
    removals: usize,
}

impl MemoryStorage {
    fn with_region(bytes: Vec<u8>) -> Self {
        let region_append_start = bytes.len();
        Self {
            files: vec![MemoryFile {
                path: REGION_PATH.into(),
                bytes,
            }],
            handles: Vec::new(),
            directories: Vec::new(),
            failure: Failure::None,
            max_io: usize::MAX,
            max_write_request: 0,
            region_append_start,
            region_append_bytes_this_step: 0,
            writes: 0,
            flushes: 0,
            renames: 0,
            removals: 0,
        }
    }

    fn get(&self, path: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.bytes.as_slice())
    }

    fn io_error(operation: Operation) -> PlatformError {
        PlatformError::new(operation, ErrorKind::Backend, -77)
    }
}

impl Storage for MemoryStorage {
    type File = usize;
    type Directory = usize;

    fn open(&mut self, path: &str, options: OpenOptions) -> Result<Self::File, PlatformError> {
        let index = if let Some(index) = self.files.iter().position(|file| file.path == path) {
            if options.truncate {
                self.files[index].bytes.clear();
            }
            index
        } else if options.create {
            self.files.push(MemoryFile {
                path: path.into(),
                bytes: Vec::new(),
            });
            self.files.len() - 1
        } else {
            return Err(Self::io_error(Operation::Open));
        };
        let cursor = if options.append {
            self.files[index].bytes.len()
        } else {
            0
        };
        self.handles.push(OpenFile { index, cursor });
        Ok(self.handles.len() - 1)
    }

    fn read(&mut self, file: Self::File, output: &mut [u8]) -> Result<usize, PlatformError> {
        let handle = self
            .handles
            .get(file)
            .ok_or_else(|| Self::io_error(Operation::Read))?;
        let start = handle.cursor;
        let index = handle.index;
        let count = output
            .len()
            .min(self.max_io)
            .min(self.files[index].bytes.len().saturating_sub(start));
        output[..count].copy_from_slice(&self.files[index].bytes[start..start + count]);
        self.handles[file].cursor += count;
        Ok(count)
    }

    fn write(&mut self, file: Self::File, input: &[u8]) -> Result<usize, PlatformError> {
        self.writes += 1;
        self.max_write_request = self.max_write_request.max(input.len());
        if self.failure == Failure::Write(self.writes) {
            return Err(Self::io_error(Operation::Write));
        }
        let handle = self
            .handles
            .get(file)
            .ok_or_else(|| Self::io_error(Operation::Write))?;
        let index = handle.index;
        let start = handle.cursor;
        let count = input.len().min(self.max_io);
        if self.files[index].path == REGION_PATH && start >= self.region_append_start {
            self.region_append_bytes_this_step =
                self.region_append_bytes_this_step.saturating_add(count);
        }
        let end = start
            .checked_add(count)
            .ok_or_else(|| Self::io_error(Operation::Write))?;
        if end > self.files[index].bytes.len() {
            self.files[index].bytes.resize(end, 0);
        }
        self.files[index].bytes[start..end].copy_from_slice(&input[..count]);
        self.handles[file].cursor = end;
        Ok(count)
    }

    fn seek(
        &mut self,
        file: Self::File,
        offset: i64,
        from: SeekFrom,
    ) -> Result<u64, PlatformError> {
        let handle = self
            .handles
            .get(file)
            .ok_or_else(|| Self::io_error(Operation::Seek))?;
        let base = match from {
            SeekFrom::Start => 0_i64,
            SeekFrom::Current => {
                i64::try_from(handle.cursor).map_err(|_| Self::io_error(Operation::Seek))?
            }
            SeekFrom::End => i64::try_from(self.files[handle.index].bytes.len())
                .map_err(|_| Self::io_error(Operation::Seek))?,
        };
        let position = base
            .checked_add(offset)
            .filter(|position| *position >= 0)
            .ok_or_else(|| Self::io_error(Operation::Seek))?;
        self.handles[file].cursor = position as usize;
        Ok(position as u64)
    }

    fn flush(&mut self, _file: Self::File) -> Result<(), PlatformError> {
        self.flushes += 1;
        if self.failure == Failure::Flush(self.flushes) {
            return Err(Self::io_error(Operation::Flush));
        }
        Ok(())
    }

    fn close(&mut self, _file: Self::File) -> Result<(), PlatformError> {
        Ok(())
    }

    fn open_dir(&mut self, path: &str) -> Result<Self::Directory, PlatformError> {
        self.directories.push(OpenDirectory {
            path: path.into(),
            next_file: 0,
        });
        Ok(self.directories.len() - 1)
    }

    fn read_dir(
        &mut self,
        directory: Self::Directory,
        entry: &mut DirectoryEntry,
    ) -> Result<bool, PlatformError> {
        loop {
            let next = self.directories[directory].next_file;
            if next >= self.files.len() {
                return Ok(false);
            }
            self.directories[directory].next_file += 1;
            let path = self.files[next].path.as_str();
            let (parent, name) = path
                .rsplit_once('/')
                .map_or((".", path), |(parent, name)| (parent, name));
            if parent == self.directories[directory].path {
                entry.set_name(name.as_bytes())?;
                entry.is_directory = false;
                entry.size_bytes = self.files[next].bytes.len() as u64;
                return Ok(true);
            }
        }
    }

    fn close_dir(&mut self, _directory: Self::Directory) -> Result<(), PlatformError> {
        Ok(())
    }

    fn create_dir(&mut self, _path: &str) -> Result<(), PlatformError> {
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), PlatformError> {
        self.renames += 1;
        if self.failure == Failure::Rename || self.failure == Failure::RenameAt(self.renames) {
            return Err(Self::io_error(Operation::Rename));
        }
        let Some(source) = self.files.iter().position(|file| file.path == from) else {
            return Err(Self::io_error(Operation::Rename));
        };
        if self.files.iter().any(|file| file.path == to) {
            return Err(Self::io_error(Operation::Rename));
        }
        self.files[source].path = to.into();
        Ok(())
    }

    fn remove_file(&mut self, path: &str) -> Result<(), PlatformError> {
        self.removals += 1;
        if self.failure == Failure::Remove || self.failure == Failure::RemoveAt(self.removals) {
            return Err(Self::io_error(Operation::Remove));
        }
        let Some(index) = self.files.iter().position(|file| file.path == path) else {
            return Err(Self::io_error(Operation::Remove));
        };
        self.files.remove(index);
        for handle in &mut self.handles {
            if handle.index > index {
                handle.index -= 1;
            }
        }
        Ok(())
    }
}

fn chunk_nbt() -> NamedTag {
    NamedTag::new(
        NbtString::default(),
        Tag::Compound(vec![NamedTag::new(
            NbtString::from_utf8("Level"),
            Tag::Compound(vec![
                NamedTag::new(NbtString::from_utf8("xPos"), Tag::Int(TARGET.x)),
                NamedTag::new(NbtString::from_utf8("zPos"), Tag::Int(TARGET.z)),
            ]),
        )]),
    )
}

fn compound_field<'a>(fields: &'a [NamedTag], name: &str) -> &'a Tag {
    fields
        .iter()
        .find(|field| field.name == NbtString::from_utf8(name))
        .map(|field| &field.payload)
        .unwrap_or_else(|| panic!("missing NBT field {name}"))
}

fn set_record(bytes: &mut [u8], x: u8, z: u8, sector: u32, timestamp: u32) {
    let index = usize::from(x) + usize::from(z) * 32;
    let header = index * 4;
    bytes[header..header + 4].copy_from_slice(&[
        (sector >> 16) as u8,
        (sector >> 8) as u8,
        sector as u8,
        1,
    ]);
    bytes[SECTOR_BYTES + header..SECTOR_BYTES + header + 4]
        .copy_from_slice(&timestamp.to_be_bytes());
    let start = sector as usize * SECTOR_BYTES;
    bytes[start..start + 4].copy_from_slice(&((JAVA_ZLIB.len() + 1) as u32).to_be_bytes());
    bytes[start + 4] = CompressionKind::Zlib as u8;
    bytes[start + 5..start + 5 + JAVA_ZLIB.len()].copy_from_slice(JAVA_ZLIB);
}

fn initial_region() -> Vec<u8> {
    let mut bytes = vec![0; 4 * SECTOR_BYTES];
    set_record(&mut bytes, 31, 31, 2, 100);
    set_record(&mut bytes, 30, 31, 3, 200);
    bytes
}

fn region_with_orphan_sectors() -> Vec<u8> {
    let mut bytes = initial_region();
    bytes.resize(5 * SECTOR_BYTES, 0xa5);
    bytes
}

fn prepare(snapshot: &[u8]) -> rustcraft_save_anvil::RegionWritePlan {
    prepare_chunk_write(
        snapshot,
        RegionPos::new(-2, -1),
        TARGET,
        &chunk_nbt(),
        777,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap()
}

fn assert_old_chunk_is_intact(bytes: &[u8]) {
    let region = RegionFile::parse(bytes, RegionLimits::DEFAULT).unwrap();
    let (_, target) = TARGET.region_and_local();
    let (_, neighbor) = NEIGHBOR.region_and_local();
    let old = region.chunk(target.x(), target.z()).unwrap().unwrap();
    assert_eq!(old.timestamp, 100);
    assert_eq!(old.compressed_data, JAVA_ZLIB);
    let neighbor = region.chunk(neighbor.x(), neighbor.z()).unwrap().unwrap();
    assert_eq!(neighbor.timestamp, 200);
    assert_eq!(neighbor.compressed_data, JAVA_ZLIB);
}

fn assert_new_chunk_is_present(bytes: &[u8]) {
    let region = RegionFile::parse(bytes, RegionLimits::DEFAULT).unwrap();
    let (_, target) = TARGET.region_and_local();
    let written = region.chunk(target.x(), target.z()).unwrap().unwrap();
    assert_eq!(written.timestamp, 777);
    assert_eq!(written.compression, CompressionKind::Zlib);
    let (_, neighbor) = NEIGHBOR.region_and_local();
    let untouched = region.chunk(neighbor.x(), neighbor.z()).unwrap().unwrap();
    assert_eq!(untouched.timestamp, 200);
    assert_eq!(untouched.compressed_data, JAVA_ZLIB);
}

fn assert_compacted_region_matches(source: &[u8], compacted: &[u8]) {
    let source_region = RegionFile::parse(source, RegionLimits::DEFAULT).unwrap();
    let compacted_region = RegionFile::parse(compacted, RegionLimits::DEFAULT).unwrap();
    assert_eq!(compacted_region.sector_count(), 4);
    for (x, z) in [(31, 31), (30, 31)] {
        let before = source_region.chunk(x, z).unwrap().unwrap();
        let after = compacted_region.chunk(x, z).unwrap().unwrap();
        assert_eq!(after.timestamp, before.timestamp);
        assert_eq!(after.compression, before.compression);
        assert_eq!(after.compressed_data, before.compressed_data);
    }
}

fn assert_valid_region_preserves_live_chunks(source: &[u8], recovered: &[u8]) {
    let source_region = RegionFile::parse(source, RegionLimits::DEFAULT).unwrap();
    let recovered_region = RegionFile::parse(recovered, RegionLimits::DEFAULT).unwrap();
    assert!(matches!(recovered_region.sector_count(), 4 | 5));
    for (x, z) in [(31, 31), (30, 31)] {
        let before = source_region.chunk(x, z).unwrap().unwrap();
        let after = recovered_region.chunk(x, z).unwrap().unwrap();
        assert_eq!(after.timestamp, before.timestamp);
        assert_eq!(after.compression, before.compression);
        assert_eq!(after.compressed_data, before.compressed_data);
    }
}

#[test]
fn commits_append_before_header_and_preserves_neighbor_records() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.max_io = 97; // exercise legal short reads and writes

    commit_region_write(
        &mut storage,
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &snapshot,
        &plan,
        RegionLimits::DEFAULT,
    )
    .unwrap();

    let bytes = storage.get(REGION_PATH).unwrap();
    let region = RegionFile::parse(bytes, RegionLimits::DEFAULT).unwrap();
    let (_, local) = TARGET.region_and_local();
    let written = region.chunk(local.x(), local.z()).unwrap().unwrap();
    assert_eq!(written.timestamp, 777);
    assert_eq!(written.compression, CompressionKind::Zlib);
    let (_, neighbor) = NEIGHBOR.region_and_local();
    let untouched = region.chunk(neighbor.x(), neighbor.z()).unwrap().unwrap();
    assert_eq!(untouched.timestamp, 200);
    assert_eq!(untouched.compressed_data, JAVA_ZLIB);
    assert!(storage.get(JOURNAL_PATH).is_none());
}

#[test]
fn incremental_region_write_bounds_each_append_step_and_keeps_the_journal_until_done() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let append_len = plan.append_sectors().len();
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.max_io = usize::MAX;
    let mut job = RegionWriteJob::<usize>::new(
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &snapshot,
        plan,
        RegionLimits::DEFAULT,
    )
    .unwrap();
    assert!(job.memory_bytes() >= append_len + REGION_PATH.len() + JOURNAL_PATH.len());

    let mut steps = 0;
    let complete = loop {
        steps += 1;
        storage.region_append_bytes_this_step = 0;
        let complete = job.step(&mut storage, 512).unwrap();
        assert!(storage.region_append_bytes_this_step <= 512);
        if !complete {
            assert!(storage.get(JOURNAL_PATH).is_some());
            assert_eq!(
                &storage.get(REGION_PATH).unwrap()[..SECTOR_BYTES * 2],
                &snapshot[..SECTOR_BYTES * 2],
            );
        }
        if complete {
            break complete;
        }
    };

    assert!(complete);
    assert!(steps >= append_len.div_ceil(512));
    assert!(storage.max_write_request <= 512);
    assert!(storage.get(JOURNAL_PATH).is_none());
    assert_new_chunk_is_present(storage.get(REGION_PATH).unwrap());
}

#[test]
fn incremental_region_write_failure_recovers_partial_append_to_old_chunk() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.max_io = 128;
    storage.failure = Failure::Write(3); // fail after one partial payload write
    let mut job = RegionWriteJob::<usize>::new(
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &snapshot,
        plan,
        RegionLimits::DEFAULT,
    )
    .unwrap();

    assert!(matches!(
        job.step(&mut storage, 512),
        Err(TransactionError::Storage(PlatformError {
            operation: Operation::Write,
            code: -77,
            ..
        }))
    ));
    assert!(storage.get(JOURNAL_PATH).is_some());
    assert_eq!(
        &storage.get(REGION_PATH).unwrap()[..SECTOR_BYTES * 2],
        &snapshot[..SECTOR_BYTES * 2],
    );
    let mut cached_snapshot = snapshot.clone();
    assert_eq!(
        job.apply_completed_to_snapshot(&mut cached_snapshot),
        Err(TransactionError::InvalidPlan),
    );
    assert_eq!(cached_snapshot, snapshot);

    storage.failure = Failure::None;
    recover_region_write(
        &mut storage,
        REGION_PATH,
        JOURNAL_PATH,
        RegionLimits::DEFAULT,
    )
    .unwrap();
    assert_old_chunk_is_intact(storage.get(REGION_PATH).unwrap());
    assert!(storage.get(JOURNAL_PATH).is_none());
}

#[test]
fn completed_incremental_write_updates_cached_snapshot_to_committed_region_bytes() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    let mut cached_snapshot = snapshot.clone();
    let mut job = RegionWriteJob::<usize>::new(
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &snapshot,
        plan,
        RegionLimits::DEFAULT,
    )
    .unwrap();

    assert_eq!(
        job.apply_completed_to_snapshot(&mut cached_snapshot),
        Err(TransactionError::InvalidPlan),
    );
    assert_eq!(cached_snapshot, snapshot);

    while !job.step(&mut storage, 512).unwrap() {}
    job.apply_completed_to_snapshot(&mut cached_snapshot)
        .unwrap();
    assert_eq!(
        cached_snapshot.as_slice(),
        storage.get(REGION_PATH).unwrap()
    );

    let next_plan = prepare(&cached_snapshot);
    let mut next_job = RegionWriteJob::<usize>::new(
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &cached_snapshot,
        next_plan,
        RegionLimits::DEFAULT,
    )
    .unwrap();
    while !next_job.step(&mut storage, 512).unwrap() {}
    next_job
        .apply_completed_to_snapshot(&mut cached_snapshot)
        .unwrap();
    assert_eq!(
        cached_snapshot.as_slice(),
        storage.get(REGION_PATH).unwrap()
    );
}

#[test]
fn saves_and_reloads_a_block_edit_in_a_copied_synthetic_region() {
    const FIRST_BLOCK: BlockPos = BlockPos::new(-528, 64, -16);
    const SECOND_BLOCK: BlockPos = BlockPos::new(-527, 64, -16);

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 32, 32 * 8192, 1)).unwrap();
    let handle = chunks.request_chunk(TARGET).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    chunks
        .set_block(FIRST_BLOCK, BlockState::from_raw(0x1001))
        .unwrap();
    chunks
        .set_block(SECOND_BLOCK, BlockState::from_raw(0xa12c))
        .unwrap();

    let serialize = |chunks: &ChunkStore, handle| {
        let mut height_map = vec![0; 256];
        height_map[0] = 65;
        height_map[1] = 65;
        build_legacy_chunk_nbt(
            export_chunk_block_arrays(chunks, handle).unwrap(),
            vec![LegacySectionLightArrays {
                y: 4,
                block_light: vec![0; 2048],
                sky_light: vec![0xff; 2048],
            }],
            LegacyChunkNbtMetadata {
                last_update: 100,
                terrain_populated: true,
                height_map,
                biomes: vec![1; 256],
                entities: Vec::new(),
                tile_entities: Vec::new(),
                pending_ticks: None,
            },
            NbtLimits::DEFAULT,
        )
    };
    let save = |storage: &mut MemoryStorage, snapshot: &[u8], document: &NamedTag, timestamp| {
        let plan = prepare_chunk_write(
            snapshot,
            RegionPos::new(-2, -1),
            TARGET,
            document,
            timestamp,
            RegionWriteLimits::DEFAULT,
        )
        .unwrap();
        commit_region_write(
            storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            snapshot,
            &plan,
            RegionLimits::DEFAULT,
        )
        .unwrap();
    };

    let initial_document = serialize(&chunks, handle).unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    let original_copy = initial_region();
    let mut copied_world = MemoryStorage::with_region(original_copy.clone());
    save(&mut copied_world, &original_copy, &initial_document, 777);
    chunks.mark_saved_after_commit(handle).unwrap();
    let first_saved_region = copied_world.get(REGION_PATH).unwrap().to_vec();
    assert_eq!(original_copy, initial_region());
    assert!(copied_world.get(JOURNAL_PATH).is_none());

    let mut restored = ChunkStore::new(
        ChunkStoreConfig::new(1, 32, 32 * 8192, 1).with_light_budget(32, 32 * 4096),
    )
    .unwrap();
    let first_import = import_region_chunk(&first_saved_region, TARGET, &mut restored).unwrap();
    assert_eq!(
        restored
            .resident_block(first_import.handle, FIRST_BLOCK)
            .unwrap(),
        BlockQuery::Loaded(BlockState::from_raw(0x1001))
    );
    assert_eq!(
        restored
            .resident_block(first_import.handle, SECOND_BLOCK)
            .unwrap(),
        BlockQuery::Loaded(BlockState::from_raw(0xa12c))
    );

    chunks
        .set_block(SECOND_BLOCK, BlockState::from_raw(0x2002))
        .unwrap();
    let mut snapshot_buffer = vec![0; RegionLimits::DEFAULT.max_file_bytes];
    copied_world.failure = Failure::Write(copied_world.writes + 4);
    assert!(matches!(
        commit_chunk_block_edit_from_storage(
            &mut chunks,
            handle,
            &mut copied_world,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &mut snapshot_buffer,
            RegionPos::new(-2, -1),
            Vec::new(),
            778,
            RegionWriteLimits::DEFAULT,
        ),
        Err(ChunkSaveError::Transaction(_))
    ));
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Ready));
    assert!(chunks.is_dirty(handle).unwrap());
    assert!(copied_world.get(JOURNAL_PATH).is_some());

    copied_world.failure = Failure::None;
    commit_chunk_block_edit_from_storage(
        &mut chunks,
        handle,
        &mut copied_world,
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &mut snapshot_buffer,
        RegionPos::new(-2, -1),
        Vec::new(),
        778,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();
    let edited_region = copied_world.get(REGION_PATH).unwrap().to_vec();

    let mut reloaded = ChunkStore::new(
        ChunkStoreConfig::new(1, 32, 32 * 8192, 1).with_light_budget(32, 32 * 4096),
    )
    .unwrap();
    let edited_import = import_region_chunk(&edited_region, TARGET, &mut reloaded).unwrap();
    assert_eq!(
        reloaded
            .resident_block(edited_import.handle, FIRST_BLOCK)
            .unwrap(),
        BlockQuery::Loaded(BlockState::from_raw(0x1001))
    );
    assert_eq!(
        reloaded
            .resident_block(edited_import.handle, SECOND_BLOCK)
            .unwrap(),
        BlockQuery::Loaded(BlockState::from_raw(0x2002))
    );
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Ready));
    assert!(!chunks.is_dirty(handle).unwrap());
}

// Dense host-only reference for the 3x3 fixture. Keep world coordinates here
// so the expected result does not share Anvil nibble or chunk-edge indexing.
fn expected_window_light(chunks: &[LegacyGeneratedChunkData]) -> Vec<u8> {
    let mut attenuation = vec![15u8; 48 * 48 * 256];
    let mut light = vec![0u8; attenuation.len()];
    let mut pending = std::collections::VecDeque::new();
    for (chunk, data) in chunks.iter().enumerate() {
        for section in &data.blocks.sections {
            assert!(section.add.is_none());
            for (i, &id) in section.blocks.iter().enumerate() {
                let x = chunk % 3 * 16 + i % 16;
                let z = chunk / 3 * 16 + i / 16 % 16;
                let y = usize::from(section.y) * 16 + i / 256;
                let pos = (y * 48 + z) * 48 + x;
                if id == 0 {
                    attenuation[pos] = 1;
                    continue;
                }
                let props = legacy_152_block_light_properties(u16::from(id)).unwrap();
                attenuation[pos] = props.light_opacity.max(1);
                if props.light_emission != 0 {
                    light[pos] = props.light_emission;
                    pending.push_back(pos);
                }
            }
        }
    }
    while let Some(pos) = pending.pop_front() {
        for (stride, size) in [(1, 48), (48, 48), (48 * 48, 256)] {
            let axis = pos / stride % size;
            for neighbor in [
                (axis > 0).then(|| pos - stride),
                (axis + 1 < size).then(|| pos + stride),
            ]
            .into_iter()
            .flatten()
            {
                let value = light[pos].saturating_sub(attenuation[neighbor]);
                if value > light[neighbor] {
                    light[neighbor] = value;
                    pending.push_back(neighbor);
                }
            }
        }
    }
    light
}

#[test]
fn seeded_base_terrain_anvil_records_roundtrip_with_computed_metadata() {
    const SEED: i64 = 3;
    const WINDOW_ORIGIN: ChunkPos = ChunkPos::new(-35, -3);
    const WORLD_CONFIG: ChunkStoreConfig =
        ChunkStoreConfig::new(9, 9 * 16, 9 * 16 * 8192, 0).with_light_budget(9 * 16, 9 * 16 * 4096);

    let mut generator = LegacyOverworldGenerator::new(SEED, LegacyWorldType::Default).unwrap();
    let mut source = ChunkStore::new(WORLD_CONFIG).unwrap();
    let mut handles = Vec::new();
    let mut generated = Vec::new();
    for local_z in 0..3 {
        for local_x in 0..3 {
            let position = ChunkPos::new(WINDOW_ORIGIN.x + local_x, WINDOW_ORIGIN.z + local_z);
            let handle = source.request_chunk(position).unwrap();
            generator
                .populate_chunk_store(&mut source, handle, position)
                .unwrap();
            for next in [
                ChunkLifecycle::Lighting,
                ChunkLifecycle::MeshPending,
                ChunkLifecycle::Ready,
            ] {
                source.advance_lifecycle(handle, next).unwrap();
            }
            generated.push(LegacyGeneratedChunkData {
                blocks: export_chunk_block_arrays(&source, handle).unwrap(),
                biomes: generator
                    .biome_ids_for_chunk(position.x, position.z)
                    .unwrap(),
            });
            handles.push(handle);
        }
    }

    let mut opacity_by_block_id = [0_u8; 4096];
    for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
        if let Some(properties) =
            rustcraft_save_anvil::legacy_152_block_light_properties(block_id as u16)
        {
            *opacity = properties.light_opacity;
        }
    }
    let expected_light = expected_window_light(&generated);
    assert!(
        expected_light.contains(&15),
        "fixture must include a light source"
    );
    let expected_biomes: Vec<_> = generated.iter().map(|chunk| chunk.biomes.clone()).collect();
    let documents =
        build_legacy_generated_chunk_nbt(generated, 0, &opacity_by_block_id, NbtLimits::DEFAULT)
            .unwrap();
    assert_eq!(documents.len(), 9);
    for (index, document) in documents.iter().enumerate() {
        let Tag::Compound(root_fields) = &document.payload else {
            panic!("generated chunk root must be a compound");
        };
        let Tag::Compound(level_fields) = compound_field(root_fields, "Level") else {
            panic!("generated chunk Level must be a compound");
        };
        assert_eq!(compound_field(level_fields, "LastUpdate"), &Tag::Long(0));
        assert_eq!(
            compound_field(level_fields, "TerrainPopulated"),
            &Tag::Byte(0)
        );
        assert!(matches!(
            compound_field(level_fields, "HeightMap"),
            Tag::IntArray(values) if values.len() == 256
        ));
        assert_eq!(
            compound_field(level_fields, "Biomes"),
            &Tag::ByteArray(expected_biomes[index].clone())
        );
        for list_name in ["Entities", "TileEntities"] {
            assert!(matches!(
                compound_field(level_fields, list_name),
                Tag::List { values, .. } if values.is_empty()
            ));
        }
        assert!(
            !level_fields
                .iter()
                .any(|field| field.name == NbtString::from_utf8("TileTicks"))
        );
        let Tag::List { values, .. } = compound_field(level_fields, "Sections") else {
            panic!("generated chunk Sections must be a list");
        };
        for section in values {
            let Tag::Compound(section_fields) = section else {
                panic!("generated section must be a compound");
            };
            for light_name in ["BlockLight", "SkyLight"] {
                assert!(matches!(
                    compound_field(section_fields, light_name),
                    Tag::ByteArray(values) if values.len() == 2048
                ));
            }
            let Tag::Byte(section_y) = compound_field(section_fields, "Y") else {
                panic!("missing section Y")
            };
            let Tag::ByteArray(bytes) = compound_field(section_fields, "BlockLight") else {
                panic!("missing BlockLight")
            };
            for i in 0..4096 {
                let x = index % 3 * 16 + i % 16;
                let z = index / 3 * 16 + i / 16 % 16;
                let y = *section_y as usize * 16 + i / 256;
                let actual = (bytes[i / 2] >> (4 * (i % 2))) & 15;
                assert_eq!(
                    actual,
                    expected_light[(y * 48 + z) * 48 + x],
                    "light at {x},{y},{z}"
                );
            }
        }
    }

    let mut storage = MemoryStorage::with_region(vec![0; SECTOR_BYTES * 2]);
    let region_position = RegionPos::new(-2, -1);
    let mut snapshot = storage.get(REGION_PATH).unwrap().to_vec();
    for (index, document) in documents.iter().enumerate() {
        let position = ChunkPos::new(
            WINDOW_ORIGIN.x + (index % 3) as i32,
            WINDOW_ORIGIN.z + (index / 3) as i32,
        );
        let plan = prepare_chunk_write(
            &snapshot,
            region_position,
            position,
            document,
            0,
            RegionWriteLimits::DEFAULT,
        )
        .unwrap();
        commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &snapshot,
            &plan,
            RegionLimits::DEFAULT,
        )
        .unwrap();
        snapshot = storage.get(REGION_PATH).unwrap().to_vec();
    }
    assert!(storage.get(JOURNAL_PATH).is_none());

    let saved_region = storage.get(REGION_PATH).unwrap();
    let parsed_region = RegionFile::parse(saved_region, RegionLimits::DEFAULT).unwrap();
    let mut restored = ChunkStore::new(WORLD_CONFIG).unwrap();
    for (index, document) in documents.iter().enumerate() {
        let position = ChunkPos::new(
            WINDOW_ORIGIN.x + (index % 3) as i32,
            WINDOW_ORIGIN.z + (index / 3) as i32,
        );
        let (_, local) = position.region_and_local();
        let record = parsed_region
            .chunk(local.x(), local.z())
            .unwrap()
            .expect("saved generated chunk record");
        let nbt = decompress(
            record.compressed_data,
            record.compression,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
        assert_eq!(decode(&nbt, NbtLimits::DEFAULT).unwrap(), *document);

        let report = import_region_chunk(saved_region, position, &mut restored).unwrap();
        for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
            restored.advance_lifecycle(report.handle, next).unwrap();
        }
        assert_eq!(
            export_chunk_block_arrays(&restored, report.handle).unwrap(),
            export_chunk_block_arrays(&source, handles[index]).unwrap(),
            "generated block arrays changed at {position:?}"
        );
    }
}

#[test]
fn seeded_window_saves_dirty_chunks_before_reimport_across_signed_cardinal_edges() {
    const CONFIG: ChunkStoreConfig = ChunkStoreConfig::new(12, 12 * 16, 12 * 16 * 8192, 0)
        .with_light_budget(12 * 16, 12 * 16 * 4096);
    let initial_center = ChunkPos::new(-33, -1);
    let window = ChunkWindow::new(1).unwrap();
    let mut chunks = ChunkStore::new(CONFIG).unwrap();
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut residents = Vec::with_capacity(12);
    for z in initial_center.z - 1..=initial_center.z + 1 {
        for x in initial_center.x - 1..=initial_center.x + 1 {
            let position = ChunkPos::new(x, z);
            let handle = generate_ready_chunk(&mut chunks, &mut generator, position);
            residents.push((position, handle));
        }
    }

    let west_chunk = ChunkPos::new(-34, -1);
    let south_chunk = ChunkPos::new(-33, -2);
    let west_block = BlockPos::new(west_chunk.x * 16 + 5, 70, west_chunk.z * 16 + 5);
    let south_block = BlockPos::new(south_chunk.x * 16 + 7, 71, south_chunk.z * 16 + 7);
    chunks
        .set_block(west_block, BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(south_block, BlockState::from_raw(3))
        .unwrap();

    let mut expected_meshes = Vec::new();
    for position in [west_chunk, south_chunk] {
        let (_, handle) = residents
            .iter()
            .find(|(resident, _)| *resident == position)
            .copied()
            .unwrap();
        let mesh =
            ChunkMesh::build_in_window(&chunks, handle, 4, 8192, window, initial_center).unwrap();
        expected_meshes.push((
            position,
            mesh.vertices().to_vec(),
            mesh.cutout_vertices().to_vec(),
        ));
    }

    let mut opacity_by_block_id = [0_u8; 4096];
    for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *opacity = properties.light_opacity;
        }
    }
    let mut storage = MemoryStorage::with_region(vec![0; SECTOR_BYTES * 2]);
    let region_position = RegionPos::new(-2, -1);
    let mut region_snapshot = storage.get(REGION_PATH).unwrap().to_vec();
    let mut expected_saved = Vec::new();
    let mut reimported = Vec::new();
    let route = [
        ChunkPos::new(-32, -1),
        ChunkPos::new(-32, 0),
        ChunkPos::new(-33, 0),
        initial_center,
    ];
    let mut center = initial_center;

    for requested_center in route {
        let next_center = ChunkWindow::next_center(center, requested_center);
        assert_eq!(next_center, requested_center);
        let current: Vec<_> = residents.iter().map(|(position, _)| *position).collect();
        let mut loads = [ChunkPos::new(0, 0); 3];
        let mut evictions = [ChunkPos::new(0, 0); 3];
        let delta = window
            .plan(next_center, &current, &mut loads, &mut evictions)
            .unwrap();
        assert_eq!(delta.load_count, 3);
        assert_eq!(delta.evict_count, 3);

        for position in &evictions[..delta.evict_count] {
            let (_, handle) = residents
                .iter()
                .find(|(resident, _)| resident == position)
                .copied()
                .unwrap();
            if !chunks.is_dirty(handle).unwrap() {
                continue;
            }
            let blocks = export_chunk_block_arrays(&chunks, handle).unwrap();
            expected_saved.push((*position, blocks.clone()));
            let data = LegacyGeneratedChunkData {
                blocks,
                biomes: generator
                    .biome_ids_for_chunk(position.x, position.z)
                    .unwrap(),
            };
            let mut documents = build_legacy_generated_chunk_nbt(
                vec![data],
                1_700_000_000,
                &opacity_by_block_id,
                NbtLimits::DEFAULT,
            )
            .unwrap();
            let document = documents.pop().unwrap();
            chunks
                .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
                .unwrap();
            chunks
                .advance_lifecycle(handle, ChunkLifecycle::Saving)
                .unwrap();
            let plan = prepare_chunk_write(
                &region_snapshot,
                region_position,
                *position,
                &document,
                1_700_000_000,
                RegionWriteLimits::DEFAULT,
            )
            .unwrap();
            commit_region_write(
                &mut storage,
                REGION_PATH,
                JOURNAL_PATH,
                JOURNAL_TEMP_PATH,
                &region_snapshot,
                &plan,
                RegionLimits::DEFAULT,
            )
            .unwrap();
            region_snapshot = storage.get(REGION_PATH).unwrap().to_vec();
            chunks.mark_saved_after_commit(handle).unwrap();
        }

        for position in &loads[..delta.load_count] {
            let persisted = expected_saved.iter().any(|(saved, _)| saved == position);
            let handle = if persisted {
                let saved_region = storage.get(REGION_PATH).unwrap();
                let report = import_region_chunk(saved_region, *position, &mut chunks).unwrap();
                for lifecycle in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
                    chunks.advance_lifecycle(report.handle, lifecycle).unwrap();
                }
                reimported.push(*position);
                report.handle
            } else {
                generate_ready_chunk(&mut chunks, &mut generator, *position)
            };
            residents.push((*position, handle));
        }

        for position in &evictions[..delta.evict_count] {
            let index = residents
                .iter()
                .position(|(resident, _)| resident == position)
                .unwrap();
            let (_, handle) = residents.remove(index);
            chunks.evict_clean(handle).unwrap();
        }

        center = next_center;
        assert_eq!(residents.len(), 9);
        for (position, handle) in &residents {
            assert!(
                window.contains(center, *position),
                "outside window: {position:?}"
            );
            assert_eq!(
                chunks.lifecycle(*handle),
                Ok(ChunkLifecycle::Ready),
                "not ready: {position:?}"
            );
        }
    }

    assert_eq!(center, initial_center);
    assert_eq!(reimported, [west_chunk, south_chunk]);
    assert_eq!(expected_saved.len(), 2);
    for (position, expected) in expected_saved {
        let (_, handle) = residents
            .iter()
            .find(|(resident, _)| *resident == position)
            .copied()
            .unwrap();
        assert_eq!(
            export_chunk_block_arrays(&chunks, handle).unwrap(),
            expected,
            "edited generated chunk did not survive rolling-window persistence at {position:?}"
        );
        assert!(!chunks.is_dirty(handle).unwrap());
    }
    assert_eq!(
        chunks.block(west_block),
        BlockQuery::Loaded(BlockState::from_raw(1))
    );
    assert_eq!(
        chunks.block(south_block),
        BlockQuery::Loaded(BlockState::from_raw(3))
    );
    for (position, expected_opaque, expected_cutout) in expected_meshes {
        let (_, handle) = residents
            .iter()
            .find(|(resident, _)| *resident == position)
            .copied()
            .unwrap();
        let mesh =
            ChunkMesh::build_in_window(&chunks, handle, 4, 8192, window, initial_center).unwrap();
        assert_eq!(
            mesh.vertices(),
            expected_opaque,
            "opaque section mesh changed after Anvil reload at {position:?}"
        );
        assert_eq!(
            mesh.cutout_vertices(),
            expected_cutout,
            "cutout section mesh changed after Anvil reload at {position:?}"
        );
    }
    assert!(storage.get(JOURNAL_PATH).is_none());
}

fn generate_ready_chunk(
    chunks: &mut ChunkStore,
    generator: &mut LegacyOverworldGenerator,
    position: ChunkPos,
) -> ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
    generator
        .populate_chunk_store(chunks, handle, position)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
    handle
}

#[test]
fn world_directory_rotates_metadata_and_player_backups_and_recovers_primary_corruption() {
    let paths = LegacyWorldPaths::new("WORLD_META").unwrap();
    let mut storage = MemoryStorage::with_region(vec![0; 2 * SECTOR_BYTES]);
    paths.create_layout(&mut storage).unwrap();

    let mut world = test_world_metadata(3);
    paths
        .save_world_data(
            &mut storage,
            world.clone(),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    world.seed = 42;
    paths
        .save_world_data(
            &mut storage,
            world,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(
        world_seed(
            &paths
                .load_world_data(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT,)
                .unwrap()
        ),
        42
    );

    let corrupt = storage
        .open(
            paths.level_dat(),
            OpenOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    rustcraft_platform_api::write_all(&mut storage, corrupt, &[0, 1, 2]).unwrap();
    storage.flush(corrupt).unwrap();
    storage.close(corrupt).unwrap();
    assert_eq!(
        world_seed(
            &paths
                .load_world_data(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT,)
                .unwrap()
        ),
        3
    );

    let player_name = "OraclePlayer";
    let first_player = vec![NamedTag::new(
        NbtString::from_utf8("OnGround"),
        Tag::Byte(1),
    )];
    paths
        .save_player_data(
            &mut storage,
            player_name,
            first_player,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    let second_player = vec![NamedTag::new(
        NbtString::from_utf8("OnGround"),
        Tag::Byte(0),
    )];
    paths
        .save_player_data(
            &mut storage,
            player_name,
            second_player,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(
        tag_compound_field(
            &paths
                .load_player_data(
                    &mut storage,
                    player_name,
                    NbtLimits::DEFAULT,
                    CompressionLimits::DEFAULT,
                )
                .unwrap()
                .payload,
            "OnGround"
        ),
        &Tag::Byte(0)
    );

    let (player_path, _, _) = paths.player_paths(player_name).unwrap();
    let corrupt_player = storage
        .open(
            &player_path,
            OpenOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    rustcraft_platform_api::write_all(&mut storage, corrupt_player, &[0]).unwrap();
    storage.flush(corrupt_player).unwrap();
    storage.close(corrupt_player).unwrap();
    assert_eq!(
        tag_compound_field(
            &paths
                .load_player_data(
                    &mut storage,
                    player_name,
                    NbtLimits::DEFAULT,
                    CompressionLimits::DEFAULT,
                )
                .unwrap()
                .payload,
            "OnGround"
        ),
        &Tag::Byte(1)
    );
    assert!(matches!(
        paths.player_paths("../outside"),
        Err(rustcraft_save_anvil::WorldDirectoryError::InvalidPlayerName)
    ));
    paths
        .write_session_lock(&mut storage, 0x0102_0304_0506_0708)
        .unwrap();
    assert_eq!(
        storage.get(paths.session_lock()),
        Some(&[1, 2, 3, 4, 5, 6, 7, 8][..])
    );
}

#[test]
fn world_directory_recovers_old_level_dat_if_staged_publish_fails() {
    let paths = LegacyWorldPaths::new("WORLD_RECOVERY").unwrap();
    let mut storage = MemoryStorage::with_region(vec![0; 2 * SECTOR_BYTES]);
    paths.create_layout(&mut storage).unwrap();
    paths
        .save_world_data(
            &mut storage,
            test_world_metadata(3),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    storage.failure = Failure::RenameAt(storage.renames + 2);
    assert!(
        paths
            .save_world_data(
                &mut storage,
                test_world_metadata(42),
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .is_err()
    );
    storage.failure = Failure::None;

    let recovered = paths
        .load_world_data(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();
    assert_eq!(world_seed(&recovered), 3);
    assert!(storage.get(paths.level_dat()).is_none());
    assert!(storage.get(paths.level_dat_old()).is_some());
}

fn test_world_metadata(seed: i64) -> LegacyWorldData {
    LegacyWorldData {
        seed,
        generator_name: NbtString::from_utf8("default"),
        generator_version: 1,
        generator_options: NbtString::default(),
        game_type: 1,
        map_features: true,
        spawn_x: 0,
        spawn_y: 65,
        spawn_z: 0,
        time: 0,
        day_time: 0,
        size_on_disk: 0,
        last_played: 1_700_000_000_000,
        level_name: NbtString::from_utf8("metadata test"),
        version: 19133,
        rain_time: 0,
        raining: false,
        thunder_time: 0,
        thundering: false,
        hardcore: false,
        allow_commands: false,
        initialized: true,
        game_rules: Vec::new(),
        player: None,
    }
}

fn world_seed(root: &NamedTag) -> i64 {
    let Tag::Compound(root_fields) = &root.payload else {
        panic!("level.dat root is a compound");
    };
    let Tag::Compound(data_fields) = compound_field(root_fields, "Data") else {
        panic!("Data is a compound");
    };
    match compound_field(data_fields, "RandomSeed") {
        Tag::Long(value) => *value,
        _ => panic!("Data.RandomSeed is a long"),
    }
}

fn tag_compound_field<'a>(tag: &'a Tag, name: &str) -> &'a Tag {
    match tag {
        Tag::Compound(fields) => compound_field(fields, name),
        _ => panic!("expected a compound before {name}"),
    }
}

#[test]
#[ignore = "requires RUSTCRAFT_REFERENCE_REGION_DIR or RUSTCRAFT_REFERENCE_REGION to point to a verified private Minecraft 1.5.2 save"]
fn commits_and_reloads_a_vanilla_chunk_edit_in_memory() {
    let source = std::env::var_os("RUSTCRAFT_REFERENCE_REGION_DIR")
        .or_else(|| std::env::var_os("RUSTCRAFT_REFERENCE_REGION"))
        .expect("reference region file or directory path");
    let source = std::path::PathBuf::from(source);
    let source = if source.is_absolute() {
        source
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(source)
    };
    let region_path = if source.is_dir() {
        let mut paths: Vec<_> = std::fs::read_dir(source)
            .expect("list reference region directory")
            .map(|entry| entry.expect("read region directory entry").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "mca"))
            .collect();
        paths.sort();
        paths
            .into_iter()
            .next()
            .expect("reference region directory is nonempty")
    } else {
        source
    };
    let source_region = std::fs::read(&region_path).expect("read original region read-only");
    let source_region_copy = source_region.clone();
    let file_name = region_path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("region filename is UTF-8");
    let coordinates = file_name
        .strip_prefix("r.")
        .and_then(|name| name.strip_suffix(".mca"))
        .expect("region filename has Anvil shape");
    let (region_x, region_z) = coordinates
        .split_once('.')
        .expect("region filename contains two coordinates");
    let region_position = RegionPos::new(
        region_x.parse().expect("region X is an integer"),
        region_z.parse().expect("region Z is an integer"),
    );
    let source_region_view = RegionFile::parse(&source_region, RegionLimits::DEFAULT).unwrap();
    let mut selected = None;
    'chunks: for local_z in 0..32 {
        for local_x in 0..32 {
            if source_region_view
                .chunk(local_x, local_z)
                .unwrap()
                .is_some()
            {
                let x = region_position
                    .x
                    .checked_mul(32)
                    .and_then(|x| x.checked_add(i32::from(local_x)))
                    .expect("chunk X is representable");
                let z = region_position
                    .z
                    .checked_mul(32)
                    .and_then(|z| z.checked_add(i32::from(local_z)))
                    .expect("chunk Z is representable");
                selected = Some((
                    ChunkPos::new(x, z),
                    source_region_view
                        .chunk(local_x, local_z)
                        .unwrap()
                        .unwrap()
                        .timestamp,
                ));
                break 'chunks;
            }
        }
    }
    let (chunk_position, old_timestamp) = selected.expect("reference region contains a chunk");
    let chunk_origin = chunk_position.block_origin().unwrap();

    let config = ChunkStoreConfig::new(1, 16, 16 * 8192, 1).with_light_budget(16, 16 * 4096);
    let mut chunks = ChunkStore::new(config).unwrap();
    let imported = import_region_chunk(&source_region, chunk_position, &mut chunks).unwrap();
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        chunks.advance_lifecycle(imported.handle, next).unwrap();
    }
    let mut edit_position = None;
    let mut retained_block = None;
    'blocks: for y in 0..256 {
        for local_z in 0..16 {
            for local_x in 0..16 {
                let position = BlockPos::new(chunk_origin.x + local_x, y, chunk_origin.z + local_z);
                let BlockQuery::Loaded(state) =
                    chunks.resident_block(imported.handle, position).unwrap()
                else {
                    continue;
                };
                if state.raw() == 0 && edit_position.is_none() {
                    edit_position = Some(position);
                } else if state.raw() != 0 && retained_block.is_none() {
                    retained_block = Some((position, state));
                }
                if edit_position.is_some() && retained_block.is_some() {
                    break 'blocks;
                }
            }
        }
    }
    let edit_position = edit_position.expect("saved section contains an air cell");
    let (retained_position, retained_state) =
        retained_block.expect("saved chunk contains a non-air block");
    chunks
        .set_block(edit_position, BlockState::from_raw(1))
        .unwrap();
    assert!(chunks.is_dirty(imported.handle).unwrap());

    let mut copied_world = MemoryStorage::with_region(source_region.clone());
    let mut snapshot_buffer = vec![0; RegionLimits::DEFAULT.max_file_bytes];
    copied_world.failure = Failure::Write(copied_world.writes + 4);
    assert!(matches!(
        commit_chunk_block_edit_from_storage(
            &mut chunks,
            imported.handle,
            &mut copied_world,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &mut snapshot_buffer,
            region_position,
            Vec::new(),
            old_timestamp.wrapping_add(1),
            RegionWriteLimits::DEFAULT,
        ),
        Err(ChunkSaveError::Transaction(_))
    ));
    assert_eq!(chunks.lifecycle(imported.handle), Ok(ChunkLifecycle::Ready));
    assert!(chunks.is_dirty(imported.handle).unwrap());
    assert!(copied_world.get(JOURNAL_PATH).is_some());

    copied_world.failure = Failure::None;
    commit_chunk_block_edit_from_storage(
        &mut chunks,
        imported.handle,
        &mut copied_world,
        REGION_PATH,
        JOURNAL_PATH,
        JOURNAL_TEMP_PATH,
        &mut snapshot_buffer,
        region_position,
        Vec::new(),
        old_timestamp.wrapping_add(1),
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();
    assert_eq!(chunks.lifecycle(imported.handle), Ok(ChunkLifecycle::Ready));
    assert!(!chunks.is_dirty(imported.handle).unwrap());
    assert!(copied_world.get(JOURNAL_PATH).is_none());

    let edited_region = copied_world.get(REGION_PATH).unwrap();
    let edited_region_view = RegionFile::parse(edited_region, RegionLimits::DEFAULT).unwrap();
    for local_z in 0..32 {
        for local_x in 0..32 {
            let before = source_region_view.chunk(local_x, local_z).unwrap();
            let after = edited_region_view.chunk(local_x, local_z).unwrap();
            if (local_x, local_z) == {
                let (_, local) = chunk_position.region_and_local();
                (local.x(), local.z())
            } {
                assert_eq!(after.unwrap().timestamp, old_timestamp.wrapping_add(1));
            } else {
                assert_eq!(
                    before.map(|record| (
                        record.timestamp,
                        record.compression,
                        record.compressed_data
                    )),
                    after.map(|record| (
                        record.timestamp,
                        record.compression,
                        record.compressed_data
                    )),
                );
            }
        }
    }

    let mut reloaded = ChunkStore::new(config).unwrap();
    let reloaded_chunk = import_region_chunk(edited_region, chunk_position, &mut reloaded).unwrap();
    assert_eq!(
        reloaded
            .resident_block(reloaded_chunk.handle, edit_position)
            .unwrap(),
        BlockQuery::Loaded(BlockState::from_raw(1))
    );
    assert_eq!(
        reloaded
            .resident_block(reloaded_chunk.handle, retained_position)
            .unwrap(),
        BlockQuery::Loaded(retained_state)
    );
    assert_eq!(source_region, source_region_copy);
}

#[test]
fn recovers_old_header_after_partial_append_or_header_failure() {
    for (failure, max_io) in [
        (Failure::Write(1), usize::MAX), // journal temp write failed
        (Failure::Write(2), usize::MAX),
        (Failure::Write(3), 2048), // half the appended sector reached disk
        (Failure::Write(3), usize::MAX), // location entry failed
        (Failure::Write(4), usize::MAX), // timestamp entry failed
        (Failure::Flush(1), usize::MAX), // journal temp sync failed
        (Failure::Flush(2), usize::MAX), // journal rename sync failed
        (Failure::Flush(3), usize::MAX), // append sync failed
        (Failure::Flush(4), usize::MAX), // header sync failed
        (Failure::Flush(5), usize::MAX), // journal deletion sync failed
        (Failure::Rename, usize::MAX),
        (Failure::Remove, usize::MAX),
    ] {
        let snapshot = initial_region();
        let plan = prepare(&snapshot);
        let mut storage = MemoryStorage::with_region(snapshot.clone());
        storage.failure = failure;
        storage.max_io = max_io;
        let file_snapshot = storage.get(REGION_PATH).unwrap().to_vec();
        let result = commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &file_snapshot,
            &plan,
            RegionLimits::DEFAULT,
        );
        assert!(result.is_err(), "expected failure at {failure:?}");

        storage.failure = Failure::None;
        if storage.get(JOURNAL_PATH).is_some() {
            recover_region_write(
                &mut storage,
                REGION_PATH,
                JOURNAL_PATH,
                RegionLimits::DEFAULT,
            )
            .unwrap();
            assert_old_chunk_is_intact(storage.get(REGION_PATH).unwrap());
        } else if failure == Failure::Flush(5) {
            assert_new_chunk_is_present(storage.get(REGION_PATH).unwrap());
            continue;
        } else {
            assert_old_chunk_is_intact(storage.get(REGION_PATH).unwrap());
        }
    }
}

#[test]
fn region_snapshot_loading_recovers_journal_before_returning_region_bytes() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.failure = Failure::Write(4); // timestamp publication after location update
    assert!(
        commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &snapshot,
            &plan,
            RegionLimits::DEFAULT,
        )
        .is_err()
    );
    assert!(storage.get(JOURNAL_PATH).is_some());

    storage.failure = Failure::None;
    let mut output = vec![0; snapshot.len() + plan.append_sectors().len()];
    let loaded = read_region_snapshot_recovering(
        &mut storage,
        REGION_PATH,
        JOURNAL_PATH,
        &mut output,
        RegionLimits::DEFAULT,
    )
    .unwrap();

    assert_eq!(loaded, snapshot.len() + plan.append_sectors().len());
    assert_old_chunk_is_intact(&output[..loaded]);
    assert_old_chunk_is_intact(storage.get(REGION_PATH).unwrap());
    assert!(storage.get(JOURNAL_PATH).is_none());
}

#[test]
fn region_snapshot_loading_recovers_before_reporting_a_small_buffer() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.failure = Failure::Write(4);
    assert!(
        commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &snapshot,
            &plan,
            RegionLimits::DEFAULT,
        )
        .is_err()
    );
    assert!(storage.get(JOURNAL_PATH).is_some());

    storage.failure = Failure::None;
    let mut output = vec![0; SECTOR_BYTES * 2 - 1];
    assert_eq!(
        read_region_snapshot_recovering(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            &mut output,
            RegionLimits::DEFAULT,
        ),
        Err(TransactionError::SnapshotBufferTooSmall),
    );
    assert_old_chunk_is_intact(storage.get(REGION_PATH).unwrap());
    assert!(storage.get(JOURNAL_PATH).is_none());
}

#[test]
fn invalid_journal_is_rejected_without_changing_the_region() {
    let snapshot = initial_region();
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.files.push(MemoryFile {
        path: JOURNAL_PATH.into(),
        bytes: vec![0; 42],
    });
    assert_eq!(
        recover_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            RegionLimits::DEFAULT,
        ),
        Err(TransactionError::InvalidJournal),
    );
    assert_eq!(storage.get(REGION_PATH).unwrap(), snapshot);
}

#[test]
fn rejects_a_plan_from_an_outdated_target_header_before_creating_journal() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut changed = snapshot.clone();
    let (_, local) = TARGET.region_and_local();
    let header = local.region_index() * 4;
    changed[SECTOR_BYTES + header..SECTOR_BYTES + header + 4]
        .copy_from_slice(&999_u32.to_be_bytes());
    let mut storage = MemoryStorage::with_region(changed);
    assert_eq!(
        commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &snapshot,
            &plan,
            RegionLimits::DEFAULT,
        ),
        Err(TransactionError::ConcurrentModification),
    );
    assert!(storage.get(JOURNAL_PATH).is_none());
}

#[test]
fn refuses_to_replace_an_unrecovered_journal() {
    let snapshot = initial_region();
    let plan = prepare(&snapshot);
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    storage.files.push(MemoryFile {
        path: JOURNAL_PATH.into(),
        bytes: vec![0; 42],
    });
    assert_eq!(
        commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            JOURNAL_TEMP_PATH,
            &snapshot,
            &plan,
            RegionLimits::DEFAULT,
        ),
        Err(TransactionError::ActiveJournal),
    );
    assert_old_chunk_is_intact(storage.get(REGION_PATH).unwrap());
}

#[test]
fn region_sidecars_cannot_alias_on_case_insensitive_storage() {
    let snapshot = region_with_orphan_sectors();
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    let aliased_backup = "WORLD/region/R.-2.-1.MCA.COMPACT.TMP";
    assert_eq!(
        compact_region(
            &mut storage,
            REGION_PATH,
            COMPACT_TEMP_PATH,
            aliased_backup,
            &snapshot,
            RegionLimits::DEFAULT,
        ),
        Err(CompactionError::InvalidPaths)
    );

    let aliased_journal = "WORLD/region/R.-2.-1.MCA";
    assert_eq!(
        recover_region_write(
            &mut storage,
            REGION_PATH,
            aliased_journal,
            RegionLimits::DEFAULT,
        ),
        Err(TransactionError::InvalidPaths)
    );
    assert_eq!(
        commit_region_write(
            &mut storage,
            REGION_PATH,
            JOURNAL_PATH,
            "WORLD/region/R.-2.-1.MCA.JOURNAL",
            &snapshot,
            &prepare(&snapshot),
            RegionLimits::DEFAULT,
        ),
        Err(TransactionError::InvalidPaths)
    );
    assert_eq!(storage.get(REGION_PATH).unwrap(), snapshot);
    assert!(storage.get(COMPACT_TEMP_PATH).is_none());
    assert!(storage.get(JOURNAL_PATH).is_none());
}

#[test]
fn compacts_orphan_sectors_and_preserves_live_chunk_payloads() {
    let snapshot = region_with_orphan_sectors();
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    compact_region(
        &mut storage,
        REGION_PATH,
        COMPACT_TEMP_PATH,
        COMPACT_BACKUP_PATH,
        &snapshot,
        RegionLimits::DEFAULT,
    )
    .unwrap();

    assert_compacted_region_matches(&snapshot, storage.get(REGION_PATH).unwrap());
    assert!(storage.get(COMPACT_TEMP_PATH).is_none());
    assert!(storage.get(COMPACT_BACKUP_PATH).is_none());
}

#[test]
fn compaction_recovery_syncs_the_region_before_removing_either_sidecar() {
    let snapshot = region_with_orphan_sectors();
    for sidecar in [COMPACT_BACKUP_PATH, COMPACT_TEMP_PATH] {
        let mut storage = MemoryStorage::with_region(snapshot.clone());
        storage.files.push(MemoryFile {
            path: sidecar.into(),
            bytes: snapshot.clone(),
        });
        storage.failure = Failure::Flush(1);

        assert!(matches!(
            recover_region_compaction(
                &mut storage,
                REGION_PATH,
                COMPACT_TEMP_PATH,
                COMPACT_BACKUP_PATH,
                RegionLimits::DEFAULT,
            ),
            Err(CompactionError::Storage(_))
        ));
        assert!(
            storage.get(sidecar) == Some(snapshot.as_slice()),
            "recovery must preserve {sidecar} when the first sync fails"
        );

        storage.failure = Failure::None;
        recover_region_compaction(
            &mut storage,
            REGION_PATH,
            COMPACT_TEMP_PATH,
            COMPACT_BACKUP_PATH,
            RegionLimits::DEFAULT,
        )
        .unwrap();
        assert_eq!(storage.get(REGION_PATH), Some(snapshot.as_slice()));
        assert!(storage.get(sidecar).is_none());
    }
}

#[test]
fn compaction_recovers_after_each_write_sync_and_swap_failure() {
    let snapshot = region_with_orphan_sectors();
    let mut successful = MemoryStorage::with_region(snapshot.clone());
    compact_region(
        &mut successful,
        REGION_PATH,
        COMPACT_TEMP_PATH,
        COMPACT_BACKUP_PATH,
        &snapshot,
        RegionLimits::DEFAULT,
    )
    .unwrap();
    let write_count = successful.writes;
    let flush_count = successful.flushes;

    let mut failures = Vec::new();
    failures.extend((1..=write_count).map(Failure::Write));
    failures.extend((1..=flush_count).map(Failure::Flush));
    failures.extend([
        Failure::RenameAt(1),
        Failure::RenameAt(2),
        Failure::RemoveAt(1),
    ]);

    for failure in failures {
        let mut storage = MemoryStorage::with_region(snapshot.clone());
        storage.failure = failure;
        let result = compact_region(
            &mut storage,
            REGION_PATH,
            COMPACT_TEMP_PATH,
            COMPACT_BACKUP_PATH,
            &snapshot,
            RegionLimits::DEFAULT,
        );
        assert!(
            result.is_err(),
            "expected compaction failure at {failure:?}"
        );

        storage.failure = Failure::None;
        recover_region_compaction(
            &mut storage,
            REGION_PATH,
            COMPACT_TEMP_PATH,
            COMPACT_BACKUP_PATH,
            RegionLimits::DEFAULT,
        )
        .unwrap();
        assert_valid_region_preserves_live_chunks(&snapshot, storage.get(REGION_PATH).unwrap());
        assert!(storage.get(COMPACT_TEMP_PATH).is_none());
        assert!(storage.get(COMPACT_BACKUP_PATH).is_none());
    }
}

#[test]
fn rejects_invalid_source_and_existing_compaction_sidecars_without_mutation() {
    let snapshot = region_with_orphan_sectors();
    let mut invalid = snapshot.clone();
    invalid[0] = 1;
    let mut storage = MemoryStorage::with_region(snapshot.clone());
    assert!(
        compact_region(
            &mut storage,
            REGION_PATH,
            COMPACT_TEMP_PATH,
            COMPACT_BACKUP_PATH,
            &invalid,
            RegionLimits::DEFAULT,
        )
        .is_err()
    );
    assert_eq!(storage.get(REGION_PATH).unwrap(), snapshot);
    assert!(storage.get(COMPACT_TEMP_PATH).is_none());

    storage.files.push(MemoryFile {
        path: COMPACT_TEMP_PATH.into(),
        bytes: vec![0; SECTOR_BYTES],
    });
    assert_eq!(
        compact_region(
            &mut storage,
            REGION_PATH,
            COMPACT_TEMP_PATH,
            COMPACT_BACKUP_PATH,
            &snapshot,
            RegionLimits::DEFAULT,
        ),
        Err(CompactionError::ActiveCompaction),
    );
    assert_eq!(storage.get(REGION_PATH).unwrap(), snapshot);
}

#[test]
fn generated_lava_illuminates_the_adjacent_anvil_chunk_but_not_a_dark_window() {
    let mut opacity = [0; 4096];
    opacity[1] = 15;
    for source in [0, 11] {
        let mut window = Vec::new();
        for x in [-1, 0] {
            let mut blocks = vec![0; 4096];
            blocks[0] = 1;
            if x == -1 {
                blocks[15] = source;
            }
            window.push(LegacyGeneratedChunkData {
                blocks: rustcraft_save_anvil::LegacyChunkBlockArrays {
                    position: ChunkPos::new(x, 0),
                    sections: vec![rustcraft_save_anvil::LegacySectionBlockArrays {
                        y: 0,
                        blocks,
                        data: vec![0; 2048],
                        add: None,
                    }],
                },
                biomes: vec![1; 256],
            });
        }
        let docs =
            build_legacy_generated_chunk_nbt(window, 0, &opacity, NbtLimits::DEFAULT).unwrap();
        let Tag::Compound(root) = &docs[1].payload else {
            panic!()
        };
        let Tag::Compound(level) = compound_field(root, "Level") else {
            panic!()
        };
        let Tag::List { values, .. } = compound_field(level, "Sections") else {
            panic!()
        };
        let Tag::Compound(section) = &values[0] else {
            panic!()
        };
        let Tag::ByteArray(light) = compound_field(section, "BlockLight") else {
            panic!()
        };
        if source == 0 {
            assert!(light.iter().all(|v| *v == 0));
        } else {
            assert_eq!(light[0] & 15, 0, "opaque neighbor");
            assert_eq!(light[8] & 15, 13, "two steps around the corner");
        }
    }
}
