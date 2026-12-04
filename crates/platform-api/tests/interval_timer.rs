use rustcraft_platform_api::IntervalTimer;

#[test]
fn interval_timer_fires_at_deadline_and_retries_from_each_attempt() {
    let mut timer = IntervalTimer::new(60, 100).unwrap();

    assert!(!timer.due(159));
    assert!(timer.due(160));
    assert!(!timer.due(219));
    assert!(timer.due(220));
}

#[test]
fn interval_timer_rejects_zero_interval() {
    assert!(IntervalTimer::new(0, 100).is_none());
}
