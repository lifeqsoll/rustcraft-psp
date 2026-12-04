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
    BlockState::from_raw(4),  // Cobblestone
    BlockState::from_raw(5),  // Oak planks
    BlockState::from_raw(12), // Sand
    BlockState::from_raw(13), // Gravel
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
    /// Construct a stack that fits the current Creative hotbar's block limit.
    pub const fn new(block_state: BlockState, count: u8) -> Result<Self, HotbarError> {
        if count == 0 || count > DEFAULT_CREATIVE_STACK_COUNT {
            return Err(HotbarError::InvalidStackCount);
        }
        Ok(Self { block_state, count })
    }

    pub const fn block_state(self) -> BlockState {
        self.block_state
    }

    pub const fn count(self) -> u8 {
        self.count
    }

    const fn with_count(self, count: u8) -> Self {
        Self {
            block_state: self.block_state,
            count,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotbarError {
    InvalidSlot,
    InvalidStackCount,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreativeHotbar {
    slots: [Option<ItemStack>; HOTBAR_SLOT_COUNT],
    selected_slot: u8,
}

impl CreativeHotbar {
    pub const fn empty() -> Self {
        Self {
            slots: [None; HOTBAR_SLOT_COUNT],
            selected_slot: 0,
        }
    }

    /// Restore the nine persisted stack slots and selected hotbar index.
    pub const fn from_slots(
        slots: [Option<ItemStack>; HOTBAR_SLOT_COUNT],
        selected_slot: u8,
    ) -> Result<Self, HotbarError> {
        if selected_slot as usize >= HOTBAR_SLOT_COUNT {
            return Err(HotbarError::InvalidSlot);
        }
        Ok(Self {
            slots,
            selected_slot,
        })
    }

    pub const fn selected_slot(self) -> u8 {
        self.selected_slot
    }

    pub const fn slots(&self) -> &[Option<ItemStack>; HOTBAR_SLOT_COUNT] {
        &self.slots
    }

    pub const fn selected_stack(&self) -> Option<ItemStack> {
        self.slots[self.selected_slot as usize]
    }

    /// Removes one item from the selected slot for a world drop.
    pub fn drop_selected_one(&mut self) -> Option<ItemStack> {
        let index = self.selected_slot as usize;
        let stack = self.slots[index]?;
        self.slots[index] = (stack.count > 1).then(|| stack.with_count(stack.count - 1));
        Some(stack.with_count(1))
    }

    /// Removes the entire selected stack for a world drop.
    pub fn drop_selected_stack(&mut self) -> Option<ItemStack> {
        self.slots[self.selected_slot as usize].take()
    }

    /// Inserts as much of a collected stack as fits, merging before using empty slots.
    /// Returns the remaining items when this bounded hotbar has no room.
    pub fn collect_stack(&mut self, mut incoming: ItemStack) -> Option<ItemStack> {
        for target in self.slots.iter_mut().flatten() {
            if target.block_state != incoming.block_state
                || target.count >= DEFAULT_CREATIVE_STACK_COUNT
            {
                continue;
            }
            let moved = incoming
                .count
                .min(DEFAULT_CREATIVE_STACK_COUNT - target.count);
            target.count += moved;
            incoming.count -= moved;
            if incoming.count == 0 {
                return None;
            }
        }

        for slot in &mut self.slots {
            if slot.is_some() {
                continue;
            }
            let moved = incoming.count.min(DEFAULT_CREATIVE_STACK_COUNT);
            *slot = Some(incoming.with_count(moved));
            incoming.count -= moved;
            if incoming.count == 0 {
                return None;
            }
        }

        Some(incoming)
    }

    pub fn select(&mut self, slot: u8) -> Result<(), HotbarError> {
        if usize::from(slot) >= HOTBAR_SLOT_COUNT {
            return Err(HotbarError::InvalidSlot);
        }
        self.selected_slot = slot;
        Ok(())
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreativeInventorySelection {
    Catalog(u8),
    Hotbar(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreativeInventoryAction {
    Changed,
    Unchanged,
}

/// Bounded Creative catalog and nine-slot player inventory with a carried stack.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CreativeInventory {
    cursor_slot: u8,
    hotbar_cursor: Option<u8>,
    carried: Option<ItemStack>,
}

impl CreativeInventory {
    pub const fn cursor_slot(self) -> u8 {
        self.cursor_slot
    }

    pub const fn selected_block_state(self) -> BlockState {
        CREATIVE_CATALOG[self.cursor_slot as usize]
    }

    pub const fn selection(self) -> CreativeInventorySelection {
        match self.hotbar_cursor {
            Some(slot) => CreativeInventorySelection::Hotbar(slot),
            None => CreativeInventorySelection::Catalog(self.cursor_slot),
        }
    }

    pub const fn carried_stack(self) -> Option<ItemStack> {
        self.carried
    }

    /// Moves through the 3×3 catalog and the nine hotbar slots.
    pub fn move_cursor(&mut self, horizontal: i8, vertical: i8) {
        if let Some(slot) = self.hotbar_cursor {
            if vertical < 0 {
                self.hotbar_cursor = None;
                let column =
                    (i16::from(slot % 3) + i16::from(horizontal.signum())).clamp(0, 2) as u8;
                self.cursor_slot = 6 + column;
            } else if horizontal != 0 {
                self.hotbar_cursor =
                    Some((i16::from(slot) + i16::from(horizontal.signum())).clamp(0, 8) as u8);
            }
            return;
        }

        let column = i16::from(self.cursor_slot % 3);
        let row = i16::from(self.cursor_slot / 3);
        let column = (column + i16::from(horizontal.signum())).clamp(0, 2);
        if vertical > 0 && row == 2 {
            self.hotbar_cursor = Some(column as u8);
        } else {
            let row = (row + i16::from(vertical.signum())).clamp(0, 2);
            self.cursor_slot = (row * 3 + column) as u8;
        }
    }

    /// CROSS: pick up or deposit exactly one item.
    pub fn click_cross(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) => {
                let block_state = CREATIVE_CATALOG[index as usize];
                match self.carried {
                    None => {
                        self.carried = Some(ItemStack {
                            block_state,
                            count: 1,
                        });
                        CreativeInventoryAction::Changed
                    }
                    Some(carried)
                        if carried.block_state == block_state
                            && carried.count < DEFAULT_CREATIVE_STACK_COUNT =>
                    {
                        self.carried = Some(carried.with_count(carried.count + 1));
                        CreativeInventoryAction::Changed
                    }
                    _ => CreativeInventoryAction::Unchanged,
                }
            }
            CreativeInventorySelection::Hotbar(index) => {
                let slot = &mut hotbar.slots[index as usize];
                match (self.carried, *slot) {
                    (None, Some(stack)) => {
                        self.carried = Some(stack.with_count(1));
                        *slot = (stack.count > 1).then(|| stack.with_count(stack.count - 1));
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), None) => {
                        *slot = Some(carried.with_count(1));
                        self.set_carried_remainder(carried, 1);
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), Some(target))
                        if carried.block_state == target.block_state
                            && target.count < DEFAULT_CREATIVE_STACK_COUNT =>
                    {
                        *slot = Some(target.with_count(target.count + 1));
                        self.set_carried_remainder(carried, 1);
                        CreativeInventoryAction::Changed
                    }
                    _ => CreativeInventoryAction::Unchanged,
                }
            }
        }
    }

    /// L: pick up a stack, merge it, deposit into a slot, or perform a valid swap.
    pub fn click_left(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) => {
                let block_state = CREATIVE_CATALOG[index as usize];
                match self.carried {
                    None => {
                        self.carried = Some(ItemStack {
                            block_state,
                            count: DEFAULT_CREATIVE_STACK_COUNT,
                        });
                        CreativeInventoryAction::Changed
                    }
                    Some(carried) if carried.block_state == block_state => {
                        self.carried = Some(carried.with_count(DEFAULT_CREATIVE_STACK_COUNT));
                        CreativeInventoryAction::Changed
                    }
                    _ => CreativeInventoryAction::Unchanged,
                }
            }
            CreativeInventorySelection::Hotbar(index) => {
                let slot = &mut hotbar.slots[index as usize];
                match (self.carried, *slot) {
                    (None, Some(stack)) => {
                        self.carried = Some(stack);
                        *slot = None;
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), None) => {
                        *slot = Some(carried);
                        self.carried = None;
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), Some(target)) if carried.block_state == target.block_state => {
                        let capacity = DEFAULT_CREATIVE_STACK_COUNT - target.count;
                        if capacity == 0 {
                            return CreativeInventoryAction::Unchanged;
                        }
                        let moved = carried.count.min(capacity);
                        *slot = Some(target.with_count(target.count + moved));
                        self.set_carried_remainder(carried, moved);
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), Some(target))
                        if carried.count <= DEFAULT_CREATIVE_STACK_COUNT
                            && target.count <= DEFAULT_CREATIVE_STACK_COUNT =>
                    {
                        *slot = Some(carried);
                        self.carried = Some(target);
                        CreativeInventoryAction::Changed
                    }
                    _ => CreativeInventoryAction::Unchanged,
                }
            }
        }
    }

    /// R: split a stack using the historical rounded-up half, or deposit one.
    pub fn click_right(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) if self.carried.is_none() => {
                self.carried = Some(ItemStack {
                    block_state: CREATIVE_CATALOG[index as usize],
                    count: DEFAULT_CREATIVE_STACK_COUNT.div_ceil(2),
                });
                CreativeInventoryAction::Changed
            }
            CreativeInventorySelection::Catalog(_) => CreativeInventoryAction::Unchanged,
            CreativeInventorySelection::Hotbar(index) => {
                let slot = &mut hotbar.slots[index as usize];
                match (self.carried, *slot) {
                    (None, Some(stack)) => {
                        let picked_up = stack.count.div_ceil(2);
                        self.carried = Some(stack.with_count(picked_up));
                        *slot = (stack.count > picked_up)
                            .then(|| stack.with_count(stack.count - picked_up));
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), None) => {
                        *slot = Some(carried.with_count(1));
                        self.set_carried_remainder(carried, 1);
                        CreativeInventoryAction::Changed
                    }
                    (Some(carried), Some(target))
                        if carried.block_state == target.block_state
                            && target.count < DEFAULT_CREATIVE_STACK_COUNT =>
                    {
                        *slot = Some(target.with_count(target.count + 1));
                        self.set_carried_remainder(carried, 1);
                        CreativeInventoryAction::Changed
                    }
                    _ => CreativeInventoryAction::Unchanged,
                }
            }
        }
    }

    /// Shift-click: add a Creative catalog stack or move a hotbar stack.
    pub fn quick_transfer(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) => {
                let block_state = CREATIVE_CATALOG[index as usize];
                if let Some(target) = hotbar.slots.iter_mut().flatten().find(|stack| {
                    stack.block_state == block_state && stack.count < DEFAULT_CREATIVE_STACK_COUNT
                }) {
                    target.count = DEFAULT_CREATIVE_STACK_COUNT;
                    return CreativeInventoryAction::Changed;
                }
                if let Some(target) = hotbar.slots.iter_mut().find(|slot| slot.is_none()) {
                    *target = Some(ItemStack {
                        block_state,
                        count: DEFAULT_CREATIVE_STACK_COUNT,
                    });
                    CreativeInventoryAction::Changed
                } else {
                    CreativeInventoryAction::Unchanged
                }
            }
            CreativeInventorySelection::Hotbar(source_index) => {
                let Some(mut source) = hotbar.slots[source_index as usize] else {
                    return CreativeInventoryAction::Unchanged;
                };
                for index in 0..HOTBAR_SLOT_COUNT {
                    if index == source_index as usize {
                        continue;
                    }
                    let Some(mut target) = hotbar.slots[index] else {
                        continue;
                    };
                    if target.block_state != source.block_state
                        || target.count >= DEFAULT_CREATIVE_STACK_COUNT
                    {
                        continue;
                    }
                    let moved = source
                        .count
                        .min(DEFAULT_CREATIVE_STACK_COUNT - target.count);
                    target.count += moved;
                    source.count -= moved;
                    hotbar.slots[index] = Some(target);
                    if source.count == 0 {
                        hotbar.slots[source_index as usize] = None;
                        return CreativeInventoryAction::Changed;
                    }
                }
                if let Some(target) = hotbar.slots.iter_mut().find(|slot| slot.is_none()) {
                    *target = Some(source);
                    hotbar.slots[source_index as usize] = None;
                    CreativeInventoryAction::Changed
                } else if source != hotbar.slots[source_index as usize].unwrap() {
                    hotbar.slots[source_index as usize] = Some(source);
                    CreativeInventoryAction::Changed
                } else {
                    CreativeInventoryAction::Unchanged
                }
            }
        }
    }

    fn set_carried_remainder(&mut self, stack: ItemStack, transferred: u8) {
        self.carried =
            (stack.count > transferred).then(|| stack.with_count(stack.count - transferred));
    }
}
