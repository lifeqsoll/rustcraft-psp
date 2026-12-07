use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, DirtyLightScheduler,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

fn ready(chunks: &mut ChunkStore, handle: ChunkHandle) {
    chunks.begin_chunk_load(handle).unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
}

#[test]
fn scheduler_prefers_larger_dirty_neighborhoods_and_rotates_ties() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(3, 16, 16 * 8192, 3)).unwrap();
    let first = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let second = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let third = chunks.request_chunk(ChunkPos::new(2, 0)).unwrap();
    ready(&mut chunks, second);
    ready(&mut chunks, third);
    chunks.clear_dirty_light_sections(second, u16::MAX).unwrap();
    chunks.clear_dirty_light_sections(third, u16::MAX).unwrap();
    for (x, handle) in [(0, first), (16, second), (32, third)] {
        chunks
            .set_block(BlockPos::new(x, 0, 0), BlockState::from_raw(1))
            .unwrap();
        assert_ne!(chunks.dirty_light_sections(handle).unwrap(), 0);
    }

    let handles = [first, second, third];
    let mut scheduler = DirtyLightScheduler::new();
    assert_eq!(
        scheduler.next_ready_dirty_chunk(&chunks, &handles),
        Some((second, 1))
    );
    assert_eq!(
        scheduler.next_ready_dirty_chunk(&chunks, &handles),
        Some((third, 1))
    );
    assert_eq!(
        scheduler.next_ready_dirty_chunk(&chunks, &handles),
        Some((second, 1))
    );

    chunks.clear_dirty_light_sections(second, u16::MAX).unwrap();
    assert_eq!(
        scheduler.next_ready_dirty_chunk(&chunks, &handles),
        Some((third, 1))
    );
}

#[test]
fn scheduler_covers_full_five_by_five_dirty_window_in_four_rebuild_groups() {
    const RADIUS: i32 = 2;
    const SIDE: usize = (RADIUS as usize) * 2 + 1;
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
        SIDE * SIDE,
        SIDE * SIDE * 16,
        SIDE * SIDE * 16 * 8192,
        SIDE * SIDE,
    ))
    .unwrap();
    let mut handles = Vec::new();
    for z in -RADIUS..=RADIUS {
        for x in -RADIUS..=RADIUS {
            let handle = chunks.request_chunk(ChunkPos::new(x, z)).unwrap();
            ready(&mut chunks, handle);
            handles.push(handle);
        }
    }

    let mut scheduler = DirtyLightScheduler::new();
    let mut rebuild_groups = 0;
    while let Some((center_handle, dirty_sections)) =
        scheduler.next_ready_dirty_chunk(&chunks, &handles)
    {
        assert_ne!(dirty_sections, 0);
        let center = chunks.position(center_handle).unwrap();
        for &handle in &handles {
            let position = chunks.position(handle).unwrap();
            if position.x.abs_diff(center.x) <= 1 && position.z.abs_diff(center.z) <= 1 {
                let dirty = chunks.dirty_light_sections(handle).unwrap();
                if dirty != 0 {
                    chunks.clear_dirty_light_sections(handle, dirty).unwrap();
                }
            }
        }
        rebuild_groups += 1;
    }

    assert_eq!(rebuild_groups, 4);
    assert!(
        handles
            .iter()
            .all(|&handle| chunks.dirty_light_sections(handle) == Ok(0))
    );
}

#[test]
fn dirty_neighbor_rebuild_detection_only_includes_three_by_three_groups() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(3, 48, 3 * 16 * 8192, 3)).unwrap();
    let target = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let neighbor = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let outside = chunks.request_chunk(ChunkPos::new(2, 0)).unwrap();
    for handle in [target, neighbor, outside] {
        ready(&mut chunks, handle);
        chunks.clear_dirty_light_sections(handle, u16::MAX).unwrap();
    }

    // A block edit in the adjacent chunk marks its edge neighborhood dirty.
    chunks
        .set_block(BlockPos::new(16, 0, 0), BlockState::from_raw(1))
        .unwrap();
    chunks.clear_dirty_light_sections(target, u16::MAX).unwrap();
    chunks
        .clear_dirty_light_sections(outside, u16::MAX)
        .unwrap();

    assert!(DirtyLightScheduler::has_ready_dirty_rebuild_covering(
        &chunks,
        &[target, neighbor, outside],
        target
    ));

    chunks.clear_dirty_light_sections(target, u16::MAX).unwrap();
    chunks
        .clear_dirty_light_sections(neighbor, u16::MAX)
        .unwrap();
    chunks
        .clear_dirty_light_sections(outside, u16::MAX)
        .unwrap();
    // The distant dirty candidate is outside the target's 3×3 rebuild set.
    chunks
        .set_block(BlockPos::new(32, 0, 0), BlockState::from_raw(1))
        .unwrap();
    chunks.clear_dirty_light_sections(target, u16::MAX).unwrap();
    chunks
        .clear_dirty_light_sections(neighbor, u16::MAX)
        .unwrap();
    assert!(!DirtyLightScheduler::has_ready_dirty_rebuild_covering(
        &chunks,
        &[target, neighbor, outside],
        target
    ));
}

#[test]
fn targeted_scheduler_leaves_unrelated_dirty_groups_for_later_frames() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(3, 48, 3 * 16 * 8192, 3)).unwrap();
    let mut handles = Vec::new();
    for position in [
        ChunkPos::new(0, 0),
        ChunkPos::new(1, 0),
        ChunkPos::new(0, 2),
    ] {
        let handle = chunks.request_chunk(position).unwrap();
        ready(&mut chunks, handle);
        handles.push(handle);
    }

    let target = handles[0];
    let target_position = chunks.position(target).unwrap();
    let mut scheduler = DirtyLightScheduler::new();
    let mut rebuild_groups = 0;
    while let Some((center_handle, dirty_sections)) =
        scheduler.next_ready_dirty_chunk_for_target(&chunks, &handles, target_position)
    {
        assert_ne!(dirty_sections, 0);
        let center = chunks.position(center_handle).unwrap();
        assert!(center.x.abs_diff(target_position.x) <= 1);
        assert!(center.z.abs_diff(target_position.z) <= 1);
        for &handle in &handles {
            let position = chunks.position(handle).unwrap();
            if position.x.abs_diff(center.x) <= 1 && position.z.abs_diff(center.z) <= 1 {
                let dirty = chunks.dirty_light_sections(handle).unwrap();
                if dirty != 0 {
                    chunks.clear_dirty_light_sections(handle, dirty).unwrap();
                }
            }
        }
        rebuild_groups += 1;
    }

    assert_eq!(rebuild_groups, 1);
    assert!(!DirtyLightScheduler::has_ready_dirty_rebuild_covering(
        &chunks, &handles, target
    ));
    assert_ne!(chunks.dirty_light_sections(handles[2]).unwrap(), 0);
}
