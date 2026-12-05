use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES, LightChannel,
};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::{ResidentBlockLightRebuild, rebuild_resident_chunks_block_light};

fn ready(chunks: &mut ChunkStore, handle: ChunkHandle) {
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
}

fn nibble(bytes: &[u8], index: usize) -> u8 {
    let value = bytes[index / 2];
    if index & 1 == 0 {
        value & 0x0f
    } else {
        value >> 4
    }
}

#[test]
fn resident_adapter_rebuilds_loaded_neighbor_chunks_and_preserves_sky() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(2, 32, 32 * 8192, 2).with_light_budget(32, 128 * 1024),
    )
    .unwrap();
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    for handle in [west, east] {
        chunks.begin_chunk_load(handle).unwrap();
        let zero = vec![0; LIGHT_NIBBLE_BYTES];
        let sky = vec![0xff; LIGHT_NIBBLE_BYTES];
        chunks
            .replace_section_lights(handle, 1, &zero, &sky)
            .unwrap();
    }
    chunks
        .load_block(west, BlockPos::new(15, 20, 8), BlockState::from_raw(50))
        .unwrap();
    ready(&mut chunks, west);
    ready(&mut chunks, east);

    let rebuilt = rebuild_resident_chunks_block_light(&chunks, &[west, east]).unwrap();
    assert_eq!(rebuilt.len(), 2);
    assert_eq!((rebuilt[0].handle, rebuilt[1].handle), (west, east));
    assert_eq!(rebuilt[0].sections.len(), 16);
    assert_eq!(rebuilt[1].sections.len(), 16);

    let west_source = 4 * 256 + 8 * 16 + 15;
    let east_neighbor = 4 * 256 + 8 * 16;
    assert_eq!(nibble(&rebuilt[0].sections[1].block_light, west_source), 14);
    assert_eq!(
        nibble(&rebuilt[1].sections[1].block_light, east_neighbor),
        13
    );
    assert_eq!(
        rebuilt[0].sections[1].sky_light,
        vec![0xff; LIGHT_NIBBLE_BYTES]
    );
    assert_eq!(
        rebuilt[1].sections[1].sky_light,
        vec![0xff; LIGHT_NIBBLE_BYTES]
    );
    assert_eq!(
        chunks.section_light(east, 1, LightChannel::Block, east_neighbor),
        Ok(0),
        "adapter returns the full neighborhood result without mutating the store"
    );
}

#[test]
fn cooperative_resident_rebuild_does_not_publish_partial_light() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(2, 32, 32 * 8192, 2).with_light_budget(32, 128 * 1024),
    )
    .unwrap();
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    for handle in [west, east] {
        chunks.begin_chunk_load(handle).unwrap();
        let zero = vec![0; LIGHT_NIBBLE_BYTES];
        let sky = vec![0xff; LIGHT_NIBBLE_BYTES];
        chunks
            .replace_section_lights(handle, 1, &zero, &sky)
            .unwrap();
    }
    chunks
        .load_block(west, BlockPos::new(15, 20, 8), BlockState::from_raw(50))
        .unwrap();
    ready(&mut chunks, west);
    ready(&mut chunks, east);
    let west_dirty_before = chunks.dirty_light_sections(west).unwrap();
    let east_dirty_before = chunks.dirty_light_sections(east).unwrap();

    let mut rebuild = ResidentBlockLightRebuild::new(&chunks, &[west, east]).unwrap();
    let first = rebuild.step(&chunks, 16_384).unwrap();
    assert!(!first.complete);
    assert!(first.processed_operations <= 16_384);
    assert_eq!(
        chunks.section_light(east, 1, LightChannel::Block, 4 * 256 + 8 * 16),
        Ok(0),
        "partial work remains isolated in the job workspace"
    );
    assert_eq!(chunks.dirty_light_sections(west), Ok(west_dirty_before));
    assert_eq!(chunks.dirty_light_sections(east), Ok(east_dirty_before));

    while !rebuild.is_complete() {
        let progress = rebuild.step(&chunks, 16_384).unwrap();
        assert!(progress.processed_operations <= 16_384);
    }
    let rebuilt = rebuild.finish().unwrap();
    assert_eq!(rebuilt.len(), 2);
    let east_neighbor = 4 * 256 + 8 * 16;
    assert_eq!(
        nibble(&rebuilt[1].sections[1].block_light, east_neighbor),
        13
    );
    assert_eq!(
        rebuilt[0].sections[1].sky_light,
        vec![0xff; LIGHT_NIBBLE_BYTES]
    );
    assert_eq!(
        rebuilt[1].sections[1].sky_light,
        vec![0xff; LIGHT_NIBBLE_BYTES]
    );
    assert_eq!(
        chunks.section_light(east, 1, LightChannel::Block, east_neighbor),
        Ok(0),
        "the owner still decides when to atomically publish completed output"
    );
}

#[test]
fn cooperative_resident_rebuild_rejects_a_changed_source_snapshot() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 1).with_light_budget(16, 64 * 1024),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    ready(&mut chunks, handle);

    let mut rebuild = ResidentBlockLightRebuild::new(&chunks, &[handle]).unwrap();
    rebuild.step(&chunks, 8).unwrap();
    chunks
        .set_block(BlockPos::new(2, 20, 2), BlockState::from_raw(1))
        .unwrap();

    assert_eq!(
        rebuild.step(&chunks, 8),
        Err(rustcraft_save_anvil::ResidentBlockLightError::SourceChanged)
    );
}
