//! Bounded legacy 1.5.2 SkyLight rebuild for supplied sections in one chunk.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;

use crate::{
    LegacyChunkBlockArrays, LegacyColumnSkylightError, LegacyHeightMapError,
    LegacySectionBlockArrays, LegacySectionLightArrays, rebuild_legacy_column_skylight,
    rebuild_legacy_height_map,
};

const SECTION_COUNT: usize = 16;
const COLUMN_SIZE: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;
const MAX_QUEUED_BYTES: usize = SECTION_COUNT * SECTION_BLOCK_COUNT / 8;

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
    // Validate all shapes and allocate before mutating caller-owned light data.
    rebuild_legacy_height_map(blocks, opacity_by_block_id)?;
    let mut block_sections: [Option<&LegacySectionBlockArrays>; SECTION_COUNT] =
        [None; SECTION_COUNT];
    for section in &blocks.sections {
        block_sections[usize::from(section.y)] = Some(section);
    }

    let mut lighting_indices = [None; SECTION_COUNT];
    for (index, section) in lighting.iter().enumerate() {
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
        if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES {
            return Err(LegacySkylightError::InvalidLightingArrayLength(section.y));
        }
        lighting_indices[section_y] = Some(index);
    }
    for (section_y, section) in block_sections.iter().enumerate() {
        if section.is_some() && lighting_indices[section_y].is_none() {
            return Err(LegacySkylightError::MissingLightingSection(section_y as u8));
        }
    }

    let queue_capacity = blocks
        .sections
        .len()
        .checked_mul(SECTION_BLOCK_COUNT)
        .ok_or(LegacySkylightError::AllocationFailed)?;
    let mut queue = VecDeque::<u16>::new();
    queue
        .try_reserve_exact(queue_capacity)
        .map_err(|_| LegacySkylightError::AllocationFailed)?;
    let mut queued = Vec::new();
    queued
        .try_reserve_exact(MAX_QUEUED_BYTES)
        .map_err(|_| LegacySkylightError::AllocationFailed)?;
    queued.resize(MAX_QUEUED_BYTES, 0_u8);

    rebuild_legacy_column_skylight(blocks, lighting, opacity_by_block_id)?;

    // Seed only direct-light cells that can improve a neighbor. This avoids
    // queuing every open-sky block in an otherwise fully lit chunk.
    for (section_y, section) in block_sections.iter().enumerate() {
        if section.is_none() {
            continue;
        }
        let light_index = lighting_indices[section_y].expect("validated light section pairing");
        for local_index in 0..SECTION_BLOCK_COUNT {
            let light = get_nibble(&lighting[light_index].sky_light, local_index);
            if light == 0 {
                continue;
            }
            let local_y = local_index / COLUMN_SIZE;
            let column = local_index % COLUMN_SIZE;
            let x = column % 16;
            let z = column / 16;
            let y = section_y * 16 + local_y;
            let source_position = y * COLUMN_SIZE + column;
            for (next_x, next_y, next_z) in neighbors(x, y, z) {
                let Some((target_light_index, target_index, target_section)) =
                    target_cell(next_x, next_y, next_z, &block_sections, &lighting_indices)
                else {
                    continue;
                };
                let target_id = block_id_at(target_section, target_index);
                let candidate =
                    light.saturating_sub(opacity_by_block_id[usize::from(target_id)].max(1));
                if candidate > get_nibble(&lighting[target_light_index].sky_light, target_index)
                    && !is_queued(&queued, source_position)
                {
                    queue.push_back(source_position as u16);
                    set_queued(&mut queued, source_position, true);
                }
            }
        }
    }

    while let Some(position) = queue.pop_front() {
        let position = usize::from(position);
        set_queued(&mut queued, position, false);
        let y = position / COLUMN_SIZE;
        let column = position % COLUMN_SIZE;
        let x = column % 16;
        let z = column / 16;
        let section_y = y / 16;
        let light_index =
            lighting_indices[section_y].expect("queued source belongs to a supplied light section");
        let source_index = (y % 16) * COLUMN_SIZE + column;
        let light = get_nibble(&lighting[light_index].sky_light, source_index);
        if light <= 1 {
            continue;
        }

        for (next_x, next_y, next_z) in neighbors(x, y, z) {
            let Some((target_light_index, target_index, target_section)) =
                target_cell(next_x, next_y, next_z, &block_sections, &lighting_indices)
            else {
                continue;
            };
            let target_id = block_id_at(target_section, target_index);
            let attenuation = opacity_by_block_id[usize::from(target_id)].max(1);
            let candidate = light.saturating_sub(attenuation);
            if candidate > get_nibble(&lighting[target_light_index].sky_light, target_index) {
                set_nibble(
                    &mut lighting[target_light_index].sky_light,
                    target_index,
                    candidate,
                );
                let target_position = next_y * COLUMN_SIZE + next_z * 16 + next_x;
                if !is_queued(&queued, target_position) {
                    queue.push_back(target_position as u16);
                    set_queued(&mut queued, target_position, true);
                }
            }
        }
    }

    Ok(())
}

fn target_cell<'a>(
    x: usize,
    y: usize,
    z: usize,
    block_sections: &[Option<&'a LegacySectionBlockArrays>; SECTION_COUNT],
    lighting_indices: &[Option<usize>; SECTION_COUNT],
) -> Option<(usize, usize, &'a LegacySectionBlockArrays)> {
    if x >= 16 || y >= SECTION_COUNT * 16 || z >= 16 {
        return None;
    }
    let section_y = y / 16;
    let section = block_sections[section_y]?;
    let light_index = lighting_indices[section_y]?;
    let local_index = (y % 16) * COLUMN_SIZE + z * 16 + x;
    Some((light_index, local_index, section))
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
