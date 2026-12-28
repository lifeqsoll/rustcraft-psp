use rustcraft_core::{
    blocks::BlockState,
    dropped_items::{
        DroppedItemError, DroppedItemPool, ITEM_DESPAWN_TICKS, PLAYER_DROP_PICKUP_DELAY_TICKS,
    },
    inventory::{CreativeHotbar, ItemStack},
    math::{Aabb, DVec3},
};

#[test]
fn pool_preserves_stack_position_and_rejects_overflow_without_replacing_items() {
    let mut drops = DroppedItemPool::<1>::new();
    let stack = ItemStack::new(BlockState::from_raw(3), 37).unwrap();
    let position = DVec3::new(2.5, 4.0, -1.25);

    drops
        .spawn(stack, position, DVec3::new(0.0, 0.0, 0.0), 10)
        .unwrap();

    assert!(drops.is_full());
    assert_eq!(drops.items()[0].unwrap().stack(), stack);
    assert_eq!(drops.items()[0].unwrap().position(), position);
    assert_eq!(
        drops.spawn(
            ItemStack::new(BlockState::from_raw(1), 1).unwrap(),
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            0,
        ),
        Err(DroppedItemError::Capacity)
    );
    assert_eq!(drops.items()[0].unwrap().stack(), stack);
}

#[test]
fn item_falls_with_legacy_gravity_and_horizontal_drag() {
    let mut drops = DroppedItemPool::<2>::new();
    drops
        .spawn(
            ItemStack::new(BlockState::from_raw(12), 1).unwrap(),
            DVec3::new(0.0, 10.0, 0.0),
            DVec3::new(0.1, 0.0, -0.2),
            0,
        )
        .unwrap();

    drops.tick(&[]).unwrap();

    let item = drops.items()[0].unwrap();
    assert!((item.position().x - 0.1).abs() < 1.0e-9);
    assert!((item.position().y - 9.96).abs() < 1.0e-9);
    assert!((item.position().z + 0.2).abs() < 1.0e-9);
    assert!((item.velocity().x - 0.098).abs() < 1.0e-9);
    assert!((item.velocity().z + 0.196).abs() < 1.0e-9);
}

#[test]
fn item_lands_on_collision_boxes_and_stops_vertical_motion() {
    let floor = Aabb::new(DVec3::new(-2.0, -0.5, -2.0), DVec3::new(2.0, 0.0, 2.0)).unwrap();
    let mut drops = DroppedItemPool::<1>::new();
    drops
        .spawn(
            ItemStack::new(BlockState::from_raw(1), 2).unwrap(),
            DVec3::new(0.0, 0.25, 0.0),
            DVec3::new(0.0, -0.2, 0.0),
            0,
        )
        .unwrap();

    drops.tick(&[floor]).unwrap();

    let item = drops.items()[0].unwrap();
    assert!(item.on_ground());
    assert!((item.position().y - 0.125).abs() < 1.0e-9);
    assert_eq!(item.velocity().y, 0.0);
}

#[test]
fn pickup_delay_is_honored_and_collected_items_merge_into_the_hotbar() {
    let mut drops = DroppedItemPool::<2>::new();
    let stack = ItemStack::new(BlockState::from_raw(3), 8).unwrap();
    drops
        .spawn(
            stack,
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            2,
        )
        .unwrap();
    let mut slots = [None; 9];
    slots[0] = Some(ItemStack::new(BlockState::from_raw(3), 60).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 0).unwrap();

    assert_eq!(
        drops.collect_near(DVec3::new(0.0, 0.0, 0.0), &mut hotbar),
        0
    );
    drops.tick(&[]).unwrap();
    assert_eq!(
        drops.collect_near(DVec3::new(0.0, 0.0, 0.0), &mut hotbar),
        0
    );
    drops.tick(&[]).unwrap();

    assert_eq!(
        drops.collect_near(DVec3::new(0.0, 0.0, 0.0), &mut hotbar),
        8
    );
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    assert_eq!(hotbar.slots()[1].unwrap().count(), 4);
    assert!(drops.items()[0].is_none());
}

#[test]
fn a_partially_collected_stack_remains_in_the_world() {
    let mut drops = DroppedItemPool::<1>::new();
    drops
        .spawn(
            ItemStack::new(BlockState::from_raw(12), 10).unwrap(),
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            0,
        )
        .unwrap();
    let mut slots = core::array::from_fn(|index| {
        Some(ItemStack::new(BlockState::from_raw(index as u16 + 1), 64).unwrap())
    });
    slots[0] = Some(ItemStack::new(BlockState::from_raw(12), 60).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 0).unwrap();

    assert_eq!(
        drops.collect_near(DVec3::new(0.0, 0.0, 0.0), &mut hotbar),
        4
    );
    assert_eq!(drops.items()[0].unwrap().stack().count(), 6);
}

#[test]
fn one_item_drop_transfers_exactly_one_item_from_the_selected_slot_into_the_world() {
    let mut drops = DroppedItemPool::<2>::new();
    let mut hotbar = CreativeHotbar::default();
    hotbar.select(4).unwrap();
    let selected = hotbar.selected_stack().unwrap();

    assert!(
        drops
            .drop_selected_one(
                &mut hotbar,
                DVec3::new(2.0, 3.0, 4.0),
                DVec3::new(0.0, 0.1, 0.0),
                40,
            )
            .unwrap()
    );

    assert_eq!(hotbar.selected_stack().unwrap().count(), 63);
    assert_eq!(
        drops.items()[0].unwrap().stack().block_state().unwrap(),
        selected.block_state().unwrap()
    );
    assert_eq!(drops.items()[0].unwrap().stack().count(), 1);
}

#[test]
fn full_stack_drop_is_atomic_when_the_bounded_entity_pool_is_full() {
    let mut drops = DroppedItemPool::<1>::new();
    drops
        .spawn(
            ItemStack::new(BlockState::from_raw(1), 1).unwrap(),
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            0,
        )
        .unwrap();
    let mut hotbar = CreativeHotbar::default();
    hotbar.select(5).unwrap();
    let before = hotbar.selected_stack();

    assert_eq!(
        drops.drop_selected_stack(
            &mut hotbar,
            DVec3::new(2.0, 3.0, 4.0),
            DVec3::new(0.0, 0.1, 0.0),
            40,
        ),
        Err(DroppedItemError::Capacity)
    );
    assert_eq!(hotbar.selected_stack(), before);
    assert_eq!(drops.active_count(), 1);
}

#[test]
fn a_drop_uses_the_original_player_pickup_delay_and_despawn_age() {
    assert_eq!(PLAYER_DROP_PICKUP_DELAY_TICKS, 40);
    assert_eq!(ITEM_DESPAWN_TICKS, 6_000);

    let mut drops = DroppedItemPool::<1>::new();
    drops
        .spawn(
            ItemStack::new(BlockState::from_raw(1), 1).unwrap(),
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            PLAYER_DROP_PICKUP_DELAY_TICKS,
        )
        .unwrap();
    for _ in 0..ITEM_DESPAWN_TICKS {
        drops.tick(&[]).unwrap();
    }
    assert_eq!(drops.active_count(), 0);
}

#[test]
fn an_invalid_drop_position_does_not_remove_the_selected_stack() {
    let mut drops = DroppedItemPool::<1>::new();
    let mut hotbar = CreativeHotbar::default();
    let before = hotbar.selected_stack();

    assert_eq!(
        drops.drop_selected_stack(
            &mut hotbar,
            DVec3::new(f64::NAN, 0.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
            PLAYER_DROP_PICKUP_DELAY_TICKS,
        ),
        Err(DroppedItemError::InvalidPosition)
    );
    assert_eq!(hotbar.selected_stack(), before);
    assert_eq!(drops.active_count(), 0);
}
