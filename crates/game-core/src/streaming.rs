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
