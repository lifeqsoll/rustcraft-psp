use rustcraft_core::math::{Aabb, DVec3};
use rustcraft_core::player::{PlayerController, PlayerInput};

fn close(actual: f64, expected: f64, tick: usize, field: &str) {
    assert!(
        (actual - expected).abs() <= 1.0e-6,
        "tick={tick} field={field} actual={actual:.17} expected={expected:.17}"
    );
}

fn start_player() -> PlayerController {
    PlayerController::new_with_vertical_state(DVec3::new(0.5, 2.6200000047683716, 0.5), 0.0, true)
        .unwrap()
}

fn flight_floor() -> [Aabb; 1] {
    [Aabb::new(DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 1.0, 1.0)).unwrap()]
}

#[test]
fn creative_double_tap_flight_matches_the_152_reference_trace() {
    assert_trace(include_str!(
        "fixtures/mc152-creative-flight-up-12ticks.csv"
    ));
}

#[test]
fn creative_flight_forward_acceleration_matches_the_152_reference_trace() {
    assert_trace(include_str!(
        "fixtures/mc152-creative-flight-move-12ticks.csv"
    ));
}

#[test]
fn creative_sneak_descent_matches_reference_momentum_after_posture_transition() {
    let mut player = start_player();
    player.set_flight_allowed(true);
    let floor = flight_floor();
    let mut previous_expected_y = None;
    let mut previous_actual_y = None;

    for line in include_str!("fixtures/mc152-creative-flight-sneak-12ticks.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 12);
        let tick = fields[0].parse::<usize>().unwrap();
        let jump = fields[1] == "true";
        let sneak = fields[2] == "true";
        let expected_flying = fields[4] == "true";
        let expected: Vec<f64> = fields[6..12]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();
        player
            .tick_with_movement_physics(
                PlayerInput::new(0, 0, 0, 0)
                    .with_jump(jump)
                    .with_sneak(sneak),
                &floor,
            )
            .unwrap();

        let position = player.position();
        let velocity = player.velocity();
        close(velocity.y, expected[4], tick, "vy");
        close(position.x, expected[0], tick, "x");
        close(position.z, expected[2], tick, "z");
        if tick <= 7 {
            close(position.y, expected[1], tick, "y");
        } else if tick == 9 {
            let actual_delta = position.y - previous_actual_y.unwrap();
            let expected_delta = expected[1] - previous_expected_y.unwrap();
            close(actual_delta, expected_delta, tick, "sneak_descent_delta");
        }
        assert_eq!(player.is_flying(), expected_flying, "tick={tick}");

        previous_actual_y = Some(position.y);
        previous_expected_y = Some(expected[1]);
    }
}

fn assert_trace(trace: &str) {
    let mut player = start_player();
    player.set_flight_allowed(true);
    let floor = flight_floor();

    for line in trace.lines().skip(1) {
        let fields: Vec<_> = line.split(',').collect();
        assert_eq!(fields.len(), 11);
        let tick = fields[0].parse::<usize>().unwrap();
        let jump = fields[1] == "true";
        let forward = fields[2].parse::<i8>().unwrap();
        let expected_flying = fields[3] == "true";
        let expected_grounded = fields[4] == "true";
        let expected: Vec<f64> = fields[5..11]
            .iter()
            .map(|field| field.parse().unwrap())
            .collect();

        player
            .tick_with_movement_physics(PlayerInput::new(forward, 0, 0, 0).with_jump(jump), &floor)
            .unwrap();
        let position = player.position();
        let velocity = player.velocity();
        for (index, (actual, expected)) in [
            position.x, position.y, position.z, velocity.x, velocity.y, velocity.z,
        ]
        .into_iter()
        .zip(expected)
        .enumerate()
        {
            close(
                actual,
                expected,
                tick,
                ["x", "y", "z", "vx", "vy", "vz"][index],
            );
        }
        assert_eq!(player.is_flying(), expected_flying, "tick={tick}");
        assert_eq!(player.on_ground(), expected_grounded, "tick={tick}");
    }
}

#[test]
fn survival_controller_does_not_gain_flight_from_double_tapping_jump() {
    let mut player = start_player();
    let floor = flight_floor();

    for jump in [true, false, false, true, false, false, false] {
        player
            .tick_with_movement_physics(PlayerInput::new(0, 0, 0, 0).with_jump(jump), &floor)
            .unwrap();
        assert!(!player.is_flying());
    }
}

#[test]
fn second_jump_tap_must_arrive_before_the_vanilla_seven_tick_window_expires() {
    let floor = flight_floor();

    let mut inside_window = start_player();
    inside_window.set_flight_allowed(true);
    for jump in [true, false, false, false, false, false, true] {
        inside_window
            .tick_with_movement_physics(PlayerInput::new(0, 0, 0, 0).with_jump(jump), &floor)
            .unwrap();
    }
    assert!(inside_window.is_flying());

    let mut outside_window = start_player();
    outside_window.set_flight_allowed(true);
    for jump in [true, false, false, false, false, false, false, true] {
        outside_window
            .tick_with_movement_physics(PlayerInput::new(0, 0, 0, 0).with_jump(jump), &floor)
            .unwrap();
    }
    assert!(!outside_window.is_flying());
}

#[test]
fn creative_sneak_moves_down_while_flight_remains_enabled() {
    let mut player = start_player();
    player.set_flight_allowed(true);
    let floor = flight_floor();
    for jump in [true, false, false, true] {
        player
            .tick_with_movement_physics(PlayerInput::new(0, 0, 0, 0).with_jump(jump), &floor)
            .unwrap();
    }
    assert!(player.is_flying());

    let start_y = player.position().y;
    for _ in 0..4 {
        player
            .tick_with_movement_physics(PlayerInput::new(0, 0, 0, 0).with_sneak(true), &floor)
            .unwrap();
    }
    assert!(player.position().y < start_y);
    assert!(player.is_flying());
}
