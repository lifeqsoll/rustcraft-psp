//! Minecraft Java 1.5.2 saved weather state and tick transition.
//!
//! Random draws are supplied by the caller so weather uses the same ordered
//! Java-compatible world RNG stream as the rest of the simulation.

use crate::java_compat::{JavaRandom, JavaRandomError};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldWeatherRuntimeSnapshot {
    pub rain_time: i32,
    pub raining: bool,
    pub thunder_time: i32,
    pub thundering: bool,
    pub previous_rain: f32,
    pub rain: f32,
    pub previous_thunder: f32,
    pub thunder: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldWeather {
    rain_time: i32,
    raining: bool,
    thunder_time: i32,
    thundering: bool,
    previous_rain: f32,
    rain: f32,
    previous_thunder: f32,
    thunder: f32,
}

impl WorldWeather {
    /// Initialize weather as the original `World` constructor does after
    /// reading `rainTime`, `raining`, `thunderTime`, and `thundering`.
    pub const fn from_saved_state(
        rain_time: i32,
        raining: bool,
        thunder_time: i32,
        thundering: bool,
    ) -> Self {
        Self {
            rain_time,
            raining,
            thunder_time,
            thundering,
            previous_rain: 0.0,
            rain: if raining { 1.0 } else { 0.0 },
            previous_thunder: 0.0,
            thunder: if thundering { 1.0 } else { 0.0 },
        }
    }

    /// Restore a controlled runtime snapshot, including the renderer's
    /// previous/current interpolation strengths.
    pub const fn from_runtime_snapshot(snapshot: WorldWeatherRuntimeSnapshot) -> Self {
        Self {
            rain_time: snapshot.rain_time,
            raining: snapshot.raining,
            thunder_time: snapshot.thunder_time,
            thundering: snapshot.thundering,
            previous_rain: snapshot.previous_rain,
            rain: snapshot.rain,
            previous_thunder: snapshot.previous_thunder,
            thunder: snapshot.thunder,
        }
    }

    pub const fn rain_time(self) -> i32 {
        self.rain_time
    }

    pub const fn is_raining(self) -> bool {
        self.raining
    }

    pub const fn thunder_time(self) -> i32 {
        self.thunder_time
    }

    pub const fn is_thundering(self) -> bool {
        self.thundering
    }

    pub const fn previous_rain(self) -> f32 {
        self.previous_rain
    }

    pub const fn rain(self) -> f32 {
        self.rain
    }

    pub const fn previous_thunder(self) -> f32 {
        self.previous_thunder
    }

    pub const fn thunder(self) -> f32 {
        self.thunder
    }

    /// Advance one original 1.5.2 weather tick.
    ///
    /// The dimension flag corresponds to `Dimension.noSky`; the original
    /// `World.tickWeather` returns before timers, interpolation, or random
    /// draws in dimensions without weather.
    pub fn tick(
        &mut self,
        dimension_has_weather: bool,
        random: &mut JavaRandom,
    ) -> Result<(), JavaRandomError> {
        if !dimension_has_weather {
            return Ok(());
        }

        if self.thunder_time <= 0 {
            self.thunder_time = if self.thundering {
                random.next_int_bound(12_000)? + 3_600
            } else {
                random.next_int_bound(168_000)? + 12_000
            };
        } else {
            self.thunder_time -= 1;
            if self.thunder_time <= 0 {
                self.thundering = !self.thundering;
            }
        }

        if self.rain_time <= 0 {
            self.rain_time = if self.raining {
                random.next_int_bound(12_000)? + 12_000
            } else {
                random.next_int_bound(168_000)? + 12_000
            };
        } else {
            self.rain_time -= 1;
            if self.rain_time <= 0 {
                self.raining = !self.raining;
            }
        }

        self.previous_rain = self.rain;
        self.rain = if self.raining {
            (f64::from(self.rain) + 0.01) as f32
        } else {
            (f64::from(self.rain) - 0.01) as f32
        };
        self.rain = self.rain.clamp(0.0, 1.0);

        self.previous_thunder = self.thunder;
        self.thunder = if self.thundering {
            (f64::from(self.thunder) + 0.01) as f32
        } else {
            (f64::from(self.thunder) - 0.01) as f32
        };
        self.thunder = self.thunder.clamp(0.0, 1.0);

        Ok(())
    }
}
