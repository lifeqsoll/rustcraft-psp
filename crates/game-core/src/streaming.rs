//! Bounded player-centered chunk-window planning for the runtime streamer.

use crate::world::ChunkPos;

/// Maximum supported half-width. Radius four is an 81-chunk square window.
pub const MAX_CHUNK_WINDOW_RADIUS: u8 = 4;

const STREAMING_RETRY_DELAY_TICKS: u64 = 20;

/// Failure while replacing the drawable mesh set for a streamed window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeshReplacementError<E> {
    Replace(E),
    ReplaceAndRestore { replace: E, restore: E },
    Commit(E),
    CommitAndRestore { commit: E, restore: E },
}

/// The operation requested by [`replace_mesh_set_with_rollback`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeshReplacementStage {
    Replace,
    Commit,
    Restore,
}

/// Replaces a mesh set and invokes `restore` after any failed replacement.
///
/// The caller must keep the chunk data needed by `restore` resident until this
/// function succeeds. The `Commit` stage must be all-or-nothing so a failed
/// commit can still restore the old drawable window. This makes partial uploads
/// retryable without advancing the streaming window.
pub fn replace_mesh_set_with_rollback<E>(
    mut operation: impl FnMut(MeshReplacementStage) -> Result<(), E>,
) -> Result<(), MeshReplacementError<E>> {
    match operation(MeshReplacementStage::Replace) {
        Ok(()) => match operation(MeshReplacementStage::Commit) {
            Ok(()) => Ok(()),
            Err(commit_error) => match operation(MeshReplacementStage::Restore) {
                Ok(()) => Err(MeshReplacementError::Commit(commit_error)),
                Err(restore_error) => Err(MeshReplacementError::CommitAndRestore {
                    commit: commit_error,
                    restore: restore_error,
                }),
            },
        },
        Err(replace_error) => match operation(MeshReplacementStage::Restore) {
            Ok(()) => Err(MeshReplacementError::Replace(replace_error)),
            Err(restore_error) => Err(MeshReplacementError::ReplaceAndRestore {
                replace: replace_error,
                restore: restore_error,
            }),
        },
    }
}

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
    precommit_center: Option<ChunkPos>,
    precommit_count: usize,
    precommit_index: usize,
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
            precommit_center: None,
            precommit_count: 0,
            precommit_index: 0,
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
        self.precommit_center = None;
        self.precommit_count = 0;
        self.precommit_index = 0;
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
            Ok(()) => {
                if self.precommit_center == Some(center)
                    && self.precommit_index < self.precommit_count
                {
                    self.precommit_index += 1;
                }
                Ok(true)
            }
            Err(error) => {
                self.fail(blocked_position, current_tick);
                Err(error)
            }
        }
    }

    /// Returns the next outgoing chunk's index for streamed precommit work.
    /// The caller may finish one dirty save and return to the frame loop before
    /// requesting another. Failed precommit work leaves the cursor in place.
    pub fn next_precommit_index(&mut self, center: ChunkPos, count: usize) -> Option<usize> {
        if self.target_center != Some(center)
            || self.commit_candidate != Some(center)
            || self.blocked_position.is_some()
        {
            return None;
        }
        if self.precommit_center != Some(center) || self.precommit_count != count {
            self.precommit_center = Some(center);
            self.precommit_count = count;
            self.precommit_index = 0;
        }
        (self.precommit_index < self.precommit_count).then_some(self.precommit_index)
    }

    /// Runs target-window mesh-capacity preflight for the latest ready plan. A
    /// failure clears commit readiness, so callers cannot proceed to eviction
    /// or center commit. The same gate is used by the runtime and host fixtures.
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

    /// Replaces a preflighted drawable window, commits outgoing data, and only
    /// then advances the center. Any replace/commit failure restores the old
    /// mesh set and schedules the normal stream retry before returning.
    pub fn execute_mesh_commit<E>(
        &mut self,
        center: ChunkPos,
        blocked_position: ChunkPos,
        current_tick: u64,
        operation: impl FnMut(MeshReplacementStage) -> Result<(), E>,
    ) -> Result<bool, MeshReplacementError<E>> {
        if self.target_center != Some(center)
            || self.commit_candidate != Some(center)
            || self.preflighted_center != Some(center)
            || self.blocked_position.is_some()
        {
            return Ok(false);
        }
        match replace_mesh_set_with_rollback(operation) {
            Ok(()) => Ok(self.commit(center)),
            Err(error) => {
                self.fail(blocked_position, current_tick);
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
        self.precommit_center = None;
        self.precommit_count = 0;
        self.precommit_index = 0;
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
    /// All target chunks are resident; preflight target mesh capacity before eviction.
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

    /// Fill the initial window around saved feet, keeping all block coordinates representable.
    pub fn plan_startup(
        self,
        x: f64,
        z: f64,
        loads: &mut [ChunkPos],
    ) -> Result<ChunkPos, ChunkWindowError> {
        let axis = |value: f64| {
            let block = libm::floor(value);
            let margin = i32::from(self.radius) * 16;
            if !block.is_finite()
                || block < f64::from(i32::MIN + margin)
                || block > f64::from(i32::MAX - margin)
            {
                return Err(ChunkWindowError::CoordinateOverflow);
            }
            Ok(block as i32)
        };
        let center = crate::world::BlockPos::new(axis(x)?, 0, axis(z)?).chunk();
        self.plan(center, &[], loads, &mut [])?;
        Ok(center)
    }

    /// Returns whether a signed chunk coordinate is inside a centered window.
    pub fn contains(self, center: ChunkPos, position: ChunkPos) -> bool {
        within(center, self.radius, position)
    }

    /// Returns whether `position` needs a new mesh after shifting from one
    /// centered window to another.
    ///
    /// Meshes depend on neighboring chunk data for face culling and corner
    /// lighting. A target-window chunk must therefore be rebuilt when it is
    /// newly resident or when membership changes for any of its eight
    /// neighboring chunks. Chunks whose local neighborhood remains identical
    /// can keep their existing mesh handles across a streaming step.
    pub fn mesh_dependencies_changed(
        self,
        old_center: ChunkPos,
        new_center: ChunkPos,
        position: ChunkPos,
    ) -> bool {
        if !self.contains(new_center, position) {
            return false;
        }
        if !self.contains(old_center, position) {
            return true;
        }

        for dz in -1_i32..=1 {
            for dx in -1_i32..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                let (Some(x), Some(z)) = (position.x.checked_add(dx), position.z.checked_add(dz))
                else {
                    continue;
                };
                let neighbor = ChunkPos::new(x, z);
                if self.contains(old_center, neighbor) != self.contains(new_center, neighbor) {
                    return true;
                }
            }
        }
        false
    }

    /// Writes target-window resident chunks whose mesh cannot be reused after
    /// a window shift. `resident` must contain unique chunk positions; the
    /// returned count is bounded by its length.
    pub fn mesh_rebuild_set(
        self,
        old_center: ChunkPos,
        new_center: ChunkPos,
        resident: &[ChunkPos],
        output: &mut [ChunkPos],
    ) -> Result<usize, ChunkWindowError> {
        let count = resident
            .iter()
            .filter(|&&position| self.mesh_dependencies_changed(old_center, new_center, position))
            .count();
        if count > output.len() {
            return Err(ChunkWindowError::OutputCapacityTooSmall);
        }

        let mut output_count = 0;
        for &position in resident {
            if self.mesh_dependencies_changed(old_center, new_center, position) {
                output[output_count] = position;
                output_count += 1;
            }
        }
        Ok(output_count)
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

    /// Chooses the next bounded window center after collision detects an
    /// unloaded neighboring chunk. Keep this to one step even when the player
    /// is still inside the committed window: jumping directly to that player
    /// chunk can require more load slots than a single streaming step allows.
    pub const fn next_center_for_preload(current: ChunkPos, player: ChunkPos) -> ChunkPos {
        Self::next_center(current, player)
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
