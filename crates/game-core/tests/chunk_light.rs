use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::{ChunkMesh, mesh_sections_affected_by_light_changes};
use rustcraft_core::chunks::{
    ChangedLightSections, ChunkError, ChunkLifecycle, ChunkStore, ChunkStoreConfig,
    LIGHT_NIBBLE_BYTES, LightChannel, LightSectionUpdate, block_edit_may_change_block_light,
    can_skip_block_light_rebuild_for_edit,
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
fn world_position_light_lookup_reads_a_packed_channel_and_treats_missing_light_as_zero() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES);
    let handle = chunks.request_chunk(ChunkPos::new(-1, 0)).unwrap();
    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut block_light, 2 * 256 + 3 * 16 + 4, 11);
    chunks
        .replace_section_lights(handle, 3, &block_light, &sky_light)
        .unwrap();

    assert_eq!(
        chunks.light_at(BlockPos::new(-12, 50, 3), LightChannel::Block),
        Ok(11)
    );
    assert_eq!(
        chunks.light_at(BlockPos::new(-11, 50, 3), LightChannel::Block),
        Ok(0)
    );
    assert_eq!(
        chunks.light_at(BlockPos::new(16, 50, 3), LightChannel::Block),
        Err(ChunkError::ChunkNotResident)
    );
}

#[test]
fn packed_world_light_lookup_reads_both_java_channels_in_one_value() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES * 2);
    let handle = chunks.request_chunk(ChunkPos::new(-1, 0)).unwrap();
    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    let index = 2 * 256 + 3 * 16 + 4;
    set_nibble(&mut block_light, index, 11);
    set_nibble(&mut sky_light, index, 13);
    chunks
        .replace_section_lights(handle, 3, &block_light, &sky_light)
        .unwrap();

    assert_eq!(
        chunks.packed_light_at(BlockPos::new(-12, 50, 3)),
        Ok((13 << 20) | (11 << 4))
    );
    assert_eq!(
        chunks.packed_light_at(BlockPos::new(16, 50, 3)),
        Err(ChunkError::ChunkNotResident)
    );
}

#[test]
fn block_light_rebuild_is_needed_only_when_an_edit_can_affect_existing_or_emitted_light() {
    assert!(!block_edit_may_change_block_light(0, 0, false));
    assert!(block_edit_may_change_block_light(0, 14, false));
    assert!(block_edit_may_change_block_light(14, 0, false));
    assert!(block_edit_may_change_block_light(0, 0, true));
}

#[test]
fn unlit_edit_fast_path_keeps_initial_and_failed_light_work_pending() {
    assert!(!can_skip_block_light_rebuild_for_edit(
        false, false, false, false
    ));
    assert!(!can_skip_block_light_rebuild_for_edit(
        true, true, false, false
    ));
    assert!(!can_skip_block_light_rebuild_for_edit(
        true, false, true, false
    ));
    assert!(!can_skip_block_light_rebuild_for_edit(
        true, false, false, true
    ));
    assert!(can_skip_block_light_rebuild_for_edit(
        true, false, false, false
    ));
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
fn batched_light_replacement_is_atomic_when_combined_payload_exceeds_budget() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    let mut original = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut original, 0, 1);
    chunks
        .replace_section_lights(handle, 0, &original, &zero)
        .unwrap();
    let revision_before = chunks.light_revision(handle).unwrap();

    let mut replacement = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut replacement, 1, 2);
    let mut another_section = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut another_section, 3, 3);
    let updates = [
        LightSectionUpdate::new(handle, 0, &replacement, &zero),
        LightSectionUpdate::new(handle, 1, &another_section, &zero),
    ];

    assert_eq!(
        chunks.replace_section_lights_many(&updates),
        Err(ChunkError::LightBudgetExceeded)
    );
    assert_eq!(chunks.light_section_count(), 1);
    assert_eq!(chunks.light_bytes(), LIGHT_NIBBLE_BYTES);
    assert_eq!(chunks.light_revision(handle), Ok(revision_before));
    assert_eq!(
        chunks.section_light(handle, 0, LightChannel::Block, 0),
        Ok(1)
    );
    assert_eq!(
        chunks.section_light(handle, 0, LightChannel::Block, 1),
        Ok(0)
    );
    assert_eq!(
        chunks.section_light(handle, 1, LightChannel::Block, 3),
        Ok(0)
    );
}

#[test]
fn batched_light_replacement_advances_each_changed_chunk_once() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES * 4);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    let mut first = vec![0; LIGHT_NIBBLE_BYTES];
    let mut second = vec![0; LIGHT_NIBBLE_BYTES];
    let mut neighbor = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut first, 0, 4);
    set_nibble(&mut second, 1, 5);
    set_nibble(&mut neighbor, 2, 6);
    let updates = [
        LightSectionUpdate::new(west, 0, &first, &zero),
        LightSectionUpdate::new(west, 1, &second, &zero),
        LightSectionUpdate::new(east, 0, &neighbor, &zero),
    ];

    chunks.replace_section_lights_many(&updates).unwrap();
    assert_eq!(chunks.light_revision(west), Ok(1));
    assert_eq!(chunks.light_revision(east), Ok(1));
    assert_eq!(chunks.light_section_count(), 3);
    assert_eq!(chunks.light_bytes(), LIGHT_NIBBLE_BYTES * 3);
}

#[test]
fn batched_light_replacement_reports_only_changed_section_masks() {
    let mut chunks = store(8, LIGHT_NIBBLE_BYTES * 8);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    let mut west_ground = vec![0; LIGHT_NIBBLE_BYTES];
    let mut west_upper = vec![0; LIGHT_NIBBLE_BYTES];
    let mut east_mid = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut west_ground, 1, 4);
    set_nibble(&mut west_upper, 7, 9);
    set_nibble(&mut east_mid, 11, 3);
    let updates = [
        LightSectionUpdate::new(west, 0, &west_ground, &zero),
        LightSectionUpdate::new(west, 1, &zero, &zero),
        LightSectionUpdate::new(west, 3, &zero, &west_upper),
        LightSectionUpdate::new(east, 5, &east_mid, &zero),
    ];
    let mut changed = [None; 2];

    let count = chunks
        .replace_section_lights_many_with_changes(&updates, &mut changed)
        .unwrap();

    assert_eq!(count, 2);
    assert_eq!(
        changed,
        [
            Some(ChangedLightSections {
                chunk: west,
                section_mask: (1 << 0) | (1 << 3),
            }),
            Some(ChangedLightSections {
                chunk: east,
                section_mask: 1 << 5,
            }),
        ]
    );

    assert_eq!(
        chunks
            .replace_section_lights_many_with_changes(&updates, &mut changed)
            .unwrap(),
        0
    );
    assert_eq!(changed, [None; 2]);
}

#[test]
fn changed_section_output_capacity_is_checked_before_light_batch_commit() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES * 4);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    let mut west_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut east_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut west_light, 1, 4);
    set_nibble(&mut east_light, 1, 5);
    let updates = [
        LightSectionUpdate::new(west, 0, &west_light, &zero),
        LightSectionUpdate::new(east, 0, &east_light, &zero),
    ];
    let west_revision = chunks.light_revision(west).unwrap();
    let east_revision = chunks.light_revision(east).unwrap();
    let mut changed = [None; 1];

    assert_eq!(
        chunks.replace_section_lights_many_with_changes(&updates, &mut changed),
        Err(ChunkError::ChangedLightOutputTooSmall)
    );

    assert_eq!(chunks.light_revision(west), Ok(west_revision));
    assert_eq!(chunks.light_revision(east), Ok(east_revision));
    assert_eq!(chunks.light_section_count(), 0);
    assert_eq!(chunks.light_bytes(), 0);
}

#[test]
fn changed_light_section_mask_expands_only_to_vertical_mesh_neighbors() {
    assert_eq!(
        mesh_sections_affected_by_light_changes((1 << 0) | (1 << 7) | (1 << 15)),
        (1 << 0) | (1 << 1) | (1 << 6) | (1 << 7) | (1 << 8) | (1 << 14) | (1 << 15)
    );
    assert_eq!(mesh_sections_affected_by_light_changes(0), 0);
}

#[test]
fn runtime_light_replacement_marks_chunks_dirty_until_a_saved_commit() {
    let mut chunks = store(4, LIGHT_NIBBLE_BYTES * 4);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    make_ready(&mut chunks, handle);
    assert_eq!(chunks.is_dirty(handle), Ok(false));

    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut block_light, 13, 12);
    chunks
        .replace_section_lights_many(&[LightSectionUpdate::new(
            handle,
            0,
            &block_light,
            &sky_light,
        )])
        .unwrap();

    assert_eq!(chunks.is_dirty(handle), Ok(true));
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    chunks.mark_saved_after_commit(handle).unwrap();
    assert_eq!(chunks.is_dirty(handle), Ok(false));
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
    assert_eq!(chunks.dirty_light_sections(east), Ok((1 << 0) | (1 << 1)));
    chunks.clear_dirty_light_sections(source, 1 << 0).unwrap();
    assert_eq!(chunks.dirty_light_sections(source), Ok(1 << 1));
}

#[test]
fn corner_edit_dirties_loaded_diagonal_chunk_when_light_can_reach_it() {
    let mut chunks = store(4, 0);
    let source = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let south = chunks.request_chunk(ChunkPos::new(0, 1)).unwrap();
    let southeast = chunks.request_chunk(ChunkPos::new(1, 1)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 16, 15), BlockState::from_raw(1))
        .unwrap();

    assert_eq!(chunks.dirty_light_sections(source), Ok((1 << 0) | (1 << 1)));
    assert_eq!(chunks.dirty_light_sections(east), Ok((1 << 0) | (1 << 1)));
    assert_eq!(chunks.dirty_light_sections(south), Ok((1 << 0) | (1 << 1)));
    assert_eq!(
        chunks.dirty_light_sections(southeast),
        Ok((1 << 0) | (1 << 1))
    );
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
