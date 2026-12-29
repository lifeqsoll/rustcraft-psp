use std::fs;
use std::fs::File as FsFile;
use std::io::{Read, Seek, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{
    ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES, LightChannel,
    LightSectionUpdate,
};
use rustcraft_core::streaming::{ChunkWindow, StreamingStep, StreamingTransition};
use rustcraft_core::world::{BlockPos, ChunkPos, RegionPos};
use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;
use rustcraft_platform_api::{
    DirectoryEntry, ErrorKind, OpenOptions, Operation, PlatformError, SeekFrom, Storage, write_all,
};
use rustcraft_save_anvil::{
    CachedRegion, CompressionKind, CompressionLimits, CreativeWorldCatalog, CreativeWorldSlot,
    LegacyChunkNbtMetadata, LegacyGeneratedChunkData, LegacyPlayerInventory, LegacyPlayerItemStack,
    LegacyPlayerMotionState, LegacyPlayerSaveState, LegacyWorldPaths, NamedTag, NbtLimits,
    NbtString, RegionFile, RegionLimits, RegionWriteLimits, ResidentBlockLightRebuild, Tag,
    build_legacy_chunk_nbt, build_legacy_generated_chunk_nbt, build_legacy_level_dat,
    commit_region_write, compress, decode, decompress, encode, export_chunk_block_arrays,
    export_chunk_light_arrays, import_region_chunk, legacy_152_block_light_properties,
    prepare_chunk_write, read_region_snapshot_recovering, rebuild_legacy_height_map,
    region_cache_hit, replace_region_cache,
};

const WORLD_NAME: &str = "RustCraft disk roundtrip";
const WINDOW_ORIGIN: ChunkPos = ChunkPos::new(-1, -1);
const SAVED_CHUNK: ChunkPos = ChunkPos::new(0, 0);
const WORLD_CONFIG: ChunkStoreConfig =
    ChunkStoreConfig::new(9, 9 * 16, 9 * 16 * 8192, 0).with_light_budget(9 * 16, 9 * 16 * 4096);
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TempWorld(PathBuf);

impl TempWorld {
    fn create() -> Self {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustcraft-world-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create isolated test directory");
        Self(path)
    }
}

impl Drop for TempWorld {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct HostStorage {
    root: PathBuf,
    uppercase_listing: bool,
    flushes_until_failure: Option<usize>,
    files: Vec<Option<FsFile>>,
    directories: Vec<Option<fs::ReadDir>>,
}

impl HostStorage {
    fn new(root: &std::path::Path) -> Self {
        Self {
            root: root.to_path_buf(),
            uppercase_listing: false,
            flushes_until_failure: None,
            files: Vec::new(),
            directories: Vec::new(),
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    fn io_error(operation: Operation, error: std::io::Error) -> PlatformError {
        PlatformError::new(
            operation,
            ErrorKind::Backend,
            error.raw_os_error().unwrap_or(-1),
        )
    }

    fn invalid(operation: Operation) -> PlatformError {
        PlatformError::new(operation, ErrorKind::InvalidValue, 0)
    }
}

impl Storage for HostStorage {
    fn matches_entry(&self, listed: &[u8], requested: &[u8]) -> bool {
        if self.uppercase_listing {
            listed.eq_ignore_ascii_case(requested)
        } else {
            listed == requested
        }
    }

    type File = usize;
    type Directory = usize;

    fn open(&mut self, path: &str, options: OpenOptions) -> Result<Self::File, PlatformError> {
        if !options.is_valid() {
            return Err(Self::invalid(Operation::Open));
        }
        let mut open = fs::OpenOptions::new();
        open.read(options.read)
            .write(options.write)
            .create(options.create)
            .truncate(options.truncate)
            .append(options.append);
        let file = open
            .open(self.path(path))
            .map_err(|error| Self::io_error(Operation::Open, error))?;
        self.files.push(Some(file));
        Ok(self.files.len() - 1)
    }

    fn read(&mut self, file: Self::File, output: &mut [u8]) -> Result<usize, PlatformError> {
        self.files
            .get_mut(file)
            .and_then(Option::as_mut)
            .ok_or_else(|| Self::invalid(Operation::Read))?
            .read(output)
            .map_err(|error| Self::io_error(Operation::Read, error))
    }

    fn write(&mut self, file: Self::File, input: &[u8]) -> Result<usize, PlatformError> {
        self.files
            .get_mut(file)
            .and_then(Option::as_mut)
            .ok_or_else(|| Self::invalid(Operation::Write))?
            .write(input)
            .map_err(|error| Self::io_error(Operation::Write, error))
    }

    fn seek(
        &mut self,
        file: Self::File,
        offset: i64,
        from: SeekFrom,
    ) -> Result<u64, PlatformError> {
        let origin = match from {
            SeekFrom::Start => std::io::SeekFrom::Start(
                u64::try_from(offset).map_err(|_| Self::invalid(Operation::Seek))?,
            ),
            SeekFrom::Current => std::io::SeekFrom::Current(offset),
            SeekFrom::End => std::io::SeekFrom::End(offset),
        };
        self.files
            .get_mut(file)
            .and_then(Option::as_mut)
            .ok_or_else(|| Self::invalid(Operation::Seek))?
            .seek(origin)
            .map_err(|error| Self::io_error(Operation::Seek, error))
    }

    fn flush(&mut self, file: Self::File) -> Result<(), PlatformError> {
        if let Some(remaining) = &mut self.flushes_until_failure {
            *remaining -= 1;
            if *remaining == 0 {
                self.flushes_until_failure = None;
                return Err(PlatformError::new(
                    Operation::Flush,
                    ErrorKind::Backend,
                    -77,
                ));
            }
        }
        self.files
            .get_mut(file)
            .and_then(Option::as_mut)
            .ok_or_else(|| Self::invalid(Operation::Flush))?
            .sync_all()
            .map_err(|error| Self::io_error(Operation::Flush, error))
    }

    fn close(&mut self, file: Self::File) -> Result<(), PlatformError> {
        self.files
            .get_mut(file)
            .and_then(Option::take)
            .map(drop)
            .ok_or_else(|| Self::invalid(Operation::Close))
    }

    fn open_dir(&mut self, path: &str) -> Result<Self::Directory, PlatformError> {
        let directory = fs::read_dir(self.path(path))
            .map_err(|error| Self::io_error(Operation::OpenDirectory, error))?;
        self.directories.push(Some(directory));
        Ok(self.directories.len() - 1)
    }

    fn read_dir(
        &mut self,
        directory: Self::Directory,
        entry: &mut DirectoryEntry,
    ) -> Result<bool, PlatformError> {
        let reader = self
            .directories
            .get_mut(directory)
            .and_then(Option::as_mut)
            .ok_or_else(|| Self::invalid(Operation::ReadDirectory))?;
        let Some(item) = reader.next() else {
            return Ok(false);
        };
        let item = item.map_err(|error| Self::io_error(Operation::ReadDirectory, error))?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        if self.uppercase_listing {
            entry.set_name(name.to_ascii_uppercase().as_bytes())?;
        } else {
            entry.set_name(name.as_bytes())?;
        }
        entry.is_directory = item
            .file_type()
            .map_err(|error| Self::io_error(Operation::ReadDirectory, error))?
            .is_dir();
        entry.size_bytes = item
            .metadata()
            .map_err(|error| Self::io_error(Operation::ReadDirectory, error))?
            .len();
        Ok(true)
    }

    fn close_dir(&mut self, directory: Self::Directory) -> Result<(), PlatformError> {
        self.directories
            .get_mut(directory)
            .and_then(Option::take)
            .map(drop)
            .ok_or_else(|| Self::invalid(Operation::CloseDirectory))
    }

    fn create_dir(&mut self, path: &str) -> Result<(), PlatformError> {
        fs::create_dir(self.path(path))
            .map_err(|error| Self::io_error(Operation::CreateDirectory, error))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), PlatformError> {
        fs::rename(self.path(from), self.path(to))
            .map_err(|error| Self::io_error(Operation::Rename, error))
    }

    fn remove_file(&mut self, path: &str) -> Result<(), PlatformError> {
        fs::remove_file(self.path(path)).map_err(|error| Self::io_error(Operation::Remove, error))
    }
}

#[test]
fn generated_world_files_and_anvil_chunk_reload_from_a_host_directory() {
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut source = ChunkStore::new(WORLD_CONFIG).unwrap();
    let mut generated = Vec::new();
    let mut expected_saved_blocks = None;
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
            if position == SAVED_CHUNK {
                expected_saved_blocks = Some(export_chunk_block_arrays(&source, handle).unwrap());
            }
        }
    }

    let mut opacity_by_block_id = [0_u8; 4096];
    for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *opacity = properties.light_opacity;
        }
    }
    let documents =
        build_legacy_generated_chunk_nbt(generated, 17, &opacity_by_block_id, NbtLimits::DEFAULT)
            .unwrap();
    let saved_document = documents
        .into_iter()
        .find(|document| chunk_position(document) == SAVED_CHUNK)
        .expect("generated Anvil document for selected chunk");

    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("WORLD").unwrap();
    paths.create_layout(&mut storage).unwrap();

    let player_fields = vec![named("OnGround", Tag::Byte(1))];
    paths
        .save_world_data(
            &mut storage,
            world_data(player_fields.clone()),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(
        paths
            .load_world_seed(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap(),
        3
    );
    paths
        .save_player_data(
            &mut storage,
            "OraclePlayer",
            player_fields,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    paths
        .write_session_lock(&mut storage, 1_700_000_000_123)
        .unwrap();

    let empty_region = vec![0; 8192];
    let region_path = format!("{}/r.0.0.mca", paths.region_dir());
    let journal_path = format!("{region_path}.journal");
    let journal_temp_path = format!("{journal_path}.tmp");
    let region_file = storage
        .open(
            &region_path,
            OpenOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    write_all(&mut storage, region_file, &empty_region).unwrap();
    storage.flush(region_file).unwrap();
    storage.close(region_file).unwrap();
    let plan = prepare_chunk_write(
        &empty_region,
        RegionPos::new(0, 0),
        SAVED_CHUNK,
        &saved_document,
        17,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();
    commit_region_write(
        &mut storage,
        &region_path,
        &journal_path,
        &journal_temp_path,
        &empty_region,
        &plan,
        RegionLimits::DEFAULT,
    )
    .unwrap();

    let level = paths
        .load_world_data(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();
    assert_eq!(
        field(field(&level.payload, "Data"), "RandomSeed"),
        &Tag::Long(3)
    );
    assert_eq!(
        field(field(&level.payload, "Data"), "LevelName"),
        &Tag::String(NbtString::from_utf8(WORLD_NAME))
    );
    assert!(matches!(
        field(&level.payload, "Data"),
        Tag::Compound(fields) if fields.iter().any(|child| child.name == NbtString::from_utf8("Player"))
    ));

    let player = paths
        .load_player_data(
            &mut storage,
            "OraclePlayer",
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(field(&player.payload, "OnGround"), &Tag::Byte(1));
    assert_eq!(
        fs::read(temp.0.join(paths.session_lock())).unwrap(),
        [0, 0, 1, 139, 207, 229, 104, 123]
    );

    let mut region_buffer = vec![0; RegionLimits::DEFAULT.max_file_bytes];
    let region_length = read_region_snapshot_recovering(
        &mut storage,
        &region_path,
        &journal_path,
        &mut region_buffer,
        RegionLimits::DEFAULT,
    )
    .unwrap();
    let loaded_region = &region_buffer[..region_length];
    let region = RegionFile::parse(loaded_region, RegionLimits::DEFAULT).unwrap();
    let (_, local) = SAVED_CHUNK.region_and_local();
    assert!(region.chunk(local.x(), local.z()).unwrap().is_some());
    let mut reloaded_chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 0).with_light_budget(16, 16 * 4096),
    )
    .unwrap();
    let imported = import_region_chunk(loaded_region, SAVED_CHUNK, &mut reloaded_chunks).unwrap();
    assert!(imported.non_air_blocks > 0);
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        reloaded_chunks
            .advance_lifecycle(imported.handle, next)
            .unwrap();
    }
    assert_eq!(
        export_chunk_block_arrays(&reloaded_chunks, imported.handle).unwrap(),
        expected_saved_blocks.expect("saved chunk generated")
    );
}

#[test]
fn streaming_loads_saved_neighbor_across_signed_region_boundary() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("STREAM").unwrap();
    paths.create_layout(&mut storage).unwrap();

    let old_position = ChunkPos::new(-1, 0);
    let target_position = ChunkPos::new(0, 0);
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut generated = ChunkStore::new(WORLD_CONFIG).unwrap();
    let mut expected_target = None;
    let mut opacity = [0; 4096];
    for (block_id, value) in opacity.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *value = properties.light_opacity;
        }
    }

    for position in [old_position, target_position] {
        let handle = generated.request_chunk(position).unwrap();
        generator
            .populate_chunk_store(&mut generated, handle, position)
            .unwrap();
        for next in [
            ChunkLifecycle::Lighting,
            ChunkLifecycle::MeshPending,
            ChunkLifecycle::Ready,
        ] {
            generated.advance_lifecycle(handle, next).unwrap();
        }
        let blocks = export_chunk_block_arrays(&generated, handle).unwrap();
        if position == target_position {
            expected_target = Some(blocks.clone());
        }
        let document = build_legacy_generated_chunk_nbt(
            vec![LegacyGeneratedChunkData {
                blocks,
                biomes: generator
                    .biome_ids_for_chunk(position.x, position.z)
                    .unwrap(),
            }],
            17,
            &opacity,
            NbtLimits::DEFAULT,
        )
        .unwrap()
        .remove(0);
        let region_position = position.region_and_local().0;
        let region_path = format!(
            "{}/r.{}.{}.mca",
            paths.region_dir(),
            region_position.x,
            region_position.z
        );
        let empty_region = vec![0; 8192];
        let file = storage
            .open(
                &region_path,
                OpenOptions {
                    read: false,
                    write: true,
                    create: true,
                    truncate: true,
                    append: false,
                },
            )
            .unwrap();
        write_all(&mut storage, file, &empty_region).unwrap();
        storage.flush(file).unwrap();
        storage.close(file).unwrap();
        let plan = prepare_chunk_write(
            &empty_region,
            region_position,
            position,
            &document,
            17,
            RegionWriteLimits::DEFAULT,
        )
        .unwrap();
        commit_region_write(
            &mut storage,
            &region_path,
            &format!("{region_path}.journal"),
            &format!("{region_path}.journal.tmp"),
            &empty_region,
            &plan,
            RegionLimits::DEFAULT,
        )
        .unwrap();
    }

    assert_eq!(old_position.region_and_local().0, RegionPos::new(-1, 0));
    assert_eq!(target_position.region_and_local().0, RegionPos::new(0, 0));

    let mut runtime_chunks = ChunkStore::new(WORLD_CONFIG).unwrap();
    let mut region_cache = None;
    let mut cache_switches = 0;
    let old_handle = read_saved_chunk_through_region_cache(
        &mut storage,
        &paths,
        &mut runtime_chunks,
        &mut region_cache,
        &mut cache_switches,
        old_position,
    );
    let mut transition = StreamingTransition::new(old_position);
    transition.begin(target_position);
    let window = ChunkWindow::new(0).unwrap();
    let mut resident = [old_position, ChunkPos::new(99, 99)];
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(88, 88); 1];
    assert_eq!(
        transition
            .plan_step(window, &resident[..1], &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target_position,
            position: target_position,
            evict_count: 1,
        }
    );
    let mut target_handle = None;
    assert_eq!(
        transition.execute_load(target_position, target_position, 0, || {
            target_handle = Some(read_saved_chunk_through_region_cache(
                &mut storage,
                &paths,
                &mut runtime_chunks,
                &mut region_cache,
                &mut cache_switches,
                target_position,
            ));
            Ok::<_, ()>(())
        }),
        Ok(true)
    );
    let target_handle = target_handle.expect("HostStorage loaded the target region record");
    assert_eq!(cache_switches, 1);
    assert_eq!(
        region_cache.as_ref().map(CachedRegion::position),
        Some(RegionPos::new(0, 0))
    );
    resident[1] = target_position;
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target_position,
            evict_count: 1,
        }
    );
    assert_eq!(evictions, [old_position]);

    assert_eq!(
        transition.preflight_meshes(target_position, || {
            for section_y in 0..16 {
                if runtime_chunks
                    .section_storage_kind(target_handle, section_y)
                    .unwrap()
                    .is_some()
                {
                    ChunkMesh::build(&runtime_chunks, target_handle, section_y, 8192).unwrap();
                }
            }
            Ok::<_, ()>(())
        }),
        Ok(true)
    );
    runtime_chunks.evict_clean(old_handle).unwrap();
    assert!(transition.commit(target_position));
    assert_eq!(transition.committed_center(), target_position);
    assert_eq!(runtime_chunks.position(target_handle), Ok(target_position));
    assert_eq!(
        export_chunk_block_arrays(&runtime_chunks, target_handle).unwrap(),
        expected_target.expect("target chunk was generated")
    );
}

fn read_saved_chunk_through_region_cache(
    storage: &mut HostStorage,
    paths: &LegacyWorldPaths,
    chunks: &mut ChunkStore,
    cache: &mut Option<CachedRegion>,
    cache_switches: &mut usize,
    position: ChunkPos,
) -> rustcraft_core::chunks::ChunkHandle {
    let region_position = position.region_and_local().0;
    if !region_cache_hit(cache.as_ref().map(CachedRegion::position), region_position) {
        let region_path = format!(
            "{}/r.{}.{}.mca",
            paths.region_dir(),
            region_position.x,
            region_position.z
        );
        let mut buffer = vec![0; RegionLimits::DEFAULT.max_file_bytes];
        let length = read_region_snapshot_recovering(
            storage,
            &region_path,
            &format!("{region_path}.journal"),
            &mut buffer,
            RegionLimits::DEFAULT,
        )
        .unwrap();
        let bytes = buffer[..length].to_vec();
        if replace_region_cache(cache, region_position, bytes).is_some() {
            *cache_switches += 1;
        }
    }

    let cached = cache.as_ref().expect("cache populated from region storage");
    let report = import_region_chunk(cached.bytes(), position, chunks).unwrap();
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        chunks.advance_lifecycle(report.handle, next).unwrap();
    }
    report.handle
}

#[test]
fn missing_saved_neighbor_record_retries_without_evicting_old_window() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("MISSING_NEIGHBOR").unwrap();
    paths.create_layout(&mut storage).unwrap();

    let old_position = ChunkPos::new(-1, 0);
    let target_position = ChunkPos::new(0, 0);
    let mut chunks = ChunkStore::new(WORLD_CONFIG).unwrap();
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let old_handle = chunks.request_chunk(old_position).unwrap();
    generator
        .populate_chunk_store(&mut chunks, old_handle, old_position)
        .unwrap();
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(old_handle, next).unwrap();
    }

    let missing_region = paths.region_paths(RegionPos::new(0, 0)).unwrap();
    let file = storage
        .open(
            missing_region.file(),
            OpenOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    write_all(&mut storage, file, &[0; 8192]).unwrap();
    storage.flush(file).unwrap();
    storage.close(file).unwrap();

    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(old_position);
    transition.begin(target_position);
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(88, 88); 1];
    assert_eq!(
        transition
            .plan_step(window, &[old_position], &mut loads, &mut evictions, 40)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target_position,
            position: target_position,
            evict_count: 1,
        }
    );
    assert_eq!(evictions, [old_position]);

    assert_eq!(
        transition.execute_load(target_position, target_position, 40, || {
            let mut region_bytes = vec![0; 8192];
            let length = read_region_snapshot_recovering(
                &mut storage,
                missing_region.file(),
                missing_region.journal(),
                &mut region_bytes,
                RegionLimits::DEFAULT,
            )
            .map_err(|_| "cannot read target region")?;
            import_region_chunk(&region_bytes[..length], target_position, &mut chunks)
                .map_err(|_| "target record is missing")?;
            Ok::<_, &str>(())
        }),
        Err("target record is missing")
    );
    assert_eq!(transition.committed_center(), old_position);
    assert_eq!(transition.blocked_position(), Some(target_position));
    assert_eq!(chunks.position(old_handle), Ok(old_position));
    assert!(!transition.commit(target_position));
    assert_eq!(
        transition
            .plan_step(window, &[old_position], &mut loads, &mut evictions, 59)
            .unwrap(),
        StreamingStep::Waiting {
            center: target_position,
            blocked_position: target_position,
        }
    );
    assert_eq!(
        transition
            .plan_step(window, &[old_position], &mut loads, &mut evictions, 60)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target_position,
            position: target_position,
            evict_count: 1,
        }
    );
    assert_eq!(chunks.position(old_handle), Ok(old_position));
}

#[test]
fn world_seed_load_recovers_from_a_corrupt_primary_metadata_file() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("WORLD").unwrap();
    paths.create_layout(&mut storage).unwrap();

    paths
        .save_world_data(
            &mut storage,
            world_data(Vec::new()),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    let mut newer_world = world_data(Vec::new());
    newer_world.seed = 99;
    paths
        .save_world_data(
            &mut storage,
            newer_world,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    let corrupt_file = storage
        .open(
            paths.level_dat(),
            OpenOptions {
                read: false,
                write: true,
                create: false,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    let malformed_seed = NamedTag::new(
        NbtString::default(),
        Tag::Compound(vec![named(
            "Data",
            Tag::Compound(vec![named("RandomSeed", Tag::Int(99))]),
        )]),
    );
    let malformed_nbt = encode(&malformed_seed, NbtLimits::DEFAULT).unwrap();
    let malformed_level = compress(
        &malformed_nbt,
        CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    write_all(&mut storage, corrupt_file, &malformed_level).unwrap();
    storage.flush(corrupt_file).unwrap();
    storage.close(corrupt_file).unwrap();

    assert_eq!(
        paths
            .load_world_seed(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap(),
        3
    );
}

#[test]
fn generated_chunk_document_saves_and_reloads_through_world_directory_paths() {
    const POSITION: ChunkPos = ChunkPos::new(0, 0);
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();

    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 0).with_light_budget(16, 16 * 4096),
    )
    .unwrap();
    let handle = chunks.request_chunk(POSITION).unwrap();
    generator
        .populate_chunk_store(&mut chunks, handle, POSITION)
        .unwrap();
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    let edited_position = BlockPos::new(1, 140, 1);
    chunks
        .set_block(edited_position, BlockState::from_raw(1))
        .unwrap();
    let expected = export_chunk_block_arrays(&chunks, handle).unwrap();
    let mut opacity = [0; 4096];
    for (block_id, value) in opacity.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *value = properties.light_opacity;
        }
    }
    let document = build_legacy_generated_chunk_nbt(
        vec![LegacyGeneratedChunkData {
            blocks: expected.clone(),
            biomes: generator
                .biome_ids_for_chunk(POSITION.x, POSITION.z)
                .unwrap(),
        }],
        17,
        &opacity,
        NbtLimits::DEFAULT,
    )
    .unwrap()
    .pop()
    .unwrap();

    assert!(
        !paths
            .region_exists(&mut storage, RegionPos::new(0, 0))
            .unwrap()
    );
    storage.flushes_until_failure = Some(2);
    assert_eq!(
        paths.save_chunk_document(
            &mut storage,
            POSITION,
            &document,
            17,
            RegionWriteLimits::DEFAULT,
        ),
        Err(rustcraft_save_anvil::WorldDirectoryError::Storage(
            PlatformError::new(Operation::Flush, ErrorKind::Backend, -77)
        ))
    );
    let region_paths = paths.region_paths(RegionPos::new(0, 0)).unwrap();
    assert!(!temp.0.join(region_paths.journal()).exists());
    let initial_header = fs::read(temp.0.join(region_paths.file())).unwrap();
    assert_eq!(
        initial_header.len(),
        rustcraft_save_anvil::REGION_HEADER_BYTES
    );
    assert!(initial_header.iter().all(|&byte| byte == 0));

    paths
        .save_chunk_document(
            &mut storage,
            POSITION,
            &document,
            17,
            RegionWriteLimits::DEFAULT,
        )
        .unwrap();
    assert!(
        paths
            .region_exists(&mut storage, RegionPos::new(0, 0))
            .unwrap()
    );
    let mut region = paths
        .load_region(&mut storage, RegionPos::new(0, 0), RegionLimits::DEFAULT)
        .unwrap()
        .unwrap();
    for timestamp in 18..30 {
        paths
            .save_chunk_document_from_snapshot(
                &mut storage,
                POSITION,
                &document,
                timestamp,
                &region,
                RegionWriteLimits::DEFAULT,
            )
            .unwrap();
        region = paths
            .load_region(&mut storage, RegionPos::new(0, 0), RegionLimits::DEFAULT)
            .unwrap()
            .unwrap();
    }
    let uncompact_len = region.len();
    assert!(
        RegionFile::parse(&region, RegionLimits::DEFAULT)
            .unwrap()
            .should_compact()
            .unwrap()
    );
    paths
        .compact_region_from_snapshot(
            &mut storage,
            RegionPos::new(0, 0),
            &region,
            RegionLimits::DEFAULT,
        )
        .unwrap();
    region = paths
        .load_region(&mut storage, RegionPos::new(0, 0), RegionLimits::DEFAULT)
        .unwrap()
        .unwrap();
    assert!(region.len() < uncompact_len);
    assert!(
        !RegionFile::parse(&region, RegionLimits::DEFAULT)
            .unwrap()
            .should_compact()
            .unwrap()
    );
    for timestamp in 30..55 {
        paths
            .save_chunk_document(
                &mut storage,
                POSITION,
                &document,
                timestamp,
                RegionWriteLimits::DEFAULT,
            )
            .unwrap();
    }
    let region = paths
        .load_region(&mut storage, RegionPos::new(0, 0), RegionLimits::DEFAULT)
        .unwrap()
        .unwrap();
    assert!(
        !RegionFile::parse(&region, RegionLimits::DEFAULT)
            .unwrap()
            .should_compact()
            .unwrap()
    );
    let region_paths = paths.region_paths(RegionPos::new(0, 0)).unwrap();
    fs::rename(
        temp.0.join(region_paths.file()),
        temp.0.join(region_paths.compaction_backup()),
    )
    .unwrap();
    assert!(
        paths
            .region_exists(&mut storage, RegionPos::new(0, 0))
            .unwrap()
    );
    assert!(temp.0.join(region_paths.file()).is_file());
    assert!(!temp.0.join(region_paths.compaction_backup()).exists());
    let mut restored = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 0).with_light_budget(16, 16 * 4096),
    )
    .unwrap();
    let imported = import_region_chunk(&region, POSITION, &mut restored).unwrap();
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        restored.advance_lifecycle(imported.handle, next).unwrap();
    }
    assert_eq!(
        export_chunk_block_arrays(&restored, imported.handle).unwrap(),
        expected
    );
    assert_eq!(
        paths.region_paths(RegionPos::new(0, 0)).unwrap().file(),
        "CREATIVE/region/r.0.0.mca"
    );
}

#[test]
fn pending_runtime_lighting_roundtrips_through_host_disk_anvil_file() {
    const POSITION: ChunkPos = ChunkPos::new(0, 0);
    const TORCH: BlockPos = BlockPos::new(8, 15, 8);
    let temp = TempWorld::create();
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    let config = ChunkStoreConfig::new(1, 16, 16 * 8192, 0)
        .with_light_budget(16, 16 * LIGHT_NIBBLE_BYTES * 2);

    let mut source = ChunkStore::new(config).unwrap();
    let handle = source.request_chunk(POSITION).unwrap();
    source.begin_chunk_load(handle).unwrap();
    source
        .load_block(handle, BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();

    let block_light = [0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = [0; LIGHT_NIBBLE_BYTES];
    sky_light[17 / 2] = 9 << 4;
    source
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::Lighting)
        .unwrap();
    source.clear_dirty_light_sections(handle, u16::MAX).unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::MeshPending)
        .unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::Ready)
        .unwrap();

    source.set_block(TORCH, BlockState::from_raw(50)).unwrap();
    let pending_mask = source.dirty_light_sections(handle).unwrap();
    assert_ne!(pending_mask, 0, "placing a torch must queue relighting");

    let mut rebuild = ResidentBlockLightRebuild::new(&source, &[handle]).unwrap();
    let mut step_count = 0;
    while !rebuild.is_complete() {
        let progress = rebuild.step(&source, 16_384).unwrap();
        assert!(progress.processed_operations <= 16_384);
        step_count += 1;
        assert!(step_count < 10_000, "bounded light rebuild must finish");
    }
    let rebuilt = rebuild.finish().unwrap();
    assert_eq!(rebuilt.len(), 1);
    let updates: Vec<_> = rebuilt[0]
        .sections
        .iter()
        .map(|section| {
            LightSectionUpdate::new(handle, section.y, &section.block_light, &section.sky_light)
        })
        .collect();
    source.replace_section_lights_many(&updates).unwrap();
    source
        .clear_dirty_light_sections(handle, pending_mask)
        .unwrap();
    assert_eq!(source.dirty_light_sections(handle).unwrap(), 0);
    assert_eq!(
        source.section_light(handle, 0, LightChannel::Sky, 17),
        Ok(9),
        "the packed low nibble of the original SkyLight value must survive"
    );
    assert_eq!(
        source.section_light(handle, 1, LightChannel::Block, 8 * 16 + 8),
        Ok(13),
        "BlockLight must reach the adjacent light-only section"
    );

    let blocks = export_chunk_block_arrays(&source, handle).unwrap();
    assert_eq!(
        blocks
            .sections
            .iter()
            .map(|section| section.y)
            .collect::<Vec<_>>(),
        [0],
        "section 1 must have lighting data but no block storage"
    );
    let lighting = export_chunk_light_arrays(&source, handle, &blocks).unwrap();
    assert_eq!(
        lighting.iter().map(|section| section.y).collect::<Vec<_>>(),
        [0, 1],
        "the block-free section carrying light must be written to NBT"
    );
    let saved_block_light = lighting[1].block_light.clone();
    let saved_sky_light = lighting[0].sky_light.clone();
    let height_map = rebuild_legacy_height_map(&blocks, &[0; 4096]).unwrap();
    let document = build_legacy_chunk_nbt(
        blocks,
        lighting,
        LegacyChunkNbtMetadata {
            last_update: 0,
            terrain_populated: false,
            height_map: height_map.to_vec(),
            biomes: vec![1; 256],
            entities: Vec::new(),
            tile_entities: Vec::new(),
            pending_ticks: None,
        },
        NbtLimits::DEFAULT,
    )
    .unwrap();

    paths.create_layout(&mut HostStorage::new(&temp.0)).unwrap();
    {
        let mut storage = HostStorage::new(&temp.0);
        paths
            .save_chunk_document(
                &mut storage,
                POSITION,
                &document,
                1,
                RegionWriteLimits::DEFAULT,
            )
            .unwrap();
        let file = paths.region_paths(POSITION.region_and_local().0).unwrap();
        assert!(temp.0.join(file.file()).is_file());
    }

    let mut reopened_storage = HostStorage::new(&temp.0);
    let reopened_region = paths
        .load_region(
            &mut reopened_storage,
            RegionPos::new(0, 0),
            RegionLimits::DEFAULT,
        )
        .unwrap()
        .unwrap();
    let mut reopened = ChunkStore::new(config).unwrap();
    let imported = import_region_chunk(&reopened_region, POSITION, &mut reopened).unwrap();
    assert_eq!(
        imported.section_count, 2,
        "the imported NBT record must retain its light-only section"
    );
    assert_eq!(
        reopened.section_storage_kind(imported.handle, 1).unwrap(),
        None
    );
    let mut actual_block_light = [0; LIGHT_NIBBLE_BYTES];
    let mut actual_sky_light = [0; LIGHT_NIBBLE_BYTES];
    reopened
        .copy_section_lights(
            imported.handle,
            0,
            &mut actual_block_light,
            &mut actual_sky_light,
        )
        .unwrap();
    assert_eq!(actual_sky_light.as_slice(), saved_sky_light.as_slice());
    reopened
        .copy_section_lights(
            imported.handle,
            1,
            &mut actual_block_light,
            &mut actual_sky_light,
        )
        .unwrap();
    assert_eq!(actual_block_light.as_slice(), saved_block_light.as_slice());
    assert_eq!(
        reopened.section_light(imported.handle, 1, LightChannel::Block, 8 * 16 + 8),
        Ok(13)
    );
}

#[test]
fn world_directory_initializes_once_and_reuses_its_saved_seed() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("WORLD").unwrap();

    let first = paths
        .open_or_initialize_world(
            &mut storage,
            world_data(Vec::new()),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(first.seed, 3);
    assert!(first.created);

    let mut ignored_defaults = world_data(Vec::new());
    ignored_defaults.seed = 99;
    let second = paths
        .open_or_initialize_world(
            &mut storage,
            ignored_defaults,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(second.seed, 3);
    assert!(!second.created);
}

#[test]
fn creative_world_catalog_scan_creates_missing_parent_and_returns_empty_slots() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let catalog = CreativeWorldCatalog::new("RustCraft").unwrap();

    let worlds = catalog.scan(&mut storage).unwrap();

    assert_eq!(
        worlds.first_free(),
        Some(CreativeWorldSlot::new(0).unwrap())
    );
    assert!(!worlds.contains(CreativeWorldSlot::new(0).unwrap()));
    assert!(temp.0.join("RustCraft").is_dir());
    assert!(!temp.0.join("RustCraft/CREATIVE").exists());
}

#[test]
fn creative_world_catalog_preserves_legacy_path_and_discovers_only_slot_directories() {
    let temp = TempWorld::create();
    fs::create_dir(temp.0.join("RustCraft")).unwrap();
    fs::create_dir(temp.0.join("RustCraft/CREATIVE")).unwrap();
    fs::create_dir(temp.0.join("RustCraft/CREATIVE_03")).unwrap();
    fs::write(
        temp.0.join("RustCraft/CREATIVE_02"),
        b"not a world directory",
    )
    .unwrap();
    fs::create_dir(temp.0.join("RustCraft/OTHER")).unwrap();

    let mut storage = HostStorage::new(&temp.0);
    let catalog = CreativeWorldCatalog::new("RustCraft").unwrap();
    let worlds = catalog.scan(&mut storage).unwrap();

    let legacy = CreativeWorldSlot::new(0).unwrap();
    let second = CreativeWorldSlot::new(1).unwrap();
    let third = CreativeWorldSlot::new(2).unwrap();
    assert_eq!(
        catalog.world_paths(legacy).unwrap().root(),
        "RustCraft/CREATIVE"
    );
    assert_eq!(
        catalog.world_paths(second).unwrap().root(),
        "RustCraft/CREATIVE_02"
    );
    assert!(worlds.contains(legacy));
    assert!(!worlds.contains(second));
    assert!(worlds.contains(third));
    assert_eq!(worlds.first_free(), Some(second));
}

#[test]
fn creative_catalog_creates_selected_slot_and_reopens_it_without_touching_legacy_or_import() {
    let temp = TempWorld::create();
    let parent = temp.0.join("RustCraft");
    fs::create_dir(&parent).unwrap();
    let imported_region = parent.join("WORLD/region/r.-1.-1.mca");
    fs::create_dir_all(imported_region.parent().unwrap()).unwrap();
    fs::write(&imported_region, b"read-only imported region fixture").unwrap();
    let imported_bytes = fs::read(&imported_region).unwrap();

    let mut storage = HostStorage::new(&temp.0);
    let catalog = CreativeWorldCatalog::new("RustCraft").unwrap();
    let legacy_slot = CreativeWorldSlot::new(0).unwrap();
    let legacy_paths = catalog.world_paths(legacy_slot).unwrap();
    let legacy_open = legacy_paths
        .open_or_initialize_world(
            &mut storage,
            world_data(Vec::new()),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert!(legacy_open.created);
    assert_eq!(legacy_open.seed, 3);
    let legacy_player = LegacyPlayerSaveState {
        motion: LegacyPlayerMotionState {
            position: [1.5, 68.0, -2.5],
            motion: [0.0, 0.0, 0.0],
            rotation: [45.0, 0.0],
            on_ground: true,
            fall_distance: 0.0,
        },
        inventory: None,
    };
    legacy_paths
        .save_player_state(
            &mut storage,
            "RustCraft",
            legacy_player,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    let legacy_level_before = fs::read(temp.0.join(legacy_paths.level_dat())).unwrap();

    let initial_slots = catalog.scan(&mut storage).unwrap();
    assert!(initial_slots.contains(legacy_slot));
    let selected_slot = initial_slots.first_free().unwrap();
    assert_eq!(selected_slot.index(), 1);
    let selected_paths = catalog.world_paths(selected_slot).unwrap();
    let selected_seed = -9_876_543_210;
    let mut selected_world = world_data(Vec::new());
    selected_world.seed = selected_seed;
    let created = selected_paths
        .open_or_initialize_world(
            &mut storage,
            selected_world,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert!(created.created);
    assert_eq!(created.seed, selected_seed);
    let selected_player = LegacyPlayerSaveState {
        motion: LegacyPlayerMotionState {
            position: [12.5, 74.0, 8.5],
            motion: [0.01, -0.08, 0.0],
            rotation: [180.0, -15.0],
            on_ground: false,
            fall_distance: 1.0,
        },
        inventory: Some(LegacyPlayerInventory {
            slots: [
                Some(LegacyPlayerItemStack {
                    item_id: 1,
                    count: 32,
                    damage: 0,
                }),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ],
            selected_slot: 0,
        }),
    };
    selected_paths
        .save_player_state(
            &mut storage,
            "RustCraft",
            selected_player,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    let saved_chunk_position = ChunkPos::new(-1, -1);
    let mut generator =
        LegacyOverworldGenerator::new(selected_seed, LegacyWorldType::Default).unwrap();
    let mut generated_chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 0).with_light_budget(16, 16 * 4096),
    )
    .unwrap();
    let generated_handle = generated_chunks
        .request_chunk(saved_chunk_position)
        .unwrap();
    generator
        .populate_chunk_store(
            &mut generated_chunks,
            generated_handle,
            saved_chunk_position,
        )
        .unwrap();
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        generated_chunks
            .advance_lifecycle(generated_handle, next)
            .unwrap();
    }
    let expected_chunk = export_chunk_block_arrays(&generated_chunks, generated_handle).unwrap();
    let generated_biomes = generator
        .biome_ids_for_chunk(saved_chunk_position.x, saved_chunk_position.z)
        .unwrap();
    let mut opacity_by_block_id = [0; 4096];
    for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *opacity = properties.light_opacity;
        }
    }
    let generated_document = build_legacy_generated_chunk_nbt(
        vec![LegacyGeneratedChunkData {
            blocks: expected_chunk.clone(),
            biomes: generated_biomes,
        }],
        19,
        &opacity_by_block_id,
        NbtLimits::DEFAULT,
    )
    .unwrap()
    .pop()
    .unwrap();
    selected_paths
        .save_chunk_document(
            &mut storage,
            saved_chunk_position,
            &generated_document,
            19,
            RegionWriteLimits::DEFAULT,
        )
        .unwrap();
    drop(storage);

    let mut reopened_storage = HostStorage::new(&temp.0);
    let reopened_catalog = CreativeWorldCatalog::new("RustCraft").unwrap();
    let reopened_slots = reopened_catalog.scan(&mut reopened_storage).unwrap();
    assert!(reopened_slots.contains(legacy_slot));
    assert!(reopened_slots.contains(selected_slot));
    let reopened_selected = reopened_catalog.world_paths(selected_slot).unwrap();
    let mut replacement_defaults = world_data(Vec::new());
    replacement_defaults.seed = 77;
    let reopened = reopened_selected
        .open_or_initialize_world(
            &mut reopened_storage,
            replacement_defaults.clone(),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert!(!reopened.created);
    assert_eq!(reopened.seed, selected_seed);
    assert_eq!(
        reopened_selected
            .load_player_state(
                &mut reopened_storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        Some(selected_player)
    );
    let saved_region = reopened_selected
        .load_region(
            &mut reopened_storage,
            RegionPos::new(-1, -1),
            RegionLimits::DEFAULT,
        )
        .unwrap()
        .unwrap();
    let mut reopened_chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 0).with_light_budget(16, 16 * 4096),
    )
    .unwrap();
    let imported =
        import_region_chunk(&saved_region, saved_chunk_position, &mut reopened_chunks).unwrap();
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        reopened_chunks
            .advance_lifecycle(imported.handle, next)
            .unwrap();
    }
    assert_eq!(
        export_chunk_block_arrays(&reopened_chunks, imported.handle).unwrap(),
        expected_chunk
    );

    let reopened_legacy = reopened_catalog.world_paths(legacy_slot).unwrap();
    let legacy_again = reopened_legacy
        .open_or_initialize_world(
            &mut reopened_storage,
            replacement_defaults,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert!(!legacy_again.created);
    assert_eq!(legacy_again.seed, 3);
    assert_eq!(
        reopened_legacy
            .load_player_state(
                &mut reopened_storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        Some(legacy_player)
    );
    assert_eq!(
        fs::read(temp.0.join(reopened_legacy.level_dat())).unwrap(),
        legacy_level_before
    );
    assert_eq!(fs::read(imported_region).unwrap(), imported_bytes);
}

#[test]
fn creative_world_catalog_rejects_invalid_slot_and_parent_paths() {
    assert!(CreativeWorldSlot::new(CreativeWorldCatalog::SLOT_COUNT).is_none());
    assert!(CreativeWorldCatalog::new("").is_err());
    assert!(CreativeWorldCatalog::new("RustCraft/../outside").is_err());
}

#[test]
fn existing_world_with_unreadable_seed_is_not_replaced_by_defaults() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("WORLD").unwrap();
    paths
        .open_or_initialize_world(
            &mut storage,
            world_data(Vec::new()),
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    let file = storage
        .open(
            paths.level_dat(),
            OpenOptions {
                read: false,
                write: true,
                create: false,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    write_all(&mut storage, file, b"corrupt existing world").unwrap();
    storage.flush(file).unwrap();
    storage.close(file).unwrap();

    let mut replacement_defaults = world_data(Vec::new());
    replacement_defaults.seed = 99;
    assert!(
        paths
            .open_or_initialize_world(
                &mut storage,
                replacement_defaults,
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .is_err()
    );
    assert!(
        paths
            .load_world_seed(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .is_err()
    );
}

#[test]
fn player_motion_state_uses_the_player_backup_and_defaults_when_absent() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("WORLD").unwrap();
    paths.create_layout(&mut storage).unwrap();
    assert_eq!(
        paths
            .load_player_motion_state(
                &mut storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        None
    );

    let original = LegacyPlayerMotionState {
        position: [4.5, 70.0, -3.5],
        motion: [0.01, -0.08, 0.02],
        rotation: [92.25, -17.5],
        on_ground: false,
        fall_distance: 1.25,
    };
    paths
        .save_player_motion_state(
            &mut storage,
            "RustCraft",
            original,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    let newer = LegacyPlayerMotionState {
        position: [-15.5, 80.0, 20.5],
        ..original
    };
    paths
        .save_player_motion_state(
            &mut storage,
            "RustCraft",
            newer,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    let (primary, _, _) = paths.player_paths("RustCraft").unwrap();
    let file = storage
        .open(
            &primary,
            OpenOptions {
                read: false,
                write: true,
                create: false,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    write_all(&mut storage, file, b"broken player data").unwrap();
    storage.flush(file).unwrap();
    storage.close(file).unwrap();

    assert_eq!(
        paths
            .load_player_motion_state(
                &mut storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        Some(original)
    );
}

#[test]
fn player_save_state_persists_hotbar_and_selected_slot_through_world_paths() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("WORLD").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let expected = LegacyPlayerSaveState {
        motion: LegacyPlayerMotionState {
            position: [4.5, 70.0, -3.5],
            motion: [0.01, -0.08, 0.02],
            rotation: [92.25, -17.5],
            on_ground: false,
            fall_distance: 1.25,
        },
        inventory: Some(LegacyPlayerInventory {
            slots: [
                Some(LegacyPlayerItemStack {
                    item_id: 1,
                    count: 64,
                    damage: 0,
                }),
                None,
                Some(LegacyPlayerItemStack {
                    item_id: 12,
                    count: 5,
                    damage: 2,
                }),
                None,
                None,
                None,
                None,
                None,
                Some(LegacyPlayerItemStack {
                    item_id: 16,
                    count: 3,
                    damage: 0,
                }),
            ],
            selected_slot: 8,
        }),
    };

    assert_eq!(
        paths
            .load_player_state(
                &mut storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        None
    );
    paths
        .save_player_state(
            &mut storage,
            "RustCraft",
            expected,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(
        paths
            .load_player_state(
                &mut storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        Some(expected)
    );

    let newer = LegacyPlayerSaveState {
        motion: LegacyPlayerMotionState {
            position: [-15.5, 80.0, 20.5],
            ..expected.motion
        },
        inventory: Some(LegacyPlayerInventory {
            slots: [
                None,
                Some(LegacyPlayerItemStack {
                    item_id: 2,
                    count: 21,
                    damage: 0,
                }),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ],
            selected_slot: 1,
        }),
    };
    paths
        .save_player_state(
            &mut storage,
            "RustCraft",
            newer,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(
        paths
            .load_player_state(
                &mut storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        Some(newer)
    );

    let (primary, _, _) = paths.player_paths("RustCraft").unwrap();
    let file = storage
        .open(
            &primary,
            OpenOptions {
                read: false,
                write: true,
                create: false,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    write_all(&mut storage, file, b"broken player save").unwrap();
    storage.flush(file).unwrap();
    storage.close(file).unwrap();
    assert_eq!(
        paths
            .load_player_state(
                &mut storage,
                "RustCraft",
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap(),
        Some(expected)
    );
}

#[test]
fn world_time_loads_both_values_from_level_dat() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let mut data = world_data(Vec::new());
    data.time = 12_345;
    data.day_time = 23_999;
    data.rain_time = 81_234;
    data.raining = true;
    data.thunder_time = 98_123;
    data.thundering = true;
    paths
        .save_world_data(
            &mut storage,
            data,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    let time = paths
        .load_world_time(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();

    assert_eq!(time.time, 12_345);
    assert_eq!(time.day_time, 23_999);
    assert_eq!(time.rain_time, 81_234);
    assert!(time.raining);
    assert_eq!(time.thunder_time, 98_123);
    assert!(time.thundering);
}

#[test]
fn world_time_defaults_missing_weather_tags_to_clear_weather() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let mut data = world_data(Vec::new());
    data.rain_time = 81_234;
    data.raining = true;
    data.thunder_time = 98_123;
    data.thundering = true;
    let gzip =
        build_legacy_level_dat(data, NbtLimits::DEFAULT, CompressionLimits::DEFAULT).unwrap();
    let raw = decompress(&gzip, CompressionKind::Gzip, CompressionLimits::DEFAULT).unwrap();
    let mut document = decode(&raw, NbtLimits::DEFAULT).unwrap();
    let Tag::Compound(root_fields) = &mut document.payload else {
        panic!("level.dat root must be a compound");
    };
    let data = root_fields
        .iter_mut()
        .find(|field| field.name == NbtString::from_utf8("Data"))
        .unwrap();
    let Tag::Compound(data_fields) = &mut data.payload else {
        panic!("level.dat Data must be a compound");
    };
    data_fields.retain(|field| {
        !["rainTime", "raining", "thunderTime", "thundering"]
            .iter()
            .any(|name| field.name == NbtString::from_utf8(name))
    });
    let raw = encode(&document, NbtLimits::DEFAULT).unwrap();
    let gzip = compress(&raw, CompressionKind::Gzip, CompressionLimits::DEFAULT).unwrap();
    let file = storage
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
    write_all(&mut storage, file, &gzip).unwrap();
    storage.flush(file).unwrap();
    storage.close(file).unwrap();

    let time = paths
        .load_world_time(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();

    assert_eq!(time.rain_time, 0);
    assert!(!time.raining);
    assert_eq!(time.thunder_time, 0);
    assert!(!time.thundering);
}

#[test]
fn world_time_recovers_from_level_dat_old_when_primary_is_corrupt() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let mut first = world_data(Vec::new());
    first.time = 41;
    first.day_time = 901;
    paths
        .save_world_data(
            &mut storage,
            first,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    let mut second = world_data(Vec::new());
    second.time = 42;
    second.day_time = 902;
    paths
        .save_world_data(
            &mut storage,
            second,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();

    let primary = storage
        .open(
            paths.level_dat(),
            OpenOptions {
                read: false,
                write: true,
                create: false,
                truncate: true,
                append: false,
            },
        )
        .unwrap();
    write_all(&mut storage, primary, b"corrupt level metadata").unwrap();
    storage.flush(primary).unwrap();
    storage.close(primary).unwrap();

    let time = paths
        .load_world_time(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();

    assert_eq!(time.time, 41);
    assert_eq!(time.day_time, 901);
}

#[test]
fn world_time_defaults_missing_day_time_to_time_like_vanilla_152() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let mut data = world_data(Vec::new());
    data.time = 60_321;
    data.day_time = -1;
    let gzip =
        build_legacy_level_dat(data, NbtLimits::DEFAULT, CompressionLimits::DEFAULT).unwrap();
    let raw = decompress(&gzip, CompressionKind::Gzip, CompressionLimits::DEFAULT).unwrap();
    let mut document = decode(&raw, NbtLimits::DEFAULT).unwrap();
    let Tag::Compound(root_fields) = &mut document.payload else {
        panic!("level.dat root must be a compound");
    };
    let data = root_fields
        .iter_mut()
        .find(|field| field.name == NbtString::from_utf8("Data"))
        .unwrap();
    let Tag::Compound(data_fields) = &mut data.payload else {
        panic!("level.dat Data must be a compound");
    };
    data_fields.retain(|field| field.name != NbtString::from_utf8("DayTime"));
    let raw = encode(&document, NbtLimits::DEFAULT).unwrap();
    let gzip = compress(&raw, CompressionKind::Gzip, CompressionLimits::DEFAULT).unwrap();
    let file = storage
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
    write_all(&mut storage, file, &gzip).unwrap();
    storage.flush(file).unwrap();
    storage.close(file).unwrap();

    let time = paths
        .load_world_time(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();

    assert_eq!(time.time, 60_321);
    assert_eq!(time.day_time, 60_321);
}

fn world_data(
    player: Vec<rustcraft_save_anvil::NamedTag>,
) -> rustcraft_save_anvil::LegacyWorldData {
    rustcraft_save_anvil::LegacyWorldData {
        seed: 3,
        generator_name: NbtString::from_utf8("default"),
        generator_version: 1,
        generator_options: NbtString::default(),
        game_type: 1,
        map_features: true,
        spawn_x: 0,
        spawn_y: 65,
        spawn_z: 0,
        time: 17,
        day_time: 17,
        size_on_disk: 0,
        last_played: 1_700_000_000_123,
        level_name: NbtString::from_utf8(WORLD_NAME),
        version: 19133,
        rain_time: 0,
        raining: false,
        thunder_time: 0,
        thundering: false,
        hardcore: false,
        allow_commands: false,
        initialized: true,
        game_rules: Vec::new(),
        player: Some(player),
    }
}

fn named(name: &str, payload: Tag) -> rustcraft_save_anvil::NamedTag {
    rustcraft_save_anvil::NamedTag::new(NbtString::from_utf8(name), payload)
}

fn field<'a>(payload: &'a Tag, name: &str) -> &'a Tag {
    let Tag::Compound(fields) = payload else {
        panic!("expected compound before field {name}");
    };
    fields
        .iter()
        .find(|entry| entry.name == NbtString::from_utf8(name))
        .map(|entry| &entry.payload)
        .unwrap_or_else(|| panic!("missing field {name}"))
}

fn chunk_position(document: &rustcraft_save_anvil::NamedTag) -> ChunkPos {
    let level = field(&document.payload, "Level");
    let x = match field(level, "xPos") {
        Tag::Int(value) => *value,
        other => panic!("unexpected xPos tag: {other:?}"),
    };
    let z = match field(level, "zPos") {
        Tag::Int(value) => *value,
        other => panic!("unexpected zPos tag: {other:?}"),
    };
    ChunkPos::new(x, z)
}

#[test]
fn startup_reads_world_spawn_independently_of_saved_player() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let mut data = world_data(Vec::new());
    data.spawn_x = -17;
    data.spawn_y = 76;
    data.spawn_z = 535;
    data.time = 1234;
    paths
        .save_world_data(
            &mut storage,
            data,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    let player = LegacyPlayerSaveState {
        motion: LegacyPlayerMotionState {
            position: [-512.25, 82.0, 512.5],
            motion: [0.0; 3],
            rotation: [0.0; 2],
            on_ground: false,
            fall_distance: 0.0,
        },
        inventory: None,
    };
    paths
        .save_player_state(
            &mut storage,
            "RustCraft",
            player,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    drop(storage);
    let mut storage = HostStorage::new(&temp.0);
    let saved = paths
        .load_player_state(
            &mut storage,
            "RustCraft",
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap()
        .unwrap();
    let [x, _, z] = saved.motion.position;
    let mut loads = [ChunkPos::new(0, 0); 25];
    let center = ChunkWindow::new(2)
        .unwrap()
        .plan_startup(x, z, &mut loads)
        .unwrap();
    assert_eq!(center, ChunkPos::new(-33, 32));
    assert_eq!(loads[12], center);
    assert!(!loads.contains(&ChunkPos::new(0, 0)));
    let (clock, spawn) = paths
        .load_world_time_and_spawn(&mut storage, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
        .unwrap();
    assert_eq!(spawn, Some([-17, 76, 535]));
    assert_eq!(clock.time, 1234);
}

#[test]
fn startup_rejects_partial_spawn_and_recovers_only_a_matching_snapshot() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let limits = NbtLimits::DEFAULT;
    let compression = CompressionLimits::DEFAULT;
    let record = build_legacy_level_dat(world_data(Vec::new()), limits, compression).unwrap();
    let mut raw = decompress(&record, CompressionKind::Gzip, compression).unwrap();
    let offset = raw.windows(6).position(|name| name == b"SpawnZ").unwrap();
    raw[offset + 5] = b'X'; // Duplicate X and missing Z, still well-formed NBT.
    let partial = compress(&raw, CompressionKind::Gzip, compression).unwrap();
    let primary = temp.0.join(paths.level_dat());
    std::fs::write(&primary, &partial).unwrap();
    assert!(
        paths
            .load_world_startup(&mut storage, 3, limits, compression)
            .is_err()
    );
    let mut old = world_data(Vec::new());
    old.seed = 42;
    old.spawn_x = -513;
    old.time = 901;
    let backup = temp.0.join(paths.level_dat_old());
    let write_backup = |data| {
        std::fs::write(
            &backup,
            build_legacy_level_dat(data, limits, compression).unwrap(),
        )
        .unwrap()
    };
    write_backup(old.clone());
    assert!(
        paths
            .load_world_startup(&mut storage, 3, limits, compression)
            .is_err()
    );
    old.seed = 3;
    write_backup(old);
    let mut startup = paths
        .load_world_startup(&mut storage, 3, limits, compression)
        .unwrap();
    assert!(startup.recovered());
    assert_eq!(startup.time.time, 901);
    assert_eq!(startup.spawn, [-513, 65, 0]);
    assert_eq!(std::fs::read(&primary).unwrap(), partial);
    let good = std::fs::read(&backup).unwrap();
    let invalid = primary.with_file_name("level.dat.invalid");
    std::fs::write(&invalid, b"previous damage").unwrap();
    let mut save = || {
        startup.save(
            &paths,
            &mut storage,
            world_data(Vec::new()),
            limits,
            compression,
        )
    };
    assert!(save().is_err());
    assert_eq!(std::fs::read(&invalid).unwrap(), b"previous damage");
    assert_eq!(std::fs::read(&primary).unwrap(), partial);
    std::fs::remove_file(&invalid).unwrap();
    save().unwrap();
    assert!(!startup.recovered());
    assert_eq!(std::fs::read(&invalid).unwrap(), partial);
    assert_eq!(std::fs::read(&backup).unwrap(), good);
    assert_eq!(std::fs::read(&primary).unwrap(), record);
    let loaded = paths
        .load_world_startup(&mut storage, 3, limits, compression)
        .unwrap();
    assert!(!loaded.recovered());
    assert_eq!((loaded.time.time, loaded.spawn), (17, [0, 65, 0]));
    startup
        .save(
            &paths,
            &mut storage,
            world_data(Vec::new()),
            limits,
            compression,
        )
        .unwrap();
    assert_eq!(std::fs::read(&backup).unwrap(), record);
}

#[test]
fn metadata_save_reports_failed_sync_after_each_rename() {
    let limits = NbtLimits::DEFAULT;
    let compression = CompressionLimits::DEFAULT;
    for (failing_flush, expected_time, recovered) in [(2, 17, true), (3, 21, false)] {
        let temp = TempWorld::create();
        let mut storage = HostStorage::new(&temp.0);
        let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
        paths.create_layout(&mut storage).unwrap();
        paths
            .save_world_data(&mut storage, world_data(Vec::new()), limits, compression)
            .unwrap();
        let mut updated = world_data(Vec::new());
        updated.time = 21;
        storage.flushes_until_failure = Some(failing_flush);

        assert_eq!(
            paths.save_world_data(&mut storage, updated, limits, compression),
            Err(rustcraft_save_anvil::WorldDirectoryError::Storage(
                PlatformError::new(Operation::Flush, ErrorKind::Backend, -77)
            ))
        );
        let current = paths
            .load_world_startup(&mut storage, 3, limits, compression)
            .unwrap();
        assert_eq!(
            (current.time.time, current.recovered()),
            (expected_time, recovered)
        );
        let backup_path = temp.0.join(paths.level_dat_old());
        assert!(backup_path.exists());
        if !recovered {
            fs::remove_file(temp.0.join(paths.level_dat())).unwrap();
        }
        let backup = paths
            .load_world_startup(&mut storage, 3, limits, compression)
            .unwrap();
        assert_eq!((backup.time.time, backup.recovered()), (17, true));
    }
}

#[test]
fn metadata_save_after_recovery_preserves_backup_if_publication_sync_fails() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    let limits = NbtLimits::DEFAULT;
    let compression = CompressionLimits::DEFAULT;
    paths
        .save_world_data(&mut storage, world_data(Vec::new()), limits, compression)
        .unwrap();
    let backup_path = temp.0.join(paths.level_dat_old());
    fs::rename(temp.0.join(paths.level_dat()), &backup_path).unwrap();
    let original_backup = fs::read(&backup_path).unwrap();
    let mut startup = paths
        .load_world_startup(&mut storage, 3, limits, compression)
        .unwrap();
    assert!(startup.recovered());
    let mut updated = world_data(Vec::new());
    updated.time = 21;
    storage.flushes_until_failure = Some(2);
    assert_eq!(
        startup.save(&paths, &mut storage, updated, limits, compression),
        Err(rustcraft_save_anvil::WorldDirectoryError::Storage(
            PlatformError::new(Operation::Flush, ErrorKind::Backend, -77)
        ))
    );
    assert!(startup.recovered());
    assert!(fs::read(&backup_path).unwrap() == original_backup);
}

#[test]
fn short_fat_names_in_directory_listing_still_rotate_level_dat() {
    let temp = TempWorld::create();
    let mut storage = HostStorage::new(&temp.0);
    let paths = LegacyWorldPaths::new("CREATIVE").unwrap();
    paths.create_layout(&mut storage).unwrap();
    storage.uppercase_listing = true;
    for time in [1, 2, 3] {
        let mut data = world_data(Vec::new());
        data.time = time;
        paths
            .save_world_data(
                &mut storage,
                data,
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .unwrap();
    }
    std::fs::remove_file(temp.0.join(paths.level_dat())).unwrap();
    let backup = paths
        .load_world_startup(
            &mut storage,
            3,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .unwrap();
    assert_eq!(backup.time.time, 2);
    assert!(backup.recovered());
}
