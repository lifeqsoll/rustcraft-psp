use rustcraft_core::math::{Aabb, DVec3, clip_aabb_movement};
use rustcraft_core::player::{PlayerController, PlayerInput};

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
