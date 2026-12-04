//! Bounded Minecraft 1.5.2 world-directory operations over platform storage.

use alloc::string::String;
use alloc::vec::Vec;
use core::convert::TryFrom;

use rustcraft_platform_api::{
    DirectoryEntry, OpenOptions, PlatformError, SeekFrom, Storage, read_exact, write_all,
};

use crate::{
    CompressionError, CompressionKind, CompressionLimits, LegacyPlayerMotionError,
    LegacyPlayerMotionState, LegacyWorldData, NamedTag, NbtError, NbtLimits, Tag,
    WorldMetadataBuildError, build_legacy_level_dat, build_legacy_player_dat,
    build_legacy_player_state_dat, decode, decompress, legacy_session_lock_bytes,
    parse_legacy_player_motion_state,
};

const LEVEL_DAT: &str = "level.dat";
const LEVEL_DAT_TEMP: &str = "level.dat.tmp";
const LEVEL_DAT_OLD: &str = "level.dat_old";
const SESSION_LOCK: &str = "session.lock";
const REGION_DIR: &str = "region";
const PLAYERS_DIR: &str = "players";
const DATA_DIR: &str = "data";
const MAX_PLAYER_NAME_BYTES: usize = 16;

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

/// Seed returned when a world directory is opened or initialized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyWorldOpen {
    pub seed: i64,
    pub created: bool,
}

/// Invalid world paths, storage failures, or invalid world/player NBT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorldDirectoryError {
    InvalidWorldPath,
    InvalidPlayerName,
    AllocationFailed,
    Storage(PlatformError),
    MetadataBuild(WorldMetadataBuildError),
    PlayerMotion(LegacyPlayerMotionError),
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

fn read_level_seed_file<S: Storage>(
    storage: &mut S,
    path: &str,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<i64, WorldFileReadError> {
    let document = read_level_file(storage, path, nbt_limits, compression_limits)?;
    let Tag::Compound(root_fields) = document.payload else {
        return Err(WorldFileReadError::InvalidRoot);
    };
    let data = root_fields
        .iter()
        .find(|field| nbt_name_is(&field.name, "Data"))
        .ok_or(WorldFileReadError::MissingData)?;
    let Tag::Compound(data_fields) = &data.payload else {
        return Err(WorldFileReadError::DataNotCompound);
    };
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

fn replace_with_backup<S: Storage>(
    storage: &mut S,
    temp_path: &str,
    primary_path: &str,
    backup_path: &str,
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

    if path_exists(storage, primary_path)? {
        if path_exists(storage, backup_path)? {
            storage.remove_file(backup_path)?;
        }
        storage.rename(primary_path, backup_path)?;
    }
    storage.rename(temp_path, primary_path)?;
    Ok(())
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
            if entry.name() == name.as_bytes() {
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
            if entry.name() == name.as_bytes() {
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
            if entry.name() == name.as_bytes() {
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
