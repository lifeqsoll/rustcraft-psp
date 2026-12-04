//! Bounded legacy 1.5.2 block-light rebuild over supplied chunk sections.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;

use crate::{
    LEGACY_152_BLOCK_ID_COUNT, Legacy152BlockLightProperties, LegacyChunkBlockArrays,
    LegacySectionBlockArrays, LegacySectionLightArrays, legacy_152_block_light_properties,
};

const SECTION_COUNT: usize = 16;
const COLUMN_SIZE: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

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
    AllocationFailed,
}

/// Rebuild BlockLight from the original 1.5.2 registry properties.
///
/// This uses the original ID-indexed opacity and emission values and propagates
/// light through six face-neighbors inside the supplied sections. ID zero is
/// air. Every other block ID must be registered. Existing BlockLight nibbles
/// are replaced; SkyLight is preserved. Light is bounded by the included
/// sections and chunk, so callers needing edge correctness must update the
/// surrounding loaded chunks as well.
pub fn rebuild_legacy_block_light(
    blocks: &LegacyChunkBlockArrays,
    lighting: &mut [LegacySectionLightArrays],
) -> Result<(), LegacyBlockLightError> {
    let mut block_sections: [Option<&LegacySectionBlockArrays>; SECTION_COUNT] =
        [None; SECTION_COUNT];
    for section in &blocks.sections {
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
        block_sections[section_y] = Some(section);
    }

    let mut lighting_indices = [None; SECTION_COUNT];
    for (index, section) in lighting.iter().enumerate() {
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
        if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES {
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

    // Validate every non-air ID before mutating the caller's light arrays.
    for section in blocks.sections.iter() {
        for index in 0..SECTION_BLOCK_COUNT {
            let block_id = block_id_at(section, index);
            properties_for(block_id, section.y)?;
        }
    }

    let queue_capacity = blocks.sections.len() * SECTION_BLOCK_COUNT;
    let mut queue = VecDeque::<u16>::new();
    queue
        .try_reserve_exact(queue_capacity)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    let mut queued = Vec::new();
    let queued_bytes = (SECTION_COUNT * SECTION_BLOCK_COUNT).div_ceil(8);
    queued
        .try_reserve_exact(queued_bytes)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    queued.resize(queued_bytes, 0_u8);

    for section in lighting.iter_mut() {
        section.block_light.fill(0);
    }
    for (section_y, section) in block_sections.iter().enumerate() {
        let Some(section) = section else {
            continue;
        };
        let light_index = lighting_indices[section_y].expect("validated light section pairing");
        for index in 0..SECTION_BLOCK_COUNT {
            let block_id = block_id_at(section, index);
            let properties = properties_for(block_id, section.y)?;
            if properties.light_emission == 0 {
                continue;
            }
            set_nibble(
                &mut lighting[light_index].block_light,
                index,
                properties.light_emission,
            );
            let local_y = index / COLUMN_SIZE;
            let column = index % COLUMN_SIZE;
            let y = section_y * 16 + local_y;
            let position = y * COLUMN_SIZE + column;
            queue.push_back(position as u16);
            set_queued(&mut queued, position, true);
        }
    }

    while let Some(position) = queue.pop_front() {
        let position = usize::from(position);
        set_queued(&mut queued, position, false);
        let y = position / COLUMN_SIZE;
        let column = position % COLUMN_SIZE;
        let z = column / 16;
        let x = column % 16;
        let section_y = y / 16;
        let local_y = y % 16;
        let section_light_index = lighting_indices[section_y]
            .expect("queued light position belongs to a supplied section");
        let local_index = local_y * COLUMN_SIZE + column;
        let light = get_nibble(&lighting[section_light_index].block_light, local_index);
        if light <= 1 {
            continue;
        }

        for (next_x, next_y, next_z) in neighbors(x, y, z) {
            if next_x >= 16 || next_y >= 256 || next_z >= 16 {
                continue;
            }
            let next_section_y = next_y / 16;
            let Some(next_section) = block_sections[next_section_y] else {
                continue;
            };
            let Some(next_light_index) = lighting_indices[next_section_y] else {
                continue;
            };
            let next_local_index = (next_y % 16) * COLUMN_SIZE + next_z * 16 + next_x;
            let block_id = block_id_at(next_section, next_local_index);
            let properties = properties_for(block_id, next_section.y)?;
            if properties.light_opacity >= 15 && properties.light_emission == 0 {
                continue;
            }
            let attenuation = if properties.light_opacity >= 15 {
                1
            } else {
                properties.light_opacity.max(1)
            };
            let candidate = light.saturating_sub(attenuation);
            if candidate > get_nibble(&lighting[next_light_index].block_light, next_local_index) {
                set_nibble(
                    &mut lighting[next_light_index].block_light,
                    next_local_index,
                    candidate,
                );
                let next_position = next_y * COLUMN_SIZE + next_z * 16 + next_x;
                if !is_queued(&queued, next_position) {
                    queue.push_back(next_position as u16);
                    set_queued(&mut queued, next_position, true);
                }
            }
        }
    }

    Ok(())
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
