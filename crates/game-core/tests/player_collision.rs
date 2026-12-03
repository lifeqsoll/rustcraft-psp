use rustcraft_core::math::{Aabb, DVec3, clip_aabb_movement};
use rustcraft_core::player::{PlayerController, PlayerInput};
use rustcraft_core::{
    blocks::BlockState,
    chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome},
    debug_world::ChunkBackedDebugScene,
    world::{BlockPos, ChunkPos},
};

fn bounds(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb::new(
        DVec3::new(min[0], min[1], min[2]),
        DVec3::new(max[0], max[1], max[2]),
    )
    .unwrap()
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 1.0e-6,
        "{actual} != {expected}"
    );
}

#[test]
fn captured_two_block_wall_clips_player_motion_at_the_block_face() {
    let player = bounds([0.2, 1.0, 0.2], [0.8, 2.8, 0.8]);
    let wall = [
        bounds([0.0, 1.0, 3.0], [1.0, 2.0, 4.0]),
        bounds([0.0, 2.0, 3.0], [1.0, 3.0, 4.0]),
    ];

    let motion = clip_aabb_movement(player, &wall, DVec3::new(0.0, 0.0, 4.0)).unwrap();

    close(motion.displacement.z, 2.2);
    close(motion.bounds.max().z, 3.0);
    assert!(motion.collided_z);
    assert!(!motion.collided_x);
    assert!(!motion.on_ground);
}

#[test]
fn captured_full_cube_floor_clips_downward_motion_and_marks_ground_contact() {
    let player = bounds([0.2, 1.0, 0.2], [0.8, 2.8, 0.8]);
    let floor = [bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])];

    let motion = clip_aabb_movement(player, &floor, DVec3::new(0.0, -0.25, 0.0)).unwrap();

    close(motion.displacement.y, 0.0);
    close(motion.bounds.min().y, 1.0);
    assert!(motion.collided_y);
    assert!(motion.on_ground);
}

#[test]
fn axis_clipping_preserves_unobstructed_components() {
    let player = bounds([0.2, 1.0, 0.2], [0.8, 2.8, 0.8]);
    let wall = [bounds([0.0, 1.0, 3.0], [1.0, 3.0, 4.0])];

    let motion = clip_aabb_movement(player, &wall, DVec3::new(0.4, 0.0, 4.0)).unwrap();

    close(motion.displacement.x, 0.4);
    close(motion.displacement.z, 2.2);
    assert!(motion.collided_z);
    assert!(!motion.collided_x);
}

#[test]
fn grounded_movement_query_includes_the_step_height_collision_path() {
    let player = PlayerController::new_with_vertical_state(
        DVec3::new(0.5, 2.6200000047683716, 0.5),
        0.0,
        true,
    )
    .unwrap();

    let query = player
        .swept_movement_collision_bounds(PlayerInput::new(127, 0, 0, 0))
        .unwrap();

    close(query.max().y, 2.8 + f64::from(0.5_f32));
}

#[test]
fn empty_fixed_buffer_slots_do_not_act_as_collision_shapes() {
    let player = bounds([0.2, 1.0, 0.2], [0.8, 2.8, 0.8]);
    let shapes = [Aabb::EMPTY; 4];

    let motion = clip_aabb_movement(player, &shapes, DVec3::new(0.0, 0.0, 0.5)).unwrap();

    close(motion.displacement.z, 0.5);
    assert!(!motion.collided_z);
}

#[test]
fn collision_aware_controller_stays_on_floor_and_stops_at_captured_wall() {
    let obstacles = [
        bounds([0.0, 0.0, 0.0], [1.0, 1.0, 4.0]),
        bounds([0.0, 1.0, 3.0], [1.0, 3.0, 4.0]),
    ];
    let mut player = PlayerController::new(DVec3::new(0.5, 2.6200000047683716, 0.5)).unwrap();

    let mut motion = None;
    for _ in 0..30 {
        motion = Some(
            player
                .tick_with_collisions(PlayerInput::new(127, 0, 0, 0), &obstacles)
                .unwrap(),
        );
    }

    close(player.position().y, 2.6200000047683716);
    close(player.position().z, 2.7);
    let motion = motion.unwrap();
    assert!(motion.collided_z);
    assert_eq!(player.tick_index(), 30);
}

#[test]
fn vertical_player_state_matches_every_tick_of_the_152_fall_fixture() {
    let floor = [bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])];
    let mut player = PlayerController::new_with_vertical_state(
        DVec3::new(0.5, 5.0 + 1.6200000047683716, 0.5),
        0.0,
        false,
    )
    .unwrap();

    for line in include_str!("fixtures/mc152-fall-to-floor-20ticks.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 15);
        let expected: Vec<f64> = fields[1..13]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();
        let motion = player
            .tick_with_movement_physics(PlayerInput::default(), &floor)
            .unwrap();
        let position = player.position();
        let velocity = player.velocity();
        let actual = [
            position.x,
            position.y,
            position.z,
            velocity.x,
            velocity.y,
            velocity.z,
            motion.bounds.min().x,
            motion.bounds.min().y,
            motion.bounds.min().z,
            motion.bounds.max().x,
            motion.bounds.max().y,
            motion.bounds.max().z,
        ];
        for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() <= 1.0e-6,
                "tick={} field={index} actual={actual} expected={expected}",
                fields[0]
            );
        }
        assert_eq!(player.tick_index(), fields[0].parse::<u64>().unwrap());
        assert_eq!(motion.on_ground, fields[13] == "true");
        assert_eq!(motion.collided_y, fields[14] == "true");
        assert_eq!(player.on_ground(), fields[13] == "true");
    }
}

#[test]
fn ground_walk_matches_every_tick_of_the_152_oracle_fixture() {
    let floor: Vec<_> = (0..=5)
        .map(|z| bounds([0.0, 0.0, f64::from(z)], [1.0, 1.0, f64::from(z + 1)]))
        .collect();
    let mut player = PlayerController::new_with_vertical_state(
        DVec3::new(0.5, 2.6200000047683716, 0.5),
        0.0,
        true,
    )
    .unwrap();

    for line in include_str!("fixtures/mc152-flat-walk-20ticks.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 16);
        let expected: Vec<f64> = fields[1..13]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();
        let motion = player
            .tick_with_movement_physics(PlayerInput::new(127, 0, 0, 0), &floor)
            .unwrap();
        let position = player.position();
        let velocity = player.velocity();
        let actual = [
            position.x,
            position.y,
            position.z,
            velocity.x,
            velocity.y,
            velocity.z,
            motion.bounds.min().x,
            motion.bounds.min().y,
            motion.bounds.min().z,
            motion.bounds.max().x,
            motion.bounds.max().y,
            motion.bounds.max().z,
        ];
        for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() <= 1.0e-6,
                "tick={} field={index} actual={actual} expected={expected}",
                fields[0]
            );
        }
        assert_eq!(player.tick_index(), fields[0].parse::<u64>().unwrap());
        assert_eq!(player.on_ground(), fields[13] == "true");
        assert_eq!(motion.on_ground, fields[13] == "true");
        assert_eq!(motion.collided_x || motion.collided_z, fields[14] == "true");
        assert_eq!(motion.collided_y, fields[15] == "true");
    }
}

#[test]
fn grounded_jump_matches_every_tick_of_the_152_oracle_fixture() {
    let floor = [bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])];
    let mut player = PlayerController::new_with_vertical_state(
        DVec3::new(0.5, 2.6200000047683716, 0.5),
        0.0,
        true,
    )
    .unwrap();

    for line in include_str!("fixtures/mc152-ground-jump-once-20ticks.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 17);
        let expected: Vec<f64> = fields[1..13]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();
        let input = PlayerInput::default().with_jump(fields[16] == "true");
        let motion = player.tick_with_movement_physics(input, &floor).unwrap();
        let position = player.position();
        let velocity = player.velocity();
        let actual = [
            position.x,
            position.y,
            position.z,
            velocity.x,
            velocity.y,
            velocity.z,
            motion.bounds.min().x,
            motion.bounds.min().y,
            motion.bounds.min().z,
            motion.bounds.max().x,
            motion.bounds.max().y,
            motion.bounds.max().z,
        ];
        for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() <= 1.0e-6,
                "tick={} field={index} actual={actual} expected={expected}",
                fields[0]
            );
        }
        assert_eq!(player.tick_index(), fields[0].parse::<u64>().unwrap());
        assert_eq!(player.on_ground(), fields[13] == "true");
        assert_eq!(motion.on_ground, fields[13] == "true");
        assert_eq!(motion.collided_x || motion.collided_z, fields[14] == "true");
        assert_eq!(motion.collided_y, fields[15] == "true");
    }
}

#[test]
fn stair_step_matches_every_tick_of_the_152_oracle_fixture() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for z in 0..=8 {
        chunks
            .set_block(BlockPos::new(0, 0, z), BlockState::from_raw(1))
            .unwrap();
    }
    chunks
        .set_block(
            BlockPos::new(0, 1, 2),
            BlockState::from_raw(67 | (2_u16 << 12)),
        )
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

    let mut player = PlayerController::new_with_vertical_state(
        DVec3::new(0.5, 2.6200000047683716, 0.5),
        0.0,
        true,
    )
    .unwrap();
    let input = PlayerInput::new(127, 0, 0, 0);
    let mut obstacles = [Aabb::EMPTY; 32];
    for line in include_str!("fixtures/mc152-stair-step-30ticks.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 16);
        let expected: Vec<f64> = fields[1..13]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();
        let query = player.swept_movement_collision_bounds(input).unwrap();
        let count =
            ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut obstacles)
                .unwrap();
        let motion = player
            .tick_with_movement_physics(input, &obstacles[..count])
            .unwrap();
        let position = player.position();
        let velocity = player.velocity();
        let actual = [
            position.x,
            position.y,
            position.z,
            velocity.x,
            velocity.y,
            velocity.z,
            motion.bounds.min().x,
            motion.bounds.min().y,
            motion.bounds.min().z,
            motion.bounds.max().x,
            motion.bounds.max().y,
            motion.bounds.max().z,
        ];
        for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() <= 1.0e-6,
                "tick={} field={index} actual={actual} expected={expected}",
                fields[0],
            );
        }
        assert_eq!(player.tick_index(), fields[0].parse::<u64>().unwrap());
        assert_eq!(player.on_ground(), fields[13] == "true");
        assert_eq!(motion.on_ground, fields[13] == "true");
        assert_eq!(motion.collided_x || motion.collided_z, fields[14] == "true");
        assert_eq!(motion.collided_y, fields[15] == "true");
    }
}

#[test]
fn two_block_wall_rejects_the_step_candidate_like_the_152_oracle() {
    let mut obstacles: Vec<_> = (0..=5)
        .map(|z| bounds([0.0, 0.0, f64::from(z)], [1.0, 1.0, f64::from(z + 1)]))
        .collect();
    obstacles.extend([
        bounds([0.0, 1.0, 3.0], [1.0, 2.0, 4.0]),
        bounds([0.0, 2.0, 3.0], [1.0, 3.0, 4.0]),
    ]);
    let mut player = PlayerController::new_with_vertical_state(
        DVec3::new(0.5, 2.6200000047683716, 0.5),
        0.0,
        true,
    )
    .unwrap();
    let input = PlayerInput::new(127, 0, 0, 0);

    for line in include_str!("fixtures/mc152-wall-collision-20ticks.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 16);
        let expected: Vec<f64> = fields[1..13]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();
        let query = player.swept_movement_collision_bounds(input).unwrap();
        assert!(query.max().y >= 3.3 - 1.0e-6);
        let motion = player
            .tick_with_movement_physics(input, &obstacles)
            .unwrap();
        let position = player.position();
        let velocity = player.velocity();
        let actual = [
            position.x,
            position.y,
            position.z,
            velocity.x,
            velocity.y,
            velocity.z,
            motion.bounds.min().x,
            motion.bounds.min().y,
            motion.bounds.min().z,
            motion.bounds.max().x,
            motion.bounds.max().y,
            motion.bounds.max().z,
        ];
        for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() <= 1.0e-6,
                "tick={} field={index} actual={actual} expected={expected}",
                fields[0],
            );
        }
        assert_eq!(player.tick_index(), fields[0].parse::<u64>().unwrap());
        assert_eq!(player.on_ground(), fields[13] == "true");
        assert_eq!(motion.on_ground, fields[13] == "true");
        assert_eq!(motion.collided_x || motion.collided_z, fields[14] == "true");
        assert_eq!(motion.collided_y, fields[15] == "true");
    }
}
