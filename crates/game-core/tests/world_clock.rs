use rustcraft_core::WorldClock;

#[test]
fn world_clock_advances_both_legacy_times_once_per_world_tick() {
    let mut clock = WorldClock::new(12_345, 23_999);

    clock.tick();

    assert_eq!(clock.time(), 12_346);
    assert_eq!(clock.day_time(), 24_000);
}

#[test]
fn world_clock_uses_java_long_wraparound() {
    let mut clock = WorldClock::new(i64::MAX, i64::MAX);

    clock.tick();

    assert_eq!(clock.time(), i64::MIN);
    assert_eq!(clock.day_time(), i64::MIN);
}
