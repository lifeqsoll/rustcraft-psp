//! Bounded Minecraft 1.5.2 Anvil chunk decoding into the resident block store.

use alloc::vec::Vec;

use rustcraft_core::blocks::{BlockState, LegacyBlockId};
use rustcraft_core::chunks::{CHUNK_HEIGHT, ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore};
use rustcraft_core::world::{BlockPos, ChunkPos};

use crate::{
    CompressionError, CompressionLimits, LegacyScheduledBlockTick, NamedTag, NbtError, NbtLimits,
    RegionError, RegionFile, RegionLimits, Tag, TagType, decode, decompress,
};

const SECTION_BLOCKS: usize = 4096;
const NIBBLE_BYTES: usize = SECTION_BLOCKS / 2;

/// Which required or optional 1.5.2 section byte array had an invalid length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionArrayField {
    Blocks,
    Data,
    Add,
    BlockLight,
    SkyLight,
}

/// Invalid fields in the legacy `Level/Sections` chunk schema.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkSchemaError {
    RootNotCompound,
    MissingLevel,
    LevelNotCompound,
    MissingField,
    DuplicateField,
    WrongFieldType,
    CoordinateMismatch,
    SectionsNotCompoundList,
    InvalidTileTicks,
    TooManySections,
    AllocationFailed,
    InvalidSectionY,
    DuplicateSectionY,
    InvalidArrayLength {
        field: SectionArrayField,
        actual: usize,
        expected: usize,
    },
}

/// Failure while reading a chunk record, decoding its schema, or populating storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkImportError {
    Region(RegionError),
    MissingChunk,
    Compression(CompressionError),
    Nbt(NbtError),
    Schema(ChunkSchemaError),
    Chunk(ChunkError),
}

impl From<RegionError> for ChunkImportError {
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

impl From<CompressionError> for ChunkImportError {
    fn from(error: CompressionError) -> Self {
        Self::Compression(error)
    }
}

impl From<NbtError> for ChunkImportError {
    fn from(error: NbtError) -> Self {
        Self::Nbt(error)
    }
}

impl From<ChunkSchemaError> for ChunkImportError {
    fn from(error: ChunkSchemaError) -> Self {
        Self::Schema(error)
    }
}

impl From<ChunkError> for ChunkImportError {
    fn from(error: ChunkError) -> Self {
        Self::Chunk(error)
    }
}

/// Summary of one imported chunk. Its lifecycle is `Lighting`; the caller must
/// run the normal mesh and ready transitions before world queries can see it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChunkImportReport {
    pub handle: ChunkHandle,
    pub position: ChunkPos,
    pub section_count: u8,
    pub non_air_blocks: u32,
    pub sections_with_add: u8,
    /// Flowing water/lava callbacks from `Level/TileTicks`. Delays remain
    /// relative to the source world time, as stored in the 1.5.2 NBT record.
    pub fluid_ticks: Vec<LegacyScheduledBlockTick>,
}

struct SectionData<'a> {
    y: u8,
    blocks: &'a [u8],
    data: &'a [u8],
    add: Option<&'a [u8]>,
    block_light: &'a [u8],
    sky_light: &'a [u8],
}

/// Decodes one 1.5.2 Anvil record and fills its requested `ChunkStore` slot.
///
/// The complete region header, compressed stream, NBT tree, coordinates,
/// section list and array lengths are validated before the store is changed.
/// A storage exhaustion during population leaves the chunk in `Failed`, so
/// no partial state is visible through `ChunkStore::block` and a retry clears
/// its private sections first.
pub fn import_region_chunk(
    region_bytes: &[u8],
    position: ChunkPos,
    chunks: &mut ChunkStore,
) -> Result<ChunkImportReport, ChunkImportError> {
    let root = decode_region_chunk(region_bytes, position)?;
    let sections = parse_chunk_schema(&root, position)?;
    let fluid_ticks = parse_pending_fluid_ticks(&root)?;

    let handle = chunks.request_chunk(position)?;
    chunks.begin_chunk_load(handle)?;
    let mut non_air_blocks = 0_u32;
    let sections_with_add = sections
        .iter()
        .filter(|section| section.add.is_some())
        .count() as u8;
    let populate = (|| {
        for section in &sections {
            for index in 0..SECTION_BLOCKS {
                let low_id = u16::from(section.blocks[index]);
                let high_id = section.add.map_or(0, |add| u16::from(nibble(add, index)));
                let legacy_id = LegacyBlockId::new(low_id | (high_id << 8))
                    .expect("12-bit Anvil block id fits the legacy block identifier");
                let state = BlockState::new(legacy_id, nibble(section.data, index))
                    .expect("section metadata is a four-bit nibble");
                if state.raw() == 0 {
                    continue;
                }
                let local_x = (index % 16) as i32;
                let local_z = ((index / 16) % 16) as i32;
                let local_y = (index / 256) as i32;
                let block = BlockPos::new(
                    position.x * 16 + local_x,
                    i32::from(section.y) * 16 + local_y,
                    position.z * 16 + local_z,
                );
                if !(0..CHUNK_HEIGHT).contains(&block.y) {
                    return Err(ChunkImportError::Chunk(ChunkError::BlockOutOfBounds));
                }
                chunks.load_block(handle, block, state)?;
                non_air_blocks += 1;
            }
            chunks.replace_section_lights(
                handle,
                section.y,
                section.block_light,
                section.sky_light,
            )?;
        }
        Ok::<(), ChunkImportError>(())
    })();
    if let Err(error) = populate {
        chunks.fail_chunk_load(handle)?;
        return Err(error);
    }
    chunks.advance_lifecycle(handle, ChunkLifecycle::Lighting)?;

    Ok(ChunkImportReport {
        handle,
        position,
        section_count: sections.len() as u8,
        non_air_blocks,
        sections_with_add,
        fluid_ticks,
    })
}

fn parse_pending_fluid_ticks(
    root: &NamedTag,
) -> Result<Vec<LegacyScheduledBlockTick>, ChunkSchemaError> {
    let Tag::Compound(root_fields) = &root.payload else {
        return Err(ChunkSchemaError::RootNotCompound);
    };
    let level = unique_field(root_fields, "Level")?.ok_or(ChunkSchemaError::MissingLevel)?;
    let Tag::Compound(level_fields) = level else {
        return Err(ChunkSchemaError::LevelNotCompound);
    };
    let Some(Tag::List {
        element_type,
        values,
    }) = unique_field(level_fields, "TileTicks")?
    else {
        return Ok(Vec::new());
    };
    // NBTTagCompound.getTagList(name, TAG_Compound) in 1.5.2 returns an
    // empty list when the field is absent or has a different element type.
    if *element_type != TagType::Compound {
        return Ok(Vec::new());
    }

    let mut pending = Vec::new();
    for value in values {
        let Tag::Compound(fields) = value else {
            return Err(ChunkSchemaError::InvalidTileTicks);
        };
        let block_id = java_nbt_int_or_zero(fields, "i");
        if !matches!(block_id, 8 | 10) {
            continue;
        }
        pending
            .try_reserve(1)
            .map_err(|_| ChunkSchemaError::AllocationFailed)?;
        pending.push(LegacyScheduledBlockTick {
            block_id,
            position: BlockPos::new(
                java_nbt_int_or_zero(fields, "x"),
                java_nbt_int_or_zero(fields, "y"),
                java_nbt_int_or_zero(fields, "z"),
            ),
            delay: java_nbt_int_or_zero(fields, "t"),
            priority: java_nbt_int_or_zero(fields, "p"),
        });
    }
    Ok(pending)
}

/// Legacy `NBTTagCompound.getInteger` returns zero for an absent or non-int
/// field; keep that behavior for scheduled tick decoding.
fn java_nbt_int_or_zero(fields: &[crate::NamedTag], name: &str) -> i32 {
    fields
        .iter()
        .find(|field| {
            field
                .name
                .as_utf16()
                .iter()
                .copied()
                .eq(name.encode_utf16())
        })
        .and_then(|field| match &field.payload {
            Tag::Int(value) => Some(*value),
            _ => None,
        })
        .unwrap_or(0)
}

fn decode_region_chunk(
    region_bytes: &[u8],
    position: ChunkPos,
) -> Result<NamedTag, ChunkImportError> {
    let region = RegionFile::parse(region_bytes, RegionLimits::DEFAULT)?;
    let (_, local) = position.region_and_local();
    let record = region
        .chunk(local.x(), local.z())?
        .ok_or(ChunkImportError::MissingChunk)?;
    let document = decompress(
        record.compressed_data,
        record.compression,
        CompressionLimits::DEFAULT,
    )?;
    Ok(decode(&document, NbtLimits::DEFAULT)?)
}

fn parse_chunk_schema<'a>(
    root: &'a NamedTag,
    expected_position: ChunkPos,
) -> Result<Vec<SectionData<'a>>, ChunkSchemaError> {
    let Tag::Compound(root_fields) = &root.payload else {
        return Err(ChunkSchemaError::RootNotCompound);
    };
    let level = unique_field(root_fields, "Level")?.ok_or(ChunkSchemaError::MissingLevel)?;
    let Tag::Compound(level_fields) = level else {
        return Err(ChunkSchemaError::LevelNotCompound);
    };
    let x_pos = int_field(level_fields, "xPos")?;
    let z_pos = int_field(level_fields, "zPos")?;
    if x_pos != expected_position.x || z_pos != expected_position.z {
        return Err(ChunkSchemaError::CoordinateMismatch);
    }
    let sections_tag =
        unique_field(level_fields, "Sections")?.ok_or(ChunkSchemaError::MissingField)?;
    let Tag::List {
        element_type,
        values,
    } = sections_tag
    else {
        return Err(ChunkSchemaError::SectionsNotCompoundList);
    };
    if values.len() > 16 || (!values.is_empty() && *element_type != TagType::Compound) {
        return Err(if values.len() > 16 {
            ChunkSchemaError::TooManySections
        } else {
            ChunkSchemaError::SectionsNotCompoundList
        });
    }

    let mut parsed = Vec::new();
    parsed
        .try_reserve_exact(values.len())
        .map_err(|_| ChunkSchemaError::AllocationFailed)?;
    let mut seen_sections = 0_u16;
    for value in values {
        let Tag::Compound(section_fields) = value else {
            return Err(ChunkSchemaError::SectionsNotCompoundList);
        };
        let y = byte_field(section_fields, "Y")?;
        let Ok(y) = u8::try_from(y) else {
            return Err(ChunkSchemaError::InvalidSectionY);
        };
        if y >= 16 {
            return Err(ChunkSchemaError::InvalidSectionY);
        }
        let section_bit = 1_u16 << y;
        if seen_sections & section_bit != 0 {
            return Err(ChunkSchemaError::DuplicateSectionY);
        }
        seen_sections |= section_bit;

        let blocks = byte_array_field(section_fields, "Blocks")?;
        check_array_length(SectionArrayField::Blocks, blocks.len(), SECTION_BLOCKS)?;
        let data = byte_array_field(section_fields, "Data")?;
        check_array_length(SectionArrayField::Data, data.len(), NIBBLE_BYTES)?;
        let add = optional_byte_array_field(section_fields, "Add")?;
        if let Some(add) = add {
            check_array_length(SectionArrayField::Add, add.len(), NIBBLE_BYTES)?;
        }
        let block_light = byte_array_field(section_fields, "BlockLight")?;
        check_array_length(
            SectionArrayField::BlockLight,
            block_light.len(),
            NIBBLE_BYTES,
        )?;
        let sky_light = byte_array_field(section_fields, "SkyLight")?;
        check_array_length(SectionArrayField::SkyLight, sky_light.len(), NIBBLE_BYTES)?;
        parsed.push(SectionData {
            y,
            blocks,
            data,
            add,
            block_light,
            sky_light,
        });
    }
    Ok(parsed)
}

fn unique_field<'a>(
    fields: &'a [crate::NamedTag],
    name: &str,
) -> Result<Option<&'a Tag>, ChunkSchemaError> {
    let mut found = None;
    for field in fields {
        if field
            .name
            .as_utf16()
            .iter()
            .copied()
            .eq(name.encode_utf16())
        {
            if found.is_some() {
                return Err(ChunkSchemaError::DuplicateField);
            }
            found = Some(&field.payload);
        }
    }
    Ok(found)
}

fn int_field(fields: &[crate::NamedTag], name: &str) -> Result<i32, ChunkSchemaError> {
    match unique_field(fields, name)?.ok_or(ChunkSchemaError::MissingField)? {
        Tag::Int(value) => Ok(*value),
        _ => Err(ChunkSchemaError::WrongFieldType),
    }
}

fn byte_field(fields: &[crate::NamedTag], name: &str) -> Result<i8, ChunkSchemaError> {
    match unique_field(fields, name)?.ok_or(ChunkSchemaError::MissingField)? {
        Tag::Byte(value) => Ok(*value),
        _ => Err(ChunkSchemaError::WrongFieldType),
    }
}

fn byte_array_field<'a>(
    fields: &'a [crate::NamedTag],
    name: &str,
) -> Result<&'a [u8], ChunkSchemaError> {
    match unique_field(fields, name)?.ok_or(ChunkSchemaError::MissingField)? {
        Tag::ByteArray(values) => Ok(values),
        _ => Err(ChunkSchemaError::WrongFieldType),
    }
}

fn optional_byte_array_field<'a>(
    fields: &'a [crate::NamedTag],
    name: &str,
) -> Result<Option<&'a [u8]>, ChunkSchemaError> {
    match unique_field(fields, name)? {
        Some(Tag::ByteArray(values)) => Ok(Some(values)),
        Some(_) => Err(ChunkSchemaError::WrongFieldType),
        None => Ok(None),
    }
}

fn check_array_length(
    field: SectionArrayField,
    actual: usize,
    expected: usize,
) -> Result<(), ChunkSchemaError> {
    if actual == expected {
        Ok(())
    } else {
        Err(ChunkSchemaError::InvalidArrayLength {
            field,
            actual,
            expected,
        })
    }
}

fn nibble(values: &[u8], index: usize) -> u8 {
    let packed = values[index / 2];
    if index & 1 == 0 {
        packed & 0x0f
    } else {
        packed >> 4
    }
}
