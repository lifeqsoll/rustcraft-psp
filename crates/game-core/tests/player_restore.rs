use rustcraft_core::math::DVec3;
use rustcraft_core::player::{ANGLE_UNITS_PER_DEGREE, PlayerController, PlayerError};

#[test]
fn restores_legacy_player_angles_in_the_controller_units() {
    let mut player = PlayerController::new_with_state(
        DVec3::new(4.5, 70.0, -3.5),
        DVec3::new(0.01, -0.08, 0.02),
        false,
    )
    .unwrap();
    player.set_view_angles_degrees(390.25, -17.5).unwrap();

    assert_eq!(player.yaw_units(), 30 * ANGLE_UNITS_PER_DEGREE + 64);
    assert_eq!(player.pitch_units(), -17 * ANGLE_UNITS_PER_DEGREE - 128);
    assert_eq!(player.position(), DVec3::new(4.5, 70.0, -3.5));
    assert_eq!(player.velocity(), DVec3::new(0.01, -0.08, 0.02));
    assert!(!player.on_ground());
}

#[test]
fn restored_legacy_pitch_is_clamped_and_non_finite_angles_are_rejected() {
    let mut player = PlayerController::new(DVec3::new(0.5, 64.0, 0.5)).unwrap();
    player.set_view_angles_degrees(0.0, 100.0).unwrap();
    assert_eq!(player.pitch_units(), 90 * ANGLE_UNITS_PER_DEGREE);

    assert_eq!(
        player.set_view_angles_degrees(f32::NAN, 0.0),
        Err(PlayerError::InvalidViewAngles)
    );
    assert_eq!(player.yaw_units(), 0);
    assert_eq!(player.pitch_units(), 90 * ANGLE_UNITS_PER_DEGREE);
}
