use std::env;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use rustcraft_core::{
    ActionStream, InputAction, InputEvent, SemanticButton, TICK_DURATION_MICROS, TickClock,
    TickProgress,
};

const ACTION_CAPACITY: usize = 64;
const MAX_CATCH_UP_TICKS: u32 = 4;

struct Replay {
    ticks: u32,
    realtime: bool,
    actions: Vec<(u64, InputAction)>,
}

fn main() -> ExitCode {
    match run(env::args().skip(1)) {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run(args: impl IntoIterator<Item = String>) -> Result<String, String> {
    let args: Vec<String> = args.into_iter().collect();
    if args.len() == 1 && args[0] == "--help" {
        return Ok(help_text().to_owned());
    }

    let replay = parse_replay(&args)?;
    let mut stream = ActionStream::<ACTION_CAPACITY>::new();
    for (tick, action) in replay.actions {
        stream
            .enqueue(tick, action)
            .map_err(|error| format!("could not queue input action: {error:?}"))?;
    }
    let (clock, progress, events) = if replay.realtime {
        run_realtime(replay.ticks, &mut stream)?
    } else {
        run_deterministic(replay.ticks, &mut stream)?
    };

    let mut output = format!(
        "RustCraft headless runner\nticks={} backlog_us={} actions={}\n",
        clock.tick_index(),
        progress.backlog_micros,
        events.len()
    );
    for event in events {
        let description = describe_action(event.action);
        output.push_str(&format!(
            "action sequence={} tick={} {}\n",
            event.sequence, event.tick, description
        ));
    }
    Ok(output)
}

fn run_deterministic(
    ticks: u32,
    stream: &mut ActionStream<ACTION_CAPACITY>,
) -> Result<(TickClock, TickProgress, Vec<InputEvent>), String> {
    let mut clock = TickClock::new();
    clock
        .advance_to(0, 0)
        .map_err(|error| format!("could not initialize simulation clock: {error:?}"))?;
    let final_time = u64::from(ticks) * TICK_DURATION_MICROS;
    let progress = clock
        .advance_to(final_time, ticks)
        .map_err(|error| format!("could not advance simulation clock: {error:?}"))?;
    let events = collect_events(stream, progress);
    Ok((clock, progress, events))
}

fn run_realtime(
    ticks: u32,
    stream: &mut ActionStream<ACTION_CAPACITY>,
) -> Result<(TickClock, TickProgress, Vec<InputEvent>), String> {
    let start = Instant::now();
    let mut clock = TickClock::new();
    clock
        .advance_to(0, 0)
        .map_err(|error| format!("could not initialize simulation clock: {error:?}"))?;
    let mut last_progress = TickProgress {
        first_tick: None,
        executed_ticks: 0,
        backlog_micros: 0,
    };
    let mut events = Vec::new();

    while clock.tick_index() < u64::from(ticks) {
        let now = u64::try_from(start.elapsed().as_micros())
            .map_err(|_| "desktop clock exceeded the core timestamp range".to_owned())?;
        let remaining_ticks = u64::from(ticks) - clock.tick_index();
        let tick_limit = remaining_ticks.min(u64::from(MAX_CATCH_UP_TICKS)) as u32;
        last_progress = clock
            .advance_to(now, tick_limit)
            .map_err(|error| format!("could not advance simulation clock: {error:?}"))?;
        events.extend(collect_events(stream, last_progress));
        if last_progress.executed_ticks == 0 {
            thread::sleep(Duration::from_millis(1));
        }
    }

    Ok((clock, last_progress, events))
}

fn collect_events(
    stream: &mut ActionStream<ACTION_CAPACITY>,
    progress: TickProgress,
) -> Vec<InputEvent> {
    let mut events = Vec::new();
    if let Some(first_tick) = progress.first_tick {
        for offset in 0..progress.executed_ticks {
            let tick = first_tick + u64::from(offset);
            while let Some(event) = stream.pop_due(tick) {
                events.push(event);
            }
        }
    }
    events
}

fn parse_replay(args: &[String]) -> Result<Replay, String> {
    let mut ticks = None;
    let mut realtime = false;
    let mut actions = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--ticks" => {
                if ticks.is_some() {
                    return Err("--ticks may only be supplied once".to_owned());
                }
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--ticks requires a value".to_owned())?;
                ticks = Some(
                    value
                        .parse::<u32>()
                        .map_err(|_| "--ticks must be an unsigned 32-bit integer".to_owned())?,
                );
                index += 2;
            }
            "--action" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--action requires TICK:BUTTON:down|up".to_owned())?;
                actions.push(parse_action(value)?);
                index += 2;
            }
            "--realtime" => {
                if realtime {
                    return Err("--realtime may only be supplied once".to_owned());
                }
                realtime = true;
                index += 1;
            }
            option => return Err(format!("unknown argument {option}")),
        }
    }

    let ticks = ticks.ok_or_else(|| "--ticks is required".to_owned())?;
    for (tick, _) in &actions {
        if *tick == 0 || *tick > u64::from(ticks) {
            return Err(format!("action tick must be in 1..={ticks}"));
        }
    }
    if actions.len() > ACTION_CAPACITY {
        return Err(format!(
            "replay has {} actions; maximum is {ACTION_CAPACITY}",
            actions.len()
        ));
    }
    Ok(Replay {
        ticks,
        realtime,
        actions,
    })
}

fn parse_action(value: &str) -> Result<(u64, InputAction), String> {
    let mut parts = value.split(':');
    let tick = parts
        .next()
        .ok_or_else(|| "action requires TICK:BUTTON:down|up".to_owned())?
        .parse::<u64>()
        .map_err(|_| "action tick must be an unsigned integer".to_owned())?;
    let button_name = parts
        .next()
        .ok_or_else(|| "action requires TICK:BUTTON:down|up".to_owned())?;
    let edge = parts
        .next()
        .ok_or_else(|| "action requires TICK:BUTTON:down|up".to_owned())?;
    if parts.next().is_some() {
        return Err("action requires exactly TICK:BUTTON:down|up".to_owned());
    }
    let button = parse_button(button_name)?;
    let pressed = match edge {
        "down" => true,
        "up" => false,
        _ => return Err("action edge must be down or up".to_owned()),
    };
    Ok((tick, InputAction::SetButton { button, pressed }))
}

fn parse_button(value: &str) -> Result<SemanticButton, String> {
    match value {
        "jump" => Ok(SemanticButton::Jump),
        "sneak" => Ok(SemanticButton::Sneak),
        "sprint" => Ok(SemanticButton::Sprint),
        "attack" => Ok(SemanticButton::Attack),
        "use" => Ok(SemanticButton::Use),
        "inventory" => Ok(SemanticButton::Inventory),
        "pause" => Ok(SemanticButton::Pause),
        _ => Err(format!("unknown button {value}")),
    }
}

fn describe_action(action: InputAction) -> String {
    match action {
        InputAction::SprintRequest => "sprint request".to_owned(),
        InputAction::SetButton { button, pressed } => {
            format!("button={button:?} pressed={pressed}")
        }
        InputAction::SetMoveAxes { forward, strafe } => {
            format!("move forward={forward} strafe={strafe}")
        }
        InputAction::LookDelta { yaw, pitch } => format!("look yaw={yaw} pitch={pitch}"),
        InputAction::SelectHotbar { slot } => format!("hotbar slot={slot}"),
    }
}

fn help_text() -> &'static str {
    "RustCraft desktop runner\n\
     Usage: rustcraft-desktop --ticks N [--realtime] [--action TICK:BUTTON:down|up ...]\n\
     Buttons: jump, sneak, sprint, attack, use, inventory, pause\n\
     Without --realtime, tick samples are deterministic and instantaneous.\n\
     This runner validates deterministic timing/input transport; it does not\n\
     load a world or claim Minecraft gameplay compatibility.\n"
}
