//! PSP control-layout mapping, context isolation, and trigger-chord recognition.
//!
//! This layer converts physical controller samples into bounded semantic
//! controls. Game rules and simulation remain in `rustcraft-core`.

use crate::{Buttons, InputState};

pub const DEFAULT_TRIGGER_CHORD_WINDOW_MICROS: u64 = 80_000;

/// Input destination. Switching contexts blocks controls that are still held
/// until their physical release, preventing actions from leaking between UI
/// and gameplay.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum InputContext {
    #[default]
    Gameplay,
    PlayerInventory,
    Container,
    PauseMenu,
    QuickActions,
    TextInput,
    MainMenu,
}

/// Owner-configurable controller values. The defaults are ergonomic PSP
/// settings, not historical Minecraft constants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControllerSettings {
    pub radial_deadzone: u8,
    /// Q8.8 gain; 256 is 1.0×.
    pub analog_sensitivity_q8: u16,
    /// Yaw angle units applied per simulation tick; default is 9° at 20 TPS.
    pub horizontal_camera_units_per_tick: i16,
    /// Pitch angle units applied per simulation tick; default is 6° at 20 TPS.
    pub vertical_camera_units_per_tick: i16,
    pub invert_vertical_look: bool,
    /// Normalized forward-input level that begins a sprint gesture, 1..=127.
    pub forward_activation_threshold: u8,
    /// Normalized forward-input level at which the stick is considered released.
    pub forward_release_threshold: u8,
    /// Provisional gesture interval; historical 1.5.2 timing still needs oracle evidence.
    pub sprint_gesture_window_micros: u64,
    pub trigger_chord_window_micros: u64,
}

impl ControllerSettings {
    pub const DEFAULT: Self = Self {
        radial_deadzone: 12,
        analog_sensitivity_q8: 256,
        horizontal_camera_units_per_tick: 2304,
        vertical_camera_units_per_tick: 1536,
        invert_vertical_look: false,
        forward_activation_threshold: 96,
        forward_release_threshold: 48,
        sprint_gesture_window_micros: 350_000,
        trigger_chord_window_micros: DEFAULT_TRIGGER_CHORD_WINDOW_MICROS,
    };

    pub fn validate(self) -> Result<Self, ControllerSettingsError> {
        if self.radial_deadzone > 48 {
            return Err(ControllerSettingsError::DeadzoneOutOfRange);
        }
        if !(64..=1024).contains(&self.analog_sensitivity_q8) {
            return Err(ControllerSettingsError::SensitivityOutOfRange);
        }
        if self.horizontal_camera_units_per_tick == 0
            || self.vertical_camera_units_per_tick == 0
            || self.horizontal_camera_units_per_tick.unsigned_abs() > 8192
            || self.vertical_camera_units_per_tick.unsigned_abs() > 8192
        {
            return Err(ControllerSettingsError::CameraSpeedOutOfRange);
        }
        if self.forward_activation_threshold == 0
            || self.forward_activation_threshold > 127
            || self.forward_release_threshold >= self.forward_activation_threshold
        {
            return Err(ControllerSettingsError::ForwardThresholdOutOfRange);
        }
        if !(50_000..=2_000_000).contains(&self.sprint_gesture_window_micros) {
            return Err(ControllerSettingsError::SprintWindowOutOfRange);
        }
        if !(20_000..=250_000).contains(&self.trigger_chord_window_micros) {
            return Err(ControllerSettingsError::ChordWindowOutOfRange);
        }
        Ok(self)
    }
}

impl Default for ControllerSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControllerSettingsError {
    DeadzoneOutOfRange,
    SensitivityOutOfRange,
    CameraSpeedOutOfRange,
    ForwardThresholdOutOfRange,
    SprintWindowOutOfRange,
    ChordWindowOutOfRange,
}

/// Controls mapped for one render sample. Edge actions are one-shot; held
/// values are sampled by the fixed-tick simulation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MappedControls {
    pub move_forward: i8,
    pub move_strafe: i8,
    pub look_yaw_per_tick: i16,
    pub look_pitch_per_tick: i16,
    pub sprint_requested: bool,
    pub jump_held: bool,
    pub jump_pressed: bool,
    pub sneak_held: bool,
    pub attack_held: bool,
    pub attack_pressed: bool,
    pub use_held: bool,
    pub use_pressed: bool,
    pub inventory_pick_one: bool,
    pub inventory_pick_stack: bool,
    pub inventory_split_stack: bool,
    pub inventory_quick_transfer: bool,
    pub hotbar_slot: u8,
    pub hotbar_changed: bool,
    pub inventory_toggle: bool,
    pub drop_one: bool,
    pub drop_stack: bool,
    pub pause_requested: bool,
    pub quick_actions_requested: bool,
    pub menu_navigation: i8,
    pub menu_confirm: bool,
    pub menu_back: bool,
    /// Cursor axes for future inventory/text contexts, normalized to -127..127.
    pub cursor_x: i8,
    pub cursor_y: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChordState {
    Idle,
    PendingLeft(u64),
    PendingRight(u64),
    Active { drop_consumed: bool },
    InvalidPair,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct ChordEvents {
    rotate_left: bool,
    rotate_right: bool,
    inventory_toggle: bool,
    drop_one: bool,
    drop_stack: bool,
    single_left_action: bool,
    single_right_action: bool,
    suppress_jump: bool,
    suppress_sneak: bool,
}

struct TriggerChordRecognizer {
    state: ChordState,
    suppress_jump_until_release: bool,
    suppress_sneak_until_release: bool,
    left_started_at: Option<u64>,
    right_started_at: Option<u64>,
    left_single_emitted: bool,
    right_single_emitted: bool,
}

#[derive(Default)]
struct ForwardGestureDetector {
    forward_active: bool,
    first_tap_at: Option<u64>,
}

impl ForwardGestureDetector {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn update(&mut self, now_micros: u64, forward: i8, settings: ControllerSettings) -> bool {
        if self.forward_active {
            if forward <= settings.forward_release_threshold as i8 {
                self.forward_active = false;
            }
            return false;
        }
        if forward < settings.forward_activation_threshold as i8 {
            return false;
        }

        self.forward_active = true;
        match self.first_tap_at {
            Some(first_tap)
                if now_micros.saturating_sub(first_tap)
                    <= settings.sprint_gesture_window_micros =>
            {
                self.first_tap_at = None;
                true
            }
            _ => {
                self.first_tap_at = Some(now_micros);
                false
            }
        }
    }
}

impl TriggerChordRecognizer {
    const fn new() -> Self {
        Self {
            state: ChordState::Idle,
            suppress_jump_until_release: false,
            suppress_sneak_until_release: false,
            left_started_at: None,
            right_started_at: None,
            left_single_emitted: false,
            right_single_emitted: false,
        }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    fn update(
        &mut self,
        now_micros: u64,
        held: Buttons,
        pressed: Buttons,
        settings: ControllerSettings,
    ) -> ChordEvents {
        let left = held.contains(Buttons::L_TRIGGER);
        let right = held.contains(Buttons::R_TRIGGER);
        let left_pressed = pressed.contains(Buttons::L_TRIGGER);
        let right_pressed = pressed.contains(Buttons::R_TRIGGER);
        let jump = held.contains(Buttons::TRIANGLE);
        let sneak = held.contains(Buttons::SQUARE);
        let jump_pressed = pressed.contains(Buttons::TRIANGLE);
        let sneak_pressed = pressed.contains(Buttons::SQUARE);
        let left_started_before = self.left_started_at;
        let right_started_before = self.right_started_at;
        let left_single_emitted_before = self.left_single_emitted;
        let right_single_emitted_before = self.right_single_emitted;
        let chord_was_active = matches!(self.state, ChordState::Active { .. });
        let left_released = left_started_before.is_some() && !left;
        let right_released = right_started_before.is_some() && !right;

        if left_pressed {
            self.left_started_at = Some(now_micros);
            self.left_single_emitted = false;
        }
        if right_pressed {
            self.right_started_at = Some(now_micros);
            self.right_single_emitted = false;
        }
        if !left {
            self.left_started_at = None;
            self.left_single_emitted = false;
        }
        if !right {
            self.right_started_at = None;
            self.right_single_emitted = false;
        }
        if !jump {
            self.suppress_jump_until_release = false;
        }
        if !sneak {
            self.suppress_sneak_until_release = false;
        }

        match self.state {
            ChordState::Idle => {
                if left && right {
                    if left_pressed && right_pressed {
                        self.state = ChordState::Active {
                            drop_consumed: false,
                        };
                    } else {
                        self.state = ChordState::InvalidPair;
                    }
                } else if left_pressed {
                    self.state = ChordState::PendingLeft(now_micros);
                } else if right_pressed {
                    self.state = ChordState::PendingRight(now_micros);
                }
            }
            ChordState::PendingLeft(started) => {
                if !left {
                    self.state = ChordState::Idle;
                } else if right {
                    self.state = if right_pressed
                        && now_micros.saturating_sub(started)
                            <= settings.trigger_chord_window_micros
                    {
                        ChordState::Active {
                            drop_consumed: false,
                        }
                    } else {
                        ChordState::InvalidPair
                    };
                } else if now_micros.saturating_sub(started) > settings.trigger_chord_window_micros
                {
                    self.state = ChordState::Idle;
                }
            }
            ChordState::PendingRight(started) => {
                if !right {
                    self.state = ChordState::Idle;
                } else if left {
                    self.state = if left_pressed
                        && now_micros.saturating_sub(started)
                            <= settings.trigger_chord_window_micros
                    {
                        ChordState::Active {
                            drop_consumed: false,
                        }
                    } else {
                        ChordState::InvalidPair
                    };
                } else if now_micros.saturating_sub(started) > settings.trigger_chord_window_micros
                {
                    self.state = ChordState::Idle;
                }
            }
            ChordState::Active { .. } if !left && !right => {
                if let ChordState::Active {
                    drop_consumed: false,
                } = self.state
                {
                    let events = ChordEvents {
                        inventory_toggle: true,
                        suppress_jump: self.suppress_jump_until_release,
                        suppress_sneak: self.suppress_sneak_until_release,
                        ..ChordEvents::default()
                    };
                    self.state = ChordState::Idle;
                    return events;
                }
                self.state = ChordState::Idle;
            }
            ChordState::Active { .. } | ChordState::InvalidPair => {
                if !left && !right {
                    self.state = ChordState::Idle;
                }
            }
        }

        let mut events = ChordEvents::default();
        if !matches!(self.state, ChordState::Active { .. }) {
            if left && !right {
                events.single_left_action = self.left_started_at.is_some_and(|start| {
                    now_micros.saturating_sub(start) > settings.trigger_chord_window_micros
                }) && !self.left_single_emitted;
            } else if left_released && !chord_was_active && !left_single_emitted_before {
                events.single_left_action = true;
            }
            if right && !left {
                events.single_right_action = self.right_started_at.is_some_and(|start| {
                    now_micros.saturating_sub(start) > settings.trigger_chord_window_micros
                }) && !self.right_single_emitted;
            } else if right_released && !chord_was_active && !right_single_emitted_before {
                events.single_right_action = true;
            }
            if events.single_left_action && left {
                self.left_single_emitted = true;
            }
            if events.single_right_action && right {
                self.right_single_emitted = true;
            }
        }
        if let ChordState::Active { drop_consumed } = self.state {
            if left && right && !drop_consumed && (jump_pressed || sneak_pressed) {
                if jump_pressed {
                    events.drop_one = true;
                    self.suppress_jump_until_release = true;
                    if sneak_pressed {
                        self.suppress_sneak_until_release = true;
                    }
                } else {
                    events.drop_stack = true;
                    self.suppress_sneak_until_release = true;
                }
                self.state = ChordState::Active {
                    drop_consumed: true,
                };
            }
            events.suppress_jump = self.suppress_jump_until_release;
            events.suppress_sneak = self.suppress_sneak_until_release;
        } else {
            let chord_open = matches!(
                self.state,
                ChordState::PendingLeft(_) | ChordState::PendingRight(_)
            );
            let chord_active = matches!(self.state, ChordState::Active { .. });
            let pair_held = left && right;
            if !chord_open && !chord_active && !pair_held {
                events.rotate_left = left
                    && self.left_started_at.is_some_and(|start| {
                        now_micros.saturating_sub(start) > settings.trigger_chord_window_micros
                    });
                events.rotate_right = right
                    && self.right_started_at.is_some_and(|start| {
                        now_micros.saturating_sub(start) > settings.trigger_chord_window_micros
                    });
            }
            events.suppress_jump = self.suppress_jump_until_release;
            events.suppress_sneak = self.suppress_sneak_until_release;
        }
        events
    }
}

/// Maps PSP physical input into gameplay/menu controls and recognizes L/R
/// chords before allowing their individual camera actions.
pub struct ControllerMapper {
    settings: ControllerSettings,
    context: InputContext,
    blocked_until_release: Buttons,
    hotbar_slot: u8,
    chords: TriggerChordRecognizer,
    forward_gesture: ForwardGestureDetector,
    analog_locked_until_center: bool,
}

impl ControllerMapper {
    pub fn new(settings: ControllerSettings) -> Result<Self, ControllerSettingsError> {
        Ok(Self {
            settings: settings.validate()?,
            context: InputContext::Gameplay,
            blocked_until_release: Buttons::NONE,
            hotbar_slot: 0,
            chords: TriggerChordRecognizer::new(),
            forward_gesture: ForwardGestureDetector::default(),
            analog_locked_until_center: false,
        })
    }

    pub const fn context(&self) -> InputContext {
        self.context
    }

    pub const fn hotbar_slot(&self) -> u8 {
        self.hotbar_slot
    }

    /// Changes destination and requires every currently held control to be
    /// released before it can produce an action in the new context.
    pub fn switch_context(&mut self, context: InputContext, currently_held: Buttons) {
        self.context = context;
        self.blocked_until_release = currently_held;
        self.chords.reset();
        self.forward_gesture.reset();
    }

    /// Discards chord/gesture state after suspend and waits for digital
    /// release plus a centered stick before resuming gameplay input.
    pub fn reset_after_suspend(&mut self) {
        self.blocked_until_release = Buttons::ALL;
        self.chords.reset();
        self.forward_gesture.reset();
        self.analog_locked_until_center = true;
    }

    pub fn update(&mut self, input: InputState, now_micros: u64) -> MappedControls {
        self.blocked_until_release &= input.held;
        let held = input.held & !self.blocked_until_release;
        let pressed = input.pressed & !self.blocked_until_release;
        let (mut forward, mut strafe) = normalize_analog_stick(
            input.analog_x,
            input.analog_y,
            self.settings.radial_deadzone,
            self.settings.analog_sensitivity_q8,
        );
        if self.analog_locked_until_center {
            if forward == 0 && strafe == 0 {
                self.analog_locked_until_center = false;
            } else {
                forward = 0;
                strafe = 0;
            }
        }
        let mut mapped = MappedControls {
            hotbar_slot: self.hotbar_slot,
            ..MappedControls::default()
        };

        match self.context {
            InputContext::Gameplay => {
                if pressed.contains(Buttons::START) || pressed.contains(Buttons::SELECT) {
                    mapped.pause_requested = pressed.contains(Buttons::START);
                    mapped.quick_actions_requested =
                        !mapped.pause_requested && pressed.contains(Buttons::SELECT);
                    return mapped;
                }

                let left_slot = pressed.contains(Buttons::LEFT);
                let right_slot = pressed.contains(Buttons::RIGHT);
                if left_slot != right_slot {
                    self.hotbar_slot = if right_slot {
                        (self.hotbar_slot + 1) % 9
                    } else {
                        (self.hotbar_slot + 8) % 9
                    };
                    mapped.hotbar_changed = true;
                }

                let chord = self.chords.update(now_micros, held, pressed, self.settings);
                mapped.sprint_requested = if (held.contains(Buttons::L_TRIGGER)
                    && held.contains(Buttons::R_TRIGGER))
                    || chord.inventory_toggle
                    || chord.drop_one
                    || chord.drop_stack
                {
                    self.forward_gesture.reset();
                    false
                } else {
                    self.forward_gesture
                        .update(now_micros, forward, self.settings)
                };
                let yaw_direction = i16::from(chord.rotate_right) - i16::from(chord.rotate_left);
                let pitch_direction = if self.settings.invert_vertical_look {
                    i16::from(held.contains(Buttons::UP)) - i16::from(held.contains(Buttons::DOWN))
                } else {
                    i16::from(held.contains(Buttons::DOWN)) - i16::from(held.contains(Buttons::UP))
                };
                mapped.move_forward = forward;
                mapped.move_strafe = strafe;
                mapped.look_yaw_per_tick =
                    yaw_direction * self.settings.horizontal_camera_units_per_tick;
                mapped.look_pitch_per_tick =
                    pitch_direction * self.settings.vertical_camera_units_per_tick;
                mapped.jump_held = held.contains(Buttons::TRIANGLE) && !chord.suppress_jump;
                mapped.jump_pressed = pressed.contains(Buttons::TRIANGLE) && !chord.suppress_jump;
                mapped.sneak_held = held.contains(Buttons::SQUARE) && !chord.suppress_sneak;
                mapped.attack_held = held.contains(Buttons::CIRCLE);
                mapped.attack_pressed = pressed.contains(Buttons::CIRCLE);
                mapped.use_held = held.contains(Buttons::CROSS);
                mapped.use_pressed = pressed.contains(Buttons::CROSS);
                mapped.inventory_toggle = chord.inventory_toggle;
                mapped.drop_one = chord.drop_one;
                mapped.drop_stack = chord.drop_stack;
            }
            InputContext::QuickActions => {
                mapped.menu_navigation = menu_navigation(held, forward);
                mapped.menu_confirm = pressed.contains(Buttons::CROSS);
                mapped.menu_back =
                    pressed.contains(Buttons::CIRCLE) || pressed.contains(Buttons::SELECT);
            }
            InputContext::PauseMenu => {
                mapped.menu_navigation = menu_navigation(held, forward);
                mapped.menu_confirm = pressed.contains(Buttons::CROSS);
                mapped.menu_back =
                    pressed.contains(Buttons::START) || pressed.contains(Buttons::CIRCLE);
            }
            InputContext::PlayerInventory | InputContext::Container => {
                let chord = self.chords.update(now_micros, held, pressed, self.settings);
                let trigger_action_pending = held
                    .intersects(Buttons::L_TRIGGER | Buttons::R_TRIGGER)
                    || chord.inventory_toggle
                    || chord.drop_one
                    || chord.drop_stack
                    || chord.single_left_action
                    || chord.single_right_action;
                mapped.cursor_x = -strafe;
                mapped.cursor_y = -forward;
                mapped.menu_navigation = menu_navigation(held, forward);
                mapped.inventory_quick_transfer = (pressed.contains(Buttons::CROSS)
                    && held.contains(Buttons::SQUARE))
                    || (pressed.contains(Buttons::SQUARE) && held.contains(Buttons::CROSS));
                mapped.inventory_quick_transfer &= !trigger_action_pending;
                mapped.inventory_pick_one = pressed.contains(Buttons::CROSS)
                    && !held.contains(Buttons::SQUARE)
                    && !trigger_action_pending;
                mapped.inventory_pick_stack = chord.single_left_action;
                mapped.inventory_split_stack = chord.single_right_action;
                mapped.inventory_toggle = chord.inventory_toggle;
                mapped.drop_one = chord.drop_one;
                mapped.drop_stack = chord.drop_stack;
                mapped.menu_confirm = mapped.inventory_pick_one;
                mapped.menu_back = pressed.contains(Buttons::CIRCLE);
            }
            InputContext::TextInput | InputContext::MainMenu => {
                mapped.menu_navigation = menu_navigation(held, forward);
                mapped.menu_confirm = pressed.contains(Buttons::CROSS);
                mapped.menu_back = pressed.contains(Buttons::CIRCLE);
            }
        }
        mapped.hotbar_slot = self.hotbar_slot;
        mapped
    }
}

impl Default for ControllerMapper {
    fn default() -> Self {
        Self::new(ControllerSettings::DEFAULT).expect("default controller settings are valid")
    }
}

fn menu_navigation(held: Buttons, analog_forward: i8) -> i8 {
    let up = held.contains(Buttons::UP);
    let down = held.contains(Buttons::DOWN);
    if up == down {
        if analog_forward > 48 {
            -1
        } else if analog_forward < -48 {
            1
        } else {
            0
        }
    } else if up {
        -1
    } else {
        1
    }
}

/// Radial deadzone and gain normalization for the analog stick. Positive
/// forward is into the world; positive strafe follows player-left semantics
/// for the default camera facing +Z. Inventory cursor X is inverted separately.
pub fn normalize_analog_stick(x_raw: u8, y_raw: u8, deadzone: u8, gain_q8: u16) -> (i8, i8) {
    let x = (i16::from(x_raw) - 128).clamp(-127, 127);
    let y = (128 - i16::from(y_raw)).clamp(-127, 127);
    let radius_squared = (i32::from(x) * i32::from(x) + i32::from(y) * i32::from(y)) as u32;
    let radius = integer_sqrt(radius_squared) as i32;
    let deadzone = i32::from(deadzone);
    if radius <= deadzone || radius == 0 {
        return (0, 0);
    }
    let strength = ((radius - deadzone) * 127 / (127 - deadzone).max(1)).clamp(0, 127);
    let scale_component = |component: i16| -> i8 {
        let normalized = i32::from(component) * strength / radius;
        (normalized * i32::from(gain_q8) / 256).clamp(-127, 127) as i8
    };
    (scale_component(y), -scale_component(x))
}

fn integer_sqrt(value: u32) -> u32 {
    let mut low = 0_u32;
    let mut high = 256_u32;
    while low + 1 < high {
        let middle = (low + high) / 2;
        if middle * middle <= value {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}
