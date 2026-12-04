//! Bounded player hotbar state for the current Creative building slice.
//!
//! The catalog is intentionally limited to blocks whose 1.5.2 shape and
//! texture are already implemented by the renderer. This is not the complete
//! historical Creative inventory.

use crate::blocks::BlockState;

pub const HOTBAR_SLOT_COUNT: usize = 9;
pub const DEFAULT_CREATIVE_STACK_COUNT: u8 = 64;

const CREATIVE_BLOCK_STATES: [BlockState; HOTBAR_SLOT_COUNT] = [
    BlockState::from_raw(1),  // Stone
    BlockState::from_raw(2),  // Grass
    BlockState::from_raw(3),  // Dirt
    BlockState::from_raw(7),  // Bedrock
    BlockState::from_raw(12), // Sand
    BlockState::from_raw(13), // Gravel
    BlockState::from_raw(14), // Gold ore
    BlockState::from_raw(15), // Iron ore
    BlockState::from_raw(16), // Coal ore
];

pub const CREATIVE_CATALOG: [BlockState; HOTBAR_SLOT_COUNT] = CREATIVE_BLOCK_STATES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemStack {
    block_state: BlockState,
    count: u8,
}

impl ItemStack {
    pub const fn block_state(self) -> BlockState {
        self.block_state
    }

    pub const fn count(self) -> u8 {
        self.count
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotbarError {
    InvalidSlot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreativeHotbar {
    slots: [Option<ItemStack>; HOTBAR_SLOT_COUNT],
    selected_slot: u8,
}

impl CreativeHotbar {
    pub const fn selected_slot(self) -> u8 {
        self.selected_slot
    }

    pub const fn slots(&self) -> &[Option<ItemStack>; HOTBAR_SLOT_COUNT] {
        &self.slots
    }

    pub const fn selected_stack(&self) -> Option<ItemStack> {
        self.slots[self.selected_slot as usize]
    }

    pub fn select(&mut self, slot: u8) -> Result<(), HotbarError> {
        if usize::from(slot) >= HOTBAR_SLOT_COUNT {
            return Err(HotbarError::InvalidSlot);
        }
        self.selected_slot = slot;
        Ok(())
    }

    fn replace_selected_state(&mut self, block_state: BlockState, count: u8) {
        self.slots[self.selected_slot as usize] = Some(ItemStack { block_state, count });
    }
}

impl Default for CreativeHotbar {
    fn default() -> Self {
        Self {
            slots: CREATIVE_BLOCK_STATES.map(|block_state| {
                Some(ItemStack {
                    block_state,
                    count: DEFAULT_CREATIVE_STACK_COUNT,
                })
            }),
            selected_slot: 0,
        }
    }
}

/// A bounded selector for the implemented part of the Creative block catalog.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CreativeInventory {
    cursor_slot: u8,
}

impl CreativeInventory {
    pub const fn cursor_slot(self) -> u8 {
        self.cursor_slot
    }

    pub const fn selected_block_state(self) -> BlockState {
        CREATIVE_CATALOG[self.cursor_slot as usize]
    }

    /// Moves within the three-column catalog, clamping at its outer edges.
    pub fn move_cursor(&mut self, horizontal: i8, vertical: i8) {
        let column = i16::from(self.cursor_slot % 3);
        let row = i16::from(self.cursor_slot / 3);
        let column = (column + i16::from(horizontal.signum())).clamp(0, 2);
        let row = (row + i16::from(vertical.signum())).clamp(0, 2);
        self.cursor_slot = (row * 3 + column) as u8;
    }

    pub fn equip_selected(&self, hotbar: &mut CreativeHotbar) {
        hotbar.replace_selected_state(self.selected_block_state(), 1);
    }

    pub fn equip_selected_stack(&self, hotbar: &mut CreativeHotbar) {
        hotbar.replace_selected_state(self.selected_block_state(), DEFAULT_CREATIVE_STACK_COUNT);
    }
}
