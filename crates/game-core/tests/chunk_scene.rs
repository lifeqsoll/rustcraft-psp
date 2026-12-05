use rustcraft_core::block_interaction::{
    PlayerInteractionAction, PlayerInteractionInput, SURVIVAL_BLOCK_REACH,
};
use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome};
use rustcraft_core::debug_world::{ChunkBackedDebugScene, CollisionQueryError};
use rustcraft_core::math::{Aabb, DVec3, Ray, RayFace, clip_aabb_movement};
use rustcraft_core::player::{PlayerController, PlayerInput};
use rustcraft_core::world::{BlockPos, ChunkPos};

#[test]
fn chunk_backed_debug_scene_reports_ready_storage_and_mesh_provenance() {
    let mut scene = ChunkBackedDebugScene::build().unwrap();
    let record = scene.record().unwrap();

    assert_eq!(record.chunk_position, ChunkPos::new(0, 0));
    assert_eq!(record.section_y, 0);
    assert_eq!(record.lifecycle, ChunkLifecycle::Ready);
    assert_eq!(record.block_revision, 10);
    assert_eq!(record.occupied_blocks, 10);
    assert_eq!(record.vertex_count, 150);
    assert!(!record.mesh_stale);
    assert_eq!(scene.mesh().vertices().len(), 150);

    let encoded = record.encode();
    assert_eq!(&encoded[..8], b"B03CHN1\0");
    assert_eq!(i32::from_le_bytes(encoded[8..12].try_into().unwrap()), 0);
    assert_eq!(i32::from_le_bytes(encoded[12..16].try_into().unwrap()), 0);
    assert_eq!(encoded[16], 0);
    assert_eq!(encoded[17], 5);
    assert_eq!(u16::from_le_bytes(encoded[18..20].try_into().unwrap()), 10);
    assert_eq!(u32::from_le_bytes(encoded[20..24].try_into().unwrap()), 150);
    assert_eq!(u64::from_le_bytes(encoded[24..32].try_into().unwrap()), 10);
    assert_eq!(encoded[32], 0);

    assert!(!scene.refresh_mesh_if_stale().unwrap());
    assert!(
        scene
            .set_block(
                rustcraft_core::world::BlockPos::new(7, 2, 7),
                rustcraft_core::blocks::BlockState::from_raw(1),
            )
            .unwrap()
    );
    let stale_record = scene.record().unwrap();
    assert_eq!(stale_record.block_revision, 11);
    assert_eq!(stale_record.occupied_blocks, 11);
    assert_eq!(stale_record.vertex_count, 150);
    assert!(stale_record.mesh_stale);

    assert!(scene.refresh_mesh_if_stale().unwrap());
    assert!(!scene.refresh_mesh_if_stale().unwrap());
    let refreshed_record = scene.record().unwrap();
    assert_eq!(refreshed_record.block_revision, 11);
    assert_eq!(refreshed_record.occupied_blocks, 11);
    assert_eq!(refreshed_record.vertex_count, 174);
    assert!(!refreshed_record.mesh_stale);
}

#[test]
fn chunk_scene_collision_query_returns_only_known_shapes_in_swept_bounds() {
    let scene = ChunkBackedDebugScene::build().unwrap();
    let query = Aabb::new(DVec3::new(6.8, 1.0, 6.5), DVec3::new(8.0, 2.8, 7.0)).unwrap();
    let mut shapes = [Aabb::EMPTY; 8];

    let count = scene
        .collision_shapes_in(query, &mut shapes)
        .expect("ready synthetic chunk query should succeed");

    assert_eq!(count, 1);
    assert_eq!(shapes[0].min(), DVec3::new(7.0, 1.0, 7.0));
    assert_eq!(shapes[0].max(), DVec3::new(8.0, 2.0, 8.0));
}

#[test]
fn chunk_scene_collision_query_preserves_unloaded_and_unsupported_states() {
    let mut scene = ChunkBackedDebugScene::build().unwrap();
    let mut shapes = [Aabb::EMPTY; 8];
    let outside = Aabb::new(DVec3::new(-0.1, 1.0, 1.0), DVec3::new(0.2, 2.0, 2.0)).unwrap();
    assert_eq!(
        scene.collision_shapes_in(outside, &mut shapes),
        Err(rustcraft_core::debug_world::CollisionQueryError::Unloaded)
    );

    scene
        .set_block(
            BlockPos::new(7, 2, 7),
            // Leaves are outside the current oracle-verified shape set.
            rustcraft_core::blocks::BlockState::from_raw(18),
        )
        .unwrap();
    let unsupported = Aabb::new(DVec3::new(6.9, 1.9, 6.9), DVec3::new(8.1, 3.1, 8.1)).unwrap();
    assert_eq!(
        scene.collision_shapes_in(unsupported, &mut shapes),
        Err(rustcraft_core::debug_world::CollisionQueryError::UnsupportedBlockState)
    );
}

#[test]
fn chunk_scene_collision_query_rejects_oversized_and_underprovisioned_queries() {
    let scene = ChunkBackedDebugScene::build().unwrap();
    let large = Aabb::new(DVec3::new(0.0, 0.0, 0.0), DVec3::new(100.0, 10.0, 100.0)).unwrap();
    let mut shapes = [Aabb::EMPTY; 8];
    assert_eq!(
        scene.collision_shapes_in(large, &mut shapes),
        Err(rustcraft_core::debug_world::CollisionQueryError::QueryTooLarge)
    );

    let raised_block = Aabb::new(DVec3::new(7.0, 1.0, 7.0), DVec3::new(7.5, 1.5, 7.5)).unwrap();
    assert_eq!(
        scene.collision_shapes_in(raised_block, &mut []),
        Err(rustcraft_core::debug_world::CollisionQueryError::OutputCapacityExceeded)
    );
}

#[test]
fn generic_ready_chunk_collision_query_crosses_negative_chunk_seam() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 2, 16 * 1024, 2)).unwrap();
    let left = chunks.request_chunk(ChunkPos::new(-1, 0)).unwrap();
    let right = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(-1, 1, 0), BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(BlockPos::new(0, 1, 0), BlockState::from_raw(1))
        .unwrap();
    for handle in [left, right] {
        chunks.enqueue_generation(handle).unwrap();
    }
    for _ in 0..2 {
        let job = chunks.take_generation_job().unwrap();
        chunks
            .finish_generation_job(job, GenerationOutcome::Succeeded)
            .unwrap();
        for next in [
            ChunkLifecycle::Lighting,
            ChunkLifecycle::MeshPending,
            ChunkLifecycle::Ready,
        ] {
            chunks.advance_lifecycle(job.chunk(), next).unwrap();
        }
    }

    let query = Aabb::new(DVec3::new(-0.1, 1.0, 0.0), DVec3::new(0.1, 2.0, 1.0)).unwrap();
    let mut shapes = [Aabb::EMPTY; 4];
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();

    assert_eq!(count, 2);
    assert_eq!(shapes[0].min(), DVec3::new(-1.0, 1.0, 0.0));
    assert_eq!(shapes[1].min(), DVec3::new(0.0, 1.0, 0.0));
    assert_eq!(shapes[0].max(), DVec3::new(0.0, 2.0, 1.0));
    assert_eq!(shapes[1].max(), DVec3::new(1.0, 2.0, 1.0));
    let outside = Aabb::new(DVec3::new(-17.0, 1.0, 0.0), DVec3::new(-16.0, 2.0, 1.0)).unwrap();
    assert_eq!(
        ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, outside, &mut shapes),
        Err(CollisionQueryError::Unloaded)
    );
}

#[test]
fn legacy_ice_block_has_a_full_cube_collision_box() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(2, 2, 2), BlockState::from_raw(79))
        .unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }

    let query = Aabb::new(DVec3::new(2.0, 2.0, 2.0), DVec3::new(3.0, 3.0, 3.0)).unwrap();
    let mut shapes = [Aabb::EMPTY; 1];
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();

    assert_eq!(count, 1);
    assert_eq!(shapes[0].min(), DVec3::new(2.0, 2.0, 2.0));
    assert_eq!(shapes[0].max(), DVec3::new(3.0, 3.0, 3.0));
}

#[test]
fn generic_collision_query_returns_the_two_legacy_stair_boxes() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(2, 2, 2), BlockState::from_raw(67))
        .unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }

    let query = Aabb::new(DVec3::new(2.0, 2.0, 2.0), DVec3::new(2.99, 2.99, 2.99)).unwrap();
    let mut shapes = [Aabb::EMPTY; 4];
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();

    assert_eq!(count, 2);
    assert_eq!(shapes[0].min(), DVec3::new(2.0, 2.0, 2.0));
    assert_eq!(shapes[0].max(), DVec3::new(3.0, 2.5, 3.0));
    assert_eq!(shapes[1].min(), DVec3::new(2.5, 2.5, 2.0));
    assert_eq!(shapes[1].max(), DVec3::new(3.0, 3.0, 3.0));

    chunks
        .set_block(
            BlockPos::new(2, 2, 2),
            BlockState::from_raw(67 | (4_u16 << 12)),
        )
        .unwrap();
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(shapes[0].min(), DVec3::new(2.0, 2.5, 2.0));
    assert_eq!(shapes[0].max(), DVec3::new(3.0, 3.0, 3.0));
    assert_eq!(shapes[1].min(), DVec3::new(2.5, 2.0, 2.0));
    assert_eq!(shapes[1].max(), DVec3::new(3.0, 2.5, 3.0));

    chunks
        .set_block(BlockPos::new(2, 2, 2), BlockState::from_raw(67))
        .unwrap();
    chunks
        .set_block(
            BlockPos::new(3, 2, 2),
            BlockState::from_raw(67 | (2_u16 << 12)),
        )
        .unwrap();
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(shapes[0].min(), DVec3::new(2.0, 2.0, 2.0));
    assert_eq!(shapes[0].max(), DVec3::new(3.0, 2.5, 3.0));
    assert_eq!(shapes[1].min(), DVec3::new(2.5, 2.5, 2.5));
    assert_eq!(shapes[1].max(), DVec3::new(3.0, 3.0, 3.0));

    chunks
        .set_block(BlockPos::new(3, 2, 2), BlockState::from_raw(0))
        .unwrap();
    chunks
        .set_block(
            BlockPos::new(1, 2, 2),
            BlockState::from_raw(67 | (2_u16 << 12)),
        )
        .unwrap();
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();
    assert_eq!(count, 3);
    assert_eq!(shapes[0].min(), DVec3::new(2.0, 2.0, 2.0));
    assert_eq!(shapes[0].max(), DVec3::new(3.0, 2.5, 3.0));
    assert_eq!(shapes[1].min(), DVec3::new(2.5, 2.5, 2.0));
    assert_eq!(shapes[1].max(), DVec3::new(3.0, 3.0, 3.0));
    assert_eq!(shapes[2].min(), DVec3::new(2.0, 2.5, 2.5));
    assert_eq!(shapes[2].max(), DVec3::new(2.5, 3.0, 3.0));
}

#[test]
fn fence_collision_query_returns_the_post_and_four_connected_rails() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for neighbor in [
        BlockPos::new(1, 2, 2),
        BlockPos::new(3, 2, 2),
        BlockPos::new(2, 2, 1),
        BlockPos::new(2, 2, 3),
    ] {
        chunks.set_block(neighbor, BlockState::from_raw(1)).unwrap();
    }
    let fence = BlockPos::new(2, 2, 2);
    chunks.set_block(fence, BlockState::from_raw(85)).unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }

    let query = Aabb::new(DVec3::new(2.0, 2.0, 2.0), DVec3::new(2.999, 2.999, 2.999)).unwrap();
    let mut boxes = [Aabb::EMPTY; 5];
    let count =
        ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut boxes).unwrap();

    assert_eq!(count, 5);
    assert_eq!(boxes[0].min(), DVec3::new(2.375, 2.0, 2.375));
    assert_eq!(boxes[0].max(), DVec3::new(2.625, 3.0, 2.625));
    assert_eq!(boxes[1].min(), DVec3::new(2.0, 2.75, 2.4375));
    assert_eq!(boxes[1].max(), DVec3::new(3.0, 2.9375, 2.5625));
    assert_eq!(boxes[2].min(), DVec3::new(2.4375, 2.75, 2.0));
    assert_eq!(boxes[2].max(), DVec3::new(2.5625, 2.9375, 3.0));
    assert_eq!(boxes[3].min(), DVec3::new(2.0, 2.375, 2.4375));
    assert_eq!(boxes[3].max(), DVec3::new(3.0, 2.5625, 2.5625));
    assert_eq!(boxes[4].min(), DVec3::new(2.4375, 2.375, 2.0));
    assert_eq!(boxes[4].max(), DVec3::new(2.5625, 2.5625, 3.0));
}

#[test]
fn chunk_collision_shapes_stop_player_motion_at_a_stair_riser() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(2, 2, 2), BlockState::from_raw(67))
        .unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }

    let query = Aabb::new(DVec3::new(2.0, 2.0, 1.0), DVec3::new(2.99, 4.0, 2.99)).unwrap();
    let mut shapes = [Aabb::EMPTY; 8];
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();
    let player = Aabb::new(DVec3::new(2.2, 2.5, 1.5), DVec3::new(2.8, 4.3, 2.0)).unwrap();
    let movement = clip_aabb_movement(player, &shapes[..count], DVec3::new(0.0, 0.0, 1.0)).unwrap();

    assert_eq!(movement.displacement.z, 0.0);
    assert!(movement.collided_z);
    assert_eq!(movement.bounds.max().z, 2.0);
}

#[test]
fn stair_collision_boxes_match_original_half_cell_masks_for_all_metadata() {
    let expected_masks = [0xaf, 0x5f, 0xcf, 0x3f, 0xfa, 0xf5, 0xfc, 0xf3];
    let positions = [1, 3, 5, 7, 9, 11, 13, 15];
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 1, 8192, 2)).unwrap();
    let mut handles = [None, None];
    for (index, position) in [ChunkPos::new(0, 0), ChunkPos::new(1, 0)]
        .into_iter()
        .enumerate()
    {
        handles[index] = Some(chunks.request_chunk(position).unwrap());
    }
    for (metadata, x) in positions.into_iter().enumerate() {
        chunks
            .set_block(
                BlockPos::new(x, 4, 3),
                BlockState::from_raw(67 | ((metadata as u16) << 12)),
            )
            .unwrap();
    }
    for handle in handles.into_iter().flatten() {
        chunks.enqueue_generation(handle).unwrap();
    }
    for _ in 0..2 {
        let job = chunks.take_generation_job().unwrap();
        chunks
            .finish_generation_job(job, GenerationOutcome::Succeeded)
            .unwrap();
        for lifecycle in [
            ChunkLifecycle::Lighting,
            ChunkLifecycle::MeshPending,
            ChunkLifecycle::Ready,
        ] {
            chunks.advance_lifecycle(job.chunk(), lifecycle).unwrap();
        }
    }

    for (metadata, (x, expected)) in positions.into_iter().zip(expected_masks).enumerate() {
        let query = Aabb::new(
            DVec3::new(f64::from(x), 4.0, 3.0),
            DVec3::new(f64::from(x) + 0.99, 4.99, 3.99),
        )
        .unwrap();
        let mut boxes = [Aabb::EMPTY; 4];
        let count =
            ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut boxes)
                .unwrap();
        let mut mask = 0_u8;
        for y in 0..2 {
            for z in 0..2 {
                for local_x in 0..2 {
                    let point = DVec3::new(
                        f64::from(x) + 0.25 + f64::from(local_x) * 0.5,
                        4.25 + f64::from(y) * 0.5,
                        3.25 + f64::from(z) * 0.5,
                    );
                    if boxes[..count].iter().any(|bounds| {
                        let min = bounds.min();
                        let max = bounds.max();
                        point.x > min.x
                            && point.x < max.x
                            && point.y > min.y
                            && point.y < max.y
                            && point.z > min.z
                            && point.z < max.z
                    }) {
                        mask |= 1 << (y * 4 + z * 2 + local_x);
                    }
                }
            }
        }
        assert_eq!(mask, expected, "metadata={metadata}");
    }
}

#[test]
fn pane_collision_bounds_follow_original_connected_block_bounds() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(4, 2, 4), BlockState::from_raw(101))
        .unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }

    let query = Aabb::new(DVec3::new(4.0, 2.0, 4.0), DVec3::new(4.99, 2.99, 4.99)).unwrap();
    let mut shapes = [Aabb::EMPTY; 4];
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();

    // The 1.5.2 PaneBlock resets an isolated pane's bounds to a full cube.
    assert_eq!(count, 1);
    assert_eq!(shapes[0].min(), DVec3::new(4.0, 2.0, 4.0));
    assert_eq!(shapes[0].max(), DVec3::new(5.0, 3.0, 5.0));

    // One east opaque neighbor extends only the X bounds; the other axes
    // retain the original centered two-pixel pane thickness.
    chunks
        .set_block(BlockPos::new(5, 2, 4), BlockState::from_raw(1))
        .unwrap();
    let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut shapes)
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(shapes[0].min(), DVec3::new(4.4375, 2.0, 4.4375));
    assert_eq!(shapes[0].max(), DVec3::new(5.0, 3.0, 4.5625));
}

#[test]
fn vertical_sweep_queries_the_floor_after_gravity_starts() {
    let scene = ChunkBackedDebugScene::build().unwrap();
    let mut player = PlayerController::new_with_vertical_state(
        DVec3::new(6.5, 5.0 + 1.6200000047683716, 7.5),
        0.0,
        false,
    )
    .unwrap();
    let mut shapes = [Aabb::EMPTY; 8];
    let mut first_ground_tick = 0;
    let mut last_motion = None;

    for tick in 1..=200 {
        let input = PlayerInput::default();
        let query = player.swept_movement_collision_bounds(input).unwrap();
        let count = scene.collision_shapes_in(query, &mut shapes).unwrap();
        if query.min().y < 1.0 {
            assert!(
                count > 0,
                "tick {tick}: downward sweep {:?}..{:?} must include the floor",
                query.min(),
                query.max()
            );
            assert!(shapes[..count].iter().any(|shape| shape.max().y == 1.0));
        }
        let motion = player
            .tick_with_movement_physics(input, &shapes[..count])
            .unwrap();
        if first_ground_tick == 0 && motion.on_ground {
            first_ground_tick = tick;
        }
        last_motion = Some(motion);
    }

    assert_eq!(first_ground_tick, 11);
    assert!(player.on_ground());
    assert!(last_motion.unwrap().collided_y);
    assert!((player.position().y - 2.6200000047683716).abs() < 1.0e-6);
}

#[test]
fn chunk_backed_shapes_stop_the_player_before_the_raised_block() {
    let scene = ChunkBackedDebugScene::build().unwrap();
    let mut shapes = [Aabb::EMPTY; 8];
    let mut player = PlayerController::new(DVec3::new(7.5, 2.6200000047683716, 4.5)).unwrap();
    let input = PlayerInput::new(127, 0, 0, 0);
    let mut last_motion = None;

    for _ in 0..30 {
        let query = player.swept_collision_bounds(input).unwrap();
        let count = scene.collision_shapes_in(query, &mut shapes).unwrap();
        last_motion = Some(
            player
                .tick_with_collisions(input, &shapes[..count])
                .unwrap(),
        );
    }

    assert!((player.position().z - 6.7).abs() <= 1.0e-6);
    assert!(last_motion.unwrap().collided_z);
    assert_eq!(player.tick_index(), 30);
}

#[test]
fn chunk_backed_selection_places_breaks_and_refreshes_the_mesh() {
    let mut scene = ChunkBackedDebugScene::build().unwrap();
    let ray = Ray::new(DVec3::new(7.5, 1.5, 4.0), DVec3::new(0.0, 0.0, 1.0)).unwrap();
    let hit = scene.select_block(ray, 5.0).unwrap().unwrap();
    assert_eq!(hit.block, BlockPos::new(7, 1, 7));
    assert_eq!(hit.face, RayFace::North);

    let (placed, stale) = scene
        .place_selected(hit, rustcraft_core::blocks::BlockState::from_raw(1))
        .unwrap();
    assert_eq!(placed, BlockPos::new(7, 1, 6));
    assert!(stale);
    assert!(scene.record().unwrap().mesh_stale);
    assert!(scene.refresh_mesh_if_stale().unwrap());

    let placed_hit = scene.select_block(ray, 3.0).unwrap().unwrap();
    assert_eq!(placed_hit.block, placed);
    let stale = scene.break_selected(placed_hit).unwrap();
    assert!(stale);
    assert!(scene.record().unwrap().mesh_stale);
    assert!(scene.refresh_mesh_if_stale().unwrap());

    let record = scene.record().unwrap();
    assert_eq!(record.occupied_blocks, 10);
    assert!(!record.mesh_stale);
}

#[test]
fn chunk_scene_routes_player_look_and_press_edges_to_the_target_block() {
    let scene = ChunkBackedDebugScene::build().unwrap();
    let mut player = PlayerController::new(DVec3::new(7.5, 2.6200000047683716, 4.5)).unwrap();
    let no_input = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput::default(),
            SURVIVAL_BLOCK_REACH,
        )
        .unwrap();
    assert_eq!(no_input.target, None);
    assert_eq!(no_input.action, PlayerInteractionAction::None);

    player.tick(PlayerInput::new(0, 0, 0, 20 * 256)).unwrap();
    let selected = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput::default(),
            SURVIVAL_BLOCK_REACH,
        )
        .unwrap();
    let hit = selected.target.unwrap();
    assert_eq!(hit.block, BlockPos::new(7, 1, 7));
    assert_eq!(hit.face, RayFace::North);
    assert_eq!(selected.action, PlayerInteractionAction::None);

    let attack = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput {
                attack_pressed: true,
                use_pressed: false,
            },
            SURVIVAL_BLOCK_REACH,
        )
        .unwrap();
    assert_eq!(attack.target, Some(hit));
    assert_eq!(attack.action, PlayerInteractionAction::Attack(hit));

    let use_block = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput {
                attack_pressed: false,
                use_pressed: true,
            },
            SURVIVAL_BLOCK_REACH,
        )
        .unwrap();
    assert_eq!(use_block.target, Some(hit));
    assert_eq!(use_block.action, PlayerInteractionAction::Use(hit));
}
