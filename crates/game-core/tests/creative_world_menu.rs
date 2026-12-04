use rustcraft_core::creative_world_menu::{CreativeWorldDecision, CreativeWorldMenu};

#[test]
fn empty_slot_requires_seed_confirmation_before_creation() {
    let mut menu = CreativeWorldMenu::new(3);
    menu.navigate(1);
    assert_eq!(menu.selected_slot(), 1);
    assert_eq!(menu.confirm(false), None);
    assert!(menu.editing_seed());
    assert_eq!(
        menu.confirm(false),
        Some(CreativeWorldDecision::Create { slot: 1, seed: 3 })
    );
}

#[test]
fn existing_slot_opens_without_entering_seed_editor() {
    let mut menu = CreativeWorldMenu::new(3);
    assert_eq!(
        menu.confirm(true),
        Some(CreativeWorldDecision::Open { slot: 0 })
    );
    assert!(!menu.editing_seed());
}

#[test]
fn seed_step_changes_by_decimal_place_and_can_be_cancelled() {
    let mut menu = CreativeWorldMenu::new(3);
    menu.navigate(1);
    menu.confirm(false);
    menu.change_step(1);
    menu.navigate(-1);
    assert_eq!(menu.seed(), 13);
    assert!(menu.cancel_seed_edit());
    assert!(!menu.editing_seed());
    assert_eq!(menu.selected_slot(), 1);
}

#[test]
fn slot_navigation_wraps_across_the_bounded_catalog() {
    let mut menu = CreativeWorldMenu::new(0);
    menu.navigate(-1);
    assert_eq!(menu.selected_slot(), 7);
    menu.navigate(1);
    assert_eq!(menu.selected_slot(), 0);
}
