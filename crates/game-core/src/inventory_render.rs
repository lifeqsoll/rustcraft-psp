//! Invalidation state for cached Creative inventory widgets.
//!
//! Catalog icons, tab artwork and the selection cursor depend on different
//! pieces of inventory state. Keeping their invalidation separate avoids
//! rebuilding and uploading unchanged meshes during ordinary navigation.

use crate::inventory::{CreativeInventory, CreativeInventorySelection};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InventoryWidgetInvalidation {
    icons_dirty: bool,
    tabs_dirty: bool,
    cursor_dirty: bool,
}

impl InventoryWidgetInvalidation {
    pub const fn needs_refresh(self, inventory_open: bool) -> bool {
        inventory_open && (self.icons_dirty || self.tabs_dirty || self.cursor_dirty)
    }

    pub const fn needs_icons_refresh(self, inventory_open: bool) -> bool {
        inventory_open && self.icons_dirty
    }

    pub const fn needs_tabs_refresh(self, inventory_open: bool) -> bool {
        inventory_open && self.tabs_dirty
    }

    pub const fn needs_cursor_refresh(self, inventory_open: bool) -> bool {
        inventory_open && self.cursor_dirty
    }

    pub fn mark_all_dirty(&mut self) {
        self.mark_icons_dirty();
        self.mark_tabs_dirty();
        self.mark_cursor_dirty();
    }

    pub fn mark_icons_dirty(&mut self) {
        self.icons_dirty = true;
    }

    pub fn mark_tabs_dirty(&mut self) {
        self.tabs_dirty = true;
    }

    pub fn mark_cursor_dirty(&mut self) {
        self.cursor_dirty = true;
    }

    /// Mark only widgets whose displayed state changed after cursor movement.
    pub fn mark_navigation_changed(&mut self, before: CreativeInventory, after: CreativeInventory) {
        let previous_selection = before.selection();
        let selection = after.selection();
        if previous_selection != selection {
            self.mark_cursor_dirty();
        }
        if matches!(previous_selection, CreativeInventorySelection::Tab(_))
            != matches!(selection, CreativeInventorySelection::Tab(_))
        {
            self.mark_tabs_dirty();
        }
        if before.tab() != after.tab() || before.scroll_row() != after.scroll_row() {
            self.mark_icons_dirty();
            self.mark_tabs_dirty();
            self.mark_cursor_dirty();
        }
    }

    pub fn mark_icons_rendered(&mut self) {
        self.icons_dirty = false;
    }

    pub fn mark_tabs_rendered(&mut self) {
        self.tabs_dirty = false;
    }

    pub fn mark_cursor_rendered(&mut self) {
        self.cursor_dirty = false;
    }
}
