use rustcraft_save_anvil::{
    CompressionLimits, LegacyPlayerMotionState, NbtLimits, build_legacy_player_state_dat,
    parse_legacy_player_motion_state,
};

#[test]
fn player_motion_state_roundtrips_the_original_152_nbt_shapes() {
    let expected = LegacyPlayerMotionState {
        position: [-204.5, 61.83615999806403, -151.5],
        motion: [0.0, -0.06723200156593326, 0.0],
        rotation: [0.6, -0.3],
        on_ground: false,
        fall_distance: 0.059_040_003,
    };

    let encoded =
        build_legacy_player_state_dat(expected, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap();
    let decoded = rustcraft_save_anvil::decompress(
        &encoded,
        rustcraft_save_anvil::CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let document = rustcraft_save_anvil::decode(&decoded, NbtLimits::DEFAULT).unwrap();

    assert_eq!(
        parse_legacy_player_motion_state(&document).unwrap(),
        expected
    );
}

#[test]
fn player_motion_state_rejects_non_finite_values() {
    let invalid = LegacyPlayerMotionState {
        position: [f64::NAN, 0.0, 0.0],
        motion: [0.0; 3],
        rotation: [0.0; 2],
        on_ground: true,
        fall_distance: 0.0,
    };
    assert!(
        build_legacy_player_state_dat(invalid, NbtLimits::DEFAULT, CompressionLimits::DEFAULT,)
            .is_err()
    );
}
