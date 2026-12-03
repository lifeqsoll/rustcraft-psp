use rustcraft_core::math::DVec3;
use rustcraft_core::player::{
    ANGLE_UNITS_PER_DEGREE, PLAYER_STEP_PER_TICK, PlayerController, PlayerError, PlayerInput,
    normalize_analog_axis,
};
use rustcraft_core::world::BlockPos;

fn close(left: f64, right: f64) {
    assert!((left - right).abs() < 1.0e-9, "{left} != {right}");
}

#[test]
fn fixed_ticks_apply_forward_motion_and_count_each_simulation_step() {
    let mut player = PlayerController::new(DVec3::new(1.0, 2.0, 3.0)).unwrap();
    for _ in 0..10 {
        player.tick(PlayerInput::new(127, 0, 0, 0)).unwrap();
    }
    close(player.position().x, 1.0);
    close(player.position().y, 2.0);
    close(player.position().z, 3.0 + 10.0 * PLAYER_STEP_PER_TICK);
    assert_eq!(player.tick_index(), 10);
}

#[test]
fn injected_forward_turn_forward_trajectory_is_repeatable() {
    let mut first = PlayerController::new(DVec3::new(0.0, 0.0, 0.0)).unwrap();
    for _ in 0..10 {
        first.tick(PlayerInput::new(127, 0, 0, 0)).unwrap();
    }
    first
        .tick(PlayerInput::new(
            0,
            0,
            (90 * ANGLE_UNITS_PER_DEGREE) as i16,
            0,
        ))
        .unwrap();
    for _ in 0..10 {
        first.tick(PlayerInput::new(127, 0, 0, 0)).unwrap();
    }

    let mut second = PlayerController::new(DVec3::new(0.0, 0.0, 0.0)).unwrap();
    for _frame in 0..5 {
        for _tick in 0..2 {
            second.tick(PlayerInput::new(127, 0, 0, 0)).unwrap();
        }
    }
    second
        .tick(PlayerInput::new(
            0,
            0,
            (90 * ANGLE_UNITS_PER_DEGREE) as i16,
            0,
        ))
        .unwrap();
    for _frame in 0..5 {
        for _tick in 0..2 {
            second.tick(PlayerInput::new(127, 0, 0, 0)).unwrap();
        }
    }

    close(first.position().x, -1.0);
    close(first.position().z, 1.0);
    assert_eq!(first, second);
}

#[test]
fn yaw_is_applied_before_movement_and_wraps_across_full_turns() {
    let mut player = PlayerController::new(DVec3::new(0.0, 0.0, 0.0)).unwrap();
    player
        .tick(PlayerInput::new(
            127,
            0,
            (90 * ANGLE_UNITS_PER_DEGREE) as i16,
            0,
        ))
        .unwrap();
    close(player.position().x, -PLAYER_STEP_PER_TICK);
    close(player.position().z, 0.0);
    assert_eq!(player.yaw_units(), 90 * ANGLE_UNITS_PER_DEGREE);

    for _ in 0..2 {
        player
            .tick(PlayerInput::new(
                0,
                0,
                (120 * ANGLE_UNITS_PER_DEGREE) as i16,
                0,
            ))
            .unwrap();
    }
    player
        .tick(PlayerInput::new(
            0,
            0,
            (30 * ANGLE_UNITS_PER_DEGREE) as i16,
            0,
        ))
        .unwrap();
    assert_eq!(player.yaw_units(), 0);
}

#[test]
fn diagonal_input_is_normalized_to_one_axis_speed() {
    let mut player = PlayerController::new(DVec3::new(0.0, 0.0, 0.0)).unwrap();
    player.tick(PlayerInput::new(127, 127, 0, 0)).unwrap();
    let delta_x = player.position().x;
    let delta_z = player.position().z;
    close(delta_x, PLAYER_STEP_PER_TICK / 2.0_f64.sqrt());
    close(delta_z, PLAYER_STEP_PER_TICK / 2.0_f64.sqrt());
    close(delta_x.hypot(delta_z), PLAYER_STEP_PER_TICK);
}

#[test]
fn look_pitch_is_clamped_and_camera_axes_remain_valid() {
    let mut player = PlayerController::new(DVec3::new(8.0, 2.0, 3.0)).unwrap();
    player.tick(PlayerInput::new(0, 0, 0, i16::MAX)).unwrap();
    assert_eq!(player.pitch_units(), 89 * ANGLE_UNITS_PER_DEGREE);
    let view = player.view().unwrap();
    assert_eq!(view.render_origin, BlockPos::new(0, 0, 0));
    assert!(view.eye.iter().all(|component| component.is_finite()));
    assert!(view.target.iter().all(|component| component.is_finite()));
    assert!(view.up.iter().all(|component| component.is_finite()));
}

#[test]
fn render_origin_uses_signed_chunk_aligned_coordinates_and_small_camera_values() {
    let player = PlayerController::new(DVec3::new(1_000_001.25, 33.0, -1_000_003.5)).unwrap();
    let view = player.view().unwrap();
    assert_eq!(view.render_origin, BlockPos::new(1_000_000, 32, -1_000_016));
    assert_eq!(view.eye, [1.25, 1.0, 12.5]);
    assert!(view.target.iter().all(|component| component.abs() < 20.0));
}

#[test]
fn player_record_is_fixed_width_little_endian_and_keeps_exact_position_bits() {
    let mut player = PlayerController::new(DVec3::new(1.25, 2.5, -3.75)).unwrap();
    player.tick(PlayerInput::new(127, -64, 128, -256)).unwrap();
    let snapshot = player.snapshot().unwrap();
    let bytes = snapshot.encode();
    assert_eq!(&bytes[..8], b"B03PLY1\0");
    assert_eq!(
        f64::from_le_bytes(bytes[8..16].try_into().unwrap()),
        snapshot.position.x
    );
    assert_eq!(
        f64::from_le_bytes(bytes[16..24].try_into().unwrap()),
        snapshot.position.y
    );
    assert_eq!(
        f64::from_le_bytes(bytes[24..32].try_into().unwrap()),
        snapshot.position.z
    );
    assert_eq!(
        i32::from_le_bytes(bytes[32..36].try_into().unwrap()),
        snapshot.yaw_units
    );
    assert_eq!(
        i32::from_le_bytes(bytes[36..40].try_into().unwrap()),
        snapshot.pitch_units
    );
    assert_eq!(u64::from_le_bytes(bytes[40..48].try_into().unwrap()), 1);
    assert_eq!(i32::from_le_bytes(bytes[48..52].try_into().unwrap()), 0);
    assert_eq!(i32::from_le_bytes(bytes[52..56].try_into().unwrap()), 0);
    assert_eq!(i32::from_le_bytes(bytes[56..60].try_into().unwrap()), -16);
}

#[test]
fn nonfinite_positions_and_unrepresentable_render_origins_are_rejected() {
    assert_eq!(
        PlayerController::new(DVec3::new(f64::NAN, 0.0, 0.0)),
        Err(PlayerError::NonFinitePosition)
    );
    let player = PlayerController::new(DVec3::new(3_000_000_000.0, 0.0, 0.0)).unwrap();
    assert_eq!(player.view(), Err(PlayerError::RenderOriginOutOfRange));
}

#[test]
fn analog_axis_center_deadzone_inversion_and_extremes_are_bounded() {
    assert_eq!(normalize_analog_axis(128, false), 0);
    assert_eq!(normalize_analog_axis(116, false), 0);
    assert_eq!(normalize_analog_axis(140, false), 0);
    assert_eq!(normalize_analog_axis(115, false), -1);
    assert_eq!(normalize_analog_axis(141, false), 1);
    assert_eq!(normalize_analog_axis(0, false), -127);
    assert_eq!(normalize_analog_axis(255, false), 127);
    assert_eq!(normalize_analog_axis(0, true), 127);
    assert_eq!(normalize_analog_axis(255, true), -127);
}

#[test]
fn left_and_right_controls_match_the_default_camera_strafe_direction() {
    use rustcraft_core::player::player_strafe_input;

    assert_eq!(player_strafe_input(128, true, false), 127);
    assert_eq!(player_strafe_input(128, false, true), -127);
    assert_eq!(player_strafe_input(0, false, false), 127);
    assert_eq!(player_strafe_input(255, false, false), -127);
    assert_eq!(player_strafe_input(128, true, true), 0);
}
