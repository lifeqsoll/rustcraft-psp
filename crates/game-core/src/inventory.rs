//! Allocation-free Creative catalog, navigation and player hotbar state.
//!
//! The catalog contains block states currently supported by RustCraft's
//! renderer. It is a useful Creative building inventory, but not the complete
//! historical Minecraft item registry.

use crate::blocks::BlockState;

pub const HOTBAR_SLOT_COUNT: usize = 9;
pub const DEFAULT_CREATIVE_STACK_COUNT: u8 = 64;
pub const CREATIVE_GRID_COLUMNS: usize = 9;
pub const CREATIVE_GRID_ROWS: usize = 5;
pub const CREATIVE_GRID_VISIBLE_ITEMS: usize = CREATIVE_GRID_COLUMNS * CREATIVE_GRID_ROWS;
pub const CREATIVE_SCROLLBAR_TRAVEL: u16 = 95;

const STARTER_HOTBAR_STATES: [BlockState; HOTBAR_SLOT_COUNT] = [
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

/// One canonical source list for the catalog, category filters and inventory.
/// States use the Java 1.5.2 block ID/metadata encoding.
pub const CREATIVE_CATALOG: [BlockState; 73] = [
    BlockState::from_raw(1),
    BlockState::from_raw(2),
    BlockState::from_raw(3),
    BlockState::from_raw(4),
    BlockState::from_raw(5),
    BlockState::from_raw(0x1005),
    BlockState::from_raw(0x2005),
    BlockState::from_raw(0x3005),
    BlockState::from_raw(7),
    BlockState::from_raw(12),
    BlockState::from_raw(13),
    BlockState::from_raw(24),
    BlockState::from_raw(0x1018),
    BlockState::from_raw(0x2018),
    BlockState::from_raw(43),
    BlockState::from_raw(0x102b),
    BlockState::from_raw(0x202b),
    BlockState::from_raw(0x302b),
    BlockState::from_raw(0x402b),
    BlockState::from_raw(0x502b),
    BlockState::from_raw(0x602b),
    BlockState::from_raw(0x702b),
    BlockState::from_raw(45),
    BlockState::from_raw(49),
    BlockState::from_raw(112),
    BlockState::from_raw(155),
    BlockState::from_raw(20),
    BlockState::from_raw(101),
    BlockState::from_raw(102),
    BlockState::from_raw(35),
    BlockState::from_raw(0x1023),
    BlockState::from_raw(0x2023),
    BlockState::from_raw(0x3023),
    BlockState::from_raw(0x4023),
    BlockState::from_raw(0x5023),
    BlockState::from_raw(0x6023),
    BlockState::from_raw(0x7023),
    BlockState::from_raw(0x8023),
    BlockState::from_raw(0x9023),
    BlockState::from_raw(0xa023),
    BlockState::from_raw(0xb023),
    BlockState::from_raw(0xc023),
    BlockState::from_raw(0xd023),
    BlockState::from_raw(0xe023),
    BlockState::from_raw(0xf023),
    BlockState::from_raw(80),
    BlockState::from_raw(82),
    BlockState::from_raw(87),
    BlockState::from_raw(88),
    BlockState::from_raw(89),
    BlockState::from_raw(98),
    BlockState::from_raw(0x1062),
    BlockState::from_raw(0x2062),
    BlockState::from_raw(14),
    BlockState::from_raw(15),
    BlockState::from_raw(16),
    BlockState::from_raw(21),
    BlockState::from_raw(41),
    BlockState::from_raw(42),
    BlockState::from_raw(56),
    BlockState::from_raw(57),
    BlockState::from_raw(73),
    BlockState::from_raw(133),
    BlockState::from_raw(152),
    BlockState::from_raw(19),
    BlockState::from_raw(22),
    BlockState::from_raw(48),
    BlockState::from_raw(58),
    BlockState::from_raw(46),
    BlockState::from_raw(47),
    BlockState::from_raw(39),
    BlockState::from_raw(40),
    BlockState::from_raw(50),
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CreativeInventoryTab {
    #[default]
    All,
    Building,
    Decoration,
    Materials,
}

impl CreativeInventoryTab {
    pub const ALL: [Self; 4] = [Self::All, Self::Building, Self::Decoration, Self::Materials];

    pub const fn index(self) -> u8 {
        match self {
            Self::All => 0,
            Self::Building => 1,
            Self::Decoration => 2,
            Self::Materials => 3,
        }
    }

    pub const fn from_index(index: u8) -> Self {
        match index {
            1 => Self::Building,
            2 => Self::Decoration,
            3 => Self::Materials,
            _ => Self::All,
        }
    }

    const fn includes(self, state: BlockState) -> bool {
        let id = state.legacy_id().raw();
        match self {
            Self::All => true,
            Self::Decoration => matches!(id, 20 | 35 | 50 | 89),
            Self::Materials => matches!(id, 14 | 15 | 16 | 21 | 41 | 42 | 56 | 57 | 73 | 133 | 152),
            Self::Building => !matches!(
                id,
                14 | 15 | 16 | 21 | 41 | 42 | 56 | 57 | 73 | 133 | 152 | 20 | 35 | 50 | 89
            ),
        }
    }
}

fn catalog_count_for(tab: CreativeInventoryTab) -> usize {
    CREATIVE_CATALOG
        .iter()
        .filter(|state| tab.includes(**state))
        .count()
}

fn catalog_state_for(tab: CreativeInventoryTab, index: usize) -> Option<BlockState> {
    CREATIVE_CATALOG
        .iter()
        .copied()
        .filter(|state| tab.includes(*state))
        .nth(index)
}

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
            slots: STARTER_HOTBAR_STATES.map(|block_state| {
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
    Tab(CreativeInventoryTab),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreativeInventoryAction {
    Changed,
    Unchanged,
}

/// Fixed-size catalog navigation and nine-slot inventory state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreativeInventory {
    catalog_cursor: u8,
    tab: CreativeInventoryTab,
    tab_focused: bool,
    hotbar_cursor: Option<u8>,
    carried: Option<ItemStack>,
}

impl Default for CreativeInventory {
    fn default() -> Self {
        Self {
            catalog_cursor: 0,
            tab: CreativeInventoryTab::All,
            tab_focused: false,
            hotbar_cursor: None,
            carried: None,
        }
    }
}

impl CreativeInventory {
    pub const fn cursor_slot(self) -> u8 {
        self.catalog_cursor
    }

    pub fn selected_block_state(self) -> BlockState {
        match catalog_state_for(self.tab, self.catalog_cursor as usize) {
            Some(state) => state,
            None => BlockState::from_raw(0),
        }
    }

    pub const fn selection(self) -> CreativeInventorySelection {
        if self.tab_focused {
            CreativeInventorySelection::Tab(self.tab)
        } else if let Some(slot) = self.hotbar_cursor {
            CreativeInventorySelection::Hotbar(slot)
        } else {
            CreativeInventorySelection::Catalog(self.catalog_cursor)
        }
    }

    pub const fn tab(self) -> CreativeInventoryTab {
        self.tab
    }

    pub fn tab_icon_state(self, tab: CreativeInventoryTab) -> Option<BlockState> {
        let index = if matches!(
            tab,
            CreativeInventoryTab::All | CreativeInventoryTab::Decoration
        ) {
            1
        } else {
            0
        };
        catalog_state_for(tab, index)
    }

    pub fn catalog_item_count(self) -> usize {
        catalog_count_for(self.tab)
    }

    /// Returns the filtered catalog item at one of the 45 visible grid cells.
    pub fn visible_catalog_item(self, cell: usize) -> Option<BlockState> {
        if cell >= CREATIVE_GRID_VISIBLE_ITEMS {
            return None;
        }
        let index = usize::from(self.scroll_row()) * CREATIVE_GRID_COLUMNS + cell;
        catalog_state_for(self.tab, index)
    }

    pub fn catalog_item(self, index: u8) -> Option<BlockState> {
        catalog_state_for(self.tab, usize::from(index))
    }

    pub fn scroll_row(self) -> u8 {
        let count = self.catalog_item_count();
        let rows = count.div_ceil(CREATIVE_GRID_COLUMNS);
        let max_scroll = rows.saturating_sub(CREATIVE_GRID_ROWS);
        let selected_row = usize::from(self.catalog_cursor) / CREATIVE_GRID_COLUMNS;
        let first_visible = if selected_row < CREATIVE_GRID_ROWS {
            0
        } else {
            selected_row + 1 - CREATIVE_GRID_ROWS
        };
        first_visible.min(max_scroll) as u8
    }

    pub fn scrollbar_thumb_offset(self) -> u16 {
        let rows = self.catalog_item_count().div_ceil(CREATIVE_GRID_COLUMNS);
        let max_scroll = rows.saturating_sub(CREATIVE_GRID_ROWS);
        if max_scroll == 0 {
            0
        } else {
            (u32::from(self.scroll_row()) * u32::from(CREATIVE_SCROLLBAR_TRAVEL)
                / max_scroll as u32) as u16
        }
    }

    pub fn commit_hotbar_selection(&self, hotbar: &mut CreativeHotbar) {
        if let Some(index) = self.hotbar_cursor {
            let _ = hotbar.select(index);
        }
    }

    pub const fn carried_stack(self) -> Option<ItemStack> {
        self.carried
    }

    /// Moves through tabs, the 9×5 catalog viewport and the hotbar.
    pub fn move_cursor(&mut self, horizontal: i8, vertical: i8) {
        if self.tab_focused {
            if horizontal != 0 {
                let index = (i16::from(self.tab.index()) + i16::from(horizontal.signum()))
                    .clamp(0, (CreativeInventoryTab::ALL.len() - 1) as i16)
                    as u8;
                self.set_tab(CreativeInventoryTab::from_index(index));
            }
            if vertical > 0 {
                self.tab_focused = false;
                self.catalog_cursor = 0;
            }
            return;
        }

        if let Some(slot) = self.hotbar_cursor {
            if vertical < 0 {
                self.hotbar_cursor = None;
                let last_row_start = self.catalog_item_count().saturating_sub(1)
                    / CREATIVE_GRID_COLUMNS
                    * CREATIVE_GRID_COLUMNS;
                let column = (i16::from(slot)
                    + if horizontal == 0 {
                        0
                    } else {
                        i16::from(horizontal.signum())
                    })
                .clamp(0, (CREATIVE_GRID_COLUMNS - 1) as i16) as usize;
                self.catalog_cursor = (last_row_start + column)
                    .min(self.catalog_item_count().saturating_sub(1))
                    as u8;
            } else if horizontal != 0 {
                self.hotbar_cursor =
                    Some((i16::from(slot) + i16::from(horizontal.signum())).clamp(0, 8) as u8);
            }
            return;
        }

        let count = self.catalog_item_count();
        if count == 0 {
            return;
        }
        let index = usize::from(self.catalog_cursor);
        let row = index / CREATIVE_GRID_COLUMNS;
        let column = index % CREATIVE_GRID_COLUMNS;

        if vertical < 0 && row == 0 {
            self.tab_focused = true;
            return;
        }
        if vertical > 0 && row + 1 >= count.div_ceil(CREATIVE_GRID_COLUMNS) {
            let column = (i16::try_from(column).unwrap_or(i16::MAX)
                + if horizontal == 0 {
                    0
                } else {
                    i16::from(horizontal.signum())
                })
            .clamp(0, (HOTBAR_SLOT_COUNT - 1) as i16) as u8;
            self.hotbar_cursor = Some(column);
            return;
        }

        if vertical != 0 {
            let next_row = (i16::try_from(row).unwrap_or(i16::MAX) + i16::from(vertical.signum()))
                .clamp(0, (count.div_ceil(CREATIVE_GRID_COLUMNS) - 1) as i16)
                as usize;
            self.catalog_cursor = (next_row * CREATIVE_GRID_COLUMNS + column).min(count - 1) as u8;
        }
        if horizontal != 0 {
            let current = usize::from(self.catalog_cursor);
            let row = current / CREATIVE_GRID_COLUMNS;
            let column = current % CREATIVE_GRID_COLUMNS;
            let next_column = (i16::try_from(column).unwrap_or(i16::MAX)
                + i16::from(horizontal.signum()))
            .clamp(0, (CREATIVE_GRID_COLUMNS - 1) as i16) as usize;
            self.catalog_cursor = (row * CREATIVE_GRID_COLUMNS + next_column).min(count - 1) as u8;
        }
    }

    fn set_tab(&mut self, tab: CreativeInventoryTab) {
        self.tab = tab;
        self.catalog_cursor = 0;
        self.hotbar_cursor = None;
    }

    /// CROSS: pick up or deposit exactly one item.
    pub fn click_cross(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) => {
                let block_state = self
                    .catalog_item(index)
                    .expect("catalog cursor is in range");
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
            CreativeInventorySelection::Tab(_) => CreativeInventoryAction::Unchanged,
        }
    }

    /// L: pick up a stack, merge it, deposit into a slot, or perform a valid swap.
    pub fn click_left(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) => {
                let block_state = self
                    .catalog_item(index)
                    .expect("catalog cursor is in range");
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
            CreativeInventorySelection::Tab(_) => CreativeInventoryAction::Unchanged,
        }
    }

    /// R: split a stack using the historical rounded-up half, or deposit one.
    pub fn click_right(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) if self.carried.is_none() => {
                self.carried = Some(ItemStack {
                    block_state: self
                        .catalog_item(index)
                        .expect("catalog cursor is in range"),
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
            CreativeInventorySelection::Tab(_) => CreativeInventoryAction::Unchanged,
        }
    }

    /// Shift-click: add a Creative catalog stack or move a hotbar stack.
    pub fn quick_transfer(&mut self, hotbar: &mut CreativeHotbar) -> CreativeInventoryAction {
        match self.selection() {
            CreativeInventorySelection::Catalog(index) => {
                let block_state = self
                    .catalog_item(index)
                    .expect("catalog cursor is in range");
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
            CreativeInventorySelection::Tab(_) => CreativeInventoryAction::Unchanged,
        }
    }

    fn set_carried_remainder(&mut self, stack: ItemStack, transferred: u8) {
        self.carried =
            (stack.count > transferred).then(|| stack.with_count(stack.count - transferred));
    }
}
