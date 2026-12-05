use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES, LightChannel,
};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::rebuild_resident_chunks_block_light;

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
