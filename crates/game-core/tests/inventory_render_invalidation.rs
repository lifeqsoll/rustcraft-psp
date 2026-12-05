use rustcraft_core::inventory_render::InventoryWidgetInvalidation;

#[test]
fn opening_a_clean_inventory_does_not_request_a_widget_rebuild() {
    let state = InventoryWidgetInvalidation::default();

    assert!(!state.needs_refresh(false));
    assert!(!state.needs_refresh(true));
}

#[test]
fn changed_widgets_wait_until_visible_and_refresh_only_once() {
    let mut state = InventoryWidgetInvalidation::default();

    state.mark_dirty();
    assert!(!state.needs_refresh(false));
    assert!(state.needs_refresh(true));

    state.mark_rendered();
    assert!(!state.needs_refresh(false));
    assert!(!state.needs_refresh(true));
}
