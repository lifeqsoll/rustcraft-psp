//! Bounded legacy 1.5.2 block-light rebuild over supplied chunk sections.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;

use crate::{
    LEGACY_152_BLOCK_ID_COUNT, Legacy152BlockLightProperties, LegacyChunkBlockArrays,
    LegacySectionBlockArrays, LegacySectionLightArrays, legacy_152_block_light_properties,
};

const SECTION_COUNT: usize = 16;
const COLUMN_SIZE: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;
const CELLS_PER_CHUNK: usize = SECTION_COUNT * SECTION_BLOCK_COUNT;
const MAX_LOADED_CHUNKS: usize = 9;

/// Invalid input while rebuilding 1.5.2 block light for provided sections.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyBlockLightError {
    InvalidBlockSectionY(u8),
    DuplicateBlockSection(u8),
    InvalidBlockArrayLength(u8),
    InvalidLightingSectionY(u8),
    DuplicateLightingSection(u8),
    UnexpectedLightingSection(u8),
    MissingLightingSection(u8),
    InvalidLightingArrayLength(u8),
    UnregisteredBlockId { section_y: u8, block_id: u16 },
    TooManyChunks,
    DuplicateChunkPosition(ChunkPos),
    AllocationFailed,
}

/// One loaded chunk's block states and writable light arrays.
pub struct LegacyBlockLightChunk<'a> {
    pub blocks: &'a LegacyChunkBlockArrays,
    pub lighting: &'a mut [LegacySectionLightArrays],
}

impl<'a> LegacyBlockLightChunk<'a> {
    pub const fn new(
        blocks: &'a LegacyChunkBlockArrays,
        lighting: &'a mut [LegacySectionLightArrays],
    ) -> Self {
        Self { blocks, lighting }
    }
}

struct ValidatedBlockLightChunk<'a> {
    position: ChunkPos,
    block_sections: [Option<&'a LegacySectionBlockArrays>; SECTION_COUNT],
    lighting_indices: [Option<usize>; SECTION_COUNT],
}

/// Rebuild BlockLight from the original 1.5.2 registry properties in one chunk.
///
/// This uses the original ID-indexed opacity and emission values and propagates
/// light through six face-neighbors inside the supplied sections. ID zero is
/// air. Every other block ID must be registered. Existing BlockLight nibbles
/// are replaced; SkyLight is preserved. This single-chunk form treats all
/// unloaded neighboring chunks as boundaries.
pub fn rebuild_legacy_block_light(
    blocks: &LegacyChunkBlockArrays,
    lighting: &mut [LegacySectionLightArrays],
) -> Result<(), LegacyBlockLightError> {
    let mut chunks = [LegacyBlockLightChunk::new(blocks, lighting)];
    rebuild_legacy_block_light_chunks(&mut chunks)
}

/// Rebuild BlockLight across a bounded loaded chunk window (up to 3×3).
///
/// All block IDs, section shapes, chunk positions, light arrays, and scratch
/// allocation are validated before any BlockLight nibble is changed. Light
/// travels through six face-neighbors across supplied loaded chunks and stops
/// at omitted chunks/sections. Existing SkyLight is preserved.
pub fn rebuild_legacy_block_light_chunks(
    chunks: &mut [LegacyBlockLightChunk<'_>],
) -> Result<(), LegacyBlockLightError> {
    if chunks.len() > MAX_LOADED_CHUNKS {
        return Err(LegacyBlockLightError::TooManyChunks);
    }
    if chunks.is_empty() {
        return Ok(());
    }

    let mut validated = Vec::<ValidatedBlockLightChunk<'_>>::new();
    validated
        .try_reserve_exact(chunks.len())
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    let mut queue_capacity = 0_usize;
    for chunk in chunks.iter() {
        let position = chunk.blocks.position;
        if validated.iter().any(|prior| prior.position == position) {
            return Err(LegacyBlockLightError::DuplicateChunkPosition(position));
        }
        let mut block_sections: [Option<&LegacySectionBlockArrays>; SECTION_COUNT] =
            [None; SECTION_COUNT];
        for section in &chunk.blocks.sections {
            let section_y = usize::from(section.y);
            if section_y >= SECTION_COUNT {
                return Err(LegacyBlockLightError::InvalidBlockSectionY(section.y));
            }
            if block_sections[section_y].is_some() {
                return Err(LegacyBlockLightError::DuplicateBlockSection(section.y));
            }
            if section.blocks.len() != SECTION_BLOCK_COUNT
                || section.data.len() != NIBBLE_BYTES
                || section
                    .add
                    .as_ref()
                    .is_some_and(|array| array.len() != NIBBLE_BYTES)
            {
                return Err(LegacyBlockLightError::InvalidBlockArrayLength(section.y));
            }
            for index in 0..SECTION_BLOCK_COUNT {
                properties_for(block_id_at(section, index), section.y)?;
            }
            block_sections[section_y] = Some(section);
        }

        let mut lighting_indices = [None; SECTION_COUNT];
        for (index, section) in chunk.lighting.iter().enumerate() {
            let section_y = usize::from(section.y);
            if section_y >= SECTION_COUNT {
                return Err(LegacyBlockLightError::InvalidLightingSectionY(section.y));
            }
            if lighting_indices[section_y].is_some() {
                return Err(LegacyBlockLightError::DuplicateLightingSection(section.y));
            }
            if block_sections[section_y].is_none() {
                return Err(LegacyBlockLightError::UnexpectedLightingSection(section.y));
            }
            if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES
            {
                return Err(LegacyBlockLightError::InvalidLightingArrayLength(section.y));
            }
            lighting_indices[section_y] = Some(index);
        }
        for (section_y, section) in block_sections.iter().enumerate() {
            if section.is_some() && lighting_indices[section_y].is_none() {
                return Err(LegacyBlockLightError::MissingLightingSection(
                    section_y as u8,
                ));
            }
        }
        queue_capacity = queue_capacity
            .checked_add(
                chunk
                    .blocks
                    .sections
                    .len()
                    .checked_mul(SECTION_BLOCK_COUNT)
                    .ok_or(LegacyBlockLightError::AllocationFailed)?,
            )
            .ok_or(LegacyBlockLightError::AllocationFailed)?;
        validated.push(ValidatedBlockLightChunk {
            position,
            block_sections,
            lighting_indices,
        });
    }

    let max_positions = chunks
        .len()
        .checked_mul(CELLS_PER_CHUNK)
        .ok_or(LegacyBlockLightError::AllocationFailed)?;
    let mut queue = VecDeque::<u32>::new();
    queue
        .try_reserve_exact(queue_capacity)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    let queued_bytes = max_positions.div_ceil(8);
    let mut queued = Vec::new();
    queued
        .try_reserve_exact(queued_bytes)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    queued.resize(queued_bytes, 0_u8);

    for chunk in chunks.iter_mut() {
        for section in chunk.lighting.iter_mut() {
            section.block_light.fill(0);
        }
    }
    for (chunk_index, chunk) in chunks.iter_mut().enumerate() {
        for (section_y, section) in validated[chunk_index].block_sections.iter().enumerate() {
            let Some(section) = section else {
                continue;
            };
            let light_index = validated[chunk_index].lighting_indices[section_y]
                .expect("validated block/light section pairing");
            for index in 0..SECTION_BLOCK_COUNT {
                let properties = properties_for(block_id_at(section, index), section.y)?;
                if properties.light_emission == 0 {
                    continue;
                }
                set_nibble(
                    &mut chunk.lighting[light_index].block_light,
                    index,
                    properties.light_emission,
                );
                let local_position = section_y * SECTION_BLOCK_COUNT + index;
                let position = chunk_index * CELLS_PER_CHUNK + local_position;
                queue.push_back(position as u32);
                set_queued(&mut queued, position, true);
            }
        }
    }

    while let Some(encoded_position) = queue.pop_front() {
        let encoded_position = encoded_position as usize;
        set_queued(&mut queued, encoded_position, false);
        let chunk_index = encoded_position / CELLS_PER_CHUNK;
        let position = encoded_position % CELLS_PER_CHUNK;
        let y = position / COLUMN_SIZE;
        let column = position % COLUMN_SIZE;
        let z = column / 16;
        let x = column % 16;
        let section_y = y / 16;
        let light_index = validated[chunk_index].lighting_indices[section_y]
            .expect("queued light position belongs to a supplied section");
        let local_index = (y % 16) * COLUMN_SIZE + column;
        let light = get_nibble(
            &chunks[chunk_index].lighting[light_index].block_light,
            local_index,
        );
        if light <= 1 {
            continue;
        }

        for (next_x, next_y, next_z) in neighbors(x, y, z) {
            let Some((target_chunk, target_x, target_y, target_z)) = locate_neighbor(
                validated[chunk_index].position,
                next_x,
                next_y,
                next_z,
                &validated,
            ) else {
                continue;
            };
            let target_section_y = target_y / 16;
            let Some(target_section) = validated[target_chunk].block_sections[target_section_y]
            else {
                continue;
            };
            let Some(target_light_index) =
                validated[target_chunk].lighting_indices[target_section_y]
            else {
                continue;
            };
            let target_index = (target_y % 16) * COLUMN_SIZE + target_z * 16 + target_x;
            let properties =
                properties_for(block_id_at(target_section, target_index), target_section.y)?;
            if properties.light_opacity >= 15 && properties.light_emission == 0 {
                continue;
            }
            let attenuation = if properties.light_opacity >= 15 {
                1
            } else {
                properties.light_opacity.max(1)
            };
            let candidate = light.saturating_sub(attenuation);
            if candidate
                > get_nibble(
                    &chunks[target_chunk].lighting[target_light_index].block_light,
                    target_index,
                )
            {
                set_nibble(
                    &mut chunks[target_chunk].lighting[target_light_index].block_light,
                    target_index,
                    candidate,
                );
                let target_position = target_chunk * CELLS_PER_CHUNK
                    + target_y * COLUMN_SIZE
                    + target_z * 16
                    + target_x;
                if !is_queued(&queued, target_position) {
                    queue.push_back(target_position as u32);
                    set_queued(&mut queued, target_position, true);
                }
            }
        }
    }

    Ok(())
}

fn locate_neighbor(
    source: ChunkPos,
    x: usize,
    y: usize,
    z: usize,
    loaded: &[ValidatedBlockLightChunk<'_>],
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

fn properties_for(
    block_id: u16,
    section_y: u8,
) -> Result<Legacy152BlockLightProperties, LegacyBlockLightError> {
    if usize::from(block_id) >= LEGACY_152_BLOCK_ID_COUNT {
        return Err(LegacyBlockLightError::UnregisteredBlockId {
            section_y,
            block_id,
        });
    }
    if block_id == 0 {
        return Ok(Legacy152BlockLightProperties {
            light_opacity: 0,
            light_emission: 0,
            opaque_cube: false,
        });
    }
    legacy_152_block_light_properties(block_id).ok_or(LegacyBlockLightError::UnregisteredBlockId {
        section_y,
        block_id,
    })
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
    let value = bytes[index / 2];
    if index & 1 == 0 {
        value & 0x0f
    } else {
        value >> 4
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
    let bit = 1 << (position % 8);
    let slot = &mut bits[position / 8];
    if queued {
        *slot |= bit;
    } else {
        *slot &= !bit;
    }
}
