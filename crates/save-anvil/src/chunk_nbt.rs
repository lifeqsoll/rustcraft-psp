//! Bounded construction of the observed Minecraft 1.5.2 chunk NBT schema.
//!
//! This builder requires explicit lighting and world metadata. It deliberately
//! does not invent values for systems that do not yet produce them.

use alloc::vec::Vec;
use rustcraft_core::world::{BlockPos, ChunkPos, RegionPos};

use crate::{
    CompressionError, LegacyChunkBlockArrays, LegacySectionBlockArrays, NamedTag, NbtError,
    NbtLimits, NbtString, RegionError, RegionFile, RegionWriteError, RegionWriteLimits,
    RegionWritePlan, Tag, TagType, decode, decompress, prepare_chunk_write,
};

const SECTION_COUNT: usize = 16;
const BLOCKS_BYTES: usize = 4096;
const NIBBLE_BYTES: usize = 2048;
const COLUMN_COUNT: usize = 256;

/// Explicit light arrays for one legacy chunk section.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacySectionLightArrays {
    pub y: u8,
    pub block_light: Vec<u8>,
    pub sky_light: Vec<u8>,
}

/// A scheduled block update using the fields stored by the 1.5.2 chunk writer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyScheduledBlockTick {
    pub block_id: i32,
    pub position: BlockPos,
    /// Delay relative to the current world time, as stored in `TileTicks.t`.
    pub delay: i32,
    pub priority: i32,
}

/// World state that must accompany block arrays in a complete legacy chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyChunkNbtMetadata {
    pub last_update: i64,
    pub terrain_populated: bool,
    pub height_map: Vec<i32>,
    pub biomes: Vec<u8>,
    pub entities: Vec<Tag>,
    pub tile_entities: Vec<Tag>,
    /// `None` means the source did not provide a scheduled tick list. `Some`
    /// with no values writes an explicitly empty list.
    pub pending_ticks: Option<Vec<LegacyScheduledBlockTick>>,
}

/// Errors while validating or constructing a 1.5.2 chunk document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkNbtBuildError {
    Nbt(NbtError),
    ChunkCoordinateOutOfRange,
    InvalidHeightMap,
    InvalidBiomes,
    InvalidSectionY,
    DuplicateSection(u8),
    InvalidBlockArrayLength(u8),
    InvalidLightArrayLength(u8),
    MissingSectionLighting(u8),
    InvalidEntityList,
    InvalidTileEntityList,
    TickOutsideChunk(BlockPos),
    TickYOutOfRange(BlockPos),
    InvalidBlockId(i32),
    AllocationFailed,
}

/// Errors while replacing block arrays in an existing legacy chunk document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkNbtRewriteError {
    Nbt(NbtError),
    ChunkCoordinateOutOfRange,
    InvalidRoot,
    MissingLevel,
    DuplicateLevel,
    InvalidLevel,
    MissingField(&'static str),
    DuplicateField(&'static str),
    InvalidField(&'static str),
    CoordinateMismatch,
    InvalidSections,
    InvalidSection,
    InvalidSectionY,
    DuplicateSection(u8),
    InvalidTileTicks,
    TickOutsideChunk(BlockPos),
    TickYOutOfRange(BlockPos),
    InvalidBlockId(i32),
    InvalidBlockArrayLength(u8),
    InvalidLightArrayLength(u8),
    MissingSectionLighting(u8),
    UnexpectedSectionLighting(u8),
    AllocationFailed,
}

/// Errors while preparing a copy-on-write Anvil plan for an edited chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkEditWriteError {
    ChunkOutsideRegion,
    Region(RegionError),
    MissingChunk,
    Compression(CompressionError),
    Nbt(NbtError),
    Rewrite(ChunkNbtRewriteError),
    Write(RegionWriteError),
}

impl From<RegionError> for ChunkEditWriteError {
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

impl From<CompressionError> for ChunkEditWriteError {
    fn from(error: CompressionError) -> Self {
        Self::Compression(error)
    }
}

impl From<NbtError> for ChunkEditWriteError {
    fn from(error: NbtError) -> Self {
        Self::Nbt(error)
    }
}

impl From<ChunkNbtRewriteError> for ChunkEditWriteError {
    fn from(error: ChunkNbtRewriteError) -> Self {
        Self::Rewrite(error)
    }
}

impl From<RegionWriteError> for ChunkEditWriteError {
    fn from(error: RegionWriteError) -> Self {
        Self::Write(error)
    }
}

/// Build a complete `Level` chunk record from explicit block and world arrays.
///
/// Sections are emitted in ascending Y order. A light-only section is retained
/// with zeroed block and metadata arrays. Every block section must have a
/// matching light record; no light, biome, or height values are synthesized.
pub fn build_legacy_chunk_nbt(
    mut block_arrays: LegacyChunkBlockArrays,
    mut lighting: Vec<LegacySectionLightArrays>,
    metadata: LegacyChunkNbtMetadata,
    limits: NbtLimits,
) -> Result<NamedTag, ChunkNbtBuildError> {
    validate_metadata(&metadata, limits)?;
    let chunk_position = block_arrays.position;
    if chunk_position.block_origin().is_err() {
        return Err(ChunkNbtBuildError::ChunkCoordinateOutOfRange);
    }
    validate_ticks_for_chunk(&metadata, chunk_position)?;

    let mut block_present = [false; SECTION_COUNT];
    for section in &block_arrays.sections {
        let y = usize::from(section.y);
        if y >= SECTION_COUNT {
            return Err(ChunkNbtBuildError::InvalidSectionY);
        }
        if core::mem::replace(&mut block_present[y], true) {
            return Err(ChunkNbtBuildError::DuplicateSection(section.y));
        }
        if section.blocks.len() != BLOCKS_BYTES
            || section.data.len() != NIBBLE_BYTES
            || section
                .add
                .as_ref()
                .is_some_and(|add| add.len() != NIBBLE_BYTES)
        {
            return Err(ChunkNbtBuildError::InvalidBlockArrayLength(section.y));
        }
    }

    let mut light_present = [false; SECTION_COUNT];
    for section in &lighting {
        let y = usize::from(section.y);
        if y >= SECTION_COUNT {
            return Err(ChunkNbtBuildError::InvalidSectionY);
        }
        if core::mem::replace(&mut light_present[y], true) {
            return Err(ChunkNbtBuildError::DuplicateSection(section.y));
        }
        if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES {
            return Err(ChunkNbtBuildError::InvalidLightArrayLength(section.y));
        }
    }

    for y in 0..SECTION_COUNT {
        if block_present[y] && !light_present[y] {
            return Err(ChunkNbtBuildError::MissingSectionLighting(y as u8));
        }
    }

    let section_count = (0..SECTION_COUNT)
        .filter(|&y| block_present[y] || light_present[y])
        .count();
    ensure_collection(section_count, limits)?;
    if section_count != 0 {
        ensure_collection(BLOCKS_BYTES, limits)?;
        ensure_collection(NIBBLE_BYTES, limits)?;
    }
    ensure_collection(COLUMN_COUNT, limits)?;

    block_arrays.sections.sort_by_key(|section| section.y);
    lighting.sort_by_key(|section| section.y);
    let mut block_sections = block_arrays.sections.into_iter().peekable();
    let mut light_sections = lighting.into_iter().peekable();
    let mut section_tags = Vec::new();
    section_tags
        .try_reserve_exact(section_count)
        .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
    for y in 0..SECTION_COUNT {
        let block_section = if block_sections
            .peek()
            .is_some_and(|section| usize::from(section.y) == y)
        {
            block_sections.next()
        } else {
            None
        };
        let has_light = light_sections
            .peek()
            .is_some_and(|section| usize::from(section.y) == y);
        let light = if has_light {
            light_sections.next()
        } else {
            None
        };
        let Some(light) = light else {
            continue;
        };
        let (blocks, data, add) = match block_section {
            Some(section) => (section.blocks, section.data, section.add),
            None => (
                zeroed_bytes(BLOCKS_BYTES)?,
                zeroed_bytes(NIBBLE_BYTES)?,
                None,
            ),
        };

        let mut section_fields = Vec::new();
        section_fields
            .try_reserve_exact(if add.is_some() { 6 } else { 5 })
            .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
        push_field(&mut section_fields, "Y", Tag::Byte(y as i8))?;
        push_field(&mut section_fields, "Blocks", Tag::ByteArray(blocks))?;
        if let Some(add) = add {
            push_field(&mut section_fields, "Add", Tag::ByteArray(add))?;
        }
        push_field(&mut section_fields, "Data", Tag::ByteArray(data))?;
        push_field(
            &mut section_fields,
            "BlockLight",
            Tag::ByteArray(light.block_light),
        )?;
        push_field(
            &mut section_fields,
            "SkyLight",
            Tag::ByteArray(light.sky_light),
        )?;
        section_tags.push(Tag::Compound(section_fields));
    }

    let mut level_fields = Vec::new();
    let field_count = if metadata.pending_ticks.is_some() {
        10
    } else {
        9
    };
    level_fields
        .try_reserve_exact(field_count)
        .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
    push_field(&mut level_fields, "xPos", Tag::Int(chunk_position.x))?;
    push_field(&mut level_fields, "zPos", Tag::Int(chunk_position.z))?;
    push_field(
        &mut level_fields,
        "LastUpdate",
        Tag::Long(metadata.last_update),
    )?;
    push_field(
        &mut level_fields,
        "TerrainPopulated",
        Tag::Byte(i8::from(metadata.terrain_populated)),
    )?;
    push_field(
        &mut level_fields,
        "HeightMap",
        Tag::IntArray(metadata.height_map),
    )?;
    push_field(&mut level_fields, "Biomes", Tag::ByteArray(metadata.biomes))?;
    push_field(
        &mut level_fields,
        "Sections",
        Tag::List {
            element_type: TagType::Compound,
            values: section_tags,
        },
    )?;
    push_field(
        &mut level_fields,
        "Entities",
        compound_list_or_empty_bytes(metadata.entities),
    )?;
    push_field(
        &mut level_fields,
        "TileEntities",
        compound_list_or_empty_bytes(metadata.tile_entities),
    )?;
    if let Some(ticks) = metadata.pending_ticks {
        let mut tick_tags = Vec::new();
        tick_tags
            .try_reserve_exact(ticks.len())
            .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
        for tick in ticks {
            let mut fields = Vec::new();
            fields
                .try_reserve_exact(6)
                .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
            push_field(&mut fields, "i", Tag::Int(tick.block_id))?;
            push_field(&mut fields, "x", Tag::Int(tick.position.x))?;
            push_field(&mut fields, "y", Tag::Int(tick.position.y))?;
            push_field(&mut fields, "z", Tag::Int(tick.position.z))?;
            push_field(&mut fields, "t", Tag::Int(tick.delay))?;
            push_field(&mut fields, "p", Tag::Int(tick.priority))?;
            tick_tags.push(Tag::Compound(fields));
        }
        let element_type = if tick_tags.is_empty() {
            TagType::Byte
        } else {
            TagType::Compound
        };
        push_field(
            &mut level_fields,
            "TileTicks",
            Tag::List {
                element_type,
                values: tick_tags,
            },
        )?;
    }

    let mut root_fields = Vec::new();
    root_fields
        .try_reserve_exact(1)
        .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
    push_field(&mut root_fields, "Level", Tag::Compound(level_fields))?;
    Ok(NamedTag::new(
        NbtString::default(),
        Tag::Compound(root_fields),
    ))
}

/// Replace only legacy section block arrays while preserving every other tag.
///
/// Existing sections retain their light arrays and unknown fields. Sections
/// that become empty remain present as light-only sections with zeroed block
/// and metadata arrays. A newly introduced section requires explicit light
/// arrays; this function never fabricates those values.
pub fn rewrite_legacy_chunk_blocks_preserving_fields(
    document: NamedTag,
    block_arrays: LegacyChunkBlockArrays,
    new_section_lighting: Vec<LegacySectionLightArrays>,
    limits: NbtLimits,
) -> Result<NamedTag, ChunkNbtRewriteError> {
    rewrite_sections(
        document,
        block_arrays,
        new_section_lighting,
        None,
        None,
        limits,
    )
}

/// Save a resident chunk over its original Anvil record, including recomputed
/// lighting and heights. The generator does not own imported biomes, population
/// flags, scheduled ticks, entities or extension fields.
pub fn rewrite_runtime_chunk(
    record: crate::RegionChunk<'_>,
    blocks: LegacyChunkBlockArrays,
    lighting: Vec<LegacySectionLightArrays>,
    heights: Vec<i32>,
    limits: RegionWriteLimits,
) -> Result<NamedTag, ChunkEditWriteError> {
    let document = {
        let bytes = decompress(
            record.compressed_data,
            record.compression,
            limits.compression,
        )?;
        decode(&bytes, limits.nbt)?
    };
    Ok(rewrite_sections(
        document,
        blocks,
        lighting,
        Some(heights),
        None,
        limits.nbt,
    )?)
}

/// Save a resident chunk while replacing its pending water/lava callbacks.
/// Non-fluid `TileTicks` compounds, including fields this runtime does not
/// understand, remain byte-for-byte equivalent at the NBT value level.
pub fn rewrite_runtime_chunk_with_fluid_ticks(
    record: crate::RegionChunk<'_>,
    blocks: LegacyChunkBlockArrays,
    lighting: Vec<LegacySectionLightArrays>,
    heights: Vec<i32>,
    fluid_ticks: &[LegacyScheduledBlockTick],
    limits: RegionWriteLimits,
) -> Result<NamedTag, ChunkEditWriteError> {
    let document = {
        let bytes = decompress(
            record.compressed_data,
            record.compression,
            limits.compression,
        )?;
        decode(&bytes, limits.nbt)?
    };
    Ok(rewrite_sections(
        document,
        blocks,
        lighting,
        Some(heights),
        Some(fluid_ticks),
        limits.nbt,
    )?)
}

fn rewrite_sections(
    mut document: NamedTag,
    block_arrays: LegacyChunkBlockArrays,
    mut new_section_lighting: Vec<LegacySectionLightArrays>,
    runtime_heights: Option<Vec<i32>>,
    runtime_fluid_ticks: Option<&[LegacyScheduledBlockTick]>,
    limits: NbtLimits,
) -> Result<NamedTag, ChunkNbtRewriteError> {
    let chunk_position = block_arrays.position;
    if chunk_position.block_origin().is_err() {
        return Err(ChunkNbtRewriteError::ChunkCoordinateOutOfRange);
    }

    let mut replacement_sections: [Option<LegacySectionBlockArrays>; SECTION_COUNT] =
        core::array::from_fn(|_| None);
    for section in block_arrays.sections {
        let y = usize::from(section.y);
        if y >= SECTION_COUNT {
            return Err(ChunkNbtRewriteError::InvalidSectionY);
        }
        if replacement_sections[y].is_some() {
            return Err(ChunkNbtRewriteError::DuplicateSection(section.y));
        }
        if section.blocks.len() != BLOCKS_BYTES
            || section.data.len() != NIBBLE_BYTES
            || section
                .add
                .as_ref()
                .is_some_and(|add| add.len() != NIBBLE_BYTES)
        {
            return Err(ChunkNbtRewriteError::InvalidBlockArrayLength(section.y));
        }
        replacement_sections[y] = Some(section);
    }

    let mut light_sections: [Option<LegacySectionLightArrays>; SECTION_COUNT] =
        core::array::from_fn(|_| None);
    for section in new_section_lighting.drain(..) {
        let y = usize::from(section.y);
        if y >= SECTION_COUNT {
            return Err(ChunkNbtRewriteError::InvalidSectionY);
        }
        if light_sections[y].is_some() {
            return Err(ChunkNbtRewriteError::DuplicateSection(section.y));
        }
        if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES {
            return Err(ChunkNbtRewriteError::InvalidLightArrayLength(section.y));
        }
        light_sections[y] = Some(section);
    }

    let Tag::Compound(root_fields) = &mut document.payload else {
        return Err(ChunkNbtRewriteError::InvalidRoot);
    };
    let level_index = match find_optional_field(root_fields, "Level") {
        Ok(Some(index)) => index,
        Ok(None) => return Err(ChunkNbtRewriteError::MissingLevel),
        Err(ChunkNbtRewriteError::DuplicateField("Level")) => {
            return Err(ChunkNbtRewriteError::DuplicateLevel);
        }
        Err(error) => return Err(error),
    };
    let Tag::Compound(level_fields) = &mut root_fields[level_index].payload else {
        return Err(ChunkNbtRewriteError::InvalidLevel);
    };
    if read_int_field(level_fields, "xPos")? != chunk_position.x
        || read_int_field(level_fields, "zPos")? != chunk_position.z
    {
        return Err(ChunkNbtRewriteError::CoordinateMismatch);
    }
    if let Some(fluid_ticks) = runtime_fluid_ticks {
        replace_runtime_fluid_ticks(level_fields, chunk_position, fluid_ticks, limits)?;
    }

    let refresh_light = runtime_heights.is_some();
    if let Some(heights) = runtime_heights {
        if heights.len() != COLUMN_COUNT || heights.iter().any(|h| !(0..=256).contains(h)) {
            return Err(ChunkNbtRewriteError::InvalidField("HeightMap"));
        }
        ensure_rewrite_collection(COLUMN_COUNT, limits)?;
        let index = find_unique_field(level_fields, "HeightMap")?;
        level_fields[index].payload = Tag::IntArray(heights);
    }
    let sections_index = find_unique_field(level_fields, "Sections")?;
    let Tag::List {
        element_type,
        values: section_values,
    } = &mut level_fields[sections_index].payload
    else {
        return Err(ChunkNbtRewriteError::InvalidSections);
    };
    ensure_rewrite_collection(section_values.len(), limits)?;
    if !section_values.is_empty() && *element_type != TagType::Compound {
        return Err(ChunkNbtRewriteError::InvalidSections);
    }

    let mut existing_sections: [Option<Tag>; SECTION_COUNT] = core::array::from_fn(|_| None);
    for tag in section_values.drain(..) {
        let Tag::Compound(fields) = &tag else {
            return Err(ChunkNbtRewriteError::InvalidSection);
        };
        let y = usize::from(read_section_y(fields)?);
        if existing_sections[y].is_some() {
            return Err(ChunkNbtRewriteError::DuplicateSection(y as u8));
        }
        validate_existing_section(fields, y as u8)?;
        existing_sections[y] = Some(tag);
    }

    for y in 0..SECTION_COUNT {
        if !refresh_light && existing_sections[y].is_some() && light_sections[y].is_some() {
            return Err(ChunkNbtRewriteError::UnexpectedSectionLighting(y as u8));
        }
        if (refresh_light || existing_sections[y].is_none())
            && replacement_sections[y].is_some()
            && light_sections[y].is_none()
        {
            return Err(ChunkNbtRewriteError::MissingSectionLighting(y as u8));
        }
    }

    let mut output_section_count = 0;
    for y in 0..SECTION_COUNT {
        if existing_sections[y].is_some()
            || replacement_sections[y].is_some()
            || light_sections[y].is_some()
        {
            output_section_count += 1;
        }
    }
    ensure_rewrite_collection(output_section_count, limits)?;
    if output_section_count != 0 {
        ensure_rewrite_collection(BLOCKS_BYTES, limits)?;
        ensure_rewrite_collection(NIBBLE_BYTES, limits)?;
    }

    let mut output_sections = Vec::new();
    output_sections
        .try_reserve_exact(output_section_count)
        .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
    for y in 0..SECTION_COUNT {
        if let Some(existing) = existing_sections[y].take() {
            let Tag::Compound(mut fields) = existing else {
                return Err(ChunkNbtRewriteError::InvalidSection);
            };
            let replacement = replacement_sections[y].take();
            let (blocks, data, add) = match replacement {
                Some(section) => (section.blocks, section.data, section.add),
                None => (
                    zeroed_rewrite_bytes(BLOCKS_BYTES)?,
                    zeroed_rewrite_bytes(NIBBLE_BYTES)?,
                    None,
                ),
            };
            if let Some(light) = light_sections[y].take() {
                let block = find_unique_field(&fields, "BlockLight")?;
                let sky = find_unique_field(&fields, "SkyLight")?;
                fields[block].payload = Tag::ByteArray(light.block_light);
                fields[sky].payload = Tag::ByteArray(light.sky_light);
            }
            replace_section_arrays(&mut fields, blocks, data, add, limits)?;
            output_sections.push(Tag::Compound(fields));
        } else if replacement_sections[y].is_some() || light_sections[y].is_some() {
            let light = light_sections[y]
                .take()
                .ok_or(ChunkNbtRewriteError::MissingSectionLighting(y as u8))?;
            let (blocks, data, add) = match replacement_sections[y].take() {
                Some(section) => (section.blocks, section.data, section.add),
                None => (
                    zeroed_rewrite_bytes(BLOCKS_BYTES)?,
                    zeroed_rewrite_bytes(NIBBLE_BYTES)?,
                    None,
                ),
            };
            output_sections.push(new_section_tag(y as u8, blocks, data, add, light)?);
        }
    }
    *section_values = output_sections;
    *element_type = TagType::Compound;
    Ok(document)
}

fn replace_runtime_fluid_ticks(
    level_fields: &mut Vec<NamedTag>,
    chunk_position: ChunkPos,
    fluid_ticks: &[LegacyScheduledBlockTick],
    limits: NbtLimits,
) -> Result<(), ChunkNbtRewriteError> {
    for tick in fluid_ticks {
        if !matches!(tick.block_id, 8 | 10) {
            return Err(ChunkNbtRewriteError::InvalidBlockId(tick.block_id));
        }
        if !(0..256).contains(&tick.position.y) {
            return Err(ChunkNbtRewriteError::TickYOutOfRange(tick.position));
        }
        if tick.position.chunk() != chunk_position {
            return Err(ChunkNbtRewriteError::TickOutsideChunk(tick.position));
        }
    }

    let existing_index = find_optional_field(level_fields, "TileTicks")?;
    if existing_index.is_none() && fluid_ticks.is_empty() {
        return Ok(());
    }

    let mut preserved = Vec::new();
    if let Some(index) = existing_index {
        let Tag::List {
            element_type,
            values,
        } = &mut level_fields[index].payload
        else {
            return Err(ChunkNbtRewriteError::InvalidTileTicks);
        };
        if !values.is_empty() && *element_type != TagType::Compound {
            return Err(ChunkNbtRewriteError::InvalidTileTicks);
        }
        ensure_rewrite_collection(values.len(), limits)?;
        preserved
            .try_reserve_exact(values.len().saturating_add(fluid_ticks.len()))
            .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
        for value in values.drain(..) {
            if !is_fluid_tick_compound(&value) {
                preserved.push(value);
            }
        }
    } else {
        preserved
            .try_reserve_exact(fluid_ticks.len())
            .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
    }

    let output_count = preserved.len().saturating_add(fluid_ticks.len());
    ensure_rewrite_collection(output_count, limits)?;
    for tick in fluid_ticks {
        let mut fields = Vec::new();
        fields
            .try_reserve_exact(6)
            .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
        push_rewrite_field(&mut fields, "i", Tag::Int(tick.block_id))?;
        push_rewrite_field(&mut fields, "x", Tag::Int(tick.position.x))?;
        push_rewrite_field(&mut fields, "y", Tag::Int(tick.position.y))?;
        push_rewrite_field(&mut fields, "z", Tag::Int(tick.position.z))?;
        push_rewrite_field(&mut fields, "t", Tag::Int(tick.delay))?;
        push_rewrite_field(&mut fields, "p", Tag::Int(tick.priority))?;
        preserved.push(Tag::Compound(fields));
    }
    let element_type = if preserved.is_empty() {
        TagType::Byte
    } else {
        TagType::Compound
    };
    if let Some(index) = existing_index {
        level_fields[index].payload = Tag::List {
            element_type,
            values: preserved,
        };
    } else {
        level_fields
            .try_reserve(1)
            .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
        push_rewrite_field(
            level_fields,
            "TileTicks",
            Tag::List {
                element_type,
                values: preserved,
            },
        )?;
    }
    Ok(())
}

fn is_fluid_tick_compound(value: &Tag) -> bool {
    let Tag::Compound(fields) = value else {
        return false;
    };
    let mut found = None;
    for field in fields {
        if field.name.as_utf16().iter().copied().eq("i".encode_utf16()) {
            if found.is_some() {
                return false;
            }
            found = Some(&field.payload);
        }
    }
    matches!(found, Some(Tag::Int(8 | 10)))
}

/// Prepare a journal-ready replacement plan from a region snapshot and edited
/// block arrays while retaining every other field from the existing chunk.
///
/// The input snapshot is not modified. `timestamp` is supplied by the caller
/// because this codec layer has no world clock or platform clock source.
pub fn prepare_legacy_chunk_edit_write(
    region_snapshot: &[u8],
    region_position: RegionPos,
    chunk_position: ChunkPos,
    block_arrays: LegacyChunkBlockArrays,
    new_section_lighting: Vec<LegacySectionLightArrays>,
    timestamp: u32,
    limits: RegionWriteLimits,
) -> Result<RegionWritePlan, ChunkEditWriteError> {
    let (actual_region, local_position) = chunk_position.region_and_local();
    if actual_region != region_position {
        return Err(ChunkEditWriteError::ChunkOutsideRegion);
    }
    let region = RegionFile::parse(region_snapshot, limits.region)?;
    let record = region
        .chunk(local_position.x(), local_position.z())?
        .ok_or(ChunkEditWriteError::MissingChunk)?;
    let decoded_bytes = decompress(
        record.compressed_data,
        record.compression,
        limits.compression,
    )?;
    let document = decode(&decoded_bytes, limits.nbt)?;
    let rewritten = rewrite_legacy_chunk_blocks_preserving_fields(
        document,
        block_arrays,
        new_section_lighting,
        limits.nbt,
    )?;
    Ok(prepare_chunk_write(
        region_snapshot,
        region_position,
        chunk_position,
        &rewritten,
        timestamp,
        limits,
    )?)
}

fn validate_existing_section(fields: &[NamedTag], y: u8) -> Result<(), ChunkNbtRewriteError> {
    validate_byte_array_field(fields, "Blocks", BLOCKS_BYTES)
        .map_err(|_| ChunkNbtRewriteError::InvalidBlockArrayLength(y))?;
    validate_byte_array_field(fields, "Data", NIBBLE_BYTES)
        .map_err(|_| ChunkNbtRewriteError::InvalidBlockArrayLength(y))?;
    if find_optional_field(fields, "Add")?
        .is_some_and(|index| !matches!(&fields[index].payload, Tag::ByteArray(values) if values.len() == NIBBLE_BYTES))
    {
        return Err(ChunkNbtRewriteError::InvalidBlockArrayLength(y));
    }
    for name in ["BlockLight", "SkyLight"] {
        validate_byte_array_field(fields, name, NIBBLE_BYTES)
            .map_err(|_| ChunkNbtRewriteError::InvalidLightArrayLength(y))?;
    }
    Ok(())
}

fn read_section_y(fields: &[NamedTag]) -> Result<u8, ChunkNbtRewriteError> {
    let index = find_unique_field(fields, "Y")?;
    let Tag::Byte(y) = fields[index].payload else {
        return Err(ChunkNbtRewriteError::InvalidField("Y"));
    };
    if !(0..SECTION_COUNT as i8).contains(&y) {
        return Err(ChunkNbtRewriteError::InvalidSectionY);
    }
    Ok(y as u8)
}

fn validate_byte_array_field(
    fields: &[NamedTag],
    name: &'static str,
    expected_length: usize,
) -> Result<(), ChunkNbtRewriteError> {
    let index = find_unique_field(fields, name)?;
    if !matches!(&fields[index].payload, Tag::ByteArray(values) if values.len() == expected_length)
    {
        return Err(ChunkNbtRewriteError::InvalidField(name));
    }
    Ok(())
}

fn read_int_field(fields: &[NamedTag], name: &'static str) -> Result<i32, ChunkNbtRewriteError> {
    let index = find_unique_field(fields, name)?;
    let Tag::Int(value) = fields[index].payload else {
        return Err(ChunkNbtRewriteError::InvalidField(name));
    };
    Ok(value)
}

fn find_unique_field(
    fields: &[NamedTag],
    name: &'static str,
) -> Result<usize, ChunkNbtRewriteError> {
    let mut result = None;
    for (index, field) in fields.iter().enumerate() {
        if nbt_name_is(&field.name, name) {
            if result.is_some() {
                return Err(ChunkNbtRewriteError::DuplicateField(name));
            }
            result = Some(index);
        }
    }
    result.ok_or(ChunkNbtRewriteError::MissingField(name))
}

fn find_optional_field(
    fields: &[NamedTag],
    name: &'static str,
) -> Result<Option<usize>, ChunkNbtRewriteError> {
    let mut result = None;
    for (index, field) in fields.iter().enumerate() {
        if nbt_name_is(&field.name, name) {
            if result.is_some() {
                return Err(ChunkNbtRewriteError::DuplicateField(name));
            }
            result = Some(index);
        }
    }
    Ok(result)
}

fn replace_section_arrays(
    fields: &mut Vec<NamedTag>,
    blocks: Vec<u8>,
    data: Vec<u8>,
    add: Option<Vec<u8>>,
    limits: NbtLimits,
) -> Result<(), ChunkNbtRewriteError> {
    let blocks_index = find_unique_field(fields, "Blocks")?;
    let data_index = find_unique_field(fields, "Data")?;
    fields[blocks_index].payload = Tag::ByteArray(blocks);
    fields[data_index].payload = Tag::ByteArray(data);

    match (find_optional_field(fields, "Add")?, add) {
        (Some(index), Some(add)) => fields[index].payload = Tag::ByteArray(add),
        (Some(index), None) => {
            fields.remove(index);
        }
        (None, Some(add)) => {
            ensure_rewrite_collection(fields.len().saturating_add(1), limits)?;
            fields
                .try_reserve(1)
                .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
            let blocks_index = find_unique_field(fields, "Blocks")?;
            let tag = new_named_tag("Add", Tag::ByteArray(add))?;
            fields.insert(blocks_index + 1, tag);
        }
        (None, None) => {}
    }
    Ok(())
}

fn new_section_tag(
    y: u8,
    blocks: Vec<u8>,
    data: Vec<u8>,
    add: Option<Vec<u8>>,
    light: LegacySectionLightArrays,
) -> Result<Tag, ChunkNbtRewriteError> {
    let mut fields = Vec::new();
    fields
        .try_reserve_exact(if add.is_some() { 6 } else { 5 })
        .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
    push_rewrite_field(&mut fields, "Y", Tag::Byte(y as i8))?;
    push_rewrite_field(&mut fields, "Blocks", Tag::ByteArray(blocks))?;
    if let Some(add) = add {
        push_rewrite_field(&mut fields, "Add", Tag::ByteArray(add))?;
    }
    push_rewrite_field(&mut fields, "Data", Tag::ByteArray(data))?;
    push_rewrite_field(&mut fields, "BlockLight", Tag::ByteArray(light.block_light))?;
    push_rewrite_field(&mut fields, "SkyLight", Tag::ByteArray(light.sky_light))?;
    Ok(Tag::Compound(fields))
}

fn push_rewrite_field(
    fields: &mut Vec<NamedTag>,
    name: &'static str,
    payload: Tag,
) -> Result<(), ChunkNbtRewriteError> {
    fields.push(new_named_tag(name, payload)?);
    Ok(())
}

fn new_named_tag(name: &'static str, payload: Tag) -> Result<NamedTag, ChunkNbtRewriteError> {
    let mut utf16 = Vec::new();
    utf16
        .try_reserve_exact(name.len())
        .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
    utf16.extend(name.encode_utf16());
    Ok(NamedTag::new(NbtString::from_utf16(utf16), payload))
}

fn nbt_name_is(name: &NbtString, expected: &str) -> bool {
    name.as_utf16().iter().copied().eq(expected.encode_utf16())
}

fn ensure_rewrite_collection(length: usize, limits: NbtLimits) -> Result<(), ChunkNbtRewriteError> {
    if length > limits.max_collection_len {
        return Err(ChunkNbtRewriteError::Nbt(NbtError::CollectionTooLarge));
    }
    Ok(())
}

fn zeroed_rewrite_bytes(length: usize) -> Result<Vec<u8>, ChunkNbtRewriteError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| ChunkNbtRewriteError::AllocationFailed)?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn validate_metadata(
    metadata: &LegacyChunkNbtMetadata,
    limits: NbtLimits,
) -> Result<(), ChunkNbtBuildError> {
    if metadata.height_map.len() != COLUMN_COUNT
        || metadata
            .height_map
            .iter()
            .any(|height| !(0..=256).contains(height))
    {
        return Err(ChunkNbtBuildError::InvalidHeightMap);
    }
    if metadata.biomes.len() != COLUMN_COUNT {
        return Err(ChunkNbtBuildError::InvalidBiomes);
    }
    ensure_collection(COLUMN_COUNT, limits)?;
    validate_compounds(
        &metadata.entities,
        limits,
        ChunkNbtBuildError::InvalidEntityList,
    )?;
    validate_compounds(
        &metadata.tile_entities,
        limits,
        ChunkNbtBuildError::InvalidTileEntityList,
    )?;
    if let Some(ticks) = &metadata.pending_ticks {
        ensure_collection(ticks.len(), limits)?;
        for tick in ticks {
            if !(0..=4095).contains(&tick.block_id) {
                return Err(ChunkNbtBuildError::InvalidBlockId(tick.block_id));
            }
            if !(0..256).contains(&tick.position.y) {
                return Err(ChunkNbtBuildError::TickYOutOfRange(tick.position));
            }
        }
    }
    Ok(())
}

fn validate_compounds(
    values: &[Tag],
    limits: NbtLimits,
    invalid_list: ChunkNbtBuildError,
) -> Result<(), ChunkNbtBuildError> {
    ensure_collection(values.len(), limits)?;
    if values
        .iter()
        .any(|value| !matches!(value, Tag::Compound(_)))
    {
        return Err(invalid_list);
    }
    Ok(())
}

fn validate_ticks_for_chunk(
    metadata: &LegacyChunkNbtMetadata,
    chunk_position: ChunkPos,
) -> Result<(), ChunkNbtBuildError> {
    let Some(ticks) = &metadata.pending_ticks else {
        return Ok(());
    };
    for tick in ticks {
        if tick.position.chunk() != chunk_position {
            return Err(ChunkNbtBuildError::TickOutsideChunk(tick.position));
        }
    }
    Ok(())
}

fn compound_list_or_empty_bytes(values: Vec<Tag>) -> Tag {
    let element_type = if values.is_empty() {
        TagType::Byte
    } else {
        TagType::Compound
    };
    Tag::List {
        element_type,
        values,
    }
}

fn ensure_collection(length: usize, limits: NbtLimits) -> Result<(), ChunkNbtBuildError> {
    if length > limits.max_collection_len {
        return Err(ChunkNbtBuildError::Nbt(NbtError::CollectionTooLarge));
    }
    Ok(())
}

fn zeroed_bytes(length: usize) -> Result<Vec<u8>, ChunkNbtBuildError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn push_field(
    fields: &mut Vec<NamedTag>,
    name: &str,
    payload: Tag,
) -> Result<(), ChunkNbtBuildError> {
    let mut utf16 = Vec::new();
    utf16
        .try_reserve_exact(name.len())
        .map_err(|_| ChunkNbtBuildError::AllocationFailed)?;
    utf16.extend(name.encode_utf16());
    fields.push(NamedTag::new(NbtString::from_utf16(utf16), payload));
    Ok(())
}
