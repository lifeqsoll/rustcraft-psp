//! Bounded Minecraft 1.5.2 world-directory operations over platform storage.

use alloc::string::String;
use alloc::vec::Vec;
use core::{convert::TryFrom, fmt::Write as FmtWrite};
use rustcraft_core::world::{ChunkPos, RegionPos};

use rustcraft_platform_api::{
    DirectoryEntry, OpenOptions, PlatformError, SeekFrom, Storage, read_exact, write_all,
};

use crate::{
    CompactionError, CompressionError, CompressionKind, CompressionLimits, LegacyPlayerMotionError,
    LegacyPlayerMotionState, LegacyPlayerSaveState, LegacyWorldData, LegacyWorldTime, NamedTag,
    NbtError, NbtLimits, RegionError, RegionFile, RegionLimits, RegionWriteError,
    RegionWriteLimits, Tag, TransactionError, WorldMetadataBuildError, build_legacy_level_dat,
    build_legacy_player_dat, build_legacy_player_save_dat, build_legacy_player_state_dat,
    commit_region_write_owned, compact_region, decode, decompress, legacy_session_lock_bytes,
    parse_legacy_player_motion_state, parse_legacy_player_save_state, prepare_chunk_write,
    read_region_snapshot_recovering, recover_region_compaction,
};

const LEVEL_DAT: &str = "level.dat";
const LEVEL_DAT_TEMP: &str = "level.dat.tmp";
const LEVEL_DAT_OLD: &str = "level.dat_old";
const SESSION_LOCK: &str = "session.lock";
const REGION_DIR: &str = "region";
const PLAYERS_DIR: &str = "players";
const DATA_DIR: &str = "data";
const MAX_PLAYER_NAME_BYTES: usize = 16;
const CREATIVE_WORLD_SLOT_DIRECTORIES: [&str; 8] = [
    "CREATIVE",
    "CREATIVE_02",
    "CREATIVE_03",
    "CREATIVE_04",
    "CREATIVE_05",
    "CREATIVE_06",
    "CREATIVE_07",
    "CREATIVE_08",
];

/// Metadata selected for gameplay. Keep the recovery state until the first
/// successful replacement so a bad primary cannot displace the only good copy.
#[derive(Debug)]
pub struct WorldStartup {
    pub time: LegacyWorldTime,
    pub spawn: [i32; 3],
    recovered: bool,
}

impl WorldStartup {
    pub fn recovered(&self) -> bool {
        self.recovered
    }

    pub fn save<S: Storage>(
        &mut self,
        paths: &LegacyWorldPaths,
        storage: &mut S,
        world: LegacyWorldData,
        limits: NbtLimits,
        compression: CompressionLimits,
    ) -> Result<(), WorldDirectoryError> {
        if !self.recovered {
            return paths.save_world_data(storage, world, limits, compression);
        }
        // Recheck the backup before touching either name. This extra read
        // happens only after a recovery, never during normal autosaves.
        let current = paths.load_world_startup(storage, world.seed, limits, compression)?;
        if !current.recovered || current.time != self.time || current.spawn != self.spawn {
            return Err(WorldDirectoryError::RecoveryConflict);
        }
        let bytes = build_legacy_level_dat(world, limits, compression)
            .map_err(WorldDirectoryError::MetadataBuild)?;
        stage_file(storage, &paths.level_dat_temp, &bytes)?;
        if path_exists(storage, &paths.level_dat)? {
            let bad = child_path(paths.root(), "level.dat.invalid")?;
            if path_exists(storage, &bad)? {
                return Err(WorldDirectoryError::RecoveryConflict);
            }
            storage.rename(&paths.level_dat, &bad)?;
        }
        storage.rename(&paths.level_dat_temp, &paths.level_dat)?;
        sync_published_file(storage, &paths.level_dat)?;
        self.recovered = false;
        Ok(())
    }
}

/// Minecraft save paths for one world. The parent directory of `root` must
/// already exist; [`create_layout`](Self::create_layout) creates the world and
/// its standard 1.5.2 child directories.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyWorldPaths {
    root: String,
    region: String,
    players: String,
    data: String,
    level_dat: String,
    level_dat_temp: String,
    level_dat_old: String,
    session_lock: String,
}

/// Region, transaction journal, and staged-journal paths for one region file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyRegionPaths {
    file: String,
    journal: String,
    journal_temp: String,
    compaction_temp: String,
    compaction_backup: String,
}

impl LegacyRegionPaths {
    pub fn file(&self) -> &str {
        &self.file
    }

    pub fn journal(&self) -> &str {
        &self.journal
    }

    pub fn journal_temp(&self) -> &str {
        &self.journal_temp
    }

    pub fn compaction_temp(&self) -> &str {
        &self.compaction_temp
    }

    pub fn compaction_backup(&self) -> &str {
        &self.compaction_backup
    }

    /// Recover an interrupted compacted-region swap before reading or writing
    /// the region file.
    pub fn recover_compaction<S: Storage>(
        &self,
        storage: &mut S,
        limits: RegionLimits,
    ) -> Result<(), WorldDirectoryError> {
        recover_region_compaction(
            storage,
            &self.file,
            &self.compaction_temp,
            &self.compaction_backup,
            limits,
        )
        .map_err(WorldDirectoryError::Compaction)
    }
}

/// Seed returned when a world directory is opened or initialized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyWorldOpen {
    pub seed: i64,
    pub created: bool,
}

/// Bounded world-list slot. Slot zero maps to the original `CREATIVE` save.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreativeWorldSlot(u8);

impl CreativeWorldSlot {
    pub const fn new(index: u8) -> Option<Self> {
        if index < CreativeWorldCatalog::SLOT_COUNT {
            Some(Self(index))
        } else {
            None
        }
    }

    pub const fn index(self) -> u8 {
        self.0
    }

    pub const fn display_number(self) -> u8 {
        self.0 + 1
    }

    const fn directory_name(self) -> &'static str {
        CREATIVE_WORLD_SLOT_DIRECTORIES[self.0 as usize]
    }
}

/// Fixed-capacity existence snapshot for the Creative world list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreativeWorldSlots {
    existing: [bool; CreativeWorldCatalog::SLOT_COUNT as usize],
}

impl CreativeWorldSlots {
    pub const fn contains(self, slot: CreativeWorldSlot) -> bool {
        self.existing[slot.0 as usize]
    }

    pub fn first_free(self) -> Option<CreativeWorldSlot> {
        self.existing
            .iter()
            .position(|&exists| !exists)
            .and_then(|index| CreativeWorldSlot::new(index as u8))
    }
}

/// Safe bounded directory catalog for the generated Creative profile.
///
/// The first slot retains the pre-catalog `CREATIVE` path so existing saves
/// remain loadable. Other slots use distinct sibling directories and are
/// never created or replaced by scanning.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreativeWorldCatalog {
    parent: String,
}

impl CreativeWorldCatalog {
    pub const SLOT_COUNT: u8 = 8;

    pub fn new(parent: &str) -> Result<Self, WorldDirectoryError> {
        if parent.is_empty()
            || parent.contains('\0')
            || parent.contains('\\')
            || parent.split('/').any(|part| part == "." || part == "..")
        {
            return Err(WorldDirectoryError::InvalidWorldPath);
        }
        let parent = trim_trailing_slashes(parent);
        if parent.is_empty() || parent == "/" || parent.ends_with(':') {
            return Err(WorldDirectoryError::InvalidWorldPath);
        }
        let probe = child_path(parent, CREATIVE_WORLD_SLOT_DIRECTORIES[0])?;
        LegacyWorldPaths::new(&probe)?;
        Ok(Self {
            parent: copy_string(parent)?,
        })
    }

    pub fn world_paths(
        &self,
        slot: CreativeWorldSlot,
    ) -> Result<LegacyWorldPaths, WorldDirectoryError> {
        LegacyWorldPaths::new(&child_path(&self.parent, slot.directory_name())?)
    }

    /// Ensures the profile parent exists, then lists only known slot
    /// directories. Existing files with a slot name are not treated as worlds,
    /// and scanning never creates or deletes individual world slots.
    pub fn scan<S: Storage>(
        &self,
        storage: &mut S,
    ) -> Result<CreativeWorldSlots, WorldDirectoryError> {
        ensure_directory(storage, &self.parent)?;
        let directory = storage.open_dir(&self.parent)?;
        let result = (|| {
            let mut existing = [false; Self::SLOT_COUNT as usize];
            let mut entry = DirectoryEntry::new();
            loop {
                if !storage.read_dir(directory, &mut entry)? {
                    break;
                }
                if !entry.is_directory {
                    continue;
                }
                for (index, name) in CREATIVE_WORLD_SLOT_DIRECTORIES.iter().enumerate() {
                    if storage.matches_entry(entry.name(), name.as_bytes()) {
                        existing[index] = true;
                        break;
                    }
                }
            }
            Ok(CreativeWorldSlots { existing })
        })();
        let close = storage.close_dir(directory);
        match (result, close) {
            (Err(error), _) => Err(WorldDirectoryError::Storage(error)),
            (Ok(_), Err(error)) => Err(WorldDirectoryError::Storage(error)),
            (Ok(slots), Ok(())) => Ok(slots),
        }
    }
}

/// Invalid world paths, storage failures, or invalid world/player NBT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorldDirectoryError {
    InvalidWorldPath,
    RecoveryConflict,
    InvalidPlayerName,
    AllocationFailed,
    Storage(PlatformError),
    MetadataBuild(WorldMetadataBuildError),
    PlayerMotion(LegacyPlayerMotionError),
    Region(RegionError),
    RegionWrite(RegionWriteError),
    Transaction(TransactionError),
    Compaction(CompactionError),
    PrimaryAndBackupInvalid {
        primary: WorldFileReadError,
        backup: WorldFileReadError,
    },
}

impl From<PlatformError> for WorldDirectoryError {
    fn from(value: PlatformError) -> Self {
        Self::Storage(value)
    }
}

/// Why a primary or backup world file could not be opened and decoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorldFileReadError {
    Storage(PlatformError),
    FileTooLarge,
    AllocationFailed,
    Compression(CompressionError),
    Nbt(NbtError),
    InvalidRoot,
    MissingData,
    DuplicateData,
    DataNotCompound,
    MissingSeed,
    DuplicateSeed,
    SeedNotLong,
    SeedMismatch,
    InvalidSpawn,
    MissingTime,
    DuplicateTime,
    TimeNotLong,
    DuplicateDayTime,
    DayTimeNotLong,
    DuplicateRainTime,
    RainTimeNotInt,
    DuplicateRaining,
    RainingNotByte,
    DuplicateThunderTime,
    ThunderTimeNotInt,
    DuplicateThundering,
    ThunderingNotByte,
}

impl LegacyWorldPaths {
    /// Create standard paths rooted at a RustCraft-owned world directory.
    pub fn new(root: &str) -> Result<Self, WorldDirectoryError> {
        if root.is_empty()
            || root.contains('\0')
            || root.contains('\\')
            || root.split('/').any(|part| part == "." || part == "..")
        {
            return Err(WorldDirectoryError::InvalidWorldPath);
        }
        let root = trim_trailing_slashes(root);
        if root.is_empty() || root == "/" || root.ends_with(':') {
            return Err(WorldDirectoryError::InvalidWorldPath);
        }
        Ok(Self {
            root: copy_string(root)?,
            region: child_path(root, REGION_DIR)?,
            players: child_path(root, PLAYERS_DIR)?,
            data: child_path(root, DATA_DIR)?,
            level_dat: child_path(root, LEVEL_DAT)?,
            level_dat_temp: child_path(root, LEVEL_DAT_TEMP)?,
            level_dat_old: child_path(root, LEVEL_DAT_OLD)?,
            session_lock: child_path(root, SESSION_LOCK)?,
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn region_dir(&self) -> &str {
        &self.region
    }

    pub fn players_dir(&self) -> &str {
        &self.players
    }

    pub fn data_dir(&self) -> &str {
        &self.data
    }

    /// Build vanilla `region/r.<x>.<z>.mca` and journal paths.
    pub fn region_paths(
        &self,
        position: RegionPos,
    ) -> Result<LegacyRegionPaths, WorldDirectoryError> {
        let mut file_name = String::new();
        file_name
            .try_reserve_exact(32)
            .map_err(|_| WorldDirectoryError::AllocationFailed)?;
        write!(file_name, "r.{}.{}.mca", position.x, position.z)
            .map_err(|_| WorldDirectoryError::AllocationFailed)?;
        let file = child_path(&self.region, &file_name)?;
        let journal = format_suffix(&file, ".journal")?;
        Ok(LegacyRegionPaths {
            journal_temp: format_suffix(&journal, ".tmp")?,
            compaction_temp: format_suffix(&file, ".compact.tmp")?,
            compaction_backup: format_suffix(&file, ".compact.old")?,
            journal,
            file,
        })
    }

    /// Whether the region record file exists in this world.
    pub fn region_exists<S: Storage>(
        &self,
        storage: &mut S,
        position: RegionPos,
    ) -> Result<bool, WorldDirectoryError> {
        let paths = self.region_paths(position)?;
        paths.recover_compaction(storage, RegionLimits::DEFAULT)?;
        path_exists(storage, &paths.file)
    }

    /// Atomically create the empty two-sector Anvil header when no region file
    /// exists yet, then return its transaction paths.
    pub fn ensure_region_file<S: Storage>(
        &self,
        storage: &mut S,
        position: RegionPos,
    ) -> Result<LegacyRegionPaths, WorldDirectoryError> {
        let paths = self.region_paths(position)?;
        ensure_empty_region_file(storage, &paths)?;
        Ok(paths)
    }

    /// Recover and load a region file into an owned buffer. Missing files stay
    /// absent so callers can generate new chunks from the world seed.
    pub fn load_region<S: Storage>(
        &self,
        storage: &mut S,
        position: RegionPos,
        limits: RegionLimits,
    ) -> Result<Option<Vec<u8>>, WorldDirectoryError> {
        let paths = self.region_paths(position)?;
        paths.recover_compaction(storage, limits)?;
        if !path_exists(storage, &paths.file)? {
            return Ok(None);
        }

        let mut bytes = read_file_bounded(storage, &paths.file, limits.max_file_bytes)?;
        match read_region_snapshot_recovering(
            storage,
            &paths.file,
            &paths.journal,
            &mut bytes,
            limits,
        ) {
            Ok(length) => {
                bytes.truncate(length);
                Ok(Some(bytes))
            }
            Err(TransactionError::SnapshotBufferTooSmall) => {
                let actual_length = file_length(storage, &paths.file)?;
                if actual_length > limits.max_file_bytes as u64 {
                    return Err(WorldDirectoryError::Region(RegionError::FileTooLarge));
                }
                let actual_length = usize::try_from(actual_length)
                    .map_err(|_| WorldDirectoryError::Region(RegionError::FileTooLarge))?;
                if actual_length <= bytes.len() {
                    return Err(WorldDirectoryError::Transaction(
                        TransactionError::SnapshotBufferTooSmall,
                    ));
                }
                bytes
                    .try_reserve_exact(actual_length - bytes.len())
                    .map_err(|_| WorldDirectoryError::AllocationFailed)?;
                bytes.resize(actual_length, 0);
                let length = read_region_snapshot_recovering(
                    storage,
                    &paths.file,
                    &paths.journal,
                    &mut bytes,
                    limits,
                )
                .map_err(WorldDirectoryError::Transaction)?;
                bytes.truncate(length);
                Ok(Some(bytes))
            }
            Err(error) => Err(WorldDirectoryError::Transaction(error)),
        }
    }

    /// Journal-commit one complete 1.5.2 chunk document to this world's
    /// Anvil region. A new region begins as a flushed empty header.
    pub fn save_chunk_document<S: Storage>(
        &self,
        storage: &mut S,
        chunk_position: ChunkPos,
        document: &NamedTag,
        timestamp: u32,
        limits: RegionWriteLimits,
    ) -> Result<(), WorldDirectoryError> {
        let region_position = chunk_position.region_and_local().0;
        let paths = self.region_paths(region_position)?;
        ensure_empty_region_file(storage, &paths)?;
        let mut snapshot = self
            .load_region(storage, region_position, limits.region)?
            .ok_or(WorldDirectoryError::Region(RegionError::InvalidFileSize))?;
        let parsed =
            RegionFile::parse(&snapshot, limits.region).map_err(WorldDirectoryError::Region)?;
        if parsed
            .should_compact()
            .map_err(WorldDirectoryError::Region)?
        {
            self.compact_region_from_snapshot(storage, region_position, &snapshot, limits.region)?;
            snapshot = self
                .load_region(storage, region_position, limits.region)?
                .ok_or(WorldDirectoryError::Region(RegionError::InvalidFileSize))?;
        }
        self.save_chunk_document_from_snapshot(
            storage,
            chunk_position,
            document,
            timestamp,
            &snapshot,
            limits,
        )
    }

    /// Journal-commit a chunk using a caller-owned, already-recovered region
    /// snapshot. This avoids a second large region allocation on constrained
    /// platforms. The caller must serialize access and discard or refresh the
    /// snapshot after a successful write.
    pub fn save_chunk_document_from_snapshot<S: Storage>(
        &self,
        storage: &mut S,
        chunk_position: ChunkPos,
        document: &NamedTag,
        timestamp: u32,
        snapshot: &[u8],
        limits: RegionWriteLimits,
    ) -> Result<(), WorldDirectoryError> {
        let region_position = chunk_position.region_and_local().0;
        let paths = self.region_paths(region_position)?;
        ensure_empty_region_file(storage, &paths)?;
        let plan = prepare_chunk_write(
            snapshot,
            region_position,
            chunk_position,
            document,
            timestamp,
            limits,
        )
        .map_err(WorldDirectoryError::RegionWrite)?;
        commit_region_write_owned(
            storage,
            &paths.file,
            &paths.journal,
            &paths.journal_temp,
            snapshot,
            plan,
            limits.region,
        )
        .map_err(WorldDirectoryError::Transaction)?;
        Ok(())
    }

    /// Compact a recovered region using the caller's current snapshot. The
    /// caller must discard that snapshot after the successful swap and reload
    /// it before another transaction.
    pub fn compact_region_from_snapshot<S: Storage>(
        &self,
        storage: &mut S,
        position: RegionPos,
        snapshot: &[u8],
        limits: RegionLimits,
    ) -> Result<(), WorldDirectoryError> {
        let paths = self.region_paths(position)?;
        compact_region(
            storage,
            &paths.file,
            &paths.compaction_temp,
            &paths.compaction_backup,
            snapshot,
            limits,
        )
        .map_err(WorldDirectoryError::Compaction)
    }

    pub fn level_dat(&self) -> &str {
        &self.level_dat
    }

    pub fn level_dat_old(&self) -> &str {
        &self.level_dat_old
    }

    pub fn session_lock(&self) -> &str {
        &self.session_lock
    }

    /// Create the world directory and the vanilla region/player/data folders.
    pub fn create_layout<S: Storage>(&self, storage: &mut S) -> Result<(), WorldDirectoryError> {
        for path in [&self.root, &self.region, &self.players, &self.data] {
            ensure_directory(storage, path)?;
        }
        Ok(())
    }

    /// Open an existing world or create metadata exactly once for a new
    /// directory. Existing but unreadable metadata is returned as an error;
    /// it is never replaced by the caller's defaults.
    pub fn open_or_initialize_world<S: Storage>(
        &self,
        storage: &mut S,
        initial_world: LegacyWorldData,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<LegacyWorldOpen, WorldDirectoryError> {
        let (parent, name) = split_parent(&self.root);
        if directory_contains(storage, parent, name)? {
            self.create_layout(storage)?;
            let seed = self.load_world_seed(storage, nbt_limits, compression_limits)?;
            return Ok(LegacyWorldOpen {
                seed,
                created: false,
            });
        }

        self.create_layout(storage)?;
        let seed = initial_world.seed;
        self.save_world_data(storage, initial_world, nbt_limits, compression_limits)?;
        Ok(LegacyWorldOpen {
            seed,
            created: true,
        })
    }

    /// Write a complete explicit WorldData snapshot through a flushed staging
    /// file, rotating the previous primary to vanilla's `level.dat_old` path.
    /// An error at the final sync can leave the new primary visible. Reload
    /// the world metadata to determine which record can be read after a failure.
    pub fn save_world_data<S: Storage>(
        &self,
        storage: &mut S,
        world: LegacyWorldData,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<(), WorldDirectoryError> {
        let bytes = build_legacy_level_dat(world, nbt_limits, compression_limits)
            .map_err(WorldDirectoryError::MetadataBuild)?;
        replace_with_backup(
            storage,
            &self.level_dat_temp,
            &self.level_dat,
            &self.level_dat_old,
            &bytes,
        )
    }

    /// Read `level.dat`, falling back to `level.dat_old` if the primary file
    /// is missing, corrupt, oversized, or not a vanilla world compound.
    pub fn load_world_data<S: Storage>(
        &self,
        storage: &mut S,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<NamedTag, WorldDirectoryError> {
        let primary = read_level_file(storage, &self.level_dat, nbt_limits, compression_limits);
        if let Ok(document) = primary {
            return Ok(document);
        }
        let primary_error = primary.expect_err("primary result was checked");
        match read_level_file(storage, &self.level_dat_old, nbt_limits, compression_limits) {
            Ok(document) => Ok(document),
            Err(backup) => Err(WorldDirectoryError::PrimaryAndBackupInvalid {
                primary: primary_error,
                backup,
            }),
        }
    }

    /// Read the 1.5.2 `Data.RandomSeed` value, retrying `level.dat_old` when
    /// the primary file is unreadable or its seed field is malformed.
    pub fn load_world_seed<S: Storage>(
        &self,
        storage: &mut S,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<i64, WorldDirectoryError> {
        let primary =
            read_level_seed_file(storage, &self.level_dat, nbt_limits, compression_limits);
        if let Ok(seed) = primary {
            return Ok(seed);
        }
        let primary_error = primary.expect_err("primary result was checked");
        match read_level_seed_file(storage, &self.level_dat_old, nbt_limits, compression_limits) {
            Ok(seed) => Ok(seed),
            Err(backup) => Err(WorldDirectoryError::PrimaryAndBackupInvalid {
                primary: primary_error,
                backup,
            }),
        }
    }

    /// Read the 1.5.2 `Time` and `DayTime` counters, retrying `level.dat_old`
    /// when either the primary file or its time fields are invalid. Vanilla
    /// saves predating `DayTime` use `Time` for both counters.
    pub fn load_world_time<S: Storage>(
        &self,
        storage: &mut S,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<LegacyWorldTime, WorldDirectoryError> {
        self.load_world_time_and_spawn(storage, nbt_limits, compression_limits)
            .map(|(time, _)| time)
    }

    /// Read spawn from the same metadata snapshot as the clock, without another file open.
    /// Older minimal records may omit spawn. Never mix axes from different files.
    pub fn load_world_time_and_spawn<S: Storage>(
        &self,
        storage: &mut S,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<(LegacyWorldTime, Option<[i32; 3]>), WorldDirectoryError> {
        let primary =
            read_level_time_file(storage, &self.level_dat, nbt_limits, compression_limits);
        if let Ok(time) = primary {
            return Ok(time);
        }
        let primary_error = primary.expect_err("primary result was checked");
        match read_level_time_file(storage, &self.level_dat_old, nbt_limits, compression_limits) {
            Ok(time) => Ok(time),
            Err(backup) => Err(WorldDirectoryError::PrimaryAndBackupInvalid {
                primary: primary_error,
                backup,
            }),
        }
    }

    /// Require a complete snapshot for gameplay before preparing any chunks.
    /// The menu may already have recovered the seed from level.dat_old.
    pub fn load_world_startup<S: Storage>(
        &self,
        storage: &mut S,
        expected_seed: i64,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<WorldStartup, WorldDirectoryError> {
        let mut read = |path: &str, recovered| {
            let document = read_level_file(storage, path, nbt_limits, compression_limits)?;
            let fields = level_fields(&document)?;
            if level_seed(fields)? != expected_seed {
                return Err(WorldFileReadError::SeedMismatch);
            }
            let (time, spawn) = level_time(fields)?;
            Ok(WorldStartup {
                time,
                spawn: spawn.ok_or(WorldFileReadError::InvalidSpawn)?,
                recovered,
            })
        };
        read(&self.level_dat, false).or_else(|primary| {
            read(&self.level_dat_old, true)
                .map_err(|backup| WorldDirectoryError::PrimaryAndBackupInvalid { primary, backup })
        })
    }

    /// Build the vanilla `players/<name>.dat` record and stage it before
    /// rotating an existing record to `<name>.dat_old`.
    pub fn save_player_data<S: Storage>(
        &self,
        storage: &mut S,
        player_name: &str,
        player: Vec<crate::NamedTag>,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<(), WorldDirectoryError> {
        let (path, temp, backup) = self.player_paths(player_name)?;
        let bytes = build_legacy_player_dat(player, nbt_limits, compression_limits)
            .map_err(WorldDirectoryError::MetadataBuild)?;
        replace_with_backup(storage, &temp, &path, &backup, &bytes)
    }

    /// Read a player compound, using the last staged backup if the primary
    /// player file is unreadable.
    pub fn load_player_data<S: Storage>(
        &self,
        storage: &mut S,
        player_name: &str,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<NamedTag, WorldDirectoryError> {
        let (path, _, backup_path) = self.player_paths(player_name)?;
        let primary = read_compound_file(storage, &path, nbt_limits, compression_limits);
        if let Ok(document) = primary {
            return Ok(document);
        }
        let primary_error = primary.expect_err("primary result was checked");
        match read_compound_file(storage, &backup_path, nbt_limits, compression_limits) {
            Ok(document) => Ok(document),
            Err(backup) => Err(WorldDirectoryError::PrimaryAndBackupInvalid {
                primary: primary_error,
                backup,
            }),
        }
    }

    /// Load the validated motion fields from `players/<name>.dat`, recovering
    /// from its `_old` backup. Returns `None` only when both files are absent.
    pub fn load_player_motion_state<S: Storage>(
        &self,
        storage: &mut S,
        player_name: &str,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<Option<LegacyPlayerMotionState>, WorldDirectoryError> {
        let (primary, _, backup) = self.player_paths(player_name)?;
        if !path_exists(storage, &primary)? && !path_exists(storage, &backup)? {
            return Ok(None);
        }
        let document =
            self.load_player_data(storage, player_name, nbt_limits, compression_limits)?;
        parse_legacy_player_motion_state(&document)
            .map(Some)
            .map_err(WorldDirectoryError::PlayerMotion)
    }

    /// Load the modeled movement and hotbar fields from `players/<name>.dat`,
    /// recovering from its `_old` backup. Returns `None` when both files are
    /// absent.
    pub fn load_player_state<S: Storage>(
        &self,
        storage: &mut S,
        player_name: &str,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<Option<LegacyPlayerSaveState>, WorldDirectoryError> {
        let (primary, _, backup) = self.player_paths(player_name)?;
        if !path_exists(storage, &primary)? && !path_exists(storage, &backup)? {
            return Ok(None);
        }
        let document =
            self.load_player_data(storage, player_name, nbt_limits, compression_limits)?;
        parse_legacy_player_save_state(&document)
            .map(Some)
            .map_err(WorldDirectoryError::PlayerMotion)
    }

    /// Stage a bounded `players/<name>.dat` containing the movement and
    /// hotbar fields modeled by the generated Creative profile.
    pub fn save_player_state<S: Storage>(
        &self,
        storage: &mut S,
        player_name: &str,
        state: LegacyPlayerSaveState,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<(), WorldDirectoryError> {
        let (path, temp, backup) = self.player_paths(player_name)?;
        let bytes = build_legacy_player_save_dat(state, nbt_limits, compression_limits)
            .map_err(WorldDirectoryError::PlayerMotion)?;
        replace_with_backup(storage, &temp, &path, &backup, &bytes)
    }

    /// Stage a bounded `players/<name>.dat` record containing the movement and
    /// camera fields modeled by the generated-world profile.
    pub fn save_player_motion_state<S: Storage>(
        &self,
        storage: &mut S,
        player_name: &str,
        state: LegacyPlayerMotionState,
        nbt_limits: NbtLimits,
        compression_limits: CompressionLimits,
    ) -> Result<(), WorldDirectoryError> {
        let (path, temp, backup) = self.player_paths(player_name)?;
        let bytes = build_legacy_player_state_dat(state, nbt_limits, compression_limits)
            .map_err(WorldDirectoryError::PlayerMotion)?;
        replace_with_backup(storage, &temp, &path, &backup, &bytes)
    }

    /// Return the vanilla player file, temporary and RustCraft backup paths.
    pub fn player_paths(
        &self,
        player_name: &str,
    ) -> Result<(String, String, String), WorldDirectoryError> {
        if player_name.is_empty()
            || player_name.len() > MAX_PLAYER_NAME_BYTES
            || !player_name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(WorldDirectoryError::InvalidPlayerName);
        }
        let mut file_name = copy_string(player_name)?;
        append_string(&mut file_name, ".dat")?;
        let path = child_path(&self.players, &file_name)?;
        let temp = child_path(&self.players, &format_suffix(&file_name, ".tmp")?)?;
        let backup = child_path(&self.players, &format_suffix(&file_name, "_old")?)?;
        Ok((path, temp, backup))
    }

    /// Write the caller-provided Java millisecond timestamp to `session.lock`.
    pub fn write_session_lock<S: Storage>(
        &self,
        storage: &mut S,
        timestamp_millis: i64,
    ) -> Result<(), WorldDirectoryError> {
        let file = storage.open(
            &self.session_lock,
            OpenOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                append: false,
            },
        )?;
        let result = write_all(storage, file, &legacy_session_lock_bytes(timestamp_millis))
            .and_then(|()| storage.flush(file))
            .map_err(WorldDirectoryError::Storage);
        let close = storage.close(file);
        match (result, close) {
            (Err(error), _) => Err(error),
            (Ok(()), Err(error)) => Err(WorldDirectoryError::Storage(error)),
            (Ok(()), Ok(())) => Ok(()),
        }
    }
}

fn read_level_file<S: Storage>(
    storage: &mut S,
    path: &str,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<NamedTag, WorldFileReadError> {
    let document = read_compound_file(storage, path, nbt_limits, compression_limits)?;
    let Tag::Compound(fields) = &document.payload else {
        return Err(WorldFileReadError::InvalidRoot);
    };
    let mut data = None;
    for field in fields {
        if field.name.as_utf16()
            == [
                u16::from(b'D'),
                u16::from(b'a'),
                u16::from(b't'),
                u16::from(b'a'),
            ]
        {
            if data.is_some() {
                return Err(WorldFileReadError::DuplicateData);
            }
            data = Some(&field.payload);
        }
    }
    match data {
        None => Err(WorldFileReadError::MissingData),
        Some(Tag::Compound(_)) => Ok(document),
        Some(_) => Err(WorldFileReadError::DataNotCompound),
    }
}

fn ensure_empty_region_file<S: Storage>(
    storage: &mut S,
    paths: &LegacyRegionPaths,
) -> Result<(), WorldDirectoryError> {
    paths.recover_compaction(storage, RegionLimits::DEFAULT)?;
    if path_exists(storage, &paths.file)? {
        return Ok(());
    }
    let temp_path = format_suffix(&paths.file, ".tmp")?;
    let file = storage.open(
        &temp_path,
        OpenOptions {
            read: false,
            write: true,
            create: true,
            truncate: true,
            append: false,
        },
    )?;
    let empty_header = [0_u8; crate::REGION_HEADER_BYTES];
    let result = write_all(storage, file, &empty_header)
        .and_then(|()| storage.flush(file))
        .map_err(WorldDirectoryError::Storage);
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => return Err(error),
        (Ok(()), Err(error)) => return Err(WorldDirectoryError::Storage(error)),
        (Ok(()), Ok(())) => {}
    }
    storage
        .rename(&temp_path, &paths.file)
        .map_err(WorldDirectoryError::Storage)
}

fn read_file_bounded<S: Storage>(
    storage: &mut S,
    path: &str,
    maximum_bytes: usize,
) -> Result<Vec<u8>, WorldDirectoryError> {
    let file = storage.open(path, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length > maximum_bytes as u64 {
            return Err(WorldDirectoryError::Region(RegionError::FileTooLarge));
        }
        let length = usize::try_from(length)
            .map_err(|_| WorldDirectoryError::Region(RegionError::FileTooLarge))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|_| WorldDirectoryError::AllocationFailed)?;
        bytes.resize(length, 0);
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, &mut bytes)?;
        Ok(bytes)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(WorldDirectoryError::Storage(error)),
        (Ok(bytes), Ok(())) => Ok(bytes),
    }
}

fn file_length<S: Storage>(storage: &mut S, path: &str) -> Result<u64, WorldDirectoryError> {
    let file = storage.open(path, OpenOptions::READ)?;
    let result = storage
        .seek(file, 0, SeekFrom::End)
        .map_err(WorldDirectoryError::Storage);
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(WorldDirectoryError::Storage(error)),
        (Ok(length), Ok(())) => Ok(length),
    }
}

fn read_level_seed_file<S: Storage>(
    storage: &mut S,
    path: &str,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<i64, WorldFileReadError> {
    let document = read_level_file(storage, path, nbt_limits, compression_limits)?;
    level_seed(level_fields(&document)?)
}

fn level_fields(document: &NamedTag) -> Result<&[NamedTag], WorldFileReadError> {
    let Tag::Compound(root_fields) = &document.payload else {
        return Err(WorldFileReadError::InvalidRoot);
    };
    let data = root_fields
        .iter()
        .find(|field| nbt_name_is(&field.name, "Data"))
        .ok_or(WorldFileReadError::MissingData)?;
    let Tag::Compound(data_fields) = &data.payload else {
        return Err(WorldFileReadError::DataNotCompound);
    };
    Ok(data_fields)
}

fn level_seed(data_fields: &[NamedTag]) -> Result<i64, WorldFileReadError> {
    let mut seed = None;
    for field in data_fields {
        if !nbt_name_is(&field.name, "RandomSeed") {
            continue;
        }
        if seed.is_some() {
            return Err(WorldFileReadError::DuplicateSeed);
        }
        let Tag::Long(value) = &field.payload else {
            return Err(WorldFileReadError::SeedNotLong);
        };
        seed = Some(*value);
    }
    seed.ok_or(WorldFileReadError::MissingSeed)
}

fn read_level_time_file<S: Storage>(
    storage: &mut S,
    path: &str,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<(LegacyWorldTime, Option<[i32; 3]>), WorldFileReadError> {
    let document = read_level_file(storage, path, nbt_limits, compression_limits)?;
    level_time(level_fields(&document)?)
}

fn level_time(
    data_fields: &[NamedTag],
) -> Result<(LegacyWorldTime, Option<[i32; 3]>), WorldFileReadError> {
    let mut time = None;
    let mut day_time = None;
    let mut rain_time = None;
    let mut raining = None;
    let mut thunder_time = None;
    let mut thundering = None;
    for field in data_fields {
        if nbt_name_is(&field.name, "Time") {
            if time.is_some() {
                return Err(WorldFileReadError::DuplicateTime);
            }
            let Tag::Long(value) = field.payload else {
                return Err(WorldFileReadError::TimeNotLong);
            };
            time = Some(value);
        } else if nbt_name_is(&field.name, "DayTime") {
            if day_time.is_some() {
                return Err(WorldFileReadError::DuplicateDayTime);
            }
            let Tag::Long(value) = field.payload else {
                return Err(WorldFileReadError::DayTimeNotLong);
            };
            day_time = Some(value);
        } else if nbt_name_is(&field.name, "rainTime") {
            if rain_time.is_some() {
                return Err(WorldFileReadError::DuplicateRainTime);
            }
            let Tag::Int(value) = field.payload else {
                return Err(WorldFileReadError::RainTimeNotInt);
            };
            rain_time = Some(value);
        } else if nbt_name_is(&field.name, "raining") {
            if raining.is_some() {
                return Err(WorldFileReadError::DuplicateRaining);
            }
            let Tag::Byte(value) = field.payload else {
                return Err(WorldFileReadError::RainingNotByte);
            };
            raining = Some(value != 0);
        } else if nbt_name_is(&field.name, "thunderTime") {
            if thunder_time.is_some() {
                return Err(WorldFileReadError::DuplicateThunderTime);
            }
            let Tag::Int(value) = field.payload else {
                return Err(WorldFileReadError::ThunderTimeNotInt);
            };
            thunder_time = Some(value);
        } else if nbt_name_is(&field.name, "thundering") {
            if thundering.is_some() {
                return Err(WorldFileReadError::DuplicateThundering);
            }
            let Tag::Byte(value) = field.payload else {
                return Err(WorldFileReadError::ThunderingNotByte);
            };
            thundering = Some(value != 0);
        }
    }
    let time = time.ok_or(WorldFileReadError::MissingTime)?;
    let axis = |name| {
        let mut matches = data_fields
            .iter()
            .filter(|field| nbt_name_is(&field.name, name));
        match (&matches.next()?.payload, matches.next()) {
            (Tag::Int(value), None) => Some(*value),
            _ => None,
        }
    };
    let spawn = match (axis("SpawnX"), axis("SpawnY"), axis("SpawnZ")) {
        (Some(x), Some(y), Some(z)) => Some([x, y, z]),
        _ => None,
    };
    Ok((
        LegacyWorldTime {
            time,
            day_time: day_time.unwrap_or(time),
            rain_time: rain_time.unwrap_or(0),
            raining: raining.unwrap_or(false),
            thunder_time: thunder_time.unwrap_or(0),
            thundering: thundering.unwrap_or(false),
        },
        spawn,
    ))
}

fn nbt_name_is(name: &crate::NbtString, expected: &str) -> bool {
    name.as_utf16().len() == expected.len()
        && name
            .as_utf16()
            .iter()
            .zip(expected.bytes())
            .all(|(actual, expected)| *actual == u16::from(expected))
}

fn read_compound_file<S: Storage>(
    storage: &mut S,
    path: &str,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<NamedTag, WorldFileReadError> {
    let file = storage
        .open(path, OpenOptions::READ)
        .map_err(WorldFileReadError::Storage)?;
    let read_result = (|| {
        let file_len = storage
            .seek(file, 0, SeekFrom::End)
            .map_err(WorldFileReadError::Storage)?;
        if file_len > compression_limits.max_input_bytes as u64 {
            return Err(WorldFileReadError::FileTooLarge);
        }
        let file_len = usize::try_from(file_len).map_err(|_| WorldFileReadError::FileTooLarge)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(file_len)
            .map_err(|_| WorldFileReadError::AllocationFailed)?;
        bytes.resize(file_len, 0);
        storage
            .seek(file, 0, SeekFrom::Start)
            .map_err(WorldFileReadError::Storage)?;
        read_exact(storage, file, &mut bytes).map_err(WorldFileReadError::Storage)?;
        let nbt_bytes = decompress(&bytes, CompressionKind::Gzip, compression_limits)
            .map_err(WorldFileReadError::Compression)?;
        let document = decode(&nbt_bytes, nbt_limits).map_err(WorldFileReadError::Nbt)?;
        if !matches!(document.payload, Tag::Compound(_)) {
            return Err(WorldFileReadError::InvalidRoot);
        }
        Ok(document)
    })();
    let close = storage.close(file);
    match (read_result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(WorldFileReadError::Storage(error)),
        (Ok(document), Ok(())) => Ok(document),
    }
}

fn stage_file<S: Storage>(
    storage: &mut S,
    temp_path: &str,
    bytes: &[u8],
) -> Result<(), WorldDirectoryError> {
    let file = storage.open(
        temp_path,
        OpenOptions {
            read: false,
            write: true,
            create: true,
            truncate: true,
            append: false,
        },
    )?;
    let result = write_all(storage, file, bytes)
        .and_then(|()| storage.flush(file))
        .map_err(WorldDirectoryError::Storage);
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => return Err(error),
        (Ok(()), Err(error)) => return Err(WorldDirectoryError::Storage(error)),
        (Ok(()), Ok(())) => {}
    }

    Ok(())
}

fn replace_with_backup<S: Storage>(
    storage: &mut S,
    temp_path: &str,
    primary_path: &str,
    backup_path: &str,
    bytes: &[u8],
) -> Result<(), WorldDirectoryError> {
    stage_file(storage, temp_path, bytes)?;
    if path_exists(storage, primary_path)? {
        if path_exists(storage, backup_path)? {
            storage.remove_file(backup_path)?;
        }
        storage.rename(primary_path, backup_path)?;
        sync_published_file(storage, backup_path)?;
    }
    storage.rename(temp_path, primary_path)?;
    sync_published_file(storage, primary_path)
}

fn sync_published_file<S: Storage>(
    storage: &mut S,
    path: &str,
) -> Result<(), WorldDirectoryError> {
    let file = storage.open(path, OpenOptions::READ)?;
    let flush = storage.flush(file);
    let close = storage.close(file);
    flush.and(close).map_err(WorldDirectoryError::Storage)
}

fn path_exists<S: Storage>(storage: &mut S, path: &str) -> Result<bool, WorldDirectoryError> {
    let (parent, name) = split_parent(path);
    let directory = storage.open_dir(parent)?;
    let result = (|| {
        let mut entry = DirectoryEntry::new();
        loop {
            if !storage.read_dir(directory, &mut entry)? {
                return Ok(false);
            }
            if storage.matches_entry(entry.name(), name.as_bytes()) {
                return Ok(true);
            }
        }
    })();
    let close = storage.close_dir(directory);
    match (result, close) {
        (Err(error), _) => Err(WorldDirectoryError::Storage(error)),
        (Ok(_), Err(error)) => Err(WorldDirectoryError::Storage(error)),
        (Ok(exists), Ok(())) => Ok(exists),
    }
}

fn ensure_directory<S: Storage>(storage: &mut S, path: &str) -> Result<(), WorldDirectoryError> {
    let (parent, name) = split_parent(path);
    if name.is_empty() {
        return Err(WorldDirectoryError::InvalidWorldPath);
    }
    let directory = storage.open_dir(parent)?;
    let result = (|| {
        let mut entry = DirectoryEntry::new();
        loop {
            if !storage.read_dir(directory, &mut entry)? {
                return Ok(None);
            }
            if storage.matches_entry(entry.name(), name.as_bytes()) {
                return Ok(Some(entry.is_directory));
            }
        }
    })();
    let close = storage.close_dir(directory);
    let found = match (result, close) {
        (Err(error), _) => return Err(WorldDirectoryError::Storage(error)),
        (Ok(_), Err(error)) => return Err(WorldDirectoryError::Storage(error)),
        (Ok(found), Ok(())) => found,
    };
    match found {
        Some(true) => Ok(()),
        Some(false) => Err(WorldDirectoryError::InvalidWorldPath),
        None => storage
            .create_dir(path)
            .map_err(WorldDirectoryError::Storage),
    }
}

fn directory_contains<S: Storage>(
    storage: &mut S,
    parent: &str,
    name: &str,
) -> Result<bool, WorldDirectoryError> {
    let directory = storage.open_dir(parent)?;
    let result = (|| {
        let mut entry = DirectoryEntry::new();
        loop {
            if !storage.read_dir(directory, &mut entry)? {
                return Ok(false);
            }
            if storage.matches_entry(entry.name(), name.as_bytes()) {
                return Ok(entry.is_directory);
            }
        }
    })();
    let close = storage.close_dir(directory);
    match (result, close) {
        (Err(error), _) => Err(WorldDirectoryError::Storage(error)),
        (Ok(_), Err(error)) => Err(WorldDirectoryError::Storage(error)),
        (Ok(found), Ok(())) => Ok(found),
    }
}

fn split_parent(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((parent, name)) => (parent, name),
        None => (".", path),
    }
}

fn trim_trailing_slashes(mut path: &str) -> &str {
    while path.len() > 1 && path.ends_with('/') {
        path = &path[..path.len() - 1];
    }
    path
}

fn child_path(parent: &str, child: &str) -> Result<String, WorldDirectoryError> {
    let capacity = parent
        .len()
        .checked_add(1)
        .and_then(|length| length.checked_add(child.len()))
        .ok_or(WorldDirectoryError::AllocationFailed)?;
    let mut output = String::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| WorldDirectoryError::AllocationFailed)?;
    output.push_str(parent);
    if !parent.ends_with('/') {
        output.push('/');
    }
    output.push_str(child);
    Ok(output)
}

fn copy_string(value: &str) -> Result<String, WorldDirectoryError> {
    let mut output = String::new();
    output
        .try_reserve_exact(value.len())
        .map_err(|_| WorldDirectoryError::AllocationFailed)?;
    output.push_str(value);
    Ok(output)
}

fn append_string(output: &mut String, suffix: &str) -> Result<(), WorldDirectoryError> {
    output
        .try_reserve(suffix.len())
        .map_err(|_| WorldDirectoryError::AllocationFailed)?;
    output.push_str(suffix);
    Ok(())
}

fn format_suffix(value: &str, suffix: &str) -> Result<String, WorldDirectoryError> {
    let mut output = copy_string(value)?;
    append_string(&mut output, suffix)?;
    Ok(output)
}
