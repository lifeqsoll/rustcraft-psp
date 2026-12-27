#![no_std]

//! Platform-independent simulation timing and semantic input transport.
//!
//! This crate deliberately knows nothing about PSP, desktop, filesystems,
//! rendering, or wall-clock APIs. A frontend supplies monotonic timestamps and
//! device-independent actions.

extern crate alloc;

/// Historical fixed simulation cadence: twenty ticks per second.
pub const TICK_DURATION_MICROS: u64 = 50_000;

pub mod block_interaction;
pub mod blocks;
pub mod chunk_mesh;
pub mod chunks;
pub mod creative_world_menu;
pub mod debug_world;
pub mod dropped_items;
pub mod fluids;
pub mod gui_raster;
pub mod inventory;
pub mod inventory_render;
pub mod java_compat;
pub mod lightmap;
pub mod math;
pub mod mesh;
pub mod packing;
pub mod player;
pub mod streaming;
pub mod texture_atlas;
pub mod world;
pub mod world_clock;
pub mod world_weather;
pub mod worldgen;

pub use world_clock::WorldClock;

/// Failure while advancing the deterministic simulation clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TickClockError {
    /// The newly supplied monotonic timestamp precedes the accepted sample.
    TimeRegression,
    /// Accumulated wall time cannot be represented without losing debt.
    AccumulatorOverflow,
    /// The monotonically increasing simulation tick counter would overflow.
    TickOverflow,
}

/// Result of one bounded clock advance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickProgress {
    /// First simulation tick executed by this advance, if any.
    pub first_tick: Option<u64>,
    /// Number of ticks executed, never greater than the supplied limit.
    pub executed_ticks: u32,
    /// Unprocessed microseconds retained as explicit time debt.
    pub backlog_micros: u64,
}

/// Converts monotonic microsecond samples into bounded 20 TPS simulation work.
///
/// A caller must execute exactly the returned number of simulation steps. If
/// a frame is late, excess time remains in `backlog_micros`; it is not silently
/// thrown away. Call [`resync_after_suspend`](Self::resync_after_suspend) when
/// wall time must be reset after a suspend event.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TickClock {
    last_sample_micros: Option<u64>,
    backlog_micros: u64,
    tick_index: u64,
}

impl TickClock {
    pub const fn new() -> Self {
        Self {
            last_sample_micros: None,
            backlog_micros: 0,
            tick_index: 0,
        }
    }

    /// Accepts a monotonic timestamp and schedules up to `max_ticks` steps.
    /// The first sample establishes a baseline and executes no ticks.
    pub fn advance_to(
        &mut self,
        now_micros: u64,
        max_ticks: u32,
    ) -> Result<TickProgress, TickClockError> {
        let Some(previous) = self.last_sample_micros else {
            self.last_sample_micros = Some(now_micros);
            return Ok(TickProgress {
                first_tick: None,
                executed_ticks: 0,
                backlog_micros: self.backlog_micros,
            });
        };

        let elapsed = now_micros
            .checked_sub(previous)
            .ok_or(TickClockError::TimeRegression)?;
        let accumulated = self
            .backlog_micros
            .checked_add(elapsed)
            .ok_or(TickClockError::AccumulatorOverflow)?;
        let due_ticks = accumulated / TICK_DURATION_MICROS;
        let executed_ticks = due_ticks.min(u64::from(max_ticks)) as u32;
        let next_tick_index = self
            .tick_index
            .checked_add(u64::from(executed_ticks))
            .ok_or(TickClockError::TickOverflow)?;
        let consumed_micros = u64::from(executed_ticks) * TICK_DURATION_MICROS;
        let backlog_micros = accumulated - consumed_micros;
        let first_tick = if executed_ticks != 0 {
            Some(self.tick_index + 1)
        } else {
            None
        };

        self.last_sample_micros = Some(now_micros);
        self.backlog_micros = backlog_micros;
        self.tick_index = next_tick_index;

        Ok(TickProgress {
            first_tick,
            executed_ticks,
            backlog_micros,
        })
    }

    /// Discards wall-clock debt after suspend while preserving simulation time.
    pub fn resync_after_suspend(&mut self, now_micros: u64) {
        self.last_sample_micros = Some(now_micros);
        self.backlog_micros = 0;
    }

    pub const fn tick_index(&self) -> u64 {
        self.tick_index
    }

    pub const fn backlog_micros(&self) -> u64 {
        self.backlog_micros
    }
}

#[cfg(test)]
mod tests {
    use super::{TickClock, TickClockError};

    #[test]
    fn accumulator_overflow_preserves_the_previous_clock_state() {
        let mut clock = TickClock {
            last_sample_micros: Some(10),
            backlog_micros: u64::MAX,
            tick_index: 7,
        };

        assert_eq!(
            clock.advance_to(11, 1),
            Err(TickClockError::AccumulatorOverflow)
        );
        assert_eq!(clock.last_sample_micros, Some(10));
        assert_eq!(clock.backlog_micros, u64::MAX);
        assert_eq!(clock.tick_index, 7);
    }

    #[test]
    fn zero_tick_advance_does_not_overflow_at_the_maximum_tick_index() {
        let mut clock = TickClock {
            last_sample_micros: Some(10),
            backlog_micros: 0,
            tick_index: u64::MAX,
        };
        let progress = clock.advance_to(10, 0).unwrap();
        assert_eq!(progress.first_tick, None);
        assert_eq!(progress.executed_ticks, 0);
        assert_eq!(clock.tick_index, u64::MAX);
    }
}

/// Device-independent held/edge button actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SemanticButton {
    Jump,
    Sneak,
    Sprint,
    Attack,
    Use,
    Inventory,
    Pause,
}

/// An input action after keyboard/controller mapping and before game rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputAction {
    /// One-tick sprint intent from a platform gesture.
    SprintRequest,
    SetButton {
        button: SemanticButton,
        pressed: bool,
    },
    SetMoveAxes {
        forward: i8,
        strafe: i8,
    },
    LookDelta {
        yaw: i16,
        pitch: i16,
    },
    SelectHotbar {
        slot: u8,
    },
}

/// One sequence-stamped action assigned to a simulation tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputEvent {
    pub sequence: u64,
    pub tick: u64,
    pub action: InputAction,
}

/// An action could not be appended without changing stream semantics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionStreamError {
    /// Simulation input is applied to ticks starting at one.
    InvalidTick,
    /// The fixed-capacity stream is full; the producer must apply backpressure.
    Full,
    /// Actions must be enqueued in nondecreasing tick order.
    TickOrder,
    /// The sequence number space is exhausted.
    SequenceExhausted,
    /// The requested next tick overflows the simulation tick index.
    TickOverflow,
}

/// Bounded FIFO for deterministic, tick-stamped input actions.
///
/// Capacity is selected by the frontend. Events are never overwritten; a full
/// stream returns [`ActionStreamError::Full`]. Events at the same tick retain
/// insertion order through their monotonically increasing sequence numbers.
pub struct ActionStream<const CAPACITY: usize> {
    events: [Option<InputEvent>; CAPACITY],
    len: usize,
    next_sequence: Option<u64>,
    last_enqueued_tick: Option<u64>,
}

impl<const CAPACITY: usize> Default for ActionStream<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAPACITY: usize> ActionStream<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            events: [None; CAPACITY],
            len: 0,
            next_sequence: Some(0),
            last_enqueued_tick: None,
        }
    }

    /// Appends an action and returns its stable sequence number.
    pub fn enqueue(&mut self, tick: u64, action: InputAction) -> Result<u64, ActionStreamError> {
        if tick == 0 {
            return Err(ActionStreamError::InvalidTick);
        }
        if self.len == CAPACITY {
            return Err(ActionStreamError::Full);
        }
        if self
            .last_enqueued_tick
            .is_some_and(|previous_tick| tick < previous_tick)
        {
            return Err(ActionStreamError::TickOrder);
        }
        let sequence = self
            .next_sequence
            .ok_or(ActionStreamError::SequenceExhausted)?;

        self.events[self.len] = Some(InputEvent {
            sequence,
            tick,
            action,
        });
        self.len += 1;
        self.last_enqueued_tick = Some(tick);
        self.next_sequence = sequence.checked_add(1);
        Ok(sequence)
    }

    /// Schedules an input sampled after `current_tick` for the next simulation tick.
    pub fn enqueue_next_tick(
        &mut self,
        current_tick: u64,
        action: InputAction,
    ) -> Result<u64, ActionStreamError> {
        let tick = current_tick
            .checked_add(1)
            .ok_or(ActionStreamError::TickOverflow)?;
        self.enqueue(tick, action)
    }

    /// Removes the oldest event only when its scheduled tick is due.
    pub fn pop_due(&mut self, tick: u64) -> Option<InputEvent> {
        let event = self.events.first().copied().flatten()?;
        if event.tick > tick {
            return None;
        }

        for index in 1..self.len {
            self.events[index - 1] = self.events[index];
        }
        self.len -= 1;
        self.events[self.len] = None;
        Some(event)
    }

    /// Discards pending events at an explicit input-context boundary.
    ///
    /// Sequence numbers remain monotonic so clearing a menu transition cannot
    /// make a later action look like an earlier event in diagnostics.
    pub fn clear(&mut self) {
        self.events = [None; CAPACITY];
        self.len = 0;
        self.last_enqueued_tick = None;
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn capacity(&self) -> usize {
        CAPACITY
    }
}

/// An interaction edge sampled for a fixed simulation tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerActionEdge {
    Attack,
    Use,
}

/// A tick-local edge buffer could not retain another interaction action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TickButtonInputError {
    InteractionEdgeCapacityExceeded,
}

/// Applies ordered semantic button events while retaining held state between
/// simulation ticks and press edges within one tick.
pub struct TickButtonInput<const EDGE_CAPACITY: usize> {
    jump_held: bool,
    jump_pressed: bool,
    sneak_held: bool,
    attack_held: bool,
    use_held: bool,
    sprint_requested: bool,
    interaction_edges: [Option<PlayerActionEdge>; EDGE_CAPACITY],
    interaction_edge_count: usize,
}

impl<const EDGE_CAPACITY: usize> Default for TickButtonInput<EDGE_CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const EDGE_CAPACITY: usize> TickButtonInput<EDGE_CAPACITY> {
    pub const fn new() -> Self {
        Self {
            jump_held: false,
            jump_pressed: false,
            sneak_held: false,
            attack_held: false,
            use_held: false,
            sprint_requested: false,
            interaction_edges: [None; EDGE_CAPACITY],
            interaction_edge_count: 0,
        }
    }

    /// Begins a tick, clearing only one-shot edges and preserving held buttons.
    pub fn begin_tick(&mut self) {
        self.jump_pressed = false;
        self.sprint_requested = false;
        self.interaction_edges = [None; EDGE_CAPACITY];
        self.interaction_edge_count = 0;
    }

    /// Applies one semantic event. Repeated presses without a release are
    /// ignored as duplicate state assignments; a full edge buffer leaves the
    /// corresponding button state unchanged.
    pub fn apply(&mut self, action: InputAction) -> Result<(), TickButtonInputError> {
        let (button, pressed) = match action {
            InputAction::SprintRequest => {
                self.sprint_requested = true;
                return Ok(());
            }
            InputAction::SetButton { button, pressed } => (button, pressed),
            InputAction::SetMoveAxes { .. }
            | InputAction::LookDelta { .. }
            | InputAction::SelectHotbar { .. } => return Ok(()),
        };

        match button {
            SemanticButton::Jump => {
                if pressed && !self.jump_held {
                    self.jump_pressed = true;
                }
                self.jump_held = pressed;
            }
            SemanticButton::Sneak => self.sneak_held = pressed,
            SemanticButton::Attack => {
                if pressed && !self.attack_held {
                    self.push_interaction_edge(PlayerActionEdge::Attack)?;
                }
                self.attack_held = pressed;
            }
            SemanticButton::Use => {
                if pressed && !self.use_held {
                    self.push_interaction_edge(PlayerActionEdge::Use)?;
                }
                self.use_held = pressed;
            }
            SemanticButton::Sprint | SemanticButton::Inventory | SemanticButton::Pause => {}
        }
        Ok(())
    }

    fn push_interaction_edge(
        &mut self,
        edge: PlayerActionEdge,
    ) -> Result<(), TickButtonInputError> {
        if self.interaction_edge_count == EDGE_CAPACITY {
            return Err(TickButtonInputError::InteractionEdgeCapacityExceeded);
        }
        self.interaction_edges[self.interaction_edge_count] = Some(edge);
        self.interaction_edge_count += 1;
        Ok(())
    }

    /// Clears held and pending state after an explicit context or lifecycle change.
    pub fn reset(&mut self) {
        self.jump_held = false;
        self.jump_pressed = false;
        self.sneak_held = false;
        self.attack_held = false;
        self.use_held = false;
        self.sprint_requested = false;
        self.interaction_edges = [None; EDGE_CAPACITY];
        self.interaction_edge_count = 0;
    }

    pub const fn jump_requested(&self) -> bool {
        self.jump_pressed || self.jump_held
    }

    pub const fn jump_held(&self) -> bool {
        self.jump_held
    }

    pub const fn sneak_held(&self) -> bool {
        self.sneak_held
    }

    pub const fn attack_held(&self) -> bool {
        self.attack_held
    }

    pub const fn use_held(&self) -> bool {
        self.use_held
    }

    pub const fn sprint_requested(&self) -> bool {
        self.sprint_requested
    }

    pub const fn interaction_edge_count(&self) -> usize {
        self.interaction_edge_count
    }

    pub fn interaction_edge(&self, index: usize) -> Option<PlayerActionEdge> {
        self.interaction_edges.get(index).copied().flatten()
    }
}
