use rustcraft_core::{inventory::CreativeInventory, inventory_render::InventoryWidgetInvalidation};

#[test]
fn opening_a_clean_inventory_does_not_request_a_widget_rebuild() {
    let state = InventoryWidgetInvalidation::default();

    assert!(!state.needs_refresh(false));
    assert!(!state.needs_refresh(true));
}

#[test]
fn changed_widgets_wait_until_visible_and_refresh_only_once() {
    let mut state = InventoryWidgetInvalidation::default();

    state.mark_all_dirty();
    assert!(!state.needs_refresh(false));
    assert!(state.needs_refresh(true));

    state.mark_icons_rendered();
    state.mark_tabs_rendered();
    state.mark_cursor_rendered();
    assert!(!state.needs_refresh(false));
    assert!(!state.needs_refresh(true));
}

#[test]
fn moving_within_a_catalog_page_only_invalidates_the_cursor() {
    let mut before = CreativeInventory::default();
    let mut after = before;
    after.move_cursor(1, 0);
    let mut invalidation = InventoryWidgetInvalidation::default();

    invalidation.mark_navigation_changed(before, after);

    assert!(!invalidation.needs_icons_refresh(true));
    assert!(!invalidation.needs_tabs_refresh(true));
    assert!(invalidation.needs_cursor_refresh(true));
    invalidation.mark_cursor_rendered();
    before = after;
    invalidation.mark_navigation_changed(before, after);
    assert!(!invalidation.needs_refresh(true));
}

#[test]
fn entering_and_leaving_tab_focus_refreshes_tabs_and_cursor_only() {
    let mut before = CreativeInventory::default();
    let mut after = before;
    after.move_cursor(0, -1);
    let mut invalidation = InventoryWidgetInvalidation::default();

    invalidation.mark_navigation_changed(before, after);
    assert!(!invalidation.needs_icons_refresh(true));
    assert!(invalidation.needs_tabs_refresh(true));
    assert!(invalidation.needs_cursor_refresh(true));

    invalidation.mark_tabs_rendered();
    invalidation.mark_cursor_rendered();
    before = after;
    after.move_cursor(0, 1);
    invalidation.mark_navigation_changed(before, after);
    assert!(!invalidation.needs_icons_refresh(true));
    assert!(invalidation.needs_tabs_refresh(true));
    assert!(invalidation.needs_cursor_refresh(true));
}

#[test]
fn changing_tab_or_catalog_page_refreshes_each_dependent_widget() {
    let mut before = CreativeInventory::default();
    before.move_cursor(0, -1);
    let mut after = before;
    after.move_cursor(1, 0);
    let mut invalidation = InventoryWidgetInvalidation::default();

    invalidation.mark_navigation_changed(before, after);
    assert!(invalidation.needs_icons_refresh(true));
    assert!(invalidation.needs_tabs_refresh(true));
    assert!(invalidation.needs_cursor_refresh(true));

    invalidation = InventoryWidgetInvalidation::default();
    before = CreativeInventory::default();
    after = before;
    for _ in 0..5 {
        after.move_cursor(0, 1);
    }
    assert_ne!(before.scroll_row(), after.scroll_row());
    invalidation.mark_navigation_changed(before, after);
    assert!(invalidation.needs_icons_refresh(true));
    assert!(invalidation.needs_tabs_refresh(true));
    assert!(invalidation.needs_cursor_refresh(true));
}

#[test]
fn hotbar_content_changes_refresh_icons_without_moving_the_cursor() {
    let mut invalidation = InventoryWidgetInvalidation::default();
    invalidation.mark_icons_dirty();

    assert!(invalidation.needs_icons_refresh(true));
    assert!(!invalidation.needs_tabs_refresh(true));
    assert!(!invalidation.needs_cursor_refresh(true));

    invalidation.mark_icons_rendered();
    assert!(!invalidation.needs_refresh(true));
}
