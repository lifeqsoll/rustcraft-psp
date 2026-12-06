/// Persisted Minecraft world time values advanced by each simulation tick.
///
/// The two values are independent in legacy saves: `time` counts world ticks,
/// while `day_time` drives the day/night cycle. Java 1.5.2 increments both as
/// signed 64-bit values, so overflow wraps in two's-complement order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorldClock {
    time: i64,
    day_time: i64,
}

impl WorldClock {
    pub const fn new(time: i64, day_time: i64) -> Self {
        Self { time, day_time }
    }

    pub const fn time(self) -> i64 {
        self.time
    }

    pub const fn day_time(self) -> i64 {
        self.day_time
    }

    /// Advance both persisted counters by exactly one world simulation tick.
    pub fn tick(&mut self) {
        self.time = self.time.wrapping_add(1);
        self.day_time = self.day_time.wrapping_add(1);
    }
}
