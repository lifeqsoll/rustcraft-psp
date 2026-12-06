use rustcraft_core::lightmap::LightmapInputs;

const SKY_BRIGHTNESS_152: &str = include_str!("fixtures/mc152_world_sky_brightness_r1.tsv");
const WEATHER_SKY_BRIGHTNESS_152: &str =
    include_str!("fixtures/mc152_world_weather_sky_brightness_r1.tsv");

#[test]
fn overworld_sky_brightness_matches_152_world_and_dimension_bytecode_fixtures() {
    for line in SKY_BRIGHTNESS_152
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let mut fields = line.split('\t');
        let day_time = fields
            .next()
            .expect("day time")
            .parse::<i64>()
            .expect("valid day time");
        let partial = fields
            .next()
            .expect("partial tick")
            .parse::<f32>()
            .expect("valid partial tick");
        let expected_time_of_day =
            u32::from_str_radix(fields.next().expect("time of day bits"), 16)
                .expect("valid time of day bits");
        let expected_sky_brightness =
            u32::from_str_radix(fields.next().expect("sky brightness bits"), 16)
                .expect("valid sky brightness bits");

        let inputs = LightmapInputs::overworld_for_time(day_time, partial);
        let actual_sky_brightness = inputs.sky_brightness;
        let expected_sky_brightness = f32::from_bits(expected_sky_brightness);
        assert!(
            (actual_sky_brightness - expected_sky_brightness).abs() <= 1.0e-6,
            "day_time={day_time}, partial={partial}: expected {expected_sky_brightness:?}, got {actual_sky_brightness:?}"
        );

        let actual_time_of_day =
            rustcraft_core::lightmap::legacy_overworld_time_of_day(day_time, partial);
        let expected_time_of_day = f32::from_bits(expected_time_of_day);
        assert!(
            (actual_time_of_day - expected_time_of_day).abs() <= 1.0e-6,
            "day_time={day_time}, partial={partial}: expected phase {expected_time_of_day:?}, got {actual_time_of_day:?}"
        );
    }
}

#[test]
fn initial_lightmap_tracks_loaded_day_time_without_introducing_weather() {
    let dawn = LightmapInputs::overworld_for_time(0, 0.0);
    let noon = LightmapInputs::overworld_for_time(6000, 0.0);
    let midnight = LightmapInputs::overworld_for_time(18000, 0.0);

    assert!(dawn.sky_brightness < noon.sky_brightness);
    assert_eq!(noon.sky_brightness, 1.0);
    assert_eq!(midnight.sky_brightness, 0.2);
}

#[test]
fn weather_adjusted_sky_brightness_matches_original_world_bytecode() {
    for line in WEATHER_SKY_BRIGHTNESS_152
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let mut fields = line.split('\t');
        let day_time = fields.next().expect("day time").parse::<i64>().unwrap();
        let partial = fields.next().expect("partial tick").parse::<f32>().unwrap();
        let previous_rain = fields
            .next()
            .expect("previous rain")
            .parse::<f32>()
            .unwrap();
        let rain = fields.next().expect("rain").parse::<f32>().unwrap();
        let previous_thunder = fields
            .next()
            .expect("previous thunder")
            .parse::<f32>()
            .unwrap();
        let thunder = fields.next().expect("thunder").parse::<f32>().unwrap();
        let expected = f32::from_bits(
            u32::from_str_radix(fields.next().expect("sky brightness bits"), 16).unwrap(),
        );

        let actual = rustcraft_core::lightmap::legacy_overworld_sky_brightness_with_weather(
            day_time,
            partial,
            previous_rain,
            rain,
            previous_thunder,
            thunder,
        );
        assert!(
            (actual - expected).abs() <= 1.0e-6,
            "day_time={day_time}, partial={partial}, prev_rain={previous_rain}, rain={rain}, prev_thunder={previous_thunder}, thunder={thunder}: expected {expected:?}, got {actual:?}"
        );
    }
}

#[test]
fn weather_lightmap_inputs_apply_the_same_interpolated_world_strengths() {
    let day_time = 2_000;
    let partial = 0.75;
    let previous_rain = 0.2;
    let rain = 0.6;
    let previous_thunder = 0.1;
    let thunder = 0.5;
    let inputs = LightmapInputs::overworld_for_weather(
        day_time,
        partial,
        previous_rain,
        rain,
        previous_thunder,
        thunder,
    );
    let expected = rustcraft_core::lightmap::legacy_overworld_sky_brightness_with_weather(
        day_time,
        partial,
        previous_rain,
        rain,
        previous_thunder,
        thunder,
    );

    assert_eq!(inputs.sky_brightness, expected);
    assert_eq!(
        LightmapInputs::overworld_for_time(day_time, partial).sky_brightness,
        rustcraft_core::lightmap::legacy_overworld_sky_brightness(day_time, partial)
    );
}

#[test]
fn storm_lightmap_table_changes_need_mesh_refresh_budgeting() {
    use rustcraft_core::{
        java_compat::JavaRandom,
        lightmap::build_legacy_lightmap,
        world_weather::{WorldWeather, WorldWeatherRuntimeSnapshot},
    };

    let mut weather = WorldWeather::from_runtime_snapshot(WorldWeatherRuntimeSnapshot {
        rain_time: 1,
        raining: false,
        thunder_time: 1,
        thundering: false,
        previous_rain: 0.0,
        rain: 0.0,
        previous_thunder: 0.0,
        thunder: 0.0,
    });
    let mut random = JavaRandom::new(1_523_000);
    let mut previous_table = build_legacy_lightmap(&LightmapInputs::overworld_for_time(6_000, 0.0));
    let mut changed_tables = 0usize;
    let mut changed_pixels = 0usize;
    let mut first_100_ticks = None;

    for tick in 1..=120 {
        weather.tick(true, &mut random).unwrap();
        let table = build_legacy_lightmap(&LightmapInputs::overworld_for_weather(
            6_000,
            0.0,
            weather.previous_rain(),
            weather.rain(),
            weather.previous_thunder(),
            weather.thunder(),
        ));
        let pixel_changes = table
            .iter()
            .zip(previous_table.iter())
            .filter(|(current, previous)| current != previous)
            .count();
        if pixel_changes != 0 {
            changed_tables += 1;
            changed_pixels += pixel_changes;
        }
        previous_table = table;
        if tick == 100 {
            first_100_ticks = Some((changed_tables, changed_pixels));
        }
    }

    assert_eq!(first_100_ticks, Some((99, 10_589)));
    assert_eq!((changed_tables, changed_pixels), (101, 10_708));
}
