use rustcraft_core::{
    blocks::BlockState,
    inventory::{CreativeHotbar, CreativeInventory},
};

#[test]
fn creative_hotbar_starts_with_nine_real_block_stacks() {
    let hotbar = CreativeHotbar::default();

    assert_eq!(hotbar.selected_slot(), 0);
    assert_eq!(hotbar.slots().len(), 9);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state(),
        BlockState::from_raw(1)
    );
    assert_eq!(hotbar.selected_stack().unwrap().count(), 64);
    assert_eq!(
        hotbar.slots()[1].unwrap().block_state(),
        BlockState::from_raw(2)
    );
    assert_eq!(
        hotbar.slots()[2].unwrap().block_state(),
        BlockState::from_raw(3)
    );
}

#[test]
fn selecting_a_hotbar_slot_changes_the_active_item_and_rejects_invalid_slots() {
    let mut hotbar = CreativeHotbar::default();

    hotbar.select(8).unwrap();
    assert_eq!(hotbar.selected_slot(), 8);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state(),
        BlockState::from_raw(16)
    );

    hotbar.select(0).unwrap();
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state(),
        BlockState::from_raw(1)
    );

    assert!(hotbar.select(9).is_err());
    assert_eq!(hotbar.selected_slot(), 0);
}

#[test]
fn creative_hotbar_retains_stack_count_when_the_selected_state_is_used() {
    let hotbar = CreativeHotbar::default();
    let selected = hotbar.selected_stack().unwrap();

    assert_eq!(selected.block_state(), BlockState::from_raw(1));
    assert_eq!(selected.count(), 64);
    assert_eq!(hotbar.selected_stack().unwrap().count(), 64);
}

#[test]
fn creative_inventory_full_stack_action_equips_sixty_four_items() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::default();
    inventory.move_cursor(1, 0);

    inventory.equip_selected_stack(&mut hotbar);

    assert_eq!(
        hotbar.selected_stack().unwrap().block_state(),
        BlockState::from_raw(2)
    );
    assert_eq!(hotbar.selected_stack().unwrap().count(), 64);
}

#[test]
fn creative_inventory_cursor_moves_in_a_bounded_three_by_three_catalog() {
    let mut inventory = CreativeInventory::default();

    inventory.move_cursor(-1, -1);
    assert_eq!(inventory.cursor_slot(), 0);

    inventory.move_cursor(1, 1);
    assert_eq!(inventory.cursor_slot(), 4);

    inventory.move_cursor(1, 1);
    assert_eq!(inventory.cursor_slot(), 8);

    inventory.move_cursor(1, 1);
    assert_eq!(inventory.cursor_slot(), 8);
}

#[test]
fn creative_inventory_equips_the_highlighted_catalog_stack_to_the_selected_hotbar_slot() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::default();
    hotbar.select(2).unwrap();
    inventory.move_cursor(1, 1);
    inventory.move_cursor(1, 1);

    inventory.equip_selected(&mut hotbar);

    assert_eq!(hotbar.selected_slot(), 2);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state(),
        BlockState::from_raw(16)
    );
    assert_eq!(hotbar.selected_stack().unwrap().count(), 1);
}
