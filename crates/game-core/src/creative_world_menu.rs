//! Small device-independent state machine for the generated-world title menu.

pub const CREATIVE_WORLD_SLOT_COUNT: u8 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreativeWorldDecision {
    Open { slot: u8 },
    Create { slot: u8, seed: i64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreativeWorldMenu {
    selected_slot: u8,
    seed: i64,
    seed_step_power: u8,
    editing_seed: bool,
}

impl CreativeWorldMenu {
    pub const fn new(initial_seed: i64) -> Self {
        Self {
            selected_slot: 0,
            seed: initial_seed,
            seed_step_power: 0,
            editing_seed: false,
        }
    }

    pub const fn selected_slot(self) -> u8 {
        self.selected_slot
    }

    pub const fn seed(self) -> i64 {
        self.seed
    }

    pub const fn seed_step_power(self) -> u8 {
        self.seed_step_power
    }

    pub const fn seed_step(self) -> i64 {
        10_i64.pow(self.seed_step_power as u32)
    }

    pub const fn editing_seed(self) -> bool {
        self.editing_seed
    }

    /// Moves between slots, or adjusts the seed while the seed editor is open.
    /// Negative input is the menu's up/left direction; positive is down/right.
    pub fn navigate(&mut self, direction: i8) {
        if direction == 0 {
            return;
        }
        if self.editing_seed {
            let step = self.seed_step();
            self.seed = if direction < 0 {
                self.seed.saturating_add(step)
            } else {
                self.seed.saturating_sub(step)
            };
        } else {
            self.selected_slot = if direction < 0 {
                if self.selected_slot == 0 {
                    CREATIVE_WORLD_SLOT_COUNT - 1
                } else {
                    self.selected_slot - 1
                }
            } else if self.selected_slot + 1 == CREATIVE_WORLD_SLOT_COUNT {
                0
            } else {
                self.selected_slot + 1
            };
        }
    }

    /// Changes the seed adjustment size from one to 10^18.
    pub fn change_step(&mut self, direction: i8) {
        if !self.editing_seed || direction == 0 {
            return;
        }
        self.seed_step_power = if direction < 0 {
            self.seed_step_power.saturating_sub(1)
        } else {
            self.seed_step_power.saturating_add(1).min(18)
        };
    }

    /// Opens an existing slot, enters the seed editor for an empty slot, or
    /// confirms creation after the seed has been reviewed.
    pub fn confirm(&mut self, slot_exists: bool) -> Option<CreativeWorldDecision> {
        if self.editing_seed {
            self.editing_seed = false;
            return Some(CreativeWorldDecision::Create {
                slot: self.selected_slot,
                seed: self.seed,
            });
        }
        if slot_exists {
            Some(CreativeWorldDecision::Open {
                slot: self.selected_slot,
            })
        } else {
            self.editing_seed = true;
            None
        }
    }

    pub fn cancel_seed_edit(&mut self) -> bool {
        if !self.editing_seed {
            return false;
        }
        self.editing_seed = false;
        true
    }
}
