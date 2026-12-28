//! Save metadata assembly for freshly generated, unpopulated legacy terrain.

use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;

use crate::{
    ChunkNbtBuildError, LegacyBlockLightChunk, LegacyBlockLightError, LegacyChunkBlockArrays,
    LegacyChunkNbtMetadata, LegacySectionLightArrays, LegacySkylightChunk, LegacySkylightError,
    NamedTag, NbtLimits, build_legacy_chunk_nbt, rebuild_legacy_block_light_chunks,
    rebuild_legacy_height_map, rebuild_legacy_skylight_chunks,
};

const MAX_GENERATED_CHUNKS: usize = 9;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

/// Block and biome arrays for one untouched base-terrain chunk.
///
/// The biome array is the original block-resolution 16×16 map. This input is
/// intended for a new terrain pass before block edits, population, entities,
/// tile entities, or scheduled block updates have been added.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LegacyGeneratedChunkData {
    pub blocks: LegacyChunkBlockArrays,
    pub biomes: Vec<u8>,
}

/// Invalid generated terrain data or a failure assembling its Anvil NBT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GeneratedChunkNbtError {
    EmptyWindow,
    TooManyChunks,
    DuplicateChunkPosition(ChunkPos),
    InvalidBiomes(ChunkPos),
    AllocationFailed,
    BlockLight(LegacyBlockLightError),
    Skylight(LegacySkylightError),
    HeightMap(crate::LegacyHeightMapError),
    ChunkNbt(ChunkNbtBuildError),
}

/// Build vanilla-schema NBT for up to nine freshly generated terrain chunks.
///
/// Height maps and block/sky light arrays are calculated from the supplied
/// block arrays and version-specific opacity registry. `last_update` is the
/// caller's current world time. The chunks are marked `TerrainPopulated=0`;
/// the current world generator supplies only base terrain. Entity, tile entity,
/// and scheduled-tick collections are empty/absent because this function only
/// accepts untouched base terrain. For correct light across a window edge,
/// include each loaded neighbor that can affect the saved window.
pub fn build_legacy_generated_chunk_nbt(
    chunks: Vec<LegacyGeneratedChunkData>,
    last_update: i64,
    opacity_by_block_id: &[u8; 4096],
    limits: NbtLimits,
) -> Result<Vec<NamedTag>, GeneratedChunkNbtError> {
    if chunks.is_empty() {
        return Err(GeneratedChunkNbtError::EmptyWindow);
    }
    if chunks.len() > MAX_GENERATED_CHUNKS {
        return Err(GeneratedChunkNbtError::TooManyChunks);
    }

    for (index, chunk) in chunks.iter().enumerate() {
        let position = chunk.blocks.position;
        if chunks[..index]
            .iter()
            .any(|previous| previous.blocks.position == position)
        {
            return Err(GeneratedChunkNbtError::DuplicateChunkPosition(position));
        }
        if chunk.biomes.len() != 256 {
            return Err(GeneratedChunkNbtError::InvalidBiomes(position));
        }
    }

    let mut lighting = Vec::new();
    lighting
        .try_reserve_exact(chunks.len())
        .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
    for chunk in &chunks {
        let mut sections = Vec::new();
        sections
            .try_reserve_exact(chunk.blocks.sections.len())
            .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
        for block_section in &chunk.blocks.sections {
            sections.push(LegacySectionLightArrays {
                y: block_section.y,
                block_light: zeroed_bytes(NIBBLE_BYTES)?,
                sky_light: zeroed_bytes(NIBBLE_BYTES)?,
            });
        }
        lighting.push(sections);
    }

    // Lava in carved terrain can illuminate a neighboring chunk before population.
    let mut block_window = Vec::new();
    block_window
        .try_reserve_exact(chunks.len())
        .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
    for (chunk, sections) in chunks.iter().zip(&mut lighting) {
        block_window.push(LegacyBlockLightChunk::new(&chunk.blocks, sections));
    }
    rebuild_legacy_block_light_chunks(&mut block_window)
        .map_err(GeneratedChunkNbtError::BlockLight)?;
    drop(block_window);

    let mut skylight_window = Vec::new();
    skylight_window
        .try_reserve_exact(chunks.len())
        .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
    for (chunk, sections) in chunks.iter().zip(&mut lighting) {
        skylight_window.push(LegacySkylightChunk::new(&chunk.blocks, sections));
    }
    rebuild_legacy_skylight_chunks(&mut skylight_window, opacity_by_block_id)
        .map_err(GeneratedChunkNbtError::Skylight)?;
    drop(skylight_window);

    let mut documents = Vec::new();
    documents
        .try_reserve_exact(chunks.len())
        .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
    for (chunk, sections) in chunks.into_iter().zip(lighting) {
        let height_map = rebuild_legacy_height_map(&chunk.blocks, opacity_by_block_id)
            .map_err(GeneratedChunkNbtError::HeightMap)?;
        let mut height_map_vec = Vec::new();
        height_map_vec
            .try_reserve_exact(height_map.len())
            .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
        height_map_vec.extend_from_slice(&height_map);

        let metadata = LegacyChunkNbtMetadata {
            last_update,
            terrain_populated: false,
            height_map: height_map_vec,
            biomes: chunk.biomes,
            entities: Vec::new(),
            tile_entities: Vec::new(),
            pending_ticks: None,
        };
        documents.push(
            build_legacy_chunk_nbt(chunk.blocks, sections, metadata, limits)
                .map_err(GeneratedChunkNbtError::ChunkNbt)?,
        );
    }
    Ok(documents)
}

fn zeroed_bytes(length: usize) -> Result<Vec<u8>, GeneratedChunkNbtError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| GeneratedChunkNbtError::AllocationFailed)?;
    bytes.resize(length, 0);
    Ok(bytes)
}
