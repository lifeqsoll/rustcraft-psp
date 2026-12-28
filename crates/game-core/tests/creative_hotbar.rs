use rustcraft_core::{
    blocks::BlockState,
    inventory::{
        CREATIVE_CATALOG, CreativeHotbar, CreativeInventory, CreativeInventoryAction,
        CreativeInventorySelection, ItemStack,
    },
};

#[test]
fn creative_hotbar_starts_with_nine_real_block_stacks() {
    let hotbar = CreativeHotbar::default();

    assert_eq!(hotbar.selected_slot(), 0);
    assert_eq!(hotbar.slots().len(), 9);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );
    assert_eq!(hotbar.selected_stack().unwrap().count(), 64);
    assert_eq!(
        hotbar.slots()[1].unwrap().block_state().unwrap(),
        BlockState::from_raw(2)
    );
    assert_eq!(
        hotbar.slots()[2].unwrap().block_state().unwrap(),
        BlockState::from_raw(3)
    );
}

#[test]
fn starter_catalog_selects_cobblestone_and_oak_planks() {
    assert!(CREATIVE_CATALOG.contains(&BlockState::from_raw(4)));
    assert!(CREATIVE_CATALOG.contains(&BlockState::from_raw(5)));

    let mut inventory = CreativeInventory::default();
    inventory.move_cursor(1, 0);
    inventory.move_cursor(1, 0);
    inventory.move_cursor(1, 0);
    assert_eq!(inventory.selected_block_state(), BlockState::from_raw(4));
    inventory.move_cursor(1, 0);
    assert_eq!(inventory.selected_block_state(), BlockState::from_raw(5));

    let hotbar = CreativeHotbar::default();
    assert_eq!(
        hotbar.slots()[0].unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );
    assert_eq!(
        hotbar.slots()[8].unwrap().block_state().unwrap(),
        BlockState::from_raw(16)
    );
}

#[test]
fn selecting_a_hotbar_slot_changes_the_active_item_and_rejects_invalid_slots() {
    let mut hotbar = CreativeHotbar::default();

    hotbar.select(8).unwrap();
    assert_eq!(hotbar.selected_slot(), 8);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(16)
    );

    hotbar.select(0).unwrap();
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );

    assert!(hotbar.select(9).is_err());
    assert_eq!(hotbar.selected_slot(), 0);
}

#[test]
fn creative_hotbar_retains_stack_count_when_the_selected_state_is_used() {
    let hotbar = CreativeHotbar::default();
    let selected = hotbar.selected_stack().unwrap();

    assert_eq!(selected.block_state().unwrap(), BlockState::from_raw(1));
    assert_eq!(selected.count(), 64);
    assert_eq!(hotbar.selected_stack().unwrap().count(), 64);
}

#[test]
fn dropping_one_item_only_decrements_the_selected_hotbar_stack() {
    let mut hotbar = CreativeHotbar::default();
    hotbar.select(2).unwrap();

    let dropped = hotbar.drop_selected_one().unwrap();

    assert_eq!(dropped.block_state().unwrap(), BlockState::from_raw(3));
    assert_eq!(dropped.count(), 1);
    assert_eq!(hotbar.slots()[2].unwrap().count(), 63);
    assert_eq!(hotbar.slots()[1].unwrap().count(), 64);
}

#[test]
fn dropping_the_selected_single_item_empties_the_slot_and_cannot_drop_twice() {
    let mut slots = [None; 9];
    slots[4] = Some(ItemStack::new(BlockState::from_raw(12), 1).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 4).unwrap();

    let dropped = hotbar.drop_selected_one().unwrap();

    assert_eq!(dropped.block_state().unwrap(), BlockState::from_raw(12));
    assert_eq!(dropped.count(), 1);
    assert_eq!(hotbar.slots()[4], None);
    assert_eq!(hotbar.drop_selected_one(), None);
}

#[test]
fn dropping_a_stack_returns_its_count_and_empties_only_the_selected_slot() {
    let mut slots = [None; 9];
    slots[3] = Some(ItemStack::new(BlockState::from_raw(14), 17).unwrap());
    slots[8] = Some(ItemStack::new(BlockState::from_raw(16), 64).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 3).unwrap();

    let dropped = hotbar.drop_selected_stack().unwrap();

    assert_eq!(dropped.block_state().unwrap(), BlockState::from_raw(14));
    assert_eq!(dropped.count(), 17);
    assert_eq!(hotbar.slots()[3], None);
    assert_eq!(hotbar.slots()[8], slots[8]);
}

#[test]
fn dropping_from_an_empty_selected_slot_has_no_effect() {
    let mut slots = [None; 9];
    slots[6] = Some(ItemStack::new(BlockState::from_raw(1), 5).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 0).unwrap();

    assert_eq!(hotbar.drop_selected_one(), None);
    assert_eq!(hotbar.drop_selected_stack(), None);
    assert_eq!(hotbar.slots(), &slots);
}

#[test]
fn collecting_a_dropped_stack_merges_then_uses_empty_slots() {
    let mut slots = [None; 9];
    slots[0] = Some(ItemStack::new(BlockState::from_raw(3), 60).unwrap());
    slots[1] = Some(ItemStack::new(BlockState::from_raw(1), 10).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 0).unwrap();
    let dropped = ItemStack::new(BlockState::from_raw(3), 64).unwrap();

    let leftover = hotbar.collect_stack(dropped);

    assert_eq!(leftover, None);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    assert_eq!(
        hotbar.slots()[2].unwrap(),
        ItemStack::new(BlockState::from_raw(3), 60).unwrap()
    );
    assert_eq!(hotbar.slots()[1], slots[1]);
}

#[test]
fn collecting_into_a_full_hotbar_returns_the_uncollected_remainder() {
    let mut slots = core::array::from_fn(|index| {
        Some(ItemStack::new(BlockState::from_raw(index as u16 + 1), 64).unwrap())
    });
    slots[0] = Some(ItemStack::new(BlockState::from_raw(12), 63).unwrap());
    let mut hotbar = CreativeHotbar::from_slots(slots, 0).unwrap();

    let leftover = hotbar.collect_stack(ItemStack::new(BlockState::from_raw(12), 10).unwrap());

    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    assert_eq!(
        leftover.unwrap().block_state().unwrap(),
        BlockState::from_raw(12)
    );
    assert_eq!(leftover.unwrap().count(), 9);
}

#[test]
fn creative_hotbar_restores_saved_stack_slots_and_selection() {
    let stacks = [
        Some(ItemStack::new(BlockState::from_raw(1), 12).unwrap()),
        None,
        Some(ItemStack::new(BlockState::from_raw(12), 3).unwrap()),
        None,
        None,
        None,
        None,
        None,
        Some(ItemStack::new(BlockState::from_raw(16), 1).unwrap()),
    ];
    let hotbar = CreativeHotbar::from_slots(stacks, 8).unwrap();

    assert_eq!(hotbar.slots(), &stacks);
    assert_eq!(hotbar.selected_slot(), 8);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(16)
    );
    assert_eq!(hotbar.selected_stack().unwrap().count(), 1);
    assert!(CreativeHotbar::from_slots(stacks, 9).is_err());
    assert!(ItemStack::new(BlockState::from_raw(1), 0).is_err());
    assert!(ItemStack::new(BlockState::from_raw(1), 65).is_err());
}

#[test]
fn creative_inventory_picks_up_and_places_a_full_stack_through_the_cursor() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();
    inventory.move_cursor(1, 0);

    assert_eq!(
        inventory.click_left(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(inventory.carried_stack().unwrap().count(), 64);
    move_inventory_cursor_to_hotbar(&mut inventory, 1);
    inventory.click_left(&mut hotbar);

    assert_eq!(
        hotbar.slots()[1].unwrap().block_state().unwrap(),
        BlockState::from_raw(2)
    );
    assert_eq!(hotbar.slots()[1].unwrap().count(), 64);
    assert_eq!(inventory.carried_stack(), None);
}

#[test]
fn creative_inventory_cursor_moves_in_a_bounded_nine_by_five_catalog() {
    let mut inventory = CreativeInventory::default();

    inventory.move_cursor(-1, 0);
    assert_eq!(inventory.cursor_slot(), 0);

    inventory.move_cursor(1, 1);
    assert_eq!(inventory.cursor_slot(), 10);

    inventory.move_cursor(1, 1);
    assert_eq!(inventory.cursor_slot(), 20);

    inventory.move_cursor(1, 1);
    assert_eq!(inventory.cursor_slot(), 30);
}

#[test]
fn creative_inventory_one_item_action_keeps_the_selected_hotbar_slot_unchanged() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::default();
    inventory.move_cursor(0, 1);
    for _ in 0..7 {
        inventory.move_cursor(1, 0);
    }

    inventory.click_cross(&mut hotbar);

    assert_eq!(hotbar.selected_slot(), 0);
    assert_eq!(
        hotbar.selected_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );
    assert_eq!(hotbar.selected_stack().unwrap().count(), 64);
    assert_eq!(
        inventory.carried_stack().unwrap().block_state().unwrap(),
        inventory.selected_block_state()
    );
    assert_eq!(inventory.carried_stack().unwrap().count(), 1);
}

#[test]
fn cross_moves_one_catalog_item_to_an_empty_hotbar_slot_without_replacing_items() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();

    assert_eq!(
        inventory.click_cross(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(inventory.carried_stack().unwrap().count(), 1);
    move_inventory_cursor_to_hotbar(&mut inventory, 0);
    assert_eq!(
        inventory.click_cross(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(inventory.carried_stack(), None);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 1);

    move_inventory_cursor_to_catalog(&mut inventory, 1);
    inventory.click_cross(&mut hotbar);
    move_inventory_cursor_to_hotbar(&mut inventory, 0);
    assert_eq!(
        inventory.click_cross(&mut hotbar),
        CreativeInventoryAction::Unchanged
    );
    assert_eq!(
        hotbar.slots()[0].unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );
    assert_eq!(
        inventory.carried_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(2)
    );
}

#[test]
fn left_trigger_picks_and_merges_stacks_and_swaps_a_valid_incompatible_stack() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();

    assert_eq!(
        inventory.click_left(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(inventory.carried_stack().unwrap().count(), 64);
    move_inventory_cursor_to_hotbar(&mut inventory, 0);
    inventory.click_left(&mut hotbar);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    inventory.click_cross(&mut hotbar);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 63);
    assert_eq!(inventory.carried_stack().unwrap().count(), 1);
    inventory.click_left(&mut hotbar);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    assert_eq!(inventory.carried_stack(), None);

    move_inventory_cursor_to_catalog(&mut inventory, 1);
    inventory.click_left(&mut hotbar);
    move_inventory_cursor_to_hotbar(&mut inventory, 0);
    assert_eq!(
        inventory.click_left(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(
        hotbar.slots()[0].unwrap().block_state().unwrap(),
        BlockState::from_raw(2)
    );
    assert_eq!(
        inventory.carried_stack().unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );
}

#[test]
fn right_trigger_picks_the_rounded_up_half_of_a_stack() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();
    inventory.move_cursor(1, 0);
    for _ in 0..3 {
        inventory.click_cross(&mut hotbar);
    }
    move_inventory_cursor_to_hotbar(&mut inventory, 1);
    inventory.click_left(&mut hotbar);

    assert_eq!(hotbar.slots()[1].unwrap().count(), 3);
    assert_eq!(
        inventory.click_right(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(hotbar.slots()[1].unwrap().count(), 1);
    assert_eq!(inventory.carried_stack().unwrap().count(), 2);

    inventory.move_cursor(1, 0);
    inventory.click_left(&mut hotbar);
    assert_eq!(hotbar.slots()[2].unwrap().count(), 2);
    inventory.move_cursor(-1, 0);
    assert_eq!(
        inventory.quick_transfer(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(hotbar.slots()[1], None);
    assert_eq!(hotbar.slots()[2].unwrap().count(), 3);
}

#[test]
fn item_counts_are_bounded_and_preserved_while_merging() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();
    for _ in 0..64 {
        assert_eq!(
            inventory.click_cross(&mut hotbar),
            CreativeInventoryAction::Changed
        );
    }
    assert_eq!(
        inventory.click_cross(&mut hotbar),
        CreativeInventoryAction::Unchanged
    );
    move_inventory_cursor_to_hotbar(&mut inventory, 0);
    inventory.click_left(&mut hotbar);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    inventory.click_cross(&mut hotbar);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 63);
    assert_eq!(inventory.carried_stack().unwrap().count(), 1);
    inventory.click_left(&mut hotbar);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    assert_eq!(inventory.carried_stack(), None);
}

#[test]
fn quick_transfer_moves_catalog_stacks_to_the_first_empty_hotbar_slot() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();

    assert_eq!(
        inventory.quick_transfer(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    inventory.move_cursor(1, 0);
    assert_eq!(
        inventory.quick_transfer(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(
        hotbar.slots()[0].unwrap().block_state().unwrap(),
        BlockState::from_raw(1)
    );
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
    assert_eq!(
        hotbar.slots()[1].unwrap().block_state().unwrap(),
        BlockState::from_raw(2)
    );
    assert_eq!(hotbar.slots()[1].unwrap().count(), 64);
    assert_eq!(inventory.carried_stack(), None);
}

#[test]
fn quick_transfer_preserves_a_carried_stack_while_copying_from_the_catalog() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();
    inventory.click_cross(&mut hotbar);

    assert_eq!(
        inventory.quick_transfer(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(inventory.carried_stack().unwrap().count(), 1);
    assert_eq!(hotbar.slots()[0].unwrap().count(), 64);
}

#[test]
fn inventory_cursor_reaches_all_nine_hotbar_targets_and_returns_to_catalog() {
    let mut inventory = CreativeInventory::default();

    move_inventory_cursor_to_hotbar(&mut inventory, 8);
    assert_eq!(inventory.selection(), CreativeInventorySelection::Hotbar(8));
    inventory.move_cursor(0, -1);
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Catalog(last_catalog_row_index(
            inventory.catalog_item_count(),
            8,
        ))
    );
}

#[test]
fn inventory_cursor_keeps_diagonal_movement_when_leaving_the_hotbar_row() {
    let mut inventory = CreativeInventory::default();
    move_inventory_cursor_to_hotbar(&mut inventory, 8);

    inventory.move_cursor(-1, -1);

    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Catalog(last_catalog_row_index(
            inventory.catalog_item_count(),
            7,
        ))
    );
}

fn last_catalog_row_index(catalog_count: usize, column: u8) -> u8 {
    let last_row_start = catalog_count.saturating_sub(1) / 9 * 9;
    last_row_start
        .saturating_add(usize::from(column))
        .min(catalog_count.saturating_sub(1)) as u8
}

fn move_inventory_cursor_to_hotbar(inventory: &mut CreativeInventory, slot: u8) {
    while !matches!(inventory.selection(), CreativeInventorySelection::Hotbar(_)) {
        inventory.move_cursor(0, 1);
    }
    loop {
        let selected = match inventory.selection() {
            CreativeInventorySelection::Hotbar(selected) => selected,
            CreativeInventorySelection::Catalog(_) | CreativeInventorySelection::Tab(_) => {
                unreachable!()
            }
        };
        if selected == slot {
            break;
        }
        inventory.move_cursor(i8::from(slot > selected) - i8::from(slot < selected), 0);
    }
}

fn move_inventory_cursor_to_catalog(inventory: &mut CreativeInventory, slot: u8) {
    while !matches!(
        inventory.selection(),
        CreativeInventorySelection::Catalog(_)
    ) {
        inventory.move_cursor(0, -1);
    }
    loop {
        let selected = match inventory.selection() {
            CreativeInventorySelection::Catalog(selected) => selected,
            CreativeInventorySelection::Hotbar(_) => unreachable!(),
            CreativeInventorySelection::Tab(_) => unreachable!(),
        };
        if selected == slot {
            break;
        }
        let column_delta = i8::from(slot % 9 > selected % 9) - i8::from(slot % 9 < selected % 9);
        let row_delta = i8::from(slot / 9 > selected / 9) - i8::from(slot / 9 < selected / 9);
        inventory.move_cursor(column_delta, row_delta);
    }
}
