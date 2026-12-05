//! Runtime bridge from `ChunkStore` arrays to the verified 1.5.2 block-light pass.

use crate::{
    ChunkExportError, LegacyBlockLightChunk, LegacyBlockLightError, LegacyChunkBlockArrays,
    LegacySectionBlockArrays, LegacySectionLightArrays, export_chunk_block_arrays,
    rebuild_legacy_block_light_chunks,
};
use alloc::vec::Vec;
use rustcraft_core::chunks::{
    ChunkHandle, ChunkStore, LIGHT_NIBBLE_BYTES, SECTION_BLOCK_COUNT, SECTIONS_PER_CHUNK,
};

/// Failure while rebuilding light for one ready resident chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResidentBlockLightError {
    Export(ChunkExportError),
    Propagation(LegacyBlockLightError),
    AllocationFailed,
    InvalidSectionSet,
}

/// Rebuilt packed light arrays associated with one resident chunk handle.
pub struct ResidentChunkBlockLight {
    pub handle: ChunkHandle,
    pub sections: Vec<LegacySectionLightArrays>,
}

impl From<ChunkExportError> for ResidentBlockLightError {
    fn from(error: ChunkExportError) -> Self {
        Self::Export(error)
    }
}

/// Rebuilds BlockLight for a ready resident chunk without mutating its store.
///
/// The helper materializes all 16 legacy sections, including all-air sections,
/// so light can propagate vertically through sections with no stored blocks.
/// Existing SkyLight arrays are copied into the work data and remain unchanged.
/// Callers commit the returned arrays to `ChunkStore` only after this function
/// succeeds, then clear the corresponding dirty-light mask.
pub fn rebuild_resident_chunk_block_light(
    chunks: &ChunkStore,
    handle: ChunkHandle,
) -> Result<Vec<LegacySectionLightArrays>, ResidentBlockLightError> {
    let mut rebuilt = rebuild_resident_chunks_block_light(chunks, &[handle])?;
    rebuilt
        .pop()
        .map(|chunk| chunk.sections)
        .ok_or(ResidentBlockLightError::InvalidSectionSet)
}

/// Rebuilds BlockLight across up to a 3×3 window of ready resident chunks.
///
/// The caller supplies the complete loaded neighborhood it wants lighting to
/// cross. Missing/unready chunks are treated as boundaries. All results are
/// returned together and no `ChunkStore` light state is changed here.
pub fn rebuild_resident_chunks_block_light(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
) -> Result<Vec<ResidentChunkBlockLight>, ResidentBlockLightError> {
    if handles.len() > 9 {
        return Err(ResidentBlockLightError::Propagation(
            LegacyBlockLightError::TooManyChunks,
        ));
    }
    if handles.is_empty() {
        return Ok(Vec::new());
    }

    let mut block_arrays = Vec::<LegacyChunkBlockArrays>::new();
    block_arrays
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut lighting_arrays = Vec::<Vec<LegacySectionLightArrays>>::new();
    lighting_arrays
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;

    for &handle in handles {
        let exported = export_chunk_block_arrays(chunks, handle)?;
        block_arrays.push(materialize_all_sections(exported)?);
        lighting_arrays.push(export_lighting(chunks, handle)?);
    }

    let mut loaded = Vec::new();
    loaded
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    for (blocks, lighting) in block_arrays.iter().zip(lighting_arrays.iter_mut()) {
        loaded.push(LegacyBlockLightChunk::new(blocks, lighting));
    }
    rebuild_legacy_block_light_chunks(&mut loaded).map_err(ResidentBlockLightError::Propagation)?;
    drop(loaded);

    let mut rebuilt = Vec::new();
    rebuilt
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    for (index, &handle) in handles.iter().enumerate() {
        rebuilt.push(ResidentChunkBlockLight {
            handle,
            sections: core::mem::take(&mut lighting_arrays[index]),
        });
    }
    Ok(rebuilt)
}

fn materialize_all_sections(
    exported: LegacyChunkBlockArrays,
) -> Result<LegacyChunkBlockArrays, ResidentBlockLightError> {
    let mut source_sections = exported.sections.into_iter().peekable();
    let mut block_sections = Vec::new();
    block_sections
        .try_reserve_exact(SECTIONS_PER_CHUNK)
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    for section_y in 0..SECTIONS_PER_CHUNK {
        if source_sections
            .peek()
            .is_some_and(|section| usize::from(section.y) == section_y)
            && let Some(section) = source_sections.next()
        {
            block_sections.push(section);
        } else {
            block_sections.push(LegacySectionBlockArrays {
                y: section_y as u8,
                blocks: zeroed(SECTION_BLOCK_COUNT)?,
                data: zeroed(LIGHT_NIBBLE_BYTES)?,
                add: None,
            });
        }
    }
    if source_sections.next().is_some() {
        return Err(ResidentBlockLightError::InvalidSectionSet);
    }
    Ok(LegacyChunkBlockArrays {
        position: exported.position,
        sections: block_sections,
    })
}

fn export_lighting(
    chunks: &ChunkStore,
    handle: ChunkHandle,
) -> Result<Vec<LegacySectionLightArrays>, ResidentBlockLightError> {
    let mut lighting = Vec::new();
    lighting
        .try_reserve_exact(SECTIONS_PER_CHUNK)
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    for section_y in 0..SECTIONS_PER_CHUNK {
        let mut block_light = zeroed(LIGHT_NIBBLE_BYTES)?;
        let mut sky_light = zeroed(LIGHT_NIBBLE_BYTES)?;
        chunks
            .copy_section_lights(handle, section_y as u8, &mut block_light, &mut sky_light)
            .map_err(|error| ResidentBlockLightError::Export(ChunkExportError::Chunk(error)))?;
        lighting.push(LegacySectionLightArrays {
            y: section_y as u8,
            block_light,
            sky_light,
        });
    }
    Ok(lighting)
}

fn zeroed(length: usize) -> Result<Vec<u8>, ResidentBlockLightError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    bytes.resize(length, 0);
    Ok(bytes)
}
