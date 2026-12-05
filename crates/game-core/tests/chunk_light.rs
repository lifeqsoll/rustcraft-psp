use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{
    ChunkError, ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES, LightChannel,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

fn store(light_sections: usize, light_bytes: usize) -> ChunkStore {
    ChunkStore::new(
        ChunkStoreConfig::new(4, 64, 64 * 8192, 4).with_light_budget(light_sections, light_bytes),
    )
    .unwrap()
}

fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
    let byte = &mut bytes[index / 2];
    if index & 1 == 0 {
        *byte = (*byte & 0xf0) | value;
    } else {
        *byte = (*byte & 0x0f) | (value << 4);
    }
}

fn make_ready(chunks: &mut ChunkStore, handle: rustcraft_core::chunks::ChunkHandle) {
    chunks.begin_chunk_load(handle).unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Lighting)
        .unwrap();
    assert_eq!(chunks.dirty_light_sections(handle), Ok(u16::MAX));
    chunks.clear_dirty_light_sections(handle, u16::MAX).unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::MeshPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Ready)
        .unwrap();
}

#[test]
fn light_sections_round_trip_packed_channels_and_release_uniform_data() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let sky_light = vec![0xff; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut block_light, 0, 9);
    set_nibble(&mut block_light, 7, 6);

    chunks
        .replace_section_lights(handle, 3, &block_light, &sky_light)
        .unwrap();
    assert_eq!(chunks.light_section_count(), 1);
    assert_eq!(chunks.light_bytes(), LIGHT_NIBBLE_BYTES);
    assert_eq!(chunks.light_revision(handle), Ok(1));

    let mut copied_block = vec![0; LIGHT_NIBBLE_BYTES];
    let mut copied_sky = vec![0; LIGHT_NIBBLE_BYTES];
    chunks
        .copy_section_lights(handle, 3, &mut copied_block, &mut copied_sky)
        .unwrap();
    assert_eq!(copied_block, block_light);
    assert_eq!(copied_sky, sky_light);

    chunks
        .replace_section_lights(
            handle,
            3,
            &vec![0; LIGHT_NIBBLE_BYTES],
            &vec![0; LIGHT_NIBBLE_BYTES],
        )
        .unwrap();
    assert_eq!(chunks.light_section_count(), 0);
    assert_eq!(chunks.light_bytes(), 0);
    assert_eq!(chunks.light_revision(handle), Ok(2));
}

#[test]
fn light_budget_failure_preserves_previous_section_and_does_not_allocate_target() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let mut dense = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut dense, 4, 12);
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    chunks
        .replace_section_lights(handle, 0, &dense, &zero)
        .unwrap();

    let mut second_dense = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut second_dense, 9, 5);
    assert_eq!(
        chunks.replace_section_lights(handle, 1, &second_dense, &zero),
        Err(ChunkError::LightBudgetExceeded)
    );
    assert_eq!(chunks.light_section_count(), 1);
    assert_eq!(chunks.light_bytes(), LIGHT_NIBBLE_BYTES);
    assert_eq!(
        chunks.section_light(handle, 0, LightChannel::Block, 4),
        Ok(12)
    );
    assert_eq!(
        chunks.section_light(handle, 1, LightChannel::Block, 9),
        Ok(0)
    );
}

#[test]
fn light_section_capacity_is_bounded_even_for_uniform_channels() {
    let mut chunks = store(1, 0);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let uniform_sky = vec![0xff; LIGHT_NIBBLE_BYTES];
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    chunks
        .replace_section_lights(handle, 0, &zero, &uniform_sky)
        .unwrap();
    assert_eq!(chunks.light_bytes(), 0);
    assert_eq!(chunks.light_section_count(), 1);

    assert_eq!(
        chunks.replace_section_lights(handle, 1, &zero, &uniform_sky),
        Err(ChunkError::LightSectionCapacityFull)
    );
}

#[test]
fn block_edits_dirty_touched_vertical_and_loaded_horizontal_light_sections() {
    let mut chunks = store(4, 0);
    let source = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 16, 4), BlockState::from_raw(1))
        .unwrap();

    assert_eq!(chunks.dirty_light_sections(source), Ok((1 << 0) | (1 << 1)));
    assert_eq!(chunks.dirty_light_sections(east), Ok(1 << 1));
    chunks.clear_dirty_light_sections(source, 1 << 0).unwrap();
    assert_eq!(chunks.dirty_light_sections(source), Ok(1 << 1));
}

#[test]
fn light_revision_invalidates_neighbor_mesh_tokens_and_eviction_releases_budget() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    make_ready(&mut chunks, handle);
    make_ready(&mut chunks, east);
    let mesh = ChunkMesh::build(&chunks, handle, 0, 0).unwrap();
    let token_before = chunks.mesh_token(ChunkPos::new(0, 0)).unwrap();
    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut block_light, 3, 10);
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    chunks
        .replace_section_lights(handle, 0, &block_light, &zero)
        .unwrap();
    assert_ne!(
        token_before,
        chunks.mesh_token(ChunkPos::new(0, 0)).unwrap()
    );
    assert!(mesh.is_stale(&chunks));

    let mesh_after_source_light = ChunkMesh::build(&chunks, handle, 0, 0).unwrap();
    chunks
        .replace_section_lights(east, 0, &zero, &vec![0xff; LIGHT_NIBBLE_BYTES])
        .unwrap();
    assert!(mesh_after_source_light.is_stale(&chunks));

    chunks.evict_clean(handle).unwrap();
    chunks.evict_clean(east).unwrap();
    assert_eq!(chunks.light_section_count(), 0);
    assert_eq!(chunks.light_bytes(), 0);
}
