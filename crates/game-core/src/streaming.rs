//! Bounded player-centered chunk-window planning for the runtime streamer.

use crate::world::ChunkPos;

/// Maximum supported half-width. Radius four is an 81-chunk square window.
pub const MAX_CHUNK_WINDOW_RADIUS: u8 = 4;

const STREAMING_RETRY_DELAY_TICKS: u64 = 20;

/// Delays a failed streaming transition by one second at the historical 20 TPS.
///
/// The runtime calls [`should_wait`](Self::should_wait) on each frame. Once the
/// deadline is reached, the gate opens exactly once and the caller can retry.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StreamingRetryGate {
    retry_after_tick: Option<u64>,
}

impl StreamingRetryGate {
    /// Schedules another attempt one simulation second after `current_tick`.
    pub fn schedule(&mut self, current_tick: u64) {
        self.retry_after_tick = Some(current_tick.saturating_add(STREAMING_RETRY_DELAY_TICKS));
    }

    /// Returns whether the caller must keep waiting for the retry deadline.
    pub fn should_wait(&mut self, current_tick: u64) -> bool {
        let Some(retry_after_tick) = self.retry_after_tick else {
            return false;
        };
        if current_tick < retry_after_tick {
            true
        } else {
            self.retry_after_tick = None;
            false
        }
    }

    /// Cancels a scheduled retry, such as when a transition is replaced.
    pub fn reset(&mut self) {
        self.retry_after_tick = None;
    }
}

/// Tracks the committed center and the one window shift currently being staged.
///
/// Failed transitions stay attached to their target until the retry deadline
/// opens. A blocked or mismatched target cannot be committed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StreamingTransition {
    committed_center: ChunkPos,
    target_center: Option<ChunkPos>,
    blocked_position: Option<ChunkPos>,
    load_candidate: Option<(ChunkPos, ChunkPos)>,
    commit_candidate: Option<ChunkPos>,
    preflighted_center: Option<ChunkPos>,
    retry_gate: StreamingRetryGate,
}

impl StreamingTransition {
    pub const fn new(committed_center: ChunkPos) -> Self {
        Self {
            committed_center,
            target_center: None,
            blocked_position: None,
            load_candidate: None,
            commit_candidate: None,
            preflighted_center: None,
            retry_gate: StreamingRetryGate {
                retry_after_tick: None,
            },
        }
    }

    pub const fn committed_center(self) -> ChunkPos {
        self.committed_center
    }

    pub const fn target_center(self) -> Option<ChunkPos> {
        self.target_center
    }

    pub const fn blocked_position(self) -> Option<ChunkPos> {
        self.blocked_position
    }

    /// Begins staging a window shift and clears failure state from an old shift.
    pub fn begin(&mut self, target_center: ChunkPos) {
        self.target_center = Some(target_center);
        self.blocked_position = None;
        self.load_candidate = None;
        self.commit_candidate = None;
        self.preflighted_center = None;
        self.retry_gate.reset();
    }

    /// Records a failed load/save attempt and schedules its next attempt.
    pub fn fail(&mut self, position: ChunkPos, current_tick: u64) {
        self.blocked_position = Some(position);
        self.load_candidate = None;
        self.commit_candidate = None;
        self.preflighted_center = None;
        self.retry_gate.schedule(current_tick);
    }

    /// Plans the next bounded load or commit step for the active window shift.
    ///
    /// The output buffers are filled by [`ChunkWindow::plan`]. A caller may
    /// load only the returned chunk, then call this again on the next frame.
    /// `ReadyToCommit` is returned only after every missing chunk is resident;
    /// it does not itself authorize eviction or center commit.
    pub fn plan_step(
        &mut self,
        window: ChunkWindow,
        current: &[ChunkPos],
        loads: &mut [ChunkPos],
        evictions: &mut [ChunkPos],
        current_tick: u64,
    ) -> Result<StreamingStep, ChunkWindowError> {
        self.load_candidate = None;
        self.commit_candidate = None;
        self.preflighted_center = None;
        let Some(center) = self.target_center else {
            return Ok(StreamingStep::Idle);
        };
        if let Some(blocked_position) = self.blocked_position
            && self.wait_for_retry(current_tick)
        {
            return Ok(StreamingStep::Waiting {
                center,
                blocked_position,
            });
        }

        let delta = window.plan(center, current, loads, evictions)?;
        if delta.load_count != 0 {
            self.load_candidate = Some((center, loads[0]));
            return Ok(StreamingStep::LoadChunk {
                center,
                position: loads[0],
                evict_count: delta.evict_count,
            });
        }
        self.commit_candidate = Some(center);
        Ok(StreamingStep::ReadyToCommit {
            center,
            evict_count: delta.evict_count,
        })
    }

    /// Runs one planned load operation and schedules retry state on failure.
    /// The runtime and host fixtures use this wrapper so a failed region read,
    /// import, or generation step cannot advance the committed window center.
    pub fn execute_load<E>(
        &mut self,
        center: ChunkPos,
        position: ChunkPos,
        current_tick: u64,
        load: impl FnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        if self.target_center != Some(center)
            || self.load_candidate != Some((center, position))
            || self.blocked_position.is_some()
        {
            return Ok(false);
        }
        match load() {
            Ok(()) => {
                self.load_candidate = None;
                Ok(true)
            }
            Err(error) => {
                self.fail(position, current_tick);
                Err(error)
            }
        }
    }

    /// Records one result from saving/protecting outgoing chunks before
    /// eviction. Failures cancel commit readiness and use the same retry gate
    /// as a failed incoming chunk load.
    pub fn finish_precommit<E>(
        &mut self,
        center: ChunkPos,
        blocked_position: ChunkPos,
        current_tick: u64,
        result: Result<(), E>,
    ) -> Result<bool, E> {
        if self.target_center != Some(center)
            || self.commit_candidate != Some(center)
            || self.blocked_position.is_some()
        {
            return Ok(false);
        }
        match result {
            Ok(()) => Ok(true),
            Err(error) => {
                self.fail(blocked_position, current_tick);
                Err(error)
            }
        }
    }

    /// Runs target-window mesh preflight for the latest ready plan. A failure
    /// clears commit readiness, so callers cannot proceed to eviction or
    /// center commit. The same gate is used by the runtime and host fixtures.
    pub fn preflight_meshes<E>(
        &mut self,
        center: ChunkPos,
        preflight: impl FnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        if self.target_center != Some(center)
            || self.commit_candidate != Some(center)
            || self.blocked_position.is_some()
        {
            return Ok(false);
        }
        match preflight() {
            Ok(()) => Ok(self.finish_mesh_preflight(center, true)),
            Err(error) => {
                self.finish_mesh_preflight(center, false);
                Err(error)
            }
        }
    }

    fn finish_mesh_preflight(&mut self, center: ChunkPos, succeeded: bool) -> bool {
        if self.target_center != Some(center)
            || self.commit_candidate != Some(center)
            || self.blocked_position.is_some()
        {
            return false;
        }
        if !succeeded {
            self.commit_candidate = None;
            self.preflighted_center = None;
            return false;
        }
        self.preflighted_center = Some(center);
        true
    }

    /// Returns whether the current transition must still wait.
    ///
    /// When the deadline opens, the blocked marker is cleared so the caller can
    /// retry the pending work during this call.
    pub fn wait_for_retry(&mut self, current_tick: u64) -> bool {
        if self.blocked_position.is_none() {
            return false;
        }
        if self.retry_gate.should_wait(current_tick) {
            true
        } else {
            self.blocked_position = None;
            false
        }
    }

    /// Commits `target_center` only for the active, unblocked transition.
    pub fn commit(&mut self, target_center: ChunkPos) -> bool {
        if self.target_center != Some(target_center)
            || self.blocked_position.is_some()
            || self.preflighted_center != Some(target_center)
        {
            return false;
        }
        self.committed_center = target_center;
        self.target_center = None;
        self.load_candidate = None;
        self.commit_candidate = None;
        self.preflighted_center = None;
        self.retry_gate.reset();
        true
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkWindowError {
    RadiusOutOfRange,
    CoordinateOverflow,
    OutputCapacityTooSmall,
    DuplicateCurrentPosition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkWindowDelta {
    pub desired_count: usize,
    pub load_count: usize,
    pub evict_count: usize,
}

/// The one safe operation the shared chunk-window transition planner is ready
/// for the runtime to perform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamingStep {
    /// No center change is pending.
    Idle,
    /// A failed operation is waiting for its retry tick.
    Waiting {
        center: ChunkPos,
        blocked_position: ChunkPos,
    },
    /// Load this missing chunk, then ask the planner again on the next frame.
    LoadChunk {
        center: ChunkPos,
        position: ChunkPos,
        evict_count: usize,
    },
    /// All target chunks are resident; preflight its meshes before eviction.
    ReadyToCommit {
        center: ChunkPos,
        evict_count: usize,
    },
}

/// Plans a square resident window without allocating or mutating chunk storage.
/// The caller supplies output buffers and commits loads before safe evictions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkWindow {
    radius: u8,
}

impl ChunkWindow {
    pub const fn new(radius: u8) -> Result<Self, ChunkWindowError> {
        if radius > MAX_CHUNK_WINDOW_RADIUS {
            Err(ChunkWindowError::RadiusOutOfRange)
        } else {
            Ok(Self { radius })
        }
    }

    pub const fn radius(self) -> u8 {
        self.radius
    }

    /// Returns whether a signed chunk coordinate is inside a centered window.
    pub fn contains(self, center: ChunkPos, position: ChunkPos) -> bool {
        within(center, self.radius, position)
    }

    /// Advances at most one chunk along one axis toward a requested center.
    ///
    /// Stepping one axis at a time bounds a radius-one shift to three staged
    /// chunks, even when the player crosses a corner diagonally.
    pub const fn next_center(current: ChunkPos, requested: ChunkPos) -> ChunkPos {
        if current.x < requested.x {
            ChunkPos::new(current.x + 1, current.z)
        } else if current.x > requested.x {
            ChunkPos::new(current.x - 1, current.z)
        } else if current.z < requested.z {
            ChunkPos::new(current.x, current.z + 1)
        } else if current.z > requested.z {
            ChunkPos::new(current.x, current.z - 1)
        } else {
            current
        }
    }

    /// Fills `loads` and `evictions` in deterministic Z-major order.
    /// On any error, neither output slice is changed.
    pub fn plan(
        self,
        center: ChunkPos,
        current: &[ChunkPos],
        loads: &mut [ChunkPos],
        evictions: &mut [ChunkPos],
    ) -> Result<ChunkWindowDelta, ChunkWindowError> {
        if current
            .iter()
            .enumerate()
            .any(|(index, position)| current[..index].contains(position))
        {
            return Err(ChunkWindowError::DuplicateCurrentPosition);
        }

        let radius = i32::from(self.radius);
        let min_x = center
            .x
            .checked_sub(radius)
            .ok_or(ChunkWindowError::CoordinateOverflow)?;
        let max_x = center
            .x
            .checked_add(radius)
            .ok_or(ChunkWindowError::CoordinateOverflow)?;
        let min_z = center
            .z
            .checked_sub(radius)
            .ok_or(ChunkWindowError::CoordinateOverflow)?;
        let max_z = center
            .z
            .checked_add(radius)
            .ok_or(ChunkWindowError::CoordinateOverflow)?;
        let side = usize::from(self.radius) * 2 + 1;
        let desired_count = side
            .checked_mul(side)
            .ok_or(ChunkWindowError::CoordinateOverflow)?;

        let mut load_count = 0;
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                if !current.contains(&ChunkPos::new(x, z)) {
                    load_count += 1;
                }
            }
        }
        let evict_count = current
            .iter()
            .filter(|position| !within(center, self.radius, **position))
            .count();
        if load_count > loads.len() || evict_count > evictions.len() {
            return Err(ChunkWindowError::OutputCapacityTooSmall);
        }

        let mut load_index = 0;
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                let position = ChunkPos::new(x, z);
                if !current.contains(&position) {
                    loads[load_index] = position;
                    load_index += 1;
                }
            }
        }
        let mut eviction_index = 0;
        for position in current.iter().copied() {
            if !within(center, self.radius, position) {
                evictions[eviction_index] = position;
                eviction_index += 1;
            }
        }

        Ok(ChunkWindowDelta {
            desired_count,
            load_count,
            evict_count,
        })
    }
}

fn within(center: ChunkPos, radius: u8, position: ChunkPos) -> bool {
    let radius = i64::from(radius);
    (i64::from(position.x) - i64::from(center.x)).abs() <= radius
        && (i64::from(position.z) - i64::from(center.z)).abs() <= radius
}
