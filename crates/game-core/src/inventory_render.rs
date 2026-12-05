//! Invalidation state for cached Creative inventory widgets.
//!
//! The UI meshes are prepared independently from the inventory model. Opening
//! the screen alone does not change their contents; callers mark this state
//! dirty only when data used by those meshes changes.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InventoryWidgetInvalidation {
    dirty: bool,
}

impl InventoryWidgetInvalidation {
    pub const fn needs_refresh(self, inventory_open: bool) -> bool {
        inventory_open && self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn mark_rendered(&mut self) {
        self.dirty = false;
    }
}
