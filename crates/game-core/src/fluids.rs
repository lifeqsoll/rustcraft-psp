//! Local flowing-liquid update. Notifications, sounds and scheduling belong
//! to the caller. Missing horizontal terrain defers the complete operation.
use crate::{
    blocks::BlockState,
    chunks::{ChunkBlockWrite, ChunkError, ChunkStore},
    java_compat::JavaRandom,
    world::BlockPos,
};
use alloc::vec::Vec;

const SIDES: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
const AIR: BlockState = BlockState::from_raw(0);

/// Material movement blocking plus the liquid-specific registry exceptions.
pub fn blocks_flow(state: BlockState) -> bool {
    !matches!(state.legacy_id().raw(),0|6|8..=11|27|28|30..=32|37..=40|50|51|55|59|66|69|75..=78|93|94|104..=106|111|115|127|131|132|140..=144|149|150|157)
}

pub const fn fluid_tick_delay(block_id: u16, nether: bool) -> u64 {
    match block_id {
        8 => 5,
        10 => {
            if nether {
                10
            } else {
                30
            }
        }
        _ => 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowError {
    MissingChunk,
    InvalidSource,
    CoordinateOverflow,
}

/// A tick can change the origin and either its lower neighbor or four sides.
#[derive(Debug)]
pub struct FlowChanges {
    writes: [ChunkBlockWrite; 5],
    len: usize,
}
impl FlowChanges {
    pub fn writes(&self) -> &[ChunkBlockWrite] {
        &self.writes[..self.len]
    }
    fn push(&mut self, p: BlockPos, s: BlockState) {
        if (0..256).contains(&p.y) {
            self.writes[self.len] = ChunkBlockWrite::new(p, s);
            self.len += 1;
        }
    }
}

fn offset(p: BlockPos, x: i32, y: i32, z: i32) -> Result<BlockPos, FlowError> {
    p.offset_checked(x, y, z)
        .map_err(|_| FlowError::CoordinateOverflow)
}
fn id(s: BlockState) -> u16 {
    s.legacy_id().raw()
}
fn level(s: BlockState, kind: u16) -> Option<u8> {
    (id(s) & !1 == kind).then_some(s.metadata())
}
fn displace(s: BlockState, kind: u16) -> bool {
    level(s, kind).is_none() && !matches!(id(s), 10 | 11) && !blocks_flow(s)
}
fn liquid(kind: u16, depth: u8) -> BlockState {
    BlockState::from_raw(kind | (u16::from(depth) << 12))
}

struct Neighborhood<F> {
    read: F,
    kind: u16,
}
impl<F: Fn(BlockPos) -> Option<BlockState>> Neighborhood<F> {
    fn at(&self, p: BlockPos) -> Result<BlockState, FlowError> {
        if !(0..256).contains(&p.y) {
            return Ok(AIR);
        }
        (self.read)(p).ok_or(FlowError::MissingChunk)
    }
    // Search for a drop, excluding immediate reversals. A sealed plateau
    // gives all directions equal cost and therefore spreads on every side.
    fn costs(&self, p: BlockPos, depth: u8, back: Option<usize>) -> Result<[u8; 4], FlowError> {
        let mut costs = [u8::MAX; 4];
        for (i, (dx, dz)) in SIDES.into_iter().enumerate() {
            if back == Some(i) {
                continue;
            }
            let q = offset(p, dx, 0, dz)?;
            let s = self.at(q)?;
            if blocks_flow(s) || level(s, self.kind) == Some(0) {
                continue;
            }
            if !blocks_flow(self.at(offset(q, 0, -1, 0)?)?) {
                costs[i] = depth;
                if depth > 0 {
                    break;
                }
            } else if depth < 4 {
                costs[i] = *self.costs(q, depth + 1, Some(i ^ 1))?.iter().min().unwrap();
            }
        }
        Ok(costs)
    }
}

/// Evaluate a single flowing water (8) or lava (10) tick. Commit the updated
/// RNG alongside the writes or discard both if the world rejects the edit.
pub fn flow_tick(
    p: BlockPos,
    nether: bool,
    rng: &mut JavaRandom,
    read: impl Fn(BlockPos) -> Option<BlockState>,
) -> Result<FlowChanges, FlowError> {
    let source = read(p).ok_or(FlowError::MissingChunk)?;
    let kind = id(source);
    if !matches!(kind, 8 | 10) {
        return Err(FlowError::InvalidSource);
    }
    let world = Neighborhood { read, kind };
    let mut next_rng = *rng;
    let mut out = FlowChanges {
        writes: [ChunkBlockWrite::new(p, AIR); 5],
        len: 0,
    };
    let old = source.metadata();
    let step = if kind == 10 && !nether { 2 } else { 1 };
    let down = offset(p, 0, -1, 0)?;
    let below = world.at(down)?;
    let mut current = Some(old);
    let mut settle = true;
    if old != 0 {
        let mut min = 8;
        let mut sources = 0;
        for (dx, dz) in SIDES {
            if let Some(d) = level(world.at(offset(p, dx, 0, dz)?)?, kind) {
                sources += u8::from(d == 0);
                min = min.min(if d >= 8 { 0 } else { d });
            }
        }
        current = (min + step < 8).then_some(min + step);
        if let Some(d) = level(world.at(offset(p, 0, 1, 0)?)?, kind) {
            current = Some(d | 8)
        }
        if kind == 8
            && sources >= 2
            && (!liquid_height_material_is_non_solid(below) || level(below, kind) == Some(0))
        {
            current = Some(0);
        }
        if kind == 10
            && old < 8
            && current.is_some_and(|d| d > old && d < 8)
            && next_rng.next_int_bound(4).expect("positive bound") != 0
        {
            current = Some(old);
            settle = false;
        }
    }
    if current != Some(old) {
        out.push(p, current.map_or(AIR, |d| liquid(kind, d)));
    } else if settle {
        out.push(p, liquid(kind + 1, old));
    }
    if displace(below, kind) {
        let replacement = if kind == 10 && matches!(id(below), 8 | 9) {
            BlockState::from_raw(1)
        } else {
            liquid(kind, current.map_or(7, |d| d | 8))
        };
        out.push(down, replacement);
    } else if let Some(d) = current
        && (d == 0 || blocks_flow(below))
    {
        let spread = if d >= 8 { 1 } else { d + step };
        if spread < 8 {
            let costs = world.costs(p, 0, None)?;
            let min = *costs.iter().min().unwrap();
            for (i, (dx, dz)) in SIDES.into_iter().enumerate() {
                let q = offset(p, dx, 0, dz)?;
                if costs[i] == min && displace(world.at(q)?, kind) {
                    out.push(q, liquid(kind, spread));
                }
            }
        }
    }
    *rng = next_rng;
    Ok(out)
}

/// Water below lava is handled by the downward flow tick, not this contact.
pub fn lava_contact(
    p: BlockPos,
    lava: BlockState,
    read: impl Fn(BlockPos) -> Option<BlockState>,
) -> Result<BlockState, FlowError> {
    if !matches!(id(lava), 10 | 11) || lava.metadata() > 4 {
        return Ok(lava);
    }
    for (x, y, z) in [(0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0), (0, 1, 0)] {
        let q = offset(p, x, y, z)?;
        if q.y >= 256 {
            continue;
        }
        if matches!(id(read(q).ok_or(FlowError::MissingChunk)?), 8 | 9) {
            return Ok(BlockState::from_raw(if lava.metadata() == 0 {
                49
            } else {
                4
            }));
        }
    }
    Ok(lava)
}

pub(crate) fn liquid_height_material_is_non_solid(state: BlockState) -> bool {
    matches!(
        state.legacy_id().raw(),
        0 | 6 | 8..=11 | 27 | 28 | 31 | 32 | 37..=40 | 50 | 51 | 55 | 59 | 65 | 66 | 69
            | 75..=78 | 83 | 90 | 93 | 94 | 104..=106 | 111 | 115 | 119 | 127 | 131 | 132
            | 140..=144 | 149 | 150 | 157
    )
}

/// Bounded world-tick queue. Entries are ordered by scheduled time, vanilla
/// priority, then insertion sequence. A fluid position/family has at most one
/// pending callback.
pub struct FluidTickQueue {
    entries: Vec<FluidTick>,
    next_sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FluidTick {
    pub position: BlockPos,
    pub block_id: u16,
    pub due_tick: u64,
    pub priority: i32,
    sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FluidTickRequest {
    pub position: BlockPos,
    pub block_id: u16,
    pub due_tick: u64,
    pub priority: i32,
}

impl FluidTickRequest {
    pub const fn new(position: BlockPos, block_id: u16, due_tick: u64, priority: i32) -> Self {
        Self {
            position,
            block_id,
            due_tick,
            priority,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FluidPlanError {
    TickOverflow,
}

/// Fixed-size neighbor effects from one block change. Callers can merge these
/// writes with the triggering edit and reserve all callbacks before committing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FluidChangePlan {
    writes: [ChunkBlockWrite; 7],
    write_count: usize,
    ticks: [FluidTickRequest; 7],
    tick_count: usize,
}

impl FluidChangePlan {
    pub fn writes(&self) -> &[ChunkBlockWrite] {
        &self.writes[..self.write_count]
    }

    pub fn ticks(&self) -> &[FluidTickRequest] {
        &self.ticks[..self.tick_count]
    }
}

/// Plan the same changed-position and six-neighbor wake-up used by the runtime.
/// `changed_state` overlays the pending edit so the plan can be committed with
/// that edit in one `ChunkStore::set_blocks_atomic` operation.
pub fn plan_fluid_change(
    changed: BlockPos,
    changed_state: BlockState,
    tick: u64,
    include_changed: bool,
    read: impl Fn(BlockPos) -> Option<BlockState>,
) -> Result<FluidChangePlan, FluidPlanError> {
    let candidates = [
        include_changed.then_some(changed),
        changed.offset_checked(0, -1, 0).ok(),
        changed.offset_checked(0, 1, 0).ok(),
        changed.offset_checked(-1, 0, 0).ok(),
        changed.offset_checked(1, 0, 0).ok(),
        changed.offset_checked(0, 0, -1).ok(),
        changed.offset_checked(0, 0, 1).ok(),
    ];
    let mut plan = FluidChangePlan {
        writes: [ChunkBlockWrite::new(changed, changed_state); 7],
        write_count: 0,
        ticks: [FluidTickRequest::new(changed, 0, 0, 0); 7],
        tick_count: 0,
    };
    for position in candidates.into_iter().flatten() {
        let Some(state) = (if position == changed {
            Some(changed_state)
        } else {
            read(position)
        }) else {
            continue;
        };
        let id = state.legacy_id().raw();
        let flowing = match id {
            8 | 9 => Some(8),
            10 | 11 => Some(10),
            _ => None,
        };
        let Some(flowing) = flowing else { continue };
        let due_tick = tick
            .checked_add(fluid_tick_delay(flowing, false))
            .ok_or(FluidPlanError::TickOverflow)?;
        plan.ticks[plan.tick_count] = FluidTickRequest::new(position, flowing, due_tick, 0);
        plan.tick_count += 1;
        if id != flowing {
            plan.writes[plan.write_count] = ChunkBlockWrite::new(
                position,
                BlockState::from_raw((state.raw() & 0xf000) | flowing),
            );
            plan.write_count += 1;
        }
    }
    Ok(plan)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FluidQueueError {
    AllocationFailed,
    Full,
    SequenceOverflow,
    StaleTick,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FluidCommitError {
    Queue(FluidQueueError),
    Chunk(ChunkError),
}

/// A capacity-checked batch that holds exclusive access to its queue until it
/// is either committed or dropped. Dropping it leaves the queue untouched.
pub struct FluidTickBatchReservation<'queue, 'requests> {
    queue: &'queue mut FluidTickQueue,
    requests: &'requests [FluidTickRequest],
    replacing: Option<FluidTick>,
}

impl FluidTickBatchReservation<'_, '_> {
    /// Commit a batch already checked for capacity and sequence overflow.
    pub fn commit(self) {
        if let Some(tick) = self.replacing {
            let removed = self.queue.remove(tick);
            debug_assert!(removed, "reserved fluid tick disappeared before commit");
        }
        for request in self.requests {
            self.queue.schedule_validated(*request);
        }
    }
}

impl FluidTickQueue {
    pub const CAPACITY: usize = 512;

    pub fn new() -> Result<Self, FluidQueueError> {
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(Self::CAPACITY)
            .map_err(|_| FluidQueueError::AllocationFailed)?;
        Ok(Self {
            entries,
            next_sequence: 0,
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Coalesce duplicate updates using vanilla's earliest scheduled time.
    pub fn schedule(
        &mut self,
        position: BlockPos,
        block_id: u16,
        due_tick: u64,
    ) -> Result<bool, FluidQueueError> {
        self.schedule_with_priority(position, block_id, due_tick, 0)
    }

    pub fn schedule_with_priority(
        &mut self,
        position: BlockPos,
        block_id: u16,
        due_tick: u64,
        priority: i32,
    ) -> Result<bool, FluidQueueError> {
        if !matches!(block_id, 8 | 10) {
            return Ok(false);
        }
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.position == position && entry.block_id == block_id)
        {
            if due_tick < entry.due_tick {
                entry.due_tick = due_tick;
                entry.priority = priority;
                return Ok(true);
            }
            return Ok(false);
        }
        if self.entries.len() == Self::CAPACITY {
            return Err(FluidQueueError::Full);
        }
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(FluidQueueError::SequenceOverflow)?;
        self.entries.push(FluidTick {
            position,
            block_id,
            due_tick,
            priority,
            sequence,
        });
        Ok(true)
    }

    /// Schedule a related group of callbacks atomically. Capacity and sequence
    /// limits are checked before the first entry is changed.
    pub fn schedule_batch(&mut self, requests: &[FluidTickRequest]) -> Result<(), FluidQueueError> {
        self.reserve_batch(requests)?.commit();
        Ok(())
    }

    /// Validate capacity and hold exclusive access until the caller commits or
    /// abandons the batch. This lets world storage validate its edit between
    /// queue preflight and queue mutation without exposing a partial schedule.
    pub fn reserve_batch<'queue, 'requests>(
        &'queue mut self,
        requests: &'requests [FluidTickRequest],
    ) -> Result<FluidTickBatchReservation<'queue, 'requests>, FluidQueueError> {
        self.reserve_batch_inner(None, requests)
    }

    /// Reserve a batch that replaces one due callback as part of its commit.
    /// The consumed callback is excluded from capacity accounting, but remains
    /// intact if the caller abandons the reservation or its block writes fail.
    pub fn reserve_batch_replacing<'queue, 'requests>(
        &'queue mut self,
        consumed: FluidTick,
        requests: &'requests [FluidTickRequest],
    ) -> Result<FluidTickBatchReservation<'queue, 'requests>, FluidQueueError> {
        self.reserve_batch_inner(Some(consumed), requests)
    }

    fn reserve_batch_inner<'queue, 'requests>(
        &'queue mut self,
        replacing: Option<FluidTick>,
        requests: &'requests [FluidTickRequest],
    ) -> Result<FluidTickBatchReservation<'queue, 'requests>, FluidQueueError> {
        if replacing.is_some_and(|tick| !self.entries.contains(&tick)) {
            return Err(FluidQueueError::StaleTick);
        }
        let mut new_entries = 0_usize;
        for (index, request) in requests.iter().enumerate() {
            if !matches!(request.block_id, 8 | 10)
                || self.entries.iter().any(|entry| {
                    Some(*entry) != replacing
                        && entry.position == request.position
                        && entry.block_id == request.block_id
                })
                || requests[..index].iter().any(|previous| {
                    previous.position == request.position && previous.block_id == request.block_id
                })
            {
                continue;
            }
            new_entries = new_entries
                .checked_add(1)
                .ok_or(FluidQueueError::SequenceOverflow)?;
        }
        let resulting_len = self.entries.len() - usize::from(replacing.is_some());
        if resulting_len.saturating_add(new_entries) > Self::CAPACITY {
            return Err(FluidQueueError::Full);
        }
        self.next_sequence
            .checked_add(u64::try_from(new_entries).map_err(|_| FluidQueueError::SequenceOverflow)?)
            .ok_or(FluidQueueError::SequenceOverflow)?;
        Ok(FluidTickBatchReservation {
            queue: self,
            requests,
            replacing,
        })
    }

    fn schedule_validated(&mut self, request: FluidTickRequest) {
        if !matches!(request.block_id, 8 | 10) {
            return;
        }
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.position == request.position && entry.block_id == request.block_id)
        {
            if request.due_tick < entry.due_tick {
                entry.due_tick = request.due_tick;
                entry.priority = request.priority;
            }
            return;
        }
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .expect("fluid batch reservation validates sequence capacity");
        self.entries.push(FluidTick {
            position: request.position,
            block_id: request.block_id,
            due_tick: request.due_tick,
            priority: request.priority,
            sequence,
        });
    }

    /// Iterate over a stable value snapshot of all queued callbacks.
    pub fn iter(&self) -> impl Iterator<Item = FluidTick> + '_ {
        self.entries.iter().copied()
    }

    pub fn next_due(&self, current_tick: u64) -> Option<FluidTick> {
        self.entries
            .iter()
            .copied()
            .filter(|entry| entry.due_tick <= current_tick)
            .min_by_key(|entry| (entry.due_tick, entry.priority, entry.sequence))
    }

    pub fn remove(&mut self, tick: FluidTick) -> bool {
        let Some(i) = self.entries.iter().position(|entry| *entry == tick) else {
            return false;
        };
        self.entries.swap_remove(i);
        true
    }
}

impl FluidTickQueue {
    /// Move an existing callback without changing its position in the queue.
    /// This is used when a callback cannot inspect a neighboring chunk yet.
    pub fn reschedule(&mut self, tick: FluidTick, due_tick: u64) -> Result<bool, FluidQueueError> {
        let Some(entry) = self.entries.iter_mut().find(|entry| **entry == tick) else {
            return Ok(false);
        };
        if entry.due_tick == due_tick {
            return Ok(false);
        }
        entry.due_tick = due_tick;
        Ok(true)
    }
}

/// Commit a block batch only when its complete fluid callback group fits. A
/// failed queue preflight or block write leaves both stores unchanged.
pub fn commit_fluid_block_batch(
    chunks: &mut ChunkStore,
    queue: &mut FluidTickQueue,
    writes: &[ChunkBlockWrite],
    requests: &[FluidTickRequest],
) -> Result<usize, FluidCommitError> {
    let reservation = queue
        .reserve_batch(requests)
        .map_err(FluidCommitError::Queue)?;
    let changed = chunks
        .set_blocks_atomic(writes)
        .map_err(FluidCommitError::Chunk)?;
    reservation.commit();
    Ok(changed)
}

/// Commit a fluid callback's block outputs and its complete new callback group
/// while consuming the current callback. Queue saturation or storage failure
/// leaves both the live chunk and the current callback intact.
pub fn commit_fluid_tick_batch(
    chunks: &mut ChunkStore,
    queue: &mut FluidTickQueue,
    consumed: FluidTick,
    writes: &[ChunkBlockWrite],
    requests: &[FluidTickRequest],
) -> Result<usize, FluidCommitError> {
    let reservation = queue
        .reserve_batch_replacing(consumed, requests)
        .map_err(FluidCommitError::Queue)?;
    let changed = chunks
        .set_blocks_atomic(writes)
        .map_err(FluidCommitError::Chunk)?;
    reservation.commit();
    Ok(changed)
}
