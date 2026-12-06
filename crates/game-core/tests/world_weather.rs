use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world_weather::{WorldWeather, WorldWeatherRuntimeSnapshot};

const WEATHER_TICK_152: &str = include_str!("fixtures/mc152_world_weather_tick_r1.tsv");

#[test]
fn weather_timer_strength_and_rng_order_match_original_world_tick() {
    for line in WEATHER_TICK_152
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let mut fields = line.split('\t');
        let name = fields.next().expect("case name");
        let no_sky = fields.next().expect("dimension flag") == "1";
        let seed = fields.next().expect("random seed").parse::<i64>().unwrap();
        let rain_time = fields.next().expect("rain timer").parse::<i32>().unwrap();
        let raining = fields.next().expect("raining flag") == "1";
        let thunder_time = fields
            .next()
            .expect("thunder timer")
            .parse::<i32>()
            .unwrap();
        let thundering = fields.next().expect("thundering flag") == "1";
        let previous_rain = fixture_float(fields.next().expect("previous rain bits"));
        let rain = fixture_float(fields.next().expect("rain bits"));
        let previous_thunder = fixture_float(fields.next().expect("previous thunder bits"));
        let thunder = fixture_float(fields.next().expect("thunder bits"));
        let expected_rain_time = fields.next().expect("result rain timer").parse().unwrap();
        let expected_raining = fields.next().expect("result raining flag") == "1";
        let expected_thunder_time = fields
            .next()
            .expect("result thunder timer")
            .parse()
            .unwrap();
        let expected_thundering = fields.next().expect("result thundering flag") == "1";
        let expected_previous_rain = fixture_float(fields.next().expect("result previous rain"));
        let expected_rain = fixture_float(fields.next().expect("result rain"));
        let expected_previous_thunder =
            fixture_float(fields.next().expect("result previous thunder"));
        let expected_thunder = fixture_float(fields.next().expect("result thunder"));
        let expected_next_random = fields.next().expect("next random int").parse().unwrap();

        let mut weather = WorldWeather::from_runtime_snapshot(WorldWeatherRuntimeSnapshot {
            rain_time,
            raining,
            thunder_time,
            thundering,
            previous_rain,
            rain,
            previous_thunder,
            thunder,
        });
        let mut random = JavaRandom::new(seed);
        weather.tick(!no_sky, &mut random).unwrap();

        assert_eq!(weather.rain_time(), expected_rain_time, "{name}");
        assert_eq!(weather.is_raining(), expected_raining, "{name}");
        assert_eq!(weather.thunder_time(), expected_thunder_time, "{name}");
        assert_eq!(weather.is_thundering(), expected_thundering, "{name}");
        assert_eq!(
            weather.previous_rain().to_bits(),
            expected_previous_rain.to_bits(),
            "{name}"
        );
        assert_eq!(weather.rain().to_bits(), expected_rain.to_bits(), "{name}");
        assert_eq!(
            weather.previous_thunder().to_bits(),
            expected_previous_thunder.to_bits(),
            "{name}"
        );
        assert_eq!(
            weather.thunder().to_bits(),
            expected_thunder.to_bits(),
            "{name}"
        );
        assert_eq!(
            random.next_int(),
            expected_next_random,
            "{name}: RNG consumption/order"
        );
    }
}

#[test]
fn saved_weather_initializes_strength_targets_like_world_constructor() {
    let weather = WorldWeather::from_saved_state(300, true, 400, true);

    assert_eq!(weather.rain_time(), 300);
    assert!(weather.is_raining());
    assert_eq!(weather.thunder_time(), 400);
    assert!(weather.is_thundering());
    assert_eq!(weather.previous_rain(), 0.0);
    assert_eq!(weather.rain(), 1.0);
    assert_eq!(weather.previous_thunder(), 0.0);
    assert_eq!(weather.thunder(), 1.0);
}

fn fixture_float(bits: &str) -> f32 {
    f32::from_bits(u32::from_str_radix(bits, 16).expect("valid raw float bits"))
}
