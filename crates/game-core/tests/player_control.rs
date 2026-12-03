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
    assert_eq!(player.pitch_units(), 90 * ANGLE_UNITS_PER_DEGREE);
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
fn camera_forward_and_up_stay_orthonormal_across_absolute_angles() {
    for (yaw_degrees, pitch_degrees) in [
        (0, 30),
        (90, 30),
        (180, -45),
        (270, 60),
        (359, -89),
        (90, 90),
        (270, -90),
    ] {
        let mut player = PlayerController::new(DVec3::new(4.5, 3.0, -2.5)).unwrap();
        set_player_angles(&mut player, yaw_degrees, pitch_degrees);
        let view = player.view().unwrap();
        let forward = [
            view.target[0] - view.eye[0],
            view.target[1] - view.eye[1],
            view.target[2] - view.eye[2],
        ];
        let forward_length = dot3(forward, forward).sqrt();
        let up_length = dot3(view.up, view.up).sqrt();
        let right = cross3(forward, view.up);
        let right_length = dot3(right, right).sqrt();
        let forward_up_dot = dot3(forward, view.up);

        // The original Java MathHelper table makes the raw look vector very
        // slightly non-unit; the renderer normalizes its camera basis.
        assert!((forward_length - 1.0).abs() < 1.0e-3, "{forward:?}");
        assert!((up_length - 1.0).abs() < 1.0e-3, "{:?}", view.up);
        assert!(
            forward_up_dot.abs() < 1.0e-5,
            "yaw={yaw_degrees} pitch={pitch_degrees}: forward={forward:?} up={:?} dot={forward_up_dot}",
            view.up
        );
        assert!((right_length - 1.0).abs() < 1.0e-3, "right={right:?}");
    }
}

fn set_player_angles(player: &mut PlayerController, yaw_degrees: i32, pitch_degrees: i32) {
    let full_turn = 360 * ANGLE_UNITS_PER_DEGREE;
    let half_turn = full_turn / 2;
    let target_yaw = yaw_degrees.rem_euclid(360) * ANGLE_UNITS_PER_DEGREE;
    let mut yaw_delta = target_yaw - player.yaw_units();
    if yaw_delta > half_turn {
        yaw_delta -= full_turn;
    } else if yaw_delta < -half_turn {
        yaw_delta += full_turn;
    }
    let mut pitch_delta = pitch_degrees * ANGLE_UNITS_PER_DEGREE - player.pitch_units();

    while yaw_delta != 0 || pitch_delta != 0 {
        let yaw_step = yaw_delta.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let pitch_step = pitch_delta.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        player
            .tick(PlayerInput::new(0, 0, yaw_step, pitch_step))
            .unwrap();
        yaw_delta -= i32::from(yaw_step);
        pitch_delta -= i32::from(pitch_step);
    }
}

fn dot3(left: [f32; 3], right: [f32; 3]) -> f32 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

fn cross3(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

#[test]
fn movement_aim_raycast_and_camera_share_the_same_horizontal_heading() {
    for yaw_degrees in [0, 45, 90, 180, 270] {
        let origin = DVec3::new(4.5, 32.0, -2.5);
        let mut player =
            PlayerController::new_with_state(origin, DVec3::new(0.0, 0.0, 0.0), true).unwrap();
        set_player_angles(&mut player, yaw_degrees, 0);

        let look = player.look_direction();
        let ray = player.look_ray().unwrap();
        assert_eq!(ray.direction(), look);
        let view = player.view().unwrap();
        for (rendered, aimed) in [
            view.target[0] - view.eye[0],
            view.target[1] - view.eye[1],
            view.target[2] - view.eye[2],
        ]
        .into_iter()
        .zip([look.x, look.y, look.z])
        {
            assert!((f64::from(rendered) - aimed).abs() < 1.0e-6);
        }

        let mut walker =
            PlayerController::new_with_state(origin, DVec3::new(0.0, 0.0, 0.0), true).unwrap();
        set_player_angles(&mut walker, yaw_degrees, 0);
        walker.tick(PlayerInput::new(127, 0, 0, 0)).unwrap();
        let movement = walker.position();
        let movement_x = movement.x - origin.x;
        let movement_z = movement.z - origin.z;
        let movement_length = movement_x.hypot(movement_z);
        let look_length = look.x.hypot(look.z);
        assert!((movement_x / movement_length - look.x / look_length).abs() < 1.0e-6);
        assert!((movement_z / movement_length - look.z / look_length).abs() < 1.0e-6);
    }
}

#[test]
fn one_full_yaw_turn_rebuilds_the_original_camera_basis() {
    let mut player = PlayerController::new_with_state(
        DVec3::new(1.5, 40.0, -8.5),
        DVec3::new(0.0, 0.0, 0.0),
        true,
    )
    .unwrap();
    let initial = player.view().unwrap();
    let mut yaw_remaining = 360 * ANGLE_UNITS_PER_DEGREE;
    while yaw_remaining != 0 {
        let delta = yaw_remaining.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        player.tick(PlayerInput::new(0, 0, delta, 0)).unwrap();
        yaw_remaining -= i32::from(delta);
    }

    assert_eq!(player.yaw_units(), 0);
    let after_turn = player.view().unwrap();
    assert_eq!(initial.eye, after_turn.eye);
    assert_eq!(initial.target, after_turn.target);
    assert_eq!(initial.up, after_turn.up);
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
