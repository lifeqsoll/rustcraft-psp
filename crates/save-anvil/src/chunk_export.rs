//! Bounded export of resident block states to legacy Anvil section arrays.

use alloc::vec::Vec;
use rustcraft_core::chunks::{
    BlockQuery, ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore, SECTION_BLOCK_COUNT,
    SECTIONS_PER_CHUNK,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

use crate::LegacySectionLightArrays;

const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

/// One non-empty legacy section's block ID and metadata arrays.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacySectionBlockArrays {
    pub y: u8,
    /// Low eight bits of each legacy block ID, in `(y * 16 + z) * 16 + x` order.
    pub blocks: Vec<u8>,
    /// Four-bit metadata; even indices occupy the low nibble.
    pub data: Vec<u8>,
    /// Optional high four ID bits; absent when every ID fits in one byte.
    pub add: Option<Vec<u8>>,
}

/// Block-only export for one resident chunk, ordered by ascending section Y.
///
/// This is not a complete chunk save: lighting, biomes, height maps, entities,
/// tile entities, scheduled ticks, and unknown legacy NBT fields are not
/// represented here and must be preserved or produced by a higher-level codec.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyChunkBlockArrays {
    pub position: ChunkPos,
    pub sections: Vec<LegacySectionBlockArrays>,
}

/// Failure while extracting block arrays from a resident chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkExportError {
    Chunk(ChunkError),
    ChunkNotReady,
    UnexpectedBlockQuery(BlockQuery),
    ChunkPositionMismatch,
    AllocationFailed,
}

impl From<ChunkError> for ChunkExportError {
    fn from(error: ChunkError) -> Self {
        Self::Chunk(error)
    }
}

/// Export `Blocks`, `Data`, and optional `Add` arrays from a world-ready chunk.
///
/// The source store is borrowed immutably. Exporting never changes the chunk's
/// contents, lifecycle, revision, or dirty state. All-air sections are omitted.
pub fn export_chunk_block_arrays(
    chunks: &ChunkStore,
    handle: ChunkHandle,
) -> Result<LegacyChunkBlockArrays, ChunkExportError> {
    if chunks.lifecycle(handle)? != ChunkLifecycle::Ready {
        return Err(ChunkExportError::ChunkNotReady);
    }
    let position = chunks.position(handle)?;
    let origin = position
        .block_origin()
        .map_err(|_| ChunkExportError::Chunk(ChunkError::ChunkCoordinateOutOfRange))?;

    let mut sections = Vec::new();
    sections
        .try_reserve_exact(SECTIONS_PER_CHUNK)
        .map_err(|_| ChunkExportError::AllocationFailed)?;

    for section_y in 0..SECTIONS_PER_CHUNK {
        let mut blocks = zeroed_bytes(SECTION_BLOCK_COUNT)?;
        let mut data = zeroed_bytes(NIBBLE_BYTES)?;
        let mut add: Option<Vec<u8>> = None;
        let mut non_air = false;
        let section_base_y = (section_y * 16) as i32;

        for (index, block_id) in blocks.iter_mut().enumerate() {
            let local_x = (index % 16) as i32;
            let local_z = ((index / 16) % 16) as i32;
            let local_y = (index / 256) as i32;
            let block_position = BlockPos::new(
                origin.x + local_x,
                section_base_y + local_y,
                origin.z + local_z,
            );
            let query = chunks.resident_block(handle, block_position)?;
            let BlockQuery::Loaded(state) = query else {
                return Err(ChunkExportError::UnexpectedBlockQuery(query));
            };
            let raw = state.raw();
            if raw == 0 {
                continue;
            }
            non_air = true;
            let legacy_id = raw & 0x0fff;
            *block_id = legacy_id as u8;
            set_nibble(&mut data, index, (raw >> 12) as u8);

            let high_id = (legacy_id >> 8) as u8;
            if high_id != 0 {
                match add.as_mut() {
                    Some(add_bytes) => set_nibble(add_bytes, index, high_id),
                    None => {
                        let mut add_bytes = zeroed_bytes(NIBBLE_BYTES)?;
                        set_nibble(&mut add_bytes, index, high_id);
                        add = Some(add_bytes);
                    }
                }
            }
        }

        if non_air {
            sections.push(LegacySectionBlockArrays {
                y: section_y as u8,
                blocks,
                data,
                add,
            });
        }
    }

    Ok(LegacyChunkBlockArrays { position, sections })
}

/// Export the current BlockLight/SkyLight arrays needed by a complete chunk save.
///
/// Every section with blocks is paired with its light arrays. Nonzero light-only
/// sections are retained so propagated light in air survives an Anvil write.
pub fn export_chunk_light_arrays(
    chunks: &ChunkStore,
    handle: ChunkHandle,
    blocks: &LegacyChunkBlockArrays,
) -> Result<Vec<LegacySectionLightArrays>, ChunkExportError> {
    if chunks.lifecycle(handle)? != ChunkLifecycle::Ready {
        return Err(ChunkExportError::ChunkNotReady);
    }
    if chunks.position(handle)? != blocks.position {
        return Err(ChunkExportError::ChunkPositionMismatch);
    }

    let mut block_sections = [false; SECTIONS_PER_CHUNK];
    for section in &blocks.sections {
        let Some(present) = block_sections.get_mut(usize::from(section.y)) else {
            return Err(ChunkExportError::Chunk(ChunkError::InvalidSectionY));
        };
        *present = true;
    }

    let mut sections = Vec::new();
    sections
        .try_reserve_exact(SECTIONS_PER_CHUNK)
        .map_err(|_| ChunkExportError::AllocationFailed)?;
    for (section_y, &has_blocks) in block_sections.iter().enumerate() {
        let y = section_y as u8;
        let has_light = chunks.section_has_light_storage(handle, y)?;
        if !has_blocks && !has_light {
            continue;
        }

        let mut block_light = zeroed_bytes(NIBBLE_BYTES)?;
        let mut sky_light = zeroed_bytes(NIBBLE_BYTES)?;
        chunks.copy_section_lights(handle, y, &mut block_light, &mut sky_light)?;
        sections.push(LegacySectionLightArrays {
            y,
            block_light,
            sky_light,
        });
    }
    Ok(sections)
}

fn zeroed_bytes(length: usize) -> Result<Vec<u8>, ChunkExportError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| ChunkExportError::AllocationFailed)?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
    let slot = &mut bytes[index / 2];
    if index & 1 == 0 {
        *slot = (*slot & 0xf0) | (value & 0x0f);
    } else {
        *slot = (*slot & 0x0f) | ((value & 0x0f) << 4);
    }
}
