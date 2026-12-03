use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustcraft-desktop"))
        .args(args)
        .output()
        .expect("desktop runner process should start")
}

#[test]
fn deterministic_replay_reports_ticks_and_ordered_actions() {
    let args = [
        "--ticks",
        "3",
        "--action",
        "2:jump:down",
        "--action",
        "2:jump:up",
    ];
    let first = run(&args);
    let second = run(&args);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(first.stdout, second.stdout);
    let stdout = String::from_utf8(first.stdout).unwrap();
    assert!(stdout.contains("ticks=3 backlog_us=0 actions=2"));
    assert!(stdout.contains("action sequence=0 tick=2 button=Jump pressed=true"));
    assert!(stdout.contains("action sequence=1 tick=2 button=Jump pressed=false"));
}

#[test]
fn desktop_realtime_mode_uses_the_same_tick_and_action_core() {
    let output = run(&["--realtime", "--ticks", "2", "--action", "1:jump:down"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("ticks=2 backlog_us="));
    assert!(stdout.contains("action sequence=0 tick=1 button=Jump pressed=true"));
}

#[test]
fn help_describes_replay_arguments() {
    let output = run(&["--help"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("--ticks N"));
    assert!(stdout.contains("--action TICK:BUTTON:down|up"));
}

#[test]
fn runner_rejects_missing_tick_count() {
    let output = run(&[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--ticks is required"));
}

#[test]
fn runner_rejects_actions_outside_the_replay_tick_range() {
    let output = run(&["--ticks", "2", "--action", "3:jump:down"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("action tick must be in 1..=2"));
}

#[test]
fn runner_rejects_unknown_actions() {
    let output = run(&["--ticks", "1", "--action", "1:teleport:down"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown button teleport"));
}
