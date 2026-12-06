use rustcraft_core::lightmap::{LightmapDimension, LightmapInputs, build_legacy_lightmap};

const DAY_GAMMA_0: &str = include_str!("fixtures/mc152_lightmap_day_gamma0_v1.tsv");
const NIGHT_GAMMA_0: &str = include_str!("fixtures/mc152_lightmap_night_gamma0_v1.tsv");
const DAY_GAMMA_05: &str = include_str!("fixtures/mc152_lightmap_day_gamma05_v1.tsv");
const NETHER_GAMMA_0: &str = include_str!("fixtures/mc152_lightmap_nether_gamma0_v1.tsv");
const LIGHTNING_GAMMA_0: &str = include_str!("fixtures/mc152_lightmap_lightning_gamma0_v1.tsv");
const DAY_TORCH_08_GAMMA_0: &str =
    include_str!("fixtures/mc152_lightmap_day_torch08_gamma0_v1.tsv");
const DAY_SUNRISE_GAMMA_0: &str = include_str!("fixtures/mc152_lightmap_day_sunrise_gamma0_v1.tsv");
const WORLD_TIME_DAWN_GAMMA_0: &str =
    include_str!("fixtures/mc152_lightmap_world_time_dawn_gamma0_v1.tsv");
const WORLD_TIME_MIDNIGHT_GAMMA_0: &str =
    include_str!("fixtures/mc152_lightmap_world_time_midnight_gamma0_v1.tsv");

fn fixture_brightness(text: &str) -> [f32; 16] {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("# dimension_light_brightness="))
        .expect("fixture includes the original dimension brightness table");
    let parsed = line
        .split(',')
        .map(|value| value.parse::<f32>().expect("valid Java float"))
        .collect::<std::vec::Vec<_>>();
    parsed
        .try_into()
        .expect("original dimension brightness table has 16 entries")
}

fn fixture_pixels(text: &str) -> [u32; 256] {
    let pixels = text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("sky_light"))
        .map(|line| {
            u32::from_str_radix(line.split('\t').nth(2).expect("fixture pixel column"), 16)
                .expect("valid ABGR pixel")
        })
        .collect::<std::vec::Vec<_>>();
    pixels
        .try_into()
        .expect("original lightmap has exactly 256 pixels")
}

fn compare_fixture(
    fixture: &str,
    sky_brightness: f32,
    torch_flicker: f32,
    gamma: f32,
    dimension: LightmapDimension,
    lightning: bool,
    sunrise_sunset: Option<f32>,
) {
    let inputs = LightmapInputs {
        dimension_brightness: fixture_brightness(fixture),
        sky_brightness,
        torch_flicker,
        lightning,
        dimension,
        sunrise_sunset,
        gamma,
        night_vision_strength: None,
    };
    assert_eq!(build_legacy_lightmap(&inputs), fixture_pixels(fixture));
}

#[test]
fn all_256_pixels_match_original_152_for_controlled_environments() {
    let day = LightmapInputs::overworld_day();
    assert_eq!(day.dimension_brightness, fixture_brightness(DAY_GAMMA_0));
    assert_eq!(build_legacy_lightmap(&day), fixture_pixels(DAY_GAMMA_0));

    compare_fixture(
        DAY_GAMMA_0,
        1.0,
        0.0,
        0.0,
        LightmapDimension::Overworld,
        false,
        None,
    );
    compare_fixture(
        NIGHT_GAMMA_0,
        0.0,
        0.0,
        0.0,
        LightmapDimension::Overworld,
        false,
        None,
    );
    compare_fixture(
        DAY_GAMMA_05,
        1.0,
        0.0,
        0.5,
        LightmapDimension::Overworld,
        false,
        None,
    );
    compare_fixture(
        NETHER_GAMMA_0,
        1.0,
        0.0,
        0.0,
        LightmapDimension::Nether,
        false,
        None,
    );
    compare_fixture(
        LIGHTNING_GAMMA_0,
        1.0,
        0.0,
        0.0,
        LightmapDimension::Overworld,
        true,
        None,
    );
    compare_fixture(
        DAY_TORCH_08_GAMMA_0,
        1.0,
        0.8,
        0.0,
        LightmapDimension::Overworld,
        false,
        None,
    );
    compare_fixture(
        DAY_SUNRISE_GAMMA_0,
        1.0,
        0.0,
        0.0,
        LightmapDimension::Overworld,
        false,
        Some(0.4),
    );
}

#[test]
fn time_derived_dawn_noon_and_midnight_lightmaps_match_original_152() {
    for (day_time, fixture) in [
        (0, WORLD_TIME_DAWN_GAMMA_0),
        (6000, DAY_GAMMA_0),
        (18000, WORLD_TIME_MIDNIGHT_GAMMA_0),
    ] {
        let mut inputs = LightmapInputs::overworld_for_time(day_time, 0.0);
        inputs.dimension_brightness = fixture_brightness(fixture);
        assert_eq!(build_legacy_lightmap(&inputs), fixture_pixels(fixture));
    }
}
