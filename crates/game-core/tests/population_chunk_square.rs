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

fn surface_square() -> ChunkStore {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(4, 24, 24 * 8192, 4)).unwrap();
    for z in -1..=0 {
        for x in -1..=0 {
            let handle = generated(&mut chunks, ChunkPos::new(x, z));
            ready(&mut chunks, handle);
        }
    }
    chunks
        .set_block(
            rustcraft_core::world::BlockPos::new(-1, 63, -1),
            rustcraft_core::blocks::BlockState::from_raw(2),
        )
        .unwrap();
    chunks
}

#[test]
fn resident_birch_can_cross_all_four_chunks_with_metadata() {
    use rustcraft_core::{
        java_compat::JavaRandom,
        world::BlockPos,
        worldgen::{population::PopulationBatch, tree::LegacyTreeKind},
    };
    let mut chunks = surface_square();
    let origin = BlockPos::new(-1, 64, -1);
    let mut batch = PopulationBatch::begin(&chunks, origin.chunk())
        .unwrap()
        .unwrap();
    assert!(
        batch
            .stage_tree(
                &chunks,
                LegacyTreeKind::Birch,
                &mut JavaRandom::new(3),
                origin
            )
            .unwrap()
    );
    assert_eq!(
        chunks.block(origin),
        rustcraft_core::chunks::BlockQuery::Loaded(rustcraft_core::blocks::BlockState::from_raw(0))
    );
    assert!(batch.commit(&mut chunks).unwrap() > 4);
    let rustcraft_core::chunks::BlockQuery::Loaded(log) = chunks.block(origin) else {
        panic!()
    };
    assert_eq!((log.legacy_id().raw(), log.metadata()), (17, 2));
    for (x, z) in [(-2, -2), (0, -1), (-1, 0), (0, 0)] {
        assert!((65..75).any(|y| matches!(chunks.block(BlockPos::new(x,y,z)),rustcraft_core::chunks::BlockQuery::Loaded(state) if state.legacy_id().raw()==18 && state.metadata()==2)));
    }
}

#[test]
fn population_batch_refuses_edits_and_reused_neighbors() {
    use rustcraft_core::{
        blocks::BlockState,
        chunks::BlockQuery,
        java_compat::JavaRandom,
        world::BlockPos,
        worldgen::{population::PopulationBatch, tree::LegacyTreeKind},
    };
    for replace in [false, true] {
        let mut chunks = surface_square();
        let origin = BlockPos::new(-1, 64, -1);
        let mut batch = PopulationBatch::begin(&chunks, origin.chunk())
            .unwrap()
            .unwrap();
        assert!(
            batch
                .stage_tree(
                    &chunks,
                    LegacyTreeKind::Oak,
                    &mut JavaRandom::new(3),
                    origin
                )
                .unwrap()
        );
        if replace {
            let neighbor = chunks
                .population_chunk_square(origin.chunk())
                .unwrap()
                .unwrap()[3];
            chunks.evict_clean(neighbor).unwrap();
            let h = generated(&mut chunks, ChunkPos::new(0, 0));
            ready(&mut chunks, h);
        } else {
            chunks
                .set_block(BlockPos::new(1, 65, 1), BlockState::from_raw(1))
                .unwrap();
        }
        assert!(batch.commit(&mut chunks).is_err());
        assert_eq!(
            chunks.block(origin),
            BlockQuery::Loaded(BlockState::from_raw(0))
        );
        assert_eq!(
            chunks.block(BlockPos::new(-1, 63, -1)),
            BlockQuery::Loaded(BlockState::from_raw(2))
        );
    }
}

#[test]
fn rejected_tree_preserves_rng_and_prior_staged_writes() {
    use rustcraft_core::{
        chunks::BlockQuery,
        java_compat::JavaRandom,
        world::BlockPos,
        worldgen::{population::PopulationBatch, tree::LegacyTreeKind},
    };
    let mut chunks = surface_square();
    let origin = BlockPos::new(-1, 64, -1);
    let mut batch = PopulationBatch::begin(&chunks, origin.chunk())
        .unwrap()
        .unwrap();
    let mut rng = JavaRandom::new(3);
    assert!(
        batch
            .stage_tree(&chunks, LegacyTreeKind::Birch, &mut rng, origin)
            .unwrap()
    );
    // The second attempt must see the first canopy before publication.
    assert!(
        !batch
            .stage_tree(&chunks, LegacyTreeKind::Birch, &mut rng, origin)
            .unwrap()
    );
    let before = rng;
    assert!(
        batch
            .stage_tree(
                &chunks,
                LegacyTreeKind::Oak,
                &mut rng,
                BlockPos::new(16, 64, 0)
            )
            .is_err()
    );
    assert_eq!(rng, before);
    batch.commit(&mut chunks).unwrap();
    assert!(
        matches!(chunks.block(origin),BlockQuery::Loaded(state) if state.legacy_id().raw()==17)
    );
}

#[test]
fn interrupted_ore_stage_cannot_publish_or_continue_after_a_player_edit() {
    use rustcraft_core::{
        blocks::BlockState,
        java_compat::JavaRandom,
        world::BlockPos,
        worldgen::{
            carver::LegacyOverworldCarver,
            population::{PopulationBatch, PopulationError},
        },
    };
    let mut chunks = surface_square();
    let target = ChunkPos::new(-1, -1);
    let mut stage = PopulationBatch::begin(&chunks, target)
        .unwrap()
        .unwrap()
        .begin_ores(JavaRandom::new(3));
    let math = LegacyOverworldCarver::new().unwrap();
    assert!(!stage.advance(&chunks, &math, 19).unwrap());
    chunks
        .set_block(BlockPos::new(0, 60, 0), BlockState::from_raw(1))
        .unwrap();
    assert_eq!(
        stage.advance(&chunks, &math, usize::MAX),
        Err(PopulationError::StaleSquare)
    );
    assert_eq!(stage.attempted(), 19);
    assert!(stage.finish().is_none());
}
