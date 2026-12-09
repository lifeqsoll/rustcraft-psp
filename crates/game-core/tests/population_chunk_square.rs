use rustcraft_core::chunks::{
    ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome,
};
use rustcraft_core::world::ChunkPos;

fn store() -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(4, 4, 4 * 16 * 16 * 16 * 2, 4)).unwrap()
}

fn generated(chunks: &mut ChunkStore, position: ChunkPos) -> ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    assert_eq!(
        chunks.lifecycle(handle),
        Ok(ChunkLifecycle::AwaitingPopulation)
    );
    handle
}

fn ready(chunks: &mut ChunkStore, handle: ChunkHandle) {
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Lighting)
        .unwrap();
    chunks.clear_dirty_light_sections(handle, u16::MAX).unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::MeshPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Ready)
        .unwrap();
}

#[test]
fn population_square_waits_until_all_four_chunks_have_block_data() {
    let mut chunks = store();
    let target = ChunkPos::new(-4, 7);
    generated(&mut chunks, target);
    generated(&mut chunks, ChunkPos::new(-3, 7));
    generated(&mut chunks, ChunkPos::new(-4, 8));

    assert_eq!(chunks.population_chunk_square(target).unwrap(), None);

    let southeast = chunks.request_chunk(ChunkPos::new(-3, 8)).unwrap();
    assert_eq!(chunks.lifecycle(southeast), Ok(ChunkLifecycle::Requested));
    assert_eq!(chunks.population_chunk_square(target).unwrap(), None);
}

#[test]
fn population_square_returns_target_east_south_southeast_handles() {
    let mut chunks = store();
    let target = ChunkPos::new(-4, 7);
    for position in [
        target,
        ChunkPos::new(-3, 7),
        ChunkPos::new(-4, 8),
        ChunkPos::new(-3, 8),
    ] {
        generated(&mut chunks, position);
    }

    let square = chunks
        .population_chunk_square(target)
        .unwrap()
        .expect("all four generated chunks are population-ready");
    let positions = square.map(|handle| chunks.position(handle).unwrap());
    assert_eq!(
        positions,
        [
            target,
            ChunkPos::new(-3, 7),
            ChunkPos::new(-4, 8),
            ChunkPos::new(-3, 8),
        ]
    );
}

#[test]
fn population_square_accepts_already_loaded_ready_neighbors() {
    let mut chunks = store();
    let target = ChunkPos::new(12, -6);
    let handles = [
        generated(&mut chunks, target),
        generated(&mut chunks, ChunkPos::new(13, -6)),
        generated(&mut chunks, ChunkPos::new(12, -5)),
        generated(&mut chunks, ChunkPos::new(13, -5)),
    ];
    ready(&mut chunks, handles[1]);
    ready(&mut chunks, handles[3]);

    let square = chunks
        .population_chunk_square(target)
        .unwrap()
        .expect("generated and already-ready chunks both contain usable blocks");
    assert_eq!(square, handles);
}

#[test]
fn population_square_rejects_loading_chunks() {
    let mut chunks = store();
    let target = ChunkPos::new(0, 0);
    for position in [target, ChunkPos::new(1, 0), ChunkPos::new(0, 1)] {
        generated(&mut chunks, position);
    }
    let loading = chunks.request_chunk(ChunkPos::new(1, 1)).unwrap();
    chunks.begin_chunk_load(loading).unwrap();

    assert_eq!(chunks.population_chunk_square(target).unwrap(), None);
}
