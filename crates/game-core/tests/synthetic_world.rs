use rustcraft_core::{
    blocks::BlockState,
    debug_world::{
        BlockQuery, DebugWorldError, SYNTHETIC_AIR, SYNTHETIC_STONE, SyntheticFlatWorld,
    },
    world::BlockPos,
};

#[test]
fn synthetic_world_reports_loaded_unloaded_and_vertical_bounds() {
    let world = SyntheticFlatWorld::new();
    assert_eq!(world.origin(), BlockPos::new(-4, 0, -4));
    assert_eq!(
        world.block(BlockPos::new(-4, 0, -4)),
        BlockQuery::Loaded(SYNTHETIC_STONE)
    );
    assert_eq!(
        world.block(BlockPos::new(3, 0, 3)),
        BlockQuery::Loaded(SYNTHETIC_STONE)
    );
    assert_eq!(
        world.block(BlockPos::new(0, 1, 0)),
        BlockQuery::Loaded(SYNTHETIC_AIR)
    );
    assert_eq!(world.block(BlockPos::new(-5, 0, 0)), BlockQuery::Unloaded);
    assert_eq!(world.block(BlockPos::new(4, 0, 0)), BlockQuery::Unloaded);
    assert_eq!(
        world.block(BlockPos::new(0, -1, 0)),
        BlockQuery::OutOfBounds
    );
    assert_eq!(world.block(BlockPos::new(0, 4, 0)), BlockQuery::OutOfBounds);
    assert_eq!(
        world.block(BlockPos::new(i32::MIN, 0, 0)),
        BlockQuery::Unloaded
    );
}

#[test]
fn empty_fixture_and_mutations_update_revision_only_when_state_changes() {
    let mut world = SyntheticFlatWorld::empty();
    assert_eq!(world.revision(), 0);
    assert_eq!(
        world.block(BlockPos::new(0, 0, 0)),
        BlockQuery::Loaded(SYNTHETIC_AIR)
    );

    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    assert_eq!(world.revision(), 1);
    assert_eq!(
        world.block(BlockPos::new(0, 1, 0)),
        BlockQuery::Loaded(SYNTHETIC_STONE)
    );

    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    assert_eq!(world.revision(), 1, "same-state write must be a no-op");
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_AIR)
        .unwrap();
    assert_eq!(world.revision(), 2);
}

#[test]
fn mutations_reject_unloaded_and_out_of_bounds_positions_without_revision_change() {
    let mut world = SyntheticFlatWorld::empty();
    assert_eq!(
        world.set_block(BlockPos::new(4, 0, 0), SYNTHETIC_STONE),
        Err(DebugWorldError::Unloaded)
    );
    assert_eq!(
        world.set_block(BlockPos::new(0, 4, 0), SYNTHETIC_STONE),
        Err(DebugWorldError::OutOfBounds)
    );
    assert_eq!(world.revision(), 0);
}

#[test]
fn state_constants_use_only_the_synthetic_fixture_registry_values() {
    assert_eq!(SYNTHETIC_AIR, BlockState::from_raw(0));
    assert_eq!(SYNTHETIC_STONE, BlockState::from_raw(1));
}
