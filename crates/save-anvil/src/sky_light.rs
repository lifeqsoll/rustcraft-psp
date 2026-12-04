//! Bounded legacy 1.5.2 SkyLight rebuild for supplied sections in one chunk.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;

use crate::{
    LegacyChunkBlockArrays, LegacyColumnSkylightError, LegacyHeightMapError,
    LegacySectionBlockArrays, LegacySectionLightArrays, rebuild_legacy_column_skylight,
    rebuild_legacy_height_map,
};

const SECTION_COUNT: usize = 16;
const COLUMN_SIZE: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;
const CELLS_PER_CHUNK: usize = SECTION_COUNT * SECTION_BLOCK_COUNT;
const MAX_LOADED_CHUNKS: usize = 9;

/// Invalid input or bounded-allocation failure while rebuilding SkyLight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacySkylightError {
    HeightMap(LegacyHeightMapError),
    Column(LegacyColumnSkylightError),
    InvalidLightingSectionY(u8),
    DuplicateLightingSection(u8),
    UnexpectedLightingSection(u8),
    MissingLightingSection(u8),
    InvalidLightingArrayLength(u8),
    TooManyChunks,
    DuplicateChunkPosition(ChunkPos),
    AllocationFailed,
}

impl From<LegacyHeightMapError> for LegacySkylightError {
    fn from(error: LegacyHeightMapError) -> Self {
        Self::HeightMap(error)
    }
}

impl From<LegacyColumnSkylightError> for LegacySkylightError {
    fn from(error: LegacyColumnSkylightError) -> Self {
        Self::Column(error)
    }
}

/// Rebuild legacy SkyLight vertically and propagate it between columns.
///
/// Direct vertical values are rebuilt first using the supplied 4096-entry
/// opacity table. Positive values then propagate through six face-neighbors,
/// losing at least one level per block. Only coordinates inside this chunk
/// and sections present in `blocks` and `lighting` participate; callers must
/// update adjacent loaded chunks separately. BlockLight is preserved.
pub fn rebuild_legacy_skylight(
    blocks: &LegacyChunkBlockArrays,
    lighting: &mut [LegacySectionLightArrays],
    opacity_by_block_id: &[u8; 4096],
) -> Result<(), LegacySkylightError> {
    let mut loaded = [LegacySkylightChunk::new(blocks, lighting)];
    rebuild_legacy_skylight_chunks(&mut loaded, opacity_by_block_id)
}

/// One loaded chunk's block and writable lighting arrays for a bounded window rebuild.
pub struct LegacySkylightChunk<'a> {
    pub blocks: &'a LegacyChunkBlockArrays,
    pub lighting: &'a mut [LegacySectionLightArrays],
}

impl<'a> LegacySkylightChunk<'a> {
    pub const fn new(
        blocks: &'a LegacyChunkBlockArrays,
        lighting: &'a mut [LegacySectionLightArrays],
    ) -> Self {
        Self { blocks, lighting }
    }
}

struct ValidatedSkylightChunk<'a> {
    position: ChunkPos,
    block_sections: [Option<&'a LegacySectionBlockArrays>; SECTION_COUNT],
    lighting_indices: [Option<usize>; SECTION_COUNT],
}

/// Rebuild SkyLight for a loaded chunk window and propagate across shared edges.
///
/// The input is limited to a 3×3 window (nine chunks). All block/light shapes,
/// duplicate coordinates, and scratch allocations are checked before any
/// section is changed. The helper first rebuilds each chunk's direct vertical
/// field, then propagates through six face-neighbors across the supplied chunk
/// positions. Missing chunks and omitted sections do not carry light. BlockLight
/// is preserved.
pub fn rebuild_legacy_skylight_chunks(
    chunks: &mut [LegacySkylightChunk<'_>],
    opacity_by_block_id: &[u8; 4096],
) -> Result<(), LegacySkylightError> {
    if chunks.len() > MAX_LOADED_CHUNKS {
        return Err(LegacySkylightError::TooManyChunks);
    }
    if chunks.is_empty() {
        return Ok(());
    }

    let mut validated = Vec::<ValidatedSkylightChunk<'_>>::new();
    validated
        .try_reserve_exact(chunks.len())
        .map_err(|_| LegacySkylightError::AllocationFailed)?;
    let mut queue_capacity = 0_usize;
    for chunk in chunks.iter() {
        let position = chunk.blocks.position;
        if validated.iter().any(|prior| prior.position == position) {
            return Err(LegacySkylightError::DuplicateChunkPosition(position));
        }
        rebuild_legacy_height_map(chunk.blocks, opacity_by_block_id)?;

        let mut block_sections: [Option<&LegacySectionBlockArrays>; SECTION_COUNT] =
            [None; SECTION_COUNT];
        for section in &chunk.blocks.sections {
            block_sections[usize::from(section.y)] = Some(section);
        }
        let mut lighting_indices = [None; SECTION_COUNT];
        for (light_index, section) in chunk.lighting.iter().enumerate() {
            let section_y = usize::from(section.y);
            if section_y >= SECTION_COUNT {
                return Err(LegacySkylightError::InvalidLightingSectionY(section.y));
            }
            if lighting_indices[section_y].is_some() {
                return Err(LegacySkylightError::DuplicateLightingSection(section.y));
            }
            if block_sections[section_y].is_none() {
                return Err(LegacySkylightError::UnexpectedLightingSection(section.y));
            }
            if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES
            {
                return Err(LegacySkylightError::InvalidLightingArrayLength(section.y));
            }
            lighting_indices[section_y] = Some(light_index);
        }
        for (section_y, section) in block_sections.iter().enumerate() {
            if section.is_some() && lighting_indices[section_y].is_none() {
                return Err(LegacySkylightError::MissingLightingSection(section_y as u8));
            }
        }
        let chunk_capacity = chunk
            .blocks
            .sections
            .len()
            .checked_mul(SECTION_BLOCK_COUNT)
            .ok_or(LegacySkylightError::AllocationFailed)?;
        queue_capacity = queue_capacity
            .checked_add(chunk_capacity)
            .ok_or(LegacySkylightError::AllocationFailed)?;
        validated.push(ValidatedSkylightChunk {
            position,
            block_sections,
            lighting_indices,
        });
    }

    let max_positions = chunks
        .len()
        .checked_mul(CELLS_PER_CHUNK)
        .ok_or(LegacySkylightError::AllocationFailed)?;
    let mut queue = VecDeque::<u32>::new();
    queue
        .try_reserve_exact(queue_capacity)
        .map_err(|_| LegacySkylightError::AllocationFailed)?;
    let queued_bytes = max_positions.div_ceil(8);
    let mut queued = Vec::new();
    queued
        .try_reserve_exact(queued_bytes)
        .map_err(|_| LegacySkylightError::AllocationFailed)?;
    queued.resize(queued_bytes, 0_u8);

    // Pairing and shape validation above makes these calls infallible for the
    // supplied arrays; each direct rebuild changes only its own SkyLight.
    for chunk in chunks.iter_mut() {
        rebuild_legacy_column_skylight(chunk.blocks, chunk.lighting, opacity_by_block_id)?;
    }

    // Seed from current light values only where a neighbor in this loaded set
    // can be improved. This includes direct sun columns at chunk boundaries.
    for (chunk_index, chunk_data) in validated.iter().enumerate() {
        for (section_y, section) in chunk_data.block_sections.iter().enumerate() {
            if section.is_none() {
                continue;
            }
            let light_index =
                chunk_data.lighting_indices[section_y].expect("validated light section pairing");
            for local_index in 0..SECTION_BLOCK_COUNT {
                let light = get_nibble(
                    &chunks[chunk_index].lighting[light_index].sky_light,
                    local_index,
                );
                if light == 0 {
                    continue;
                }
                let local_y = local_index / COLUMN_SIZE;
                let column = local_index % COLUMN_SIZE;
                let x = column % 16;
                let z = column / 16;
                let y = section_y * 16 + local_y;
                let local_position = y * COLUMN_SIZE + column;
                let source_position = chunk_index * CELLS_PER_CHUNK + local_position;
                for (next_x, next_y, next_z) in neighbors(x, y, z) {
                    let Some((target_chunk, target_x, target_y, target_z)) =
                        locate_neighbor(chunk_data.position, next_x, next_y, next_z, &validated)
                    else {
                        continue;
                    };
                    let Some((target_light_index, target_index, target_section)) =
                        loaded_target_cell(target_x, target_y, target_z, &validated[target_chunk])
                    else {
                        continue;
                    };
                    let block_id = block_id_at(target_section, target_index);
                    let candidate =
                        light.saturating_sub(opacity_by_block_id[usize::from(block_id)].max(1));
                    if candidate
                        > get_nibble(
                            &chunks[target_chunk].lighting[target_light_index].sky_light,
                            target_index,
                        )
                        && !is_queued(&queued, source_position)
                    {
                        queue.push_back(source_position as u32);
                        set_queued(&mut queued, source_position, true);
                    }
                }
            }
        }
    }

    while let Some(encoded) = queue.pop_front() {
        let encoded = encoded as usize;
        set_queued(&mut queued, encoded, false);
        let chunk_index = encoded / CELLS_PER_CHUNK;
        let local_position = encoded % CELLS_PER_CHUNK;
        let y = local_position / COLUMN_SIZE;
        let column = local_position % COLUMN_SIZE;
        let x = column % 16;
        let z = column / 16;
        let section_y = y / 16;
        let chunk_data = &validated[chunk_index];
        let light_index = chunk_data.lighting_indices[section_y]
            .expect("queued source belongs to a supplied light section");
        let source_index = (y % 16) * COLUMN_SIZE + column;
        let light = get_nibble(
            &chunks[chunk_index].lighting[light_index].sky_light,
            source_index,
        );
        if light <= 1 {
            continue;
        }

        for (next_x, next_y, next_z) in neighbors(x, y, z) {
            let Some((target_chunk, target_x, target_y, target_z)) =
                locate_neighbor(chunk_data.position, next_x, next_y, next_z, &validated)
            else {
                continue;
            };
            let Some((target_light_index, target_index, target_section)) =
                loaded_target_cell(target_x, target_y, target_z, &validated[target_chunk])
            else {
                continue;
            };
            let block_id = block_id_at(target_section, target_index);
            let candidate = light.saturating_sub(opacity_by_block_id[usize::from(block_id)].max(1));
            if candidate
                > get_nibble(
                    &chunks[target_chunk].lighting[target_light_index].sky_light,
                    target_index,
                )
            {
                set_nibble(
                    &mut chunks[target_chunk].lighting[target_light_index].sky_light,
                    target_index,
                    candidate,
                );
                let target_local_position = target_y * COLUMN_SIZE + target_z * 16 + target_x;
                let target_position = target_chunk * CELLS_PER_CHUNK + target_local_position;
                if !is_queued(&queued, target_position) {
                    queue.push_back(target_position as u32);
                    set_queued(&mut queued, target_position, true);
                }
            }
        }
    }

    Ok(())
}

fn loaded_target_cell<'a>(
    x: usize,
    y: usize,
    z: usize,
    chunk: &ValidatedSkylightChunk<'a>,
) -> Option<(usize, usize, &'a LegacySectionBlockArrays)> {
    if x >= 16 || y >= SECTION_COUNT * 16 || z >= 16 {
        return None;
    }
    let section_y = y / 16;
    let section = chunk.block_sections[section_y]?;
    let light_index = chunk.lighting_indices[section_y]?;
    let local_index = (y % 16) * COLUMN_SIZE + z * 16 + x;
    Some((light_index, local_index, section))
}

fn locate_neighbor(
    source: ChunkPos,
    x: usize,
    y: usize,
    z: usize,
    loaded: &[ValidatedSkylightChunk<'_>],
) -> Option<(usize, usize, usize, usize)> {
    if y >= SECTION_COUNT * 16 {
        return None;
    }
    let (chunk_x, local_x) = if x == usize::MAX {
        (source.x.checked_sub(1)?, 15)
    } else if x >= 16 {
        (source.x.checked_add(1)?, 0)
    } else {
        (source.x, x)
    };
    let (chunk_z, local_z) = if z == usize::MAX {
        (source.z.checked_sub(1)?, 15)
    } else if z >= 16 {
        (source.z.checked_add(1)?, 0)
    } else {
        (source.z, z)
    };
    let position = ChunkPos::new(chunk_x, chunk_z);
    let chunk_index = loaded.iter().position(|chunk| chunk.position == position)?;
    Some((chunk_index, local_x, y, local_z))
}

fn block_id_at(section: &LegacySectionBlockArrays, index: usize) -> u16 {
    let high_id = section.add.as_ref().map_or(0, |add| get_nibble(add, index));
    u16::from(section.blocks[index]) | (u16::from(high_id) << 8)
}

fn neighbors(x: usize, y: usize, z: usize) -> [(usize, usize, usize); 6] {
    [
        (x.wrapping_sub(1), y, z),
        (x + 1, y, z),
        (x, y.wrapping_sub(1), z),
        (x, y + 1, z),
        (x, y, z.wrapping_sub(1)),
        (x, y, z + 1),
    ]
}

fn get_nibble(bytes: &[u8], index: usize) -> u8 {
    let packed = bytes[index / 2];
    if index & 1 == 0 {
        packed & 0x0f
    } else {
        packed >> 4
    }
}

fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
    let slot = &mut bytes[index / 2];
    if index & 1 == 0 {
        *slot = (*slot & 0xf0) | (value & 0x0f);
    } else {
        *slot = (*slot & 0x0f) | ((value & 0x0f) << 4);
    }
}

fn is_queued(bits: &[u8], position: usize) -> bool {
    bits[position / 8] & (1 << (position % 8)) != 0
}

fn set_queued(bits: &mut [u8], position: usize, queued: bool) {
    let mask = 1 << (position % 8);
    let slot = &mut bits[position / 8];
    if queued {
        *slot |= mask;
    } else {
        *slot &= !mask;
    }
}
