use rustcraft_core::{TickClock, TickClockError};

#[test]
fn tick_clock_carries_fractional_time_across_samples() {
    let mut clock = TickClock::new();
    assert_eq!(clock.advance_to(1_000, 4).unwrap().executed_ticks, 0);
    assert_eq!(clock.advance_to(50_999, 4).unwrap().executed_ticks, 0);

    let progress = clock.advance_to(51_001, 4).unwrap();
    assert_eq!(progress.first_tick, Some(1));
    assert_eq!(progress.executed_ticks, 1);
    assert_eq!(progress.backlog_micros, 1);
    assert_eq!(clock.tick_index(), 1);
}

#[test]
fn tick_clock_bounds_catchup_and_retains_all_time_debt() {
    let mut clock = TickClock::new();
    clock.advance_to(0, 8).unwrap();

    let first = clock.advance_to(250_000, 2).unwrap();
    assert_eq!(first.first_tick, Some(1));
    assert_eq!(first.executed_ticks, 2);
    assert_eq!(first.backlog_micros, 150_000);

    let second = clock.advance_to(250_000, 2).unwrap();
    assert_eq!(second.first_tick, Some(3));
    assert_eq!(second.executed_ticks, 2);
    assert_eq!(second.backlog_micros, 50_000);

    let third = clock.advance_to(250_000, 2).unwrap();
    assert_eq!(third.first_tick, Some(5));
    assert_eq!(third.executed_ticks, 1);
    assert_eq!(third.backlog_micros, 0);
    assert_eq!(clock.tick_index(), 5);
}

#[test]
fn clock_regression_is_rejected_without_advancing_its_baseline() {
    let mut clock = TickClock::new();
    clock.advance_to(0, 4).unwrap();
    clock.advance_to(100_000, 4).unwrap();
    assert_eq!(clock.tick_index(), 2);
    assert_eq!(
        clock.advance_to(99_999, 4),
        Err(TickClockError::TimeRegression)
    );

    assert_eq!(clock.advance_to(149_999, 4).unwrap().executed_ticks, 0);
    assert_eq!(clock.advance_to(150_000, 4).unwrap().executed_ticks, 1);
    assert_eq!(clock.tick_index(), 3);
}

#[test]
fn suspend_resync_discards_wall_time_but_preserves_simulation_ticks() {
    let mut clock = TickClock::new();
    clock.advance_to(100, 4).unwrap();
    assert_eq!(clock.advance_to(50_100, 4).unwrap().executed_ticks, 1);
    clock.resync_after_suspend(10_000_000);

    assert_eq!(clock.tick_index(), 1);
    assert_eq!(clock.advance_to(10_025_000, 4).unwrap().executed_ticks, 0);
    let resumed = clock.advance_to(10_050_000, 4).unwrap();
    assert_eq!(resumed.first_tick, Some(2));
    assert_eq!(resumed.executed_ticks, 1);
    assert_eq!(clock.tick_index(), 2);
}
