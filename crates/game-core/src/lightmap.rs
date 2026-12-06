//! Minecraft Java Edition 1.5.2's two-coordinate block light lookup.
//!
//! The game keeps sky light and block light as separate 0..=15 coordinates,
//! then combines them through an environment-dependent 16×16 ABGR table. The
//! interactive renderer currently supplies a fixed daytime Overworld table;
//! dynamic time, weather and effects are not connected yet.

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
    /// Fixed full-day Overworld input used by the current generated-world path.
    /// Dynamic world time, weather and effects are not wired to runtime yet.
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
