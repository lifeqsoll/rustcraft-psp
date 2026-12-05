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
fn scheduler_visits_one_ready_dirty_chunk_per_call_in_round_robin_order() {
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
