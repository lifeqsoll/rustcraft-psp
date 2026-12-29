use rustcraft_core::blocks::BlockState;
use rustcraft_core::inventory::{
    BucketKind, CREATIVE_CATALOG, CREATIVE_GRID_COLUMNS, CREATIVE_GRID_ROWS,
    CREATIVE_SCROLLBAR_TRAVEL, CreativeHotbar, CreativeInventory, CreativeInventoryAction,
    CreativeInventorySelection, CreativeInventoryTab, ItemKind,
};

#[test]
fn available_catalog_fills_a_nine_by_five_grid_and_scrolls_to_the_end() {
    let mut inventory = CreativeInventory::default();

    assert_eq!(CREATIVE_GRID_COLUMNS, 9);
    assert_eq!(CREATIVE_GRID_ROWS, 5);
    assert!(CREATIVE_CATALOG.len() > 45);
    assert_eq!(inventory.catalog_item_count(), CREATIVE_CATALOG.len() + 3);
    assert!(inventory.visible_catalog_item(0).is_some());
    assert!(inventory.visible_catalog_item(44).is_some());
    assert!(inventory.visible_catalog_item(45).is_none());
    assert_eq!(inventory.scroll_row(), 0);
    assert_eq!(inventory.scrollbar_thumb_offset(), 0);

    for _ in 0..(inventory.catalog_item_count() / CREATIVE_GRID_COLUMNS) {
        inventory.move_cursor(0, 1);
    }
    for _ in 0..(inventory.catalog_item_count() % CREATIVE_GRID_COLUMNS) {
        inventory.move_cursor(1, 0);
    }
    let last_catalog_index = inventory.catalog_item_count() - 1;
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Catalog(last_catalog_index as u8)
    );
    assert_eq!(inventory.scroll_row(), 4);
    assert_eq!(
        inventory.visible_catalog_item(0),
        Some(CREATIVE_CATALOG[36])
    );
    assert_eq!(inventory.visible_catalog_item(44), None);
    assert_eq!(
        inventory.scrollbar_thumb_offset(),
        CREATIVE_SCROLLBAR_TRAVEL
    );
    inventory.move_cursor(0, 1);
    assert_eq!(inventory.selection(), CreativeInventorySelection::Hotbar(3));
    for _ in 0..5 {
        inventory.move_cursor(1, 0);
    }
    assert_eq!(inventory.selection(), CreativeInventorySelection::Hotbar(8));
}

#[test]
fn every_catalog_item_can_be_selected_in_the_scrolling_grid() {
    let catalog_len = CreativeInventory::default().catalog_item_count();
    for index in 0..catalog_len {
        let mut inventory = CreativeInventory::default();
        for _ in 0..index / CREATIVE_GRID_COLUMNS {
            inventory.move_cursor(0, 1);
        }
        for _ in 0..index % CREATIVE_GRID_COLUMNS {
            inventory.move_cursor(1, 0);
        }

        assert_eq!(
            inventory.selection(),
            CreativeInventorySelection::Catalog(index as u8)
        );
        let expected = inventory.catalog_entry(index as u8).unwrap();
        assert_eq!(inventory.selected_item_kind(), Some(expected));
        let visible_cell = index - usize::from(inventory.scroll_row()) * CREATIVE_GRID_COLUMNS;
        assert_eq!(
            inventory.visible_catalog_entry(visible_cell),
            Some(expected)
        );
    }
}

#[test]
fn torch_is_selectable_from_the_decoration_catalog() {
    let mut inventory = CreativeInventory::default();
    inventory.move_cursor(0, -1);
    inventory.move_cursor(1, 0);
    inventory.move_cursor(1, 0);
    inventory.move_cursor(0, 1);

    assert_eq!(inventory.tab(), CreativeInventoryTab::Decoration);
    let torch = BlockState::from_raw(50);
    let index = (0..inventory.catalog_item_count())
        .find(|index| inventory.visible_catalog_item(*index) == Some(torch))
        .expect("torch should be available in the decoration tab");
    for _ in 0..index / CREATIVE_GRID_COLUMNS {
        inventory.move_cursor(0, 1);
    }
    for _ in 0..index % CREATIVE_GRID_COLUMNS {
        inventory.move_cursor(1, 0);
    }
    assert_eq!(inventory.selected_block_state(), torch);
}

#[test]
fn already_supported_cube_blocks_are_selectable_from_building_catalog() {
    let expected = [19, 22, 48, 58, 46, 47].map(BlockState::from_raw);
    let mut inventory = CreativeInventory::default();
    inventory.move_cursor(0, -1);
    inventory.move_cursor(1, 0);
    inventory.move_cursor(0, 1);

    assert_eq!(inventory.tab(), CreativeInventoryTab::Building);
    let mut found = [false; 6];
    let rows = inventory
        .catalog_item_count()
        .div_ceil(CREATIVE_GRID_COLUMNS);
    for row in 0..rows {
        let items_in_row = (inventory.catalog_item_count() - row * CREATIVE_GRID_COLUMNS)
            .min(CREATIVE_GRID_COLUMNS);
        for column in 0..items_in_row {
            let selected = inventory.selected_block_state();
            for (index, state) in expected.iter().enumerate() {
                found[index] |= selected == *state;
            }
            if column + 1 < items_in_row {
                inventory.move_cursor(1, 0);
            }
        }
        if row + 1 < rows {
            for _ in 1..CREATIVE_GRID_COLUMNS {
                inventory.move_cursor(-1, 0);
            }
            inventory.move_cursor(0, 1);
        }
    }

    assert_eq!(found, [true; 6]);
}

#[test]
fn mushroom_blocks_are_selectable_from_building_catalog() {
    for expected in [BlockState::from_raw(39), BlockState::from_raw(40)] {
        let mut inventory = CreativeInventory::default();
        inventory.move_cursor(0, -1);
        inventory.move_cursor(1, 0);
        inventory.move_cursor(0, 1);

        assert_eq!(inventory.tab(), CreativeInventoryTab::Building);
        let index = (0..inventory.catalog_item_count())
            .find(|index| inventory.catalog_item(*index as u8) == Some(expected))
            .unwrap_or_else(|| {
                panic!(
                    "block ID {} should be in Building",
                    expected.legacy_id().raw()
                )
            });
        for _ in 0..index / CREATIVE_GRID_COLUMNS {
            inventory.move_cursor(0, 1);
        }
        for _ in 0..index % CREATIVE_GRID_COLUMNS {
            inventory.move_cursor(1, 0);
        }

        assert_eq!(inventory.selected_block_state(), expected);
    }
}

#[test]
fn iron_bars_and_glass_panes_are_selectable_from_building_catalog() {
    for expected in [BlockState::from_raw(101), BlockState::from_raw(102)] {
        let mut inventory = CreativeInventory::default();
        inventory.move_cursor(0, -1);
        inventory.move_cursor(1, 0);
        inventory.move_cursor(0, 1);
        assert_eq!(inventory.tab(), CreativeInventoryTab::Building);

        let index = (0..inventory.catalog_item_count())
            .find(|index| inventory.catalog_item(*index as u8) == Some(expected))
            .expect("pane block should exist in the building tab");
        for _ in 0..index / CREATIVE_GRID_COLUMNS {
            inventory.move_cursor(0, 1);
        }
        for _ in 0..index % CREATIVE_GRID_COLUMNS {
            inventory.move_cursor(1, 0);
        }
        assert_eq!(inventory.selected_block_state(), expected);

        let mut hotbar = CreativeHotbar::empty();
        assert_eq!(
            inventory.click_cross(&mut hotbar),
            CreativeInventoryAction::Changed
        );
        while !matches!(inventory.selection(), CreativeInventorySelection::Hotbar(_)) {
            inventory.move_cursor(0, 1);
        }
        let CreativeInventorySelection::Hotbar(target_slot) = inventory.selection() else {
            panic!("moving below the final catalog row should focus the hotbar");
        };
        assert_eq!(
            inventory.click_cross(&mut hotbar),
            CreativeInventoryAction::Changed
        );
        let stack = hotbar.slots()[target_slot as usize]
            .expect("selected pane must be moved into the hotbar");
        assert_eq!(stack.block_state().unwrap(), expected);
        assert_eq!(stack.count(), 1);
    }
}

#[test]
fn bucket_items_are_catalogued_as_single_item_stacks_and_transfer_to_hotbar() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();
    let first_bucket_index = CREATIVE_CATALOG.len() as u8;

    assert_eq!(inventory.catalog_item_count(), CREATIVE_CATALOG.len() + 3);
    assert_eq!(
        inventory.catalog_entry(first_bucket_index),
        Some(ItemKind::Bucket(BucketKind::Empty))
    );
    assert_eq!(
        inventory.catalog_entry(first_bucket_index + 1),
        Some(ItemKind::Bucket(BucketKind::Water))
    );
    assert_eq!(
        inventory.catalog_entry(first_bucket_index + 2),
        Some(ItemKind::Bucket(BucketKind::Lava))
    );

    for _ in 0..usize::from(first_bucket_index / CREATIVE_GRID_COLUMNS as u8) {
        inventory.move_cursor(0, 1);
    }
    for _ in 0..(first_bucket_index as usize % CREATIVE_GRID_COLUMNS) {
        inventory.move_cursor(1, 0);
    }
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Catalog(first_bucket_index)
    );
    assert_eq!(
        inventory.click_left(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(
        inventory.carried_stack().unwrap().item_kind(),
        ItemKind::Bucket(BucketKind::Empty)
    );
    assert_eq!(inventory.carried_stack().unwrap().count(), 1);

    let hotbar_slot = first_bucket_index % CREATIVE_GRID_COLUMNS as u8;
    inventory.move_cursor(0, 1);
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Hotbar(hotbar_slot)
    );
    assert_eq!(
        inventory.click_left(&mut hotbar),
        CreativeInventoryAction::Changed
    );
    assert_eq!(
        hotbar.slots()[usize::from(hotbar_slot)]
            .unwrap()
            .item_kind(),
        ItemKind::Bucket(BucketKind::Empty)
    );
    assert_eq!(hotbar.slots()[usize::from(hotbar_slot)].unwrap().count(), 1);
}

#[test]
fn supported_legacy_inventory_entries_round_trip_bucket_and_block_ids() {
    let block = ItemKind::Block(BlockState::from_raw(0x3005));
    let water_bucket = ItemKind::Bucket(BucketKind::Water);

    assert_eq!(block.legacy_fields(), (5, 3));
    assert_eq!(water_bucket.legacy_fields(), (326, 0));
    assert_eq!(ItemKind::from_legacy_fields(5, 3), Some(block));
    assert_eq!(ItemKind::from_legacy_fields(326, 0), Some(water_bucket));
    assert_eq!(ItemKind::from_legacy_fields(326, 1), None);
    assert_eq!(ItemKind::from_legacy_fields(256, 0), None);
}

#[test]
fn full_stack_catalog_items_can_be_placed_into_all_nine_hotbar_slots() {
    let mut hotbar = CreativeHotbar::empty();

    for target_slot in 0..9 {
        let mut inventory = CreativeInventory::default();
        assert_eq!(
            inventory.click_left(&mut hotbar),
            rustcraft_core::inventory::CreativeInventoryAction::Changed
        );
        while !matches!(inventory.selection(), CreativeInventorySelection::Hotbar(_)) {
            inventory.move_cursor(0, 1);
        }
        for _ in 0..target_slot {
            inventory.move_cursor(1, 0);
        }
        assert_eq!(
            inventory.selection(),
            CreativeInventorySelection::Hotbar(target_slot)
        );
        assert_eq!(
            inventory.click_left(&mut hotbar),
            rustcraft_core::inventory::CreativeInventoryAction::Changed
        );
        let stack = hotbar.slots()[target_slot as usize].expect("target slot is populated");
        assert_eq!(stack.block_state().unwrap(), CREATIVE_CATALOG[0]);
        assert_eq!(stack.count(), 64);
        assert_eq!(inventory.carried_stack(), None);
    }
}

#[test]
fn category_focus_filters_without_losing_the_hotbar_or_carried_stack() {
    let mut inventory = CreativeInventory::default();
    let hotbar = CreativeHotbar::empty();

    inventory.move_cursor(0, -1);
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Tab(CreativeInventoryTab::All)
    );
    inventory.move_cursor(1, 0);
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Tab(CreativeInventoryTab::Building)
    );
    inventory.move_cursor(0, 1);
    assert_eq!(
        inventory.selection(),
        CreativeInventorySelection::Catalog(0)
    );
    assert!(inventory.catalog_item_count() > 0);

    inventory.move_cursor(0, -1);
    inventory.move_cursor(1, 0);
    inventory.move_cursor(0, 1);
    assert_eq!(inventory.tab(), CreativeInventoryTab::Decoration);
    assert!(inventory.catalog_item_count() > 0);
    assert_eq!(hotbar.selected_slot(), 0);
}

#[test]
fn closing_from_a_hotbar_slot_activates_that_slot_for_gameplay() {
    let mut inventory = CreativeInventory::default();
    let mut hotbar = CreativeHotbar::empty();

    for _ in 0..(CREATIVE_CATALOG.len() / CREATIVE_GRID_COLUMNS) {
        inventory.move_cursor(0, 1);
    }
    for _ in 0..(CREATIVE_CATALOG.len() % CREATIVE_GRID_COLUMNS) {
        inventory.move_cursor(1, 0);
    }
    inventory.move_cursor(0, 1);
    for _ in 0..8 {
        inventory.move_cursor(1, 0);
    }
    inventory.move_cursor(1, 1);
    assert_eq!(inventory.selection(), CreativeInventorySelection::Hotbar(8));

    inventory.commit_hotbar_selection(&mut hotbar);

    assert_eq!(hotbar.selected_slot(), 8);
}
