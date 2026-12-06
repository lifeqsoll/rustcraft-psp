//! Explicit Minecraft 1.5.2 world and player metadata writers.
//!
//! This module builds gzip-wrapped NBT bytes only. It does not choose world
//! metadata, write files, or claim crash-safe directory persistence.

use alloc::vec::Vec;

use crate::{
    CompressionError, CompressionKind, CompressionLimits, NamedTag, NbtError, NbtLimits, NbtString,
    Tag, compress, encode,
};

/// Legacy clock and weather state stored in `level.dat`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LegacyWorldTime {
    pub time: i64,
    pub day_time: i64,
    pub rain_time: i32,
    pub raining: bool,
    pub thunder_time: i32,
    pub thundering: bool,
}

/// World metadata supplied by the world/session owner.
///
/// Values are explicit so the serializer cannot silently invent a seed,
/// player state, clock value, or gameplay setting.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyWorldData {
    pub seed: i64,
    pub generator_name: NbtString,
    pub generator_version: i32,
    pub generator_options: NbtString,
    /// Minecraft 1.5.2 supports Survival (0), Creative (1), and Adventure (2).
    pub game_type: i32,
    pub map_features: bool,
    pub spawn_x: i32,
    pub spawn_y: i32,
    pub spawn_z: i32,
    pub time: i64,
    pub day_time: i64,
    pub size_on_disk: i64,
    pub last_played: i64,
    pub level_name: NbtString,
    /// Anvil worlds use 19133; callers may provide a different explicit legacy version.
    pub version: i32,
    pub rain_time: i32,
    pub raining: bool,
    pub thunder_time: i32,
    pub thundering: bool,
    pub hardcore: bool,
    pub allow_commands: bool,
    pub initialized: bool,
    /// 1.5.2 stores each game-rule value as an NBT string.
    pub game_rules: Vec<NamedTag>,
    /// Optional player compound also embedded under `Data.Player` by vanilla.
    pub player: Option<Vec<NamedTag>>,
}

/// Failures while constructing a bounded 1.5.2 world/player metadata file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorldMetadataBuildError {
    InvalidGameType(i32),
    InvalidGameRule,
    AllocationFailed,
    Nbt(NbtError),
    Compression(CompressionError),
}

impl From<NbtError> for WorldMetadataBuildError {
    fn from(value: NbtError) -> Self {
        Self::Nbt(value)
    }
}

impl From<CompressionError> for WorldMetadataBuildError {
    fn from(value: CompressionError) -> Self {
        Self::Compression(value)
    }
}

/// Build vanilla 1.5.2 `level.dat`: gzip of a root compound containing `Data`.
pub fn build_legacy_level_dat(
    world: LegacyWorldData,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<Vec<u8>, WorldMetadataBuildError> {
    if !(0..=2).contains(&world.game_type) {
        return Err(WorldMetadataBuildError::InvalidGameType(world.game_type));
    }
    if world
        .game_rules
        .iter()
        .any(|rule| !matches!(rule.payload, Tag::String(_)))
    {
        return Err(WorldMetadataBuildError::InvalidGameRule);
    }

    let mut data = Vec::new();
    data.try_reserve_exact(23 + usize::from(world.player.is_some()))
        .map_err(|_| WorldMetadataBuildError::AllocationFailed)?;
    data.push(named("RandomSeed", Tag::Long(world.seed)));
    data.push(named("generatorName", Tag::String(world.generator_name)));
    data.push(named("generatorVersion", Tag::Int(world.generator_version)));
    data.push(named(
        "generatorOptions",
        Tag::String(world.generator_options),
    ));
    data.push(named("GameType", Tag::Int(world.game_type)));
    data.push(named(
        "MapFeatures",
        Tag::Byte(bool_byte(world.map_features)),
    ));
    data.push(named("SpawnX", Tag::Int(world.spawn_x)));
    data.push(named("SpawnY", Tag::Int(world.spawn_y)));
    data.push(named("SpawnZ", Tag::Int(world.spawn_z)));
    data.push(named("Time", Tag::Long(world.time)));
    data.push(named("DayTime", Tag::Long(world.day_time)));
    data.push(named("SizeOnDisk", Tag::Long(world.size_on_disk)));
    data.push(named("LastPlayed", Tag::Long(world.last_played)));
    data.push(named("LevelName", Tag::String(world.level_name)));
    data.push(named("version", Tag::Int(world.version)));
    data.push(named("rainTime", Tag::Int(world.rain_time)));
    data.push(named("raining", Tag::Byte(bool_byte(world.raining))));
    data.push(named("thunderTime", Tag::Int(world.thunder_time)));
    data.push(named("thundering", Tag::Byte(bool_byte(world.thundering))));
    data.push(named("hardcore", Tag::Byte(bool_byte(world.hardcore))));
    data.push(named(
        "allowCommands",
        Tag::Byte(bool_byte(world.allow_commands)),
    ));
    data.push(named(
        "initialized",
        Tag::Byte(bool_byte(world.initialized)),
    ));
    data.push(named("GameRules", Tag::Compound(world.game_rules)));
    if let Some(player) = world.player {
        data.push(named("Player", Tag::Compound(player)));
    }

    let root = NamedTag::new(
        NbtString::default(),
        Tag::Compound(alloc::vec![named("Data", Tag::Compound(data))]),
    );
    encode_and_gzip(root, nbt_limits, compression_limits)
}

/// Build vanilla `players/<name>.dat`: gzip of an unnamed root compound.
pub fn build_legacy_player_dat(
    player: Vec<NamedTag>,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<Vec<u8>, WorldMetadataBuildError> {
    let root = NamedTag::new(NbtString::default(), Tag::Compound(player));
    encode_and_gzip(root, nbt_limits, compression_limits)
}

/// Encode the Java `DataOutputStream.writeLong` session-lock timestamp.
pub const fn legacy_session_lock_bytes(timestamp_millis: i64) -> [u8; 8] {
    timestamp_millis.to_be_bytes()
}

fn encode_and_gzip(
    root: NamedTag,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<Vec<u8>, WorldMetadataBuildError> {
    let raw_nbt = encode(&root, nbt_limits)?;
    Ok(compress(
        &raw_nbt,
        CompressionKind::Gzip,
        compression_limits,
    )?)
}

fn named(name: &str, payload: Tag) -> NamedTag {
    NamedTag::new(NbtString::from_utf8(name), payload)
}

const fn bool_byte(value: bool) -> i8 {
    if value { 1 } else { 0 }
}
