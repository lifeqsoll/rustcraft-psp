//! Legacy 1.5.2 HeightMap reconstruction from exported chunk block arrays.

use rustcraft_core::chunks::SECTION_BLOCK_COUNT;

use crate::{LegacyChunkBlockArrays, LegacySectionLightArrays};

const SECTION_COUNT: usize = 16;
const COLUMN_COUNT: usize = 256;
const SECTION_LAYER_BLOCKS: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;
const LEGACY_BLOCK_ID_COUNT: usize = 4096;

/// Invalid input while rebuilding a legacy chunk height map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyHeightMapError {
    InvalidSectionY(u8),
    DuplicateSection(u8),
    InvalidBlockArrayLength(u8),
}

/// Invalid section/light-array pairing while rebuilding column skylight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyColumnSkylightError {
    BlockArrays(LegacyHeightMapError),
    InvalidLightingSectionY(u8),
    DuplicateLightingSection(u8),
    UnexpectedLightingSection(u8),
    MissingLightingSection(u8),
    InvalidLightingArrayLength(u8),
}

impl From<LegacyHeightMapError> for LegacyColumnSkylightError {
    fn from(error: LegacyHeightMapError) -> Self {
        Self::BlockArrays(error)
    }
}

/// Rebuild the 1.5.2 `HeightMap` using a version-specific block-opacity table.
///
/// The table is indexed by the full twelve-bit legacy block ID. Metadata does
/// not affect 1.5.2 light opacity. Columns use the on-disk order
/// `local_z * 16 + local_x`; each value is one above the highest block whose
/// opacity is nonzero, or zero when the column is empty. This rebuilds the
/// HeightMap only; it does not calculate block light or sky-light propagation.
pub fn rebuild_legacy_height_map(
    blocks: &LegacyChunkBlockArrays,
    opacity_by_block_id: &[u8; LEGACY_BLOCK_ID_COUNT],
) -> Result<[i32; COLUMN_COUNT], LegacyHeightMapError> {
    let sections = validated_sections(blocks)?;

    let mut height_map = [0_i32; COLUMN_COUNT];
    for local_z in 0..16 {
        for local_x in 0..16 {
            let column_index = local_z * 16 + local_x;
            'scan_column: for y in (0..SECTION_COUNT * 16).rev() {
                let section_y = y / 16;
                let Some(section) = sections[section_y] else {
                    continue;
                };
                let local_y = y % 16;
                let block_index = local_y * SECTION_LAYER_BLOCKS + column_index;
                let high_id = section
                    .add
                    .as_ref()
                    .map_or(0, |add| get_nibble(add, block_index));
                let block_id =
                    usize::from(section.blocks[block_index]) | (usize::from(high_id) << 8);
                if opacity_by_block_id[block_id] != 0 {
                    height_map[column_index] = (y + 1) as i32;
                    break 'scan_column;
                }
            }
        }
    }
    Ok(height_map)
}

/// Recompute vertical skylight in already allocated section arrays.
///
/// Every block section must have a corresponding `LegacySectionLightArrays`
/// entry. Below the highest nonzero-opacity block, each cell attenuates sky
/// light by at least one, matching the original column update. This operation
/// leaves `BlockLight` untouched and does not propagate light horizontally
/// between neighboring columns or chunks.
pub fn rebuild_legacy_column_skylight(
    blocks: &LegacyChunkBlockArrays,
    lighting: &mut [LegacySectionLightArrays],
    opacity_by_block_id: &[u8; LEGACY_BLOCK_ID_COUNT],
) -> Result<(), LegacyColumnSkylightError> {
    let block_sections = validated_sections(blocks)?;
    let height_map = rebuild_legacy_height_map(blocks, opacity_by_block_id)?;
    let mut lighting_indices = [None; SECTION_COUNT];
    for (index, section) in lighting.iter().enumerate() {
        let section_y = usize::from(section.y);
        if section_y >= SECTION_COUNT {
            return Err(LegacyColumnSkylightError::InvalidLightingSectionY(
                section.y,
            ));
        }
        if lighting_indices[section_y].is_some() {
            return Err(LegacyColumnSkylightError::DuplicateLightingSection(
                section.y,
            ));
        }
        if block_sections[section_y].is_none() {
            return Err(LegacyColumnSkylightError::UnexpectedLightingSection(
                section.y,
            ));
        }
        if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES {
            return Err(LegacyColumnSkylightError::InvalidLightingArrayLength(
                section.y,
            ));
        }
        lighting_indices[section_y] = Some(index);
    }
    for (section_y, section) in block_sections.iter().enumerate() {
        let Some(section) = section else {
            continue;
        };
        if lighting_indices[section_y].is_none() {
            return Err(LegacyColumnSkylightError::MissingLightingSection(section.y));
        }
    }

    for local_z in 0..16 {
        for local_x in 0..16 {
            let column_index = local_z * 16 + local_x;
            let height = height_map[column_index] as usize;
            let mut sky_light = 15_u8;
            for y in (0..SECTION_COUNT * 16).rev() {
                let section_y = y / 16;
                let local_y = y % 16;
                if y < height {
                    let opacity = if let Some(section) = block_sections[section_y] {
                        let block_index = local_y * SECTION_LAYER_BLOCKS + column_index;
                        let high_id = section
                            .add
                            .as_ref()
                            .map_or(0, |add| get_nibble(add, block_index));
                        let block_id =
                            usize::from(section.blocks[block_index]) | (usize::from(high_id) << 8);
                        opacity_by_block_id[block_id]
                    } else {
                        0
                    };
                    let attenuation = if y + 1 == height {
                        opacity
                    } else {
                        opacity.max(1)
                    };
                    sky_light = sky_light.saturating_sub(attenuation);
                } else {
                    sky_light = 15;
                }
                if let Some(light_index) = lighting_indices[section_y] {
                    let block_index = local_y * SECTION_LAYER_BLOCKS + column_index;
                    set_nibble(&mut lighting[light_index].sky_light, block_index, sky_light);
                }
            }
        }
    }
    Ok(())
}

fn validated_sections(
    blocks: &LegacyChunkBlockArrays,
) -> Result<[Option<&crate::LegacySectionBlockArrays>; SECTION_COUNT], LegacyHeightMapError> {
    let mut sections: [Option<&crate::LegacySectionBlockArrays>; SECTION_COUNT] =
        [None; SECTION_COUNT];
    for section in &blocks.sections {
        let section_y = usize::from(section.y);
        if section_y >= SECTION_COUNT {
            return Err(LegacyHeightMapError::InvalidSectionY(section.y));
        }
        if sections[section_y].is_some() {
            return Err(LegacyHeightMapError::DuplicateSection(section.y));
        }
        if section.blocks.len() != SECTION_BLOCK_COUNT
            || section.data.len() != NIBBLE_BYTES
            || section
                .add
                .as_ref()
                .is_some_and(|array| array.len() != NIBBLE_BYTES)
        {
            return Err(LegacyHeightMapError::InvalidBlockArrayLength(section.y));
        }
        sections[section_y] = Some(section);
    }
    Ok(sections)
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
