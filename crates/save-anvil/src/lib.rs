//! Bounded legacy Anvil/NBT primitives for offline world persistence.
//!
//! This codec slice implements bounded 1.5.2 NBT and compression, region
//! validation, chunk import/export, append-only record planning, a journaled
//! record transaction, and bounded region-compaction prototype. These storage
//! operations are not yet connected to gameplay or full D02 save acceptance.

#![no_std]

extern crate alloc;

mod block_light;
mod chunk_export;
mod chunk_import;
mod chunk_nbt;
mod chunk_save;
mod compaction;
mod compression;
mod generated_chunk;
mod height_map;
mod legacy_152_light_properties;
mod player_state;
mod region;
mod runtime_block_light;
mod sky_light;
mod transaction;
mod world_directory;
mod world_metadata;

pub use block_light::{
    LegacyBlockLightChunk, LegacyBlockLightChunkAccess, LegacyBlockLightError,
    LegacyBlockLightPhase, LegacyBlockLightProgress, LegacyBlockLightRebuild,
    rebuild_legacy_block_light, rebuild_legacy_block_light_chunks,
};
pub use chunk_export::{
    ChunkExportError, LegacyChunkBlockArrays, LegacySectionBlockArrays, export_chunk_block_arrays,
    export_chunk_light_arrays,
};
pub use chunk_import::{
    ChunkImportError, ChunkImportReport, ChunkSchemaError, SectionArrayField, import_region_chunk,
};
pub use chunk_nbt::{
    ChunkEditWriteError, ChunkNbtBuildError, ChunkNbtRewriteError, LegacyChunkNbtMetadata,
    LegacyScheduledBlockTick, LegacySectionLightArrays, build_legacy_chunk_nbt,
    prepare_legacy_chunk_edit_write, rewrite_legacy_chunk_blocks_preserving_fields,
    rewrite_runtime_chunk, rewrite_runtime_chunk_with_fluid_ticks,
};
pub use chunk_save::{
    ChunkSaveError, commit_chunk_block_edit, commit_chunk_block_edit_from_storage,
};
pub use compaction::{CompactionError, compact_region, recover_region_compaction};
pub use compression::{CompressionError, CompressionKind, CompressionLimits, compress, decompress};
pub use generated_chunk::{
    GeneratedChunkNbtError, LegacyGeneratedChunkData, build_legacy_generated_chunk_nbt,
};
pub use height_map::{
    LegacyColumnSkylightError, LegacyHeightMapError, rebuild_legacy_column_skylight,
    rebuild_legacy_height_map,
};
pub use legacy_152_light_properties::{
    LEGACY_152_BLOCK_ID_COUNT, Legacy152BlockLightProperties, legacy_152_block_light_properties,
};
pub use player_state::{
    LegacyPlayerInventory, LegacyPlayerItemStack, LegacyPlayerMotionError, LegacyPlayerMotionState,
    LegacyPlayerSaveState, build_legacy_player_save_dat, build_legacy_player_state_dat,
    parse_legacy_player_inventory, parse_legacy_player_motion_state,
    parse_legacy_player_save_state,
};
pub use region::{
    CachedRegion, REGION_HEADER_BYTES, REGION_SECTOR_BYTES, RegionChunk, RegionError, RegionFile,
    RegionLimits, RegionWriteError, RegionWriteLimits, RegionWritePlan, RegionWriteStageTimings,
    prepare_chunk_write, prepare_chunk_write_with_timing, region_cache_hit, replace_region_cache,
};
pub use runtime_block_light::{
    ResidentBlockLightError, ResidentBlockLightRebuild, ResidentBlockLightWorkspace,
    ResidentChunkBlockLight, rebuild_resident_chunk_block_light,
    rebuild_resident_chunks_block_light,
};
pub use sky_light::{
    LegacySkylightChunk, LegacySkylightChunkAccess, LegacySkylightError, LegacySkylightPhase,
    LegacySkylightProgress, LegacySkylightRebuild, rebuild_legacy_skylight,
    rebuild_legacy_skylight_chunks,
};
pub use transaction::{
    RegionWriteJob, TransactionError, commit_region_write, commit_region_write_owned,
    read_region_snapshot_recovering, recover_region_write,
};
pub use world_directory::{
    CreativeWorldCatalog, CreativeWorldSlot, CreativeWorldSlots, LegacyRegionPaths,
    LegacyWorldOpen, LegacyWorldPaths, WorldDirectoryError, WorldFileReadError, WorldStartup,
};
pub use world_metadata::{
    LegacyWorldData, LegacyWorldTime, WorldMetadataBuildError, build_legacy_level_dat,
    build_legacy_player_dat, legacy_session_lock_bytes,
};

use alloc::vec::Vec;
use core::convert::TryFrom;

/// Bounds applied before decoding or allocating data from a save file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NbtLimits {
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub max_depth: usize,
    pub max_collection_len: usize,
    pub max_string_bytes: usize,
    pub max_nodes: usize,
}

impl NbtLimits {
    pub const DEFAULT: Self = Self {
        max_input_bytes: 8 * 1024 * 1024,
        max_output_bytes: 8 * 1024 * 1024,
        max_depth: 64,
        max_collection_len: 1_048_576,
        max_string_bytes: u16::MAX as usize,
        max_nodes: 65_536,
    };
}

impl Default for NbtLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Errors produced by the bounded NBT reader and writer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NbtError {
    InputTooLarge,
    OutputTooLarge,
    Truncated,
    UnsupportedTag(u8),
    InvalidRootTag,
    InvalidTagPayload,
    NegativeLength,
    CollectionTooLarge,
    DepthLimitExceeded,
    NodeLimitExceeded,
    InvalidModifiedUtf8,
    StringTooLong,
    ListTypeMismatch,
    InvalidListElementType,
    TrailingData,
    AllocationFailed,
    LengthOverflow,
}

/// Tag IDs present in the legacy 1.5.2 NBT format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum TagType {
    End = 0,
    Byte = 1,
    Short = 2,
    Int = 3,
    Long = 4,
    Float = 5,
    Double = 6,
    ByteArray = 7,
    String = 8,
    List = 9,
    Compound = 10,
    IntArray = 11,
}

impl TagType {
    fn from_id(id: u8) -> Result<Self, NbtError> {
        match id {
            0 => Ok(Self::End),
            1 => Ok(Self::Byte),
            2 => Ok(Self::Short),
            3 => Ok(Self::Int),
            4 => Ok(Self::Long),
            5 => Ok(Self::Float),
            6 => Ok(Self::Double),
            7 => Ok(Self::ByteArray),
            8 => Ok(Self::String),
            9 => Ok(Self::List),
            10 => Ok(Self::Compound),
            11 => Ok(Self::IntArray),
            _ => Err(NbtError::UnsupportedTag(id)),
        }
    }
}

/// A Java UTF-16 string stored as code units so every Java `char` survives.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NbtString(Vec<u16>);

impl NbtString {
    pub fn from_utf8(value: &str) -> Self {
        Self(value.encode_utf16().collect())
    }

    pub fn from_utf16(units: Vec<u16>) -> Self {
        Self(units)
    }

    pub fn as_utf16(&self) -> &[u16] {
        &self.0
    }

    pub fn into_utf16(self) -> Vec<u16> {
        self.0
    }
}

/// One unnamed NBT payload.
#[derive(Clone, Debug, PartialEq)]
pub enum Tag {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(NbtString),
    List {
        element_type: TagType,
        values: Vec<Tag>,
    },
    Compound(Vec<NamedTag>),
    IntArray(Vec<i32>),
}

impl Tag {
    const fn tag_type(&self) -> TagType {
        match self {
            Self::End => TagType::End,
            Self::Byte(_) => TagType::Byte,
            Self::Short(_) => TagType::Short,
            Self::Int(_) => TagType::Int,
            Self::Long(_) => TagType::Long,
            Self::Float(_) => TagType::Float,
            Self::Double(_) => TagType::Double,
            Self::ByteArray(_) => TagType::ByteArray,
            Self::String(_) => TagType::String,
            Self::List { .. } => TagType::List,
            Self::Compound(_) => TagType::Compound,
            Self::IntArray(_) => TagType::IntArray,
        }
    }
}

/// A named root tag or a named child of a compound tag.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedTag {
    pub name: NbtString,
    pub payload: Tag,
}

impl NamedTag {
    pub const fn new(name: NbtString, payload: Tag) -> Self {
        Self { name, payload }
    }
}

/// Decode one complete big-endian NBT document and reject trailing bytes.
pub fn decode(input: &[u8], limits: NbtLimits) -> Result<NamedTag, NbtError> {
    if input.len() > limits.max_input_bytes {
        return Err(NbtError::InputTooLarge);
    }

    let mut decoder = Decoder {
        input,
        cursor: 0,
        limits,
        nodes: 0,
    };
    let tag_type = TagType::from_id(decoder.read_u8()?)?;
    if tag_type == TagType::End {
        return Err(NbtError::InvalidRootTag);
    }
    let name = decoder.read_string()?;
    let payload = decoder.read_payload(tag_type, 0)?;
    if decoder.cursor != input.len() {
        return Err(NbtError::TrailingData);
    }
    Ok(NamedTag { name, payload })
}

/// Encode one NBT document using the legacy big-endian wire representation.
pub fn encode(root: &NamedTag, limits: NbtLimits) -> Result<Vec<u8>, NbtError> {
    let tag_type = root.payload.tag_type();
    if tag_type == TagType::End {
        return Err(NbtError::InvalidRootTag);
    }

    let mut encoder = Encoder {
        output: Vec::new(),
        limits,
        nodes: 0,
    };
    encoder.push_u8(tag_type as u8)?;
    encoder.write_string(&root.name)?;
    encoder.write_payload(&root.payload, 0)?;
    Ok(encoder.output)
}

struct Decoder<'a> {
    input: &'a [u8],
    cursor: usize,
    limits: NbtLimits,
    nodes: usize,
}

impl Decoder<'_> {
    fn read_payload(&mut self, tag_type: TagType, depth: usize) -> Result<Tag, NbtError> {
        if depth > self.limits.max_depth {
            return Err(NbtError::DepthLimitExceeded);
        }
        self.bump_node()?;

        match tag_type {
            TagType::End => Err(NbtError::InvalidListElementType),
            TagType::Byte => Ok(Tag::Byte(self.read_u8()? as i8)),
            TagType::Short => Ok(Tag::Short(self.read_i16()?)),
            TagType::Int => Ok(Tag::Int(self.read_i32()?)),
            TagType::Long => Ok(Tag::Long(self.read_i64()?)),
            TagType::Float => Ok(Tag::Float(f32::from_bits(self.read_u32()?))),
            TagType::Double => Ok(Tag::Double(f64::from_bits(self.read_u64()?))),
            TagType::ByteArray => self.read_byte_array(),
            TagType::String => Ok(Tag::String(self.read_string()?)),
            TagType::List => self.read_list(depth),
            TagType::Compound => self.read_compound(depth),
            TagType::IntArray => self.read_int_array(),
        }
    }

    fn read_byte_array(&mut self) -> Result<Tag, NbtError> {
        let length = self.read_length()?;
        let bytes = self.read_bytes(length)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|_| NbtError::AllocationFailed)?;
        values.extend_from_slice(bytes);
        Ok(Tag::ByteArray(values))
    }

    fn read_int_array(&mut self) -> Result<Tag, NbtError> {
        let length = self.read_length()?;
        let byte_length = length.checked_mul(4).ok_or(NbtError::LengthOverflow)?;
        let bytes = self.read_bytes(byte_length)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|_| NbtError::AllocationFailed)?;
        for chunk in bytes.chunks_exact(4) {
            values.push(i32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(Tag::IntArray(values))
    }

    fn read_list(&mut self, depth: usize) -> Result<Tag, NbtError> {
        let element_type = TagType::from_id(self.read_u8()?)?;
        let length = self.read_length()?;
        if length != 0 && element_type == TagType::End {
            return Err(NbtError::InvalidListElementType);
        }
        if length > self.limits.max_nodes.saturating_sub(self.nodes) {
            return Err(NbtError::NodeLimitExceeded);
        }

        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|_| NbtError::AllocationFailed)?;
        for _ in 0..length {
            values.push(self.read_payload(element_type, depth + 1)?);
        }
        Ok(Tag::List {
            element_type,
            values,
        })
    }

    fn read_compound(&mut self, depth: usize) -> Result<Tag, NbtError> {
        let mut children = Vec::new();
        loop {
            let tag_type = TagType::from_id(self.read_u8()?)?;
            if tag_type == TagType::End {
                break;
            }
            if self.nodes >= self.limits.max_nodes {
                return Err(NbtError::NodeLimitExceeded);
            }
            let name = self.read_string()?;
            let payload = self.read_payload(tag_type, depth + 1)?;
            children
                .try_reserve(1)
                .map_err(|_| NbtError::AllocationFailed)?;
            children.push(NamedTag { name, payload });
        }
        Ok(Tag::Compound(children))
    }

    fn read_string(&mut self) -> Result<NbtString, NbtError> {
        let byte_length = usize::from(self.read_u16()?);
        if byte_length > self.limits.max_string_bytes {
            return Err(NbtError::StringTooLong);
        }
        let bytes = self.read_bytes(byte_length)?;
        decode_modified_utf8(bytes)
    }

    fn read_length(&mut self) -> Result<usize, NbtError> {
        let signed_length = self.read_i32()?;
        if signed_length < 0 {
            return Err(NbtError::NegativeLength);
        }
        let length = usize::try_from(signed_length).map_err(|_| NbtError::LengthOverflow)?;
        if length > self.limits.max_collection_len {
            return Err(NbtError::CollectionTooLarge);
        }
        Ok(length)
    }

    fn read_bytes(&mut self, length: usize) -> Result<&[u8], NbtError> {
        let end = self
            .cursor
            .checked_add(length)
            .ok_or(NbtError::LengthOverflow)?;
        let bytes = self
            .input
            .get(self.cursor..end)
            .ok_or(NbtError::Truncated)?;
        self.cursor = end;
        Ok(bytes)
    }

    fn read_u8(&mut self) -> Result<u8, NbtError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, NbtError> {
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, NbtError> {
        let bytes = self.read_bytes(2)?;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, NbtError> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, NbtError> {
        let bytes = self.read_bytes(4)?;
        Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, NbtError> {
        let bytes = self.read_bytes(8)?;
        Ok(u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_i64(&mut self) -> Result<i64, NbtError> {
        let bytes = self.read_bytes(8)?;
        Ok(i64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn bump_node(&mut self) -> Result<(), NbtError> {
        self.nodes = self
            .nodes
            .checked_add(1)
            .ok_or(NbtError::NodeLimitExceeded)?;
        if self.nodes > self.limits.max_nodes {
            return Err(NbtError::NodeLimitExceeded);
        }
        Ok(())
    }
}

struct Encoder {
    output: Vec<u8>,
    limits: NbtLimits,
    nodes: usize,
}

impl Encoder {
    fn write_payload(&mut self, payload: &Tag, depth: usize) -> Result<(), NbtError> {
        if depth > self.limits.max_depth {
            return Err(NbtError::DepthLimitExceeded);
        }
        self.bump_node()?;

        match payload {
            Tag::End => Err(NbtError::InvalidTagPayload),
            Tag::Byte(value) => self.push_u8(*value as u8),
            Tag::Short(value) => self.append(&value.to_be_bytes()),
            Tag::Int(value) => self.append(&value.to_be_bytes()),
            Tag::Long(value) => self.append(&value.to_be_bytes()),
            Tag::Float(value) => self.append(&value.to_bits().to_be_bytes()),
            Tag::Double(value) => self.append(&value.to_bits().to_be_bytes()),
            Tag::ByteArray(values) => {
                self.write_length(values.len())?;
                self.append(values)
            }
            Tag::String(value) => self.write_string(value),
            Tag::List {
                element_type,
                values,
            } => self.write_list(*element_type, values, depth),
            Tag::Compound(children) => self.write_compound(children, depth),
            Tag::IntArray(values) => {
                self.write_length(values.len())?;
                for value in values {
                    self.append(&value.to_be_bytes())?;
                }
                Ok(())
            }
        }
    }

    fn write_list(
        &mut self,
        element_type: TagType,
        values: &[Tag],
        depth: usize,
    ) -> Result<(), NbtError> {
        if !values.is_empty() && element_type == TagType::End {
            return Err(NbtError::InvalidListElementType);
        }
        if values.len() > self.limits.max_nodes.saturating_sub(self.nodes) {
            return Err(NbtError::NodeLimitExceeded);
        }
        for value in values {
            if value.tag_type() != element_type {
                return Err(NbtError::ListTypeMismatch);
            }
        }
        self.push_u8(element_type as u8)?;
        self.write_length(values.len())?;
        for value in values {
            self.write_payload(value, depth + 1)?;
        }
        Ok(())
    }

    fn write_compound(&mut self, children: &[NamedTag], depth: usize) -> Result<(), NbtError> {
        for child in children {
            let tag_type = child.payload.tag_type();
            if tag_type == TagType::End {
                return Err(NbtError::InvalidTagPayload);
            }
            self.push_u8(tag_type as u8)?;
            self.write_string(&child.name)?;
            self.write_payload(&child.payload, depth + 1)?;
        }
        self.push_u8(TagType::End as u8)
    }

    fn write_string(&mut self, value: &NbtString) -> Result<(), NbtError> {
        let byte_length = modified_utf8_len(&value.0)?;
        if byte_length > usize::from(u16::MAX) || byte_length > self.limits.max_string_bytes {
            return Err(NbtError::StringTooLong);
        }
        self.append(&(byte_length as u16).to_be_bytes())?;
        for unit in &value.0 {
            if (1..=0x7f).contains(unit) {
                self.push_u8(*unit as u8)?;
            } else if *unit <= 0x07ff {
                self.push_u8(0xc0 | (*unit >> 6) as u8)?;
                self.push_u8(0x80 | (*unit & 0x3f) as u8)?;
            } else {
                self.push_u8(0xe0 | (*unit >> 12) as u8)?;
                self.push_u8(0x80 | ((*unit >> 6) & 0x3f) as u8)?;
                self.push_u8(0x80 | (*unit & 0x3f) as u8)?;
            }
        }
        Ok(())
    }

    fn write_length(&mut self, length: usize) -> Result<(), NbtError> {
        if length > self.limits.max_collection_len {
            return Err(NbtError::CollectionTooLarge);
        }
        let length = i32::try_from(length).map_err(|_| NbtError::LengthOverflow)?;
        self.append(&length.to_be_bytes())
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), NbtError> {
        let new_len = self
            .output
            .len()
            .checked_add(bytes.len())
            .ok_or(NbtError::LengthOverflow)?;
        if new_len > self.limits.max_output_bytes {
            return Err(NbtError::OutputTooLarge);
        }
        self.output
            .try_reserve(bytes.len())
            .map_err(|_| NbtError::AllocationFailed)?;
        self.output.extend_from_slice(bytes);
        Ok(())
    }

    fn push_u8(&mut self, value: u8) -> Result<(), NbtError> {
        self.append(&[value])
    }

    fn bump_node(&mut self) -> Result<(), NbtError> {
        self.nodes = self
            .nodes
            .checked_add(1)
            .ok_or(NbtError::NodeLimitExceeded)?;
        if self.nodes > self.limits.max_nodes {
            return Err(NbtError::NodeLimitExceeded);
        }
        Ok(())
    }
}

fn decode_modified_utf8(bytes: &[u8]) -> Result<NbtString, NbtError> {
    let mut units = Vec::new();
    units
        .try_reserve_exact(bytes.len())
        .map_err(|_| NbtError::AllocationFailed)?;
    let mut cursor = 0;
    while cursor < bytes.len() {
        let first = bytes[cursor];
        if first <= 0x7f {
            units.push(u16::from(first));
            cursor += 1;
        } else if first & 0xe0 == 0xc0 {
            let second = *bytes.get(cursor + 1).ok_or(NbtError::InvalidModifiedUtf8)?;
            if second & 0xc0 != 0x80 {
                return Err(NbtError::InvalidModifiedUtf8);
            }
            let unit = (u16::from(first & 0x1f) << 6) | u16::from(second & 0x3f);
            units.push(unit);
            cursor += 2;
        } else if first & 0xf0 == 0xe0 {
            let second = *bytes.get(cursor + 1).ok_or(NbtError::InvalidModifiedUtf8)?;
            let third = *bytes.get(cursor + 2).ok_or(NbtError::InvalidModifiedUtf8)?;
            if second & 0xc0 != 0x80 || third & 0xc0 != 0x80 {
                return Err(NbtError::InvalidModifiedUtf8);
            }
            let unit = (u16::from(first & 0x0f) << 12)
                | (u16::from(second & 0x3f) << 6)
                | u16::from(third & 0x3f);
            units.push(unit);
            cursor += 3;
        } else {
            return Err(NbtError::InvalidModifiedUtf8);
        }
    }
    Ok(NbtString(units))
}

fn modified_utf8_len(units: &[u16]) -> Result<usize, NbtError> {
    units.iter().try_fold(0usize, |length, unit| {
        let unit_length = if (1..=0x7f).contains(unit) {
            1
        } else if *unit <= 0x07ff {
            2
        } else {
            3
        };
        length
            .checked_add(unit_length)
            .ok_or(NbtError::LengthOverflow)
    })
}
