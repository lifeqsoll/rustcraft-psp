use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::{LEGACY_BASE_CHUNK_HEIGHT, LegacyOverworldGenerator};
use rustcraft_core::{
    math::DVec3,
    player::{PLAYER_EYE_HEIGHT, PlayerController},
};

#[test]
fn seed_three_default_spawn_is_above_surface_at_player_eye_height() {
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let blocks = generator.surface_block_ids_for_chunk(0, 0).unwrap();
    let top_y = (0..LEGACY_BASE_CHUNK_HEIGHT)
        .rev()
        .find(|&y| blocks[y] != 0)
        .expect("spawn column contains terrain");

    let spawn_feet_y = f64::from(u32::try_from(top_y + 1).unwrap());
    let player = PlayerController::new_from_feet_with_vertical_state(
        DVec3::new(0.5, spawn_feet_y, 0.5),
        0.0,
        true,
    )
    .unwrap();
    let player_feet_y = player.feet_position().y;
    assert!(
        player_feet_y >= spawn_feet_y,
        "seed 3 spawn intersects terrain: feet_y={player_feet_y}, top_block_y={top_y}"
    );
    assert!((player_feet_y - spawn_feet_y).abs() < 1.0e-9);
    assert!((player.position().y - (spawn_feet_y + PLAYER_EYE_HEIGHT)).abs() < 1.0e-9);
    let view = player.view().unwrap();
    let world_eye_y = f64::from(view.render_origin.y) + f64::from(view.eye[1]);
    assert!((world_eye_y - player.position().y).abs() < 1.0e-5);
}
