use rustcraft_core::{
    blocks::BlockState,
    debug_world::{
        DebugWorldError, SYNTHETIC_AIR, SYNTHETIC_STONE, SyntheticFlatWorld, break_block,
        place_adjacent, select_block,
    },
    math::{DVec3, Ray, RayFace},
    world::BlockPos,
};

fn ray(origin: [f64; 3], direction: [f64; 3]) -> Ray {
    Ray::new(
        DVec3::new(origin[0], origin[1], origin[2]),
        DVec3::new(direction[0], direction[1], direction[2]),
    )
    .unwrap()
}

#[test]
fn selection_returns_nearest_block_and_respects_maximum_parameter() {
    let mut world = SyntheticFlatWorld::empty();
    world
        .set_block(BlockPos::new(0, 1, 2), SYNTHETIC_STONE)
        .unwrap();
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    let view = ray([0.5, 1.5, 6.0], [0.0, 0.0, -1.0]);

    let hit = select_block(&world, view, 3.0).unwrap().unwrap();
    assert_eq!(hit.block, BlockPos::new(0, 1, 2));
    assert_eq!(hit.face, Some(RayFace::South));
    assert_eq!(hit.t, 3.0);
    assert_eq!(hit.state, SYNTHETIC_STONE);
    assert_eq!(select_block(&world, view, 2.99).unwrap(), None);
}

#[test]
fn selection_reports_each_entry_face_for_full_cube_bounds() {
    let mut world = SyntheticFlatWorld::empty();
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    let cases = [
        ([-2.0, 1.5, 0.5], [1.0, 0.0, 0.0], RayFace::West),
        ([2.0, 1.5, 0.5], [-1.0, 0.0, 0.0], RayFace::East),
        ([0.5, -1.0, 0.5], [0.0, 1.0, 0.0], RayFace::Down),
        ([0.5, 3.0, 0.5], [0.0, -1.0, 0.0], RayFace::Up),
        ([0.5, 1.5, -2.0], [0.0, 0.0, 1.0], RayFace::North),
        ([0.5, 1.5, 2.0], [0.0, 0.0, -1.0], RayFace::South),
    ];
    for (origin, direction, expected_face) in cases {
        let hit = select_block(&world, ray(origin, direction), 10.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.face, Some(expected_face));
        assert_eq!(hit.block, BlockPos::new(0, 1, 0));
    }
}

#[test]
fn selection_handles_parallel_miss_and_inside_origin_without_fabricated_face() {
    let mut world = SyntheticFlatWorld::empty();
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    assert_eq!(
        select_block(&world, ray([-2.0, 1.5, 2.0], [0.0, 0.0, 1.0]), 10.0).unwrap(),
        None
    );
    let inside = select_block(&world, ray([0.5, 1.5, 0.5], [1.0, 0.0, 0.0]), 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(inside.t, 0.0);
    assert_eq!(inside.face, None);
}

#[test]
fn break_and_place_mutate_only_a_current_selection_and_adjacent_empty_block() {
    let mut world = SyntheticFlatWorld::empty();
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    let hit = select_block(&world, ray([0.5, 1.5, 2.0], [0.0, 0.0, -1.0]), 10.0)
        .unwrap()
        .unwrap();
    let revision = world.revision();
    assert_eq!(
        place_adjacent(&mut world, hit, SYNTHETIC_STONE),
        Ok(BlockPos::new(0, 1, 1))
    );
    assert_eq!(
        world.block(BlockPos::new(0, 1, 1)),
        rustcraft_core::debug_world::BlockQuery::Loaded(SYNTHETIC_STONE)
    );
    assert_eq!(world.revision(), revision + 1);

    let fresh_hit = select_block(&world, ray([0.5, 1.5, 2.0], [0.0, 0.0, -1.0]), 10.0)
        .unwrap()
        .unwrap();
    break_block(&mut world, fresh_hit).unwrap();
    assert_eq!(
        world.block(fresh_hit.block),
        rustcraft_core::debug_world::BlockQuery::Loaded(SYNTHETIC_AIR)
    );

    assert_eq!(
        break_block(&mut world, fresh_hit),
        Err(DebugWorldError::StaleSelection)
    );
}

#[test]
fn place_rejects_missing_face_occupied_and_fixture_boundary_targets() {
    let mut world = SyntheticFlatWorld::empty();
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    let inside = select_block(&world, ray([0.5, 1.5, 0.5], [1.0, 0.0, 0.0]), 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(
        place_adjacent(&mut world, inside, SYNTHETIC_STONE),
        Err(DebugWorldError::MissingFace)
    );
    assert_eq!(
        place_adjacent(&mut world, inside, SYNTHETIC_AIR),
        Err(DebugWorldError::AirPlacement)
    );

    let south_hit = select_block(&world, ray([0.5, 1.5, 2.0], [0.0, 0.0, -1.0]), 10.0)
        .unwrap()
        .unwrap();
    world
        .set_block(BlockPos::new(0, 1, 1), SYNTHETIC_STONE)
        .unwrap();
    assert_eq!(
        place_adjacent(&mut world, south_hit, SYNTHETIC_STONE),
        Err(DebugWorldError::Occupied)
    );

    world
        .set_block(BlockPos::new(-4, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    let edge_hit = select_block(&world, ray([-6.0, 1.5, 0.5], [1.0, 0.0, 0.0]), 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(edge_hit.block, BlockPos::new(-4, 1, 0));
    assert_eq!(
        place_adjacent(&mut world, edge_hit, SYNTHETIC_STONE),
        Err(DebugWorldError::Unloaded)
    );
}

#[test]
fn camera_ray_selection_rejects_invalid_max_parameter() {
    let world = SyntheticFlatWorld::empty();
    assert!(
        select_block(
            &world,
            ray([0.5, 3.0, 0.5], [0.0, -1.0, 0.0]),
            f64::INFINITY
        )
        .is_err()
    );
    assert_eq!(
        select_block(&world, ray([0.5, 3.0, 0.5], [0.0, -1.0, 0.0]), -1.0),
        Err(rustcraft_core::math::RayError::InvalidRange)
    );
    assert_eq!(BlockState::from_raw(0), SYNTHETIC_AIR);
}
