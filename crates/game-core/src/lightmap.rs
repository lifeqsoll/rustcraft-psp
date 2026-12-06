//! Minecraft Java Edition 1.5.2's two-coordinate block light lookup.
//!
//! The game keeps sky light and block light as separate 0..=15 coordinates,
//! then combines them through an environment-dependent 16×16 ABGR table. The
//! generated-world renderer derives no-weather sunlight from persisted
//! `DayTime` and refreshes resident meshes when the table changes. Weather,
//! view-dependent sunrise tint and player effects remain separate inputs.

/// Dimension branch used by `GameRenderer.updateLightMap` in 1.5.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LightmapDimension {
    /// Uses the standard three-channel sky plus torch light calculation.
    Overworld,
    /// Applies the original Nether red tint after combining light channels.
    Nether,
    /// Other dimensions use the standard path unless their renderer adds a
    /// version-specific override.
    Other,
}

/// Base 1.5.2 dimension brightness values captured from `acn.a()`.
pub const LIGHT_BRIGHTNESS_152: [f32; 16] = [
    0.0,
    0.017543858,
    0.037037037,
    0.058823526,
    0.08333333,
    0.11111113,
    0.14285712,
    0.1794872,
    0.22222225,
    0.2727273,
    0.33333334,
    0.40740743,
    0.50000006,
    0.61904764,
    0.77777773,
    1.0,
];

/// Inputs consumed while building one original 1.5.2 lightmap table.
///
/// `dimension_brightness` comes from the active dimension's 16-entry light
/// brightness table. `sky_brightness` is the world's sampled sky brightness.
/// `sunrise_sunset` is the interpolated sunrise/sunset strength, when active;
/// `night_vision_strength` is the strength returned by the active effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightmapInputs {
    pub dimension_brightness: [f32; 16],
    pub sky_brightness: f32,
    pub torch_flicker: f32,
    pub lightning: bool,
    pub dimension: LightmapDimension,
    pub sunrise_sunset: Option<f32>,
    pub gamma: f32,
    pub night_vision_strength: Option<f32>,
}

impl LightmapInputs {
    /// Fixed full-day Overworld input used by controlled fixtures and defaults.
    pub const fn overworld_day() -> Self {
        Self {
            dimension_brightness: LIGHT_BRIGHTNESS_152,
            sky_brightness: 1.0,
            torch_flicker: 0.0,
            lightning: false,
            dimension: LightmapDimension::Overworld,
            sunrise_sunset: None,
            gamma: 0.0,
            night_vision_strength: None,
        }
    }

    /// Builds the no-weather Overworld inputs for a saved 1.5.2 `DayTime`.
    ///
    /// Runtime rain, thunder, gamma, potion effects, torch flicker and the
    /// camera-facing sunrise tint are separate inputs and are not synthesized
    /// here. The time and sunlight calculations follow `Dimension.getTimeOfDay`
    /// and the corresponding `World` bytecode.
    pub fn overworld_for_time(day_time: i64, partial_ticks: f32) -> Self {
        Self::overworld_for_weather(day_time, partial_ticks, 0.0, 0.0, 0.0, 0.0)
    }

    /// Builds Overworld inputs from saved `DayTime` and interpolated
    /// previous/current rain and thunder strengths.
    pub fn overworld_for_weather(
        day_time: i64,
        partial_ticks: f32,
        previous_rain: f32,
        rain: f32,
        previous_thunder: f32,
        thunder: f32,
    ) -> Self {
        Self {
            sky_brightness: legacy_overworld_sky_brightness_with_weather(
                day_time,
                partial_ticks,
                previous_rain,
                rain,
                previous_thunder,
                thunder,
            ),
            ..Self::overworld_day()
        }
    }
}

/// Returns the smoothed 1.5.2 Overworld day phase in the range `[0, 1]`.
///
/// This matches `Dimension.getTimeOfDay(long, float)`: Java's signed remainder,
/// 24,000-tick wrap, quarter-cycle offset, and cosine easing are kept in the
/// same float/double order as the original bytecode.
pub fn legacy_overworld_time_of_day(day_time: i64, partial_ticks: f32) -> f32 {
    let wrapped_ticks = (day_time % 24_000) as i32 as f32;
    let mut phase = (wrapped_ticks + partial_ticks) / 24_000.0 - 0.25;
    if phase < 0.0 {
        phase += 1.0;
    }
    if phase > 1.0 {
        phase -= 1.0;
    }

    let unsmoothed_phase = phase;
    let cosine = libm::cos(f64::from(phase) * core::f64::consts::PI);
    let eased_phase = 1.0 - ((cosine + 1.0) / 2.0) as f32;
    phase = unsmoothed_phase + (eased_phase - unsmoothed_phase) / 3.0;
    phase
}

/// Returns the no-weather 1.5.2 Overworld sky-light brightness for `DayTime`.
///
/// The original world calculation uses the 65,536-entry `MathHelper.cos`
/// lookup table. Its selected entry is evaluated with the same table-index and
/// table-angle formulas, avoiding a per-world 256 KiB copy of that table.
pub fn legacy_overworld_sky_brightness(day_time: i64, partial_ticks: f32) -> f32 {
    legacy_overworld_sky_brightness_with_weather(day_time, partial_ticks, 0.0, 0.0, 0.0, 0.0)
}

/// Returns the 1.5.2 Overworld sky brightness with interpolated rain and thunder.
///
/// The four weather values are the previous/current World rain and thunder
/// strengths. Java interpolates thunder and then scales it by interpolated
/// rain before applying the two independent sunlight attenuation factors.
pub fn legacy_overworld_sky_brightness_with_weather(
    day_time: i64,
    partial_ticks: f32,
    previous_rain: f32,
    rain: f32,
    previous_thunder: f32,
    thunder: f32,
) -> f32 {
    let phase = legacy_overworld_time_of_day(day_time, partial_ticks);
    let angle = phase * core::f32::consts::PI * 2.0;
    let mut sunlight = 1.0 - (1.0 - (legacy_math_helper_cos(angle) * 2.0 + 0.2)).clamp(0.0, 1.0);

    let rain_strength = previous_rain + (rain - previous_rain) * partial_ticks;
    let rain_factor = 1.0 - f64::from(rain_strength * 5.0) / 16.0;
    sunlight = (f64::from(sunlight) * rain_factor) as f32;

    let thunder_strength =
        (previous_thunder + (thunder - previous_thunder) * partial_ticks) * rain_strength;
    let thunder_factor = 1.0 - f64::from(thunder_strength * 5.0) / 16.0;
    sunlight = (f64::from(sunlight) * thunder_factor) as f32;

    sunlight * 0.8 + 0.2
}

fn legacy_math_helper_cos(angle: f32) -> f32 {
    let table_index = (angle * 10_430.378 + 16_384.0) as i32 as u16;
    let table_angle = (f64::from(table_index) * core::f64::consts::PI * 2.0) / 65_536.0;
    libm::sin(table_angle) as f32
}

/// Builds the exact 256-entry ABGR table used by the 1.5.2 renderer.
///
/// Entries are indexed by `(sky_light * 16) + block_light`. Inputs are sampled
/// once per table, matching the original renderer's update path. The caller is
/// responsible for supplying the active world's dimension brightness, sky,
/// weather and effect state.
pub fn build_legacy_lightmap(inputs: &LightmapInputs) -> [u32; 256] {
    let mut pixels = [0; 256];
    let sky_factor = inputs.sky_brightness * 0.65 + 0.35;

    for (index, pixel) in pixels.iter_mut().enumerate() {
        let sky_level = index / 16;
        let block_level = index % 16;

        let mut sky =
            inputs.dimension_brightness[sky_level] * (inputs.sky_brightness * 0.95 + 0.05);
        let block = inputs.dimension_brightness[block_level] * (inputs.torch_flicker * 0.1 + 1.5);
        if inputs.lightning {
            sky = inputs.dimension_brightness[sky_level];
        }

        let block_green = block * ((block * 0.6 + 0.4) * 0.6 + 0.4);
        let block_blue = block * (block * block * 0.6 + 0.4);
        let mut red = sky * sky_factor + block;
        let mut green = sky * sky_factor + block_green;
        let mut blue = sky + block_blue;

        red = red * 0.96 + 0.03;
        green = green * 0.96 + 0.03;
        blue = blue * 0.96 + 0.03;

        if let Some(sunrise_sunset) = inputs.sunrise_sunset
            && sunrise_sunset > 0.0
        {
            red = red * (1.0 - sunrise_sunset) + red * 0.7 * sunrise_sunset;
            green = green * (1.0 - sunrise_sunset) + green * 0.6 * sunrise_sunset;
            blue = blue * (1.0 - sunrise_sunset) + blue * 0.6 * sunrise_sunset;
        }

        if inputs.dimension == LightmapDimension::Nether {
            red = 0.22 + block * 0.75;
            green = 0.28 + block_green * 0.75;
            blue = 0.25 + block_blue * 0.75;
        }

        if let Some(strength) = inputs.night_vision_strength {
            let mut reciprocal_peak = 1.0 / red;
            let green_reciprocal = 1.0 / green;
            if reciprocal_peak < green_reciprocal {
                reciprocal_peak = green_reciprocal;
            }
            let blue_reciprocal = 1.0 / blue;
            if reciprocal_peak < blue_reciprocal {
                reciprocal_peak = blue_reciprocal;
            }
            red = red * (1.0 - strength) + red * reciprocal_peak * strength;
            green = green * (1.0 - strength) + green * reciprocal_peak * strength;
            blue = blue * (1.0 - strength) + blue * reciprocal_peak * strength;
        }

        if red > 1.0 {
            red = 1.0;
        }
        if green > 1.0 {
            green = 1.0;
        }
        if blue > 1.0 {
            blue = 1.0;
        }

        let inverse_red = 1.0 - red;
        let inverse_green = 1.0 - green;
        let inverse_blue = 1.0 - blue;
        let gamma_red = 1.0 - inverse_red * inverse_red * inverse_red * inverse_red;
        let gamma_green = 1.0 - inverse_green * inverse_green * inverse_green * inverse_green;
        let gamma_blue = 1.0 - inverse_blue * inverse_blue * inverse_blue * inverse_blue;
        red = red * (1.0 - inputs.gamma) + gamma_red * inputs.gamma;
        green = green * (1.0 - inputs.gamma) + gamma_green * inputs.gamma;
        blue = blue * (1.0 - inputs.gamma) + gamma_blue * inputs.gamma;

        red = red * 0.96 + 0.03;
        green = green * 0.96 + 0.03;
        blue = blue * 0.96 + 0.03;

        if red < 0.0 {
            red = 0.0;
        }
        if green < 0.0 {
            green = 0.0;
        }
        if blue < 0.0 {
            blue = 0.0;
        }

        let red = (red * 255.0) as u32;
        let green = (green * 255.0) as u32;
        let blue = (blue * 255.0) as u32;
        *pixel = 0xff00_0000 | (red << 16) | (green << 8) | blue;
    }

    pixels
}
