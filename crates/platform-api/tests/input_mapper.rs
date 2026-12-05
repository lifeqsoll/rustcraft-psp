use rustcraft_platform_api::{
    Buttons, InputState,
    input_mapper::{ControllerMapper, ControllerSettings, InputContext, normalize_analog_stick},
};

fn sample(held: Buttons, pressed: Buttons, analog_x: u8, analog_y: u8) -> InputState {
    InputState {
        held,
        pressed,
        released: Buttons::NONE,
        analog_x,
        analog_y,
    }
}

fn press(
    mapper: &mut ControllerMapper,
    button: Buttons,
    now: u64,
) -> rustcraft_platform_api::input_mapper::MappedControls {
    mapper.update(sample(button, button, 128, 128), now)
}

fn release(
    mapper: &mut ControllerMapper,
    now: u64,
) -> rustcraft_platform_api::input_mapper::MappedControls {
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), now)
}

#[test]
fn owner_gameplay_layout_maps_cross_to_use_and_circle_to_attack() {
    let mut mapper = ControllerMapper::default();
    let cross = press(&mut mapper, Buttons::CROSS, 0);
    assert!(cross.use_held && cross.use_pressed);
    assert!(!cross.attack_held && !cross.attack_pressed);

    release(&mut mapper, 1);
    let circle = press(&mut mapper, Buttons::CIRCLE, 2);
    assert!(circle.attack_held && circle.attack_pressed);
    assert!(!circle.use_held && !circle.use_pressed);

    release(&mut mapper, 3);
    let mapped = mapper.update(
        sample(
            Buttons::CROSS | Buttons::CIRCLE | Buttons::TRIANGLE | Buttons::SQUARE,
            Buttons::CROSS | Buttons::CIRCLE | Buttons::TRIANGLE | Buttons::SQUARE,
            128,
            128,
        ),
        4,
    );
    assert!(mapped.attack_held && mapped.attack_pressed);
    assert!(mapped.use_held && mapped.use_pressed);
    assert!(mapped.jump_held && mapped.jump_pressed);
    assert!(mapped.sneak_held);
    assert_eq!(mapped.look_yaw_per_tick, 0);
    assert_eq!(mapped.move_forward, 0);
    assert_eq!(mapped.move_strafe, 0);
}

#[test]
fn main_menu_routes_confirm_and_cancel_without_leaking_gameplay_actions() {
    let mut mapper = ControllerMapper::default();
    mapper.switch_context(InputContext::MainMenu, Buttons::NONE);

    let up = press(&mut mapper, Buttons::UP, 0);
    assert_eq!(up.menu_navigation, -1);
    assert!(!up.menu_confirm && !up.menu_back);
    assert_eq!(up.look_pitch_per_tick, 0);
    release(&mut mapper, 1);

    let down = press(&mut mapper, Buttons::DOWN, 2);
    assert_eq!(down.menu_navigation, 1);
    assert_eq!(down.look_pitch_per_tick, 0);
    release(&mut mapper, 3);

    let confirm = press(&mut mapper, Buttons::CROSS, 4);
    assert!(confirm.menu_confirm);
    assert!(!confirm.menu_back);
    assert!(!confirm.use_pressed && !confirm.attack_pressed);

    mapper.switch_context(InputContext::Gameplay, Buttons::CROSS);
    let held_across_context = mapper.update(sample(Buttons::CROSS, Buttons::NONE, 128, 128), 5);
    assert!(!held_across_context.use_held && !held_across_context.use_pressed);
    release(&mut mapper, 6);
    let gameplay_cross = press(&mut mapper, Buttons::CROSS, 7);
    assert!(gameplay_cross.use_held && gameplay_cross.use_pressed);
    assert!(!gameplay_cross.menu_confirm && !gameplay_cross.attack_pressed);

    mapper.switch_context(InputContext::MainMenu, Buttons::NONE);
    release(&mut mapper, 8);
    let cancel = press(&mut mapper, Buttons::CIRCLE, 9);
    assert!(cancel.menu_back);
    assert!(!cancel.attack_held && !cancel.attack_pressed);
}

#[test]
fn owner_gameplay_chords_support_sneak_build_and_jump_attack() {
    let mut mapper = ControllerMapper::default();

    let sneak_build = Buttons::SQUARE | Buttons::CROSS;
    let mapped = mapper.update(sample(sneak_build, sneak_build, 128, 128), 0);
    assert!(mapped.sneak_held);
    assert!(mapped.use_held && mapped.use_pressed);
    assert!(!mapped.attack_held && !mapped.attack_pressed);
    assert!(!mapped.jump_held && !mapped.jump_pressed);

    release(&mut mapper, 1);
    let jump_attack = Buttons::TRIANGLE | Buttons::CIRCLE;
    let mapped = mapper.update(sample(jump_attack, jump_attack, 128, 128), 2);
    assert!(mapped.jump_held && mapped.jump_pressed);
    assert!(mapped.attack_held && mapped.attack_pressed);
    assert!(!mapped.use_held && !mapped.use_pressed);
    assert!(!mapped.sneak_held);
}

#[test]
fn cross_circle_gameplay_swap_does_not_change_inventory_or_menu_controls() {
    for context in [InputContext::PlayerInventory, InputContext::Container] {
        let mut mapper = ControllerMapper::default();
        mapper.switch_context(context, Buttons::NONE);

        let cross = press(&mut mapper, Buttons::CROSS, 0);
        assert!(cross.inventory_pick_one && cross.menu_confirm);
        assert!(!cross.attack_pressed && !cross.use_pressed);
        release(&mut mapper, 1);

        let circle = press(&mut mapper, Buttons::CIRCLE, 2);
        assert!(circle.menu_back);
        assert!(!circle.menu_confirm && !circle.attack_pressed && !circle.use_pressed);
    }

    for context in [
        InputContext::QuickActions,
        InputContext::PauseMenu,
        InputContext::TextInput,
        InputContext::MainMenu,
    ] {
        let mut mapper = ControllerMapper::default();
        mapper.switch_context(context, Buttons::NONE);

        let cross = press(&mut mapper, Buttons::CROSS, 0);
        assert!(cross.menu_confirm);
        assert!(!cross.menu_back && !cross.attack_pressed && !cross.use_pressed);
        release(&mut mapper, 1);

        let circle = press(&mut mapper, Buttons::CIRCLE, 2);
        assert!(circle.menu_back);
        assert!(!circle.menu_confirm && !circle.attack_pressed && !circle.use_pressed);
    }
}

#[test]
fn dpad_camera_binding_is_gameplay_only_and_keeps_menu_contexts_isolated() {
    for context in [
        InputContext::PlayerInventory,
        InputContext::Container,
        InputContext::PauseMenu,
        InputContext::MainMenu,
    ] {
        let mut mapper = ControllerMapper::default();
        mapper.switch_context(context, Buttons::NONE);
        let mapped = press(&mut mapper, Buttons::LEFT | Buttons::UP, 0);
        assert_eq!(
            (mapped.look_yaw_per_tick, mapped.look_pitch_per_tick),
            (0, 0)
        );
        if matches!(context, InputContext::PauseMenu | InputContext::MainMenu) {
            assert_eq!(mapped.menu_navigation, -1);
        }
    }
}

#[test]
fn analog_is_the_only_gameplay_movement_source_and_has_a_radial_deadzone() {
    assert_eq!(normalize_analog_stick(128, 128, 12, 256), (0, 0));
    assert_eq!(normalize_analog_stick(136, 136, 12, 256), (0, 0));
    assert_eq!(normalize_analog_stick(140, 128, 12, 256), (0, 0));
    let forward = normalize_analog_stick(128, 0, 12, 256);
    assert_eq!(forward, (127, 0));
    assert_eq!(normalize_analog_stick(0, 128, 12, 256), (0, 127));
    assert_eq!(normalize_analog_stick(255, 128, 12, 256), (0, -127));
    let diagonal = normalize_analog_stick(255, 0, 12, 256);
    assert!(diagonal.0 > 80 && diagonal.1 < -80);
    assert!(f32::from(diagonal.0).hypot(f32::from(diagonal.1)) <= 128.0);

    let mut mapper = ControllerMapper::default();
    let mapped = mapper.update(
        sample(
            Buttons::UP | Buttons::RIGHT,
            Buttons::UP | Buttons::RIGHT,
            128,
            128,
        ),
        0,
    );
    assert_eq!((mapped.move_forward, mapped.move_strafe), (0, 0));
    assert_eq!(mapped.look_yaw_per_tick, 1629);
    assert_eq!(mapped.look_pitch_per_tick, -1086);
    assert!(!mapped.hotbar_changed);
    assert_eq!(mapped.hotbar_slot, 0);
}

#[test]
fn analog_movement_and_dpad_camera_can_be_used_together() {
    let mut mapper = ControllerMapper::default();
    let mapped = mapper.update(sample(Buttons::LEFT, Buttons::LEFT, 128, 0), 0);
    assert_eq!(mapped.move_forward, 127);
    assert_eq!(mapped.move_strafe, 0);
    assert_eq!(mapped.look_yaw_per_tick, -2304);
}

#[test]
fn double_forward_gesture_requests_sprint_only_after_release_and_second_push() {
    let mut mapper = ControllerMapper::default();
    let first = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 0);
    assert!(!first.sprint_requested);
    let held = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 100_000);
    assert!(!held.sprint_requested);
    let returned = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 110_000);
    assert!(!returned.sprint_requested);
    let second = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 300_000);
    assert!(second.sprint_requested);
    let continuous = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 310_000);
    assert!(!continuous.sprint_requested);
}

#[test]
fn sprint_gesture_requires_a_return_and_restarts_after_an_expired_window() {
    let mut mapper = ControllerMapper::default();
    assert!(
        !mapper
            .update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 0)
            .sprint_requested
    );
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 1);
    assert!(
        !mapper
            .update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 350_001)
            .sprint_requested
    );
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 350_002);
    assert!(
        mapper
            .update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 400_000)
            .sprint_requested
    );
}

#[test]
fn sprint_gesture_hysteresis_blocks_noise_and_a_trigger_chord_resets_it() {
    let mut mapper = ControllerMapper::default();
    assert!(
        !mapper
            .update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 0)
            .sprint_requested
    );
    let between_thresholds = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 66), 100_000);
    assert!(!between_thresholds.sprint_requested);
    let still_forward = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 150_000);
    assert!(!still_forward.sprint_requested);
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 160_000);

    let left_right = Buttons::L_TRIGGER | Buttons::R_TRIGGER;
    mapper.update(sample(left_right, left_right, 128, 0), 170_000);
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 180_000);
    assert!(
        !mapper
            .update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 200_000)
            .sprint_requested
    );
}

#[test]
fn switching_context_clears_an_incomplete_sprint_gesture() {
    let mut mapper = ControllerMapper::default();
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 0);
    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 1);
    mapper.switch_context(InputContext::PauseMenu, Buttons::NONE);
    mapper.switch_context(InputContext::Gameplay, Buttons::NONE);
    assert!(
        !mapper
            .update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 2)
            .sprint_requested
    );
}

#[test]
fn dpad_camera_axes_apply_together_and_normalize_diagonals() {
    let mut mapper = ControllerMapper::default();
    assert_eq!(
        ControllerSettings::DEFAULT.horizontal_camera_units_per_tick,
        2304
    );
    assert_eq!(
        ControllerSettings::DEFAULT.vertical_camera_units_per_tick,
        1536
    );
    let left = Buttons::LEFT | Buttons::UP;
    let initial = mapper.update(sample(left, left, 128, 128), 0);
    assert_eq!(initial.look_yaw_per_tick, -1629);
    assert_eq!(initial.look_pitch_per_tick, -1086);

    for (button, yaw, pitch) in [
        (Buttons::LEFT, -2304, 0),
        (Buttons::RIGHT, 2304, 0),
        (Buttons::UP, 0, -1536),
        (Buttons::DOWN, 0, 1536),
    ] {
        let mut mapper = ControllerMapper::default();
        let mapped = press(&mut mapper, button, 0);
        assert_eq!(
            (mapped.look_yaw_per_tick, mapped.look_pitch_per_tick),
            (yaw, pitch)
        );
    }

    let mut settings = ControllerSettings::DEFAULT;
    settings.invert_vertical_look = true;
    let mut inverted = ControllerMapper::new(settings).unwrap();
    let mapped = inverted.update(sample(Buttons::DOWN, Buttons::DOWN, 128, 128), 0);
    assert_eq!(mapped.look_pitch_per_tick, -1536);
}

#[test]
fn fixed_tick_camera_input_is_independent_of_render_sample_rate() {
    fn yaw_ticks(render_interval: u64) -> usize {
        let mut mapper = ControllerMapper::default();
        let mut yaw_ticks = 0;
        let mut next_tick = 50_000;
        let mut time = 0;
        while time <= 300_100 {
            let held = Buttons::LEFT;
            let pressed = if time == 0 { held } else { Buttons::NONE };
            let mapped = mapper.update(sample(held, pressed, 128, 128), time);
            while next_tick <= time {
                if mapped.look_yaw_per_tick != 0 {
                    yaw_ticks += 1;
                }
                next_tick += 50_000;
            }
            time += render_interval;
        }
        yaw_ticks
    }

    assert_eq!(yaw_ticks(16_667), 6);
    assert_eq!(yaw_ticks(50_000), 6);
}

#[test]
fn l_r_hotbar_navigation_wraps_once_per_press_without_hold_repeat() {
    let mut mapper = ControllerMapper::default();
    let mut now = 0;
    for expected in 1..=9 {
        let pending = press(&mut mapper, Buttons::R_TRIGGER, now);
        assert!(!pending.hotbar_changed);
        let mapped = mapper.update(
            sample(Buttons::R_TRIGGER, Buttons::NONE, 128, 128),
            now + 80_001,
        );
        assert!(mapped.hotbar_changed);
        assert_eq!(mapped.hotbar_slot, expected % 9);
        let held = mapper.update(
            sample(Buttons::R_TRIGGER, Buttons::NONE, 128, 128),
            now + 90_000,
        );
        assert!(!held.hotbar_changed);
        let released = release(&mut mapper, now + 100_000);
        assert!(!released.hotbar_changed);
        now += 200_000;
    }

    press(&mut mapper, Buttons::L_TRIGGER, now);
    let previous = release(&mut mapper, now + 1);
    assert!(previous.hotbar_changed);
    assert_eq!(previous.hotbar_slot, 8);
}

#[test]
fn simultaneous_opposite_dpad_directions_cancel_camera_and_leave_hotbar_alone() {
    let mut mapper = ControllerMapper::default();
    let both = mapper.update(
        sample(
            Buttons::LEFT | Buttons::RIGHT,
            Buttons::LEFT | Buttons::RIGHT,
            128,
            128,
        ),
        0,
    );

    assert!(!both.hotbar_changed);
    assert_eq!(both.look_yaw_per_tick, 0);
    assert_eq!(both.hotbar_slot, 0);
}

#[test]
fn l_then_r_chord_defers_slot_selection_and_toggles_inventory_only_after_release() {
    let mut mapper = ControllerMapper::default();
    let l = press(&mut mapper, Buttons::L_TRIGGER, 0);
    assert!(!l.hotbar_changed);
    let both = mapper.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::R_TRIGGER,
            128,
            128,
        ),
        79_999,
    );
    assert!(!both.hotbar_changed);
    assert!(!both.inventory_toggle);

    let first_release = mapper.update(sample(Buttons::R_TRIGGER, Buttons::NONE, 128, 128), 90_000);
    assert!(!first_release.inventory_toggle);
    let last_release = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 100_000);
    assert!(last_release.inventory_toggle);
    let quiet = release(&mut mapper, 100_001);
    assert!(!quiet.inventory_toggle);
}

#[test]
fn r_then_l_chord_and_same_sample_chord_suppress_both_slot_actions() {
    let mut mapper = ControllerMapper::default();
    press(&mut mapper, Buttons::R_TRIGGER, 5);
    let mapped = mapper.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::L_TRIGGER,
            128,
            128,
        ),
        80_005,
    );
    assert!(!mapped.hotbar_changed);
    let done = release(&mut mapper, 90_000);
    assert!(done.inventory_toggle);
    let quiet = release(&mut mapper, 90_001);
    assert!(!quiet.inventory_toggle);

    let mut simultaneous = ControllerMapper::default();
    let all = Buttons::L_TRIGGER | Buttons::R_TRIGGER;
    press(&mut simultaneous, all, 0);
    let done = release(&mut simultaneous, 1);
    assert!(done.inventory_toggle);
}

#[test]
fn third_drop_button_can_arrive_in_the_same_sample_as_both_triggers() {
    let mut mapper = ControllerMapper::default();
    let one = press(
        &mut mapper,
        Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::TRIANGLE,
        0,
    );
    assert!(one.drop_one);
    assert!(!one.jump_held);
    assert!(!one.inventory_toggle);

    let stack = press(
        &mut ControllerMapper::default(),
        Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::SQUARE,
        0,
    );
    assert!(stack.drop_stack);
    assert!(!stack.sneak_held);
}

#[test]
fn chord_release_order_does_not_toggle_until_the_last_trigger_is_released() {
    let mut l_then_r = ControllerMapper::default();
    press(&mut l_then_r, Buttons::L_TRIGGER, 0);
    l_then_r.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::R_TRIGGER,
            128,
            128,
        ),
        10_000,
    );
    let still_held = l_then_r.update(sample(Buttons::L_TRIGGER, Buttons::NONE, 128, 128), 20_000);
    assert!(!still_held.inventory_toggle);
    let released = release(&mut l_then_r, 30_000);
    assert!(released.inventory_toggle);

    let mut r_then_l = ControllerMapper::default();
    press(&mut r_then_l, Buttons::R_TRIGGER, 0);
    r_then_l.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::L_TRIGGER,
            128,
            128,
        ),
        10_000,
    );
    let still_held = r_then_l.update(sample(Buttons::R_TRIGGER, Buttons::NONE, 128, 128), 20_000);
    assert!(!still_held.inventory_toggle);
    let released = release(&mut r_then_l, 30_000);
    assert!(released.inventory_toggle);
}

#[test]
fn drop_one_and_drop_stack_chords_take_priority_and_never_repeat() {
    let mut drop_one = ControllerMapper::default();
    press(&mut drop_one, Buttons::L_TRIGGER | Buttons::R_TRIGGER, 0);
    let one = drop_one.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::TRIANGLE,
            Buttons::TRIANGLE,
            128,
            128,
        ),
        10_000,
    );
    assert!(one.drop_one);
    assert!(!one.drop_stack);
    assert!(!one.jump_held);
    let held = drop_one.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::TRIANGLE,
            Buttons::NONE,
            128,
            128,
        ),
        20_000,
    );
    assert!(!held.drop_one && !held.inventory_toggle);
    release(&mut drop_one, 30_000);
    let after = release(&mut drop_one, 30_001);
    assert!(!after.inventory_toggle);

    let mut drop_stack = ControllerMapper::default();
    press(&mut drop_stack, Buttons::L_TRIGGER | Buttons::R_TRIGGER, 0);
    let stack = drop_stack.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::SQUARE,
            Buttons::SQUARE,
            128,
            128,
        ),
        1,
    );
    assert!(stack.drop_stack);
    assert!(!stack.sneak_held);
    assert!(!stack.drop_one);

    let mut both_drop_buttons = ControllerMapper::default();
    press(
        &mut both_drop_buttons,
        Buttons::L_TRIGGER | Buttons::R_TRIGGER,
        0,
    );
    let priority = both_drop_buttons.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::TRIANGLE | Buttons::SQUARE,
            Buttons::TRIANGLE | Buttons::SQUARE,
            128,
            128,
        ),
        1,
    );
    assert!(priority.drop_one);
    assert!(!priority.drop_stack);
    assert!(!priority.jump_held && !priority.sneak_held);
}

#[test]
fn a_previously_held_jump_or_sneak_does_not_become_a_drop_chord() {
    let mut jump = ControllerMapper::default();
    press(&mut jump, Buttons::TRIANGLE, 0);
    let mapped = jump.update(
        sample(
            Buttons::TRIANGLE | Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            128,
            128,
        ),
        1,
    );
    assert!(!mapped.drop_one);
    assert!(mapped.jump_held);
    let toggled = release(&mut jump, 2);
    assert!(toggled.inventory_toggle);

    let mut sneak = ControllerMapper::default();
    press(&mut sneak, Buttons::SQUARE, 0);
    let mapped = sneak.update(
        sample(
            Buttons::SQUARE | Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            128,
            128,
        ),
        1,
    );
    assert!(!mapped.drop_stack);
    assert!(mapped.sneak_held);
}

#[test]
fn trigger_presses_outside_the_window_do_not_form_a_chord() {
    let mut mapper = ControllerMapper::default();
    press(&mut mapper, Buttons::L_TRIGGER, 0);
    let both = mapper.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER,
            Buttons::R_TRIGGER,
            128,
            128,
        ),
        80_001,
    );
    assert!(!both.hotbar_changed);
    assert!(!both.inventory_toggle);
    let lone_l = mapper.update(sample(Buttons::L_TRIGGER, Buttons::NONE, 128, 128), 90_000);
    assert!(!lone_l.hotbar_changed);
    assert_eq!(lone_l.hotbar_slot, 0);
    let not_chord = release(&mut mapper, 100_000);
    assert!(!not_chord.inventory_toggle);
}

#[test]
fn right_trigger_selects_next_slot_once_after_the_chord_window() {
    let mut mapper = ControllerMapper::default();
    press(&mut mapper, Buttons::R_TRIGGER, 0);
    let mapped = mapper.update(sample(Buttons::R_TRIGGER, Buttons::NONE, 128, 128), 80_001);
    assert!(mapped.hotbar_changed);
    assert_eq!(mapped.hotbar_slot, 1);
    let held = mapper.update(sample(Buttons::R_TRIGGER, Buttons::NONE, 128, 128), 90_000);
    assert!(!held.hotbar_changed);
}

#[test]
fn context_switch_blocks_held_gameplay_controls_until_they_are_released() {
    let mut mapper = ControllerMapper::default();
    let held = Buttons::CROSS | Buttons::SELECT;
    mapper.switch_context(InputContext::QuickActions, held);
    let blocked = mapper.update(sample(held, held, 255, 0), 0);
    assert!(!blocked.attack_held);
    assert!(!blocked.menu_confirm);
    assert_eq!((blocked.move_forward, blocked.move_strafe), (0, 0));

    mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 1);
    let confirm = mapper.update(sample(Buttons::CROSS, Buttons::CROSS, 128, 128), 2);
    assert!(confirm.menu_confirm);
    assert!(!confirm.attack_pressed);
}

#[test]
fn pause_and_quick_actions_requests_consume_gameplay_input() {
    let mut mapper = ControllerMapper::default();
    let pause = mapper.update(
        sample(
            Buttons::START | Buttons::CROSS,
            Buttons::START | Buttons::CROSS,
            128,
            0,
        ),
        0,
    );
    assert!(pause.pause_requested);
    assert!(!pause.quick_actions_requested);
    assert!(!pause.attack_pressed);
    assert_eq!((pause.move_forward, pause.move_strafe), (0, 0));

    let quick = mapper.update(
        sample(
            Buttons::SELECT | Buttons::CROSS,
            Buttons::SELECT | Buttons::CROSS,
            128,
            0,
        ),
        1,
    );
    assert!(quick.quick_actions_requested);
    assert!(!quick.attack_pressed);
}

#[test]
fn controller_settings_reject_unsafe_values() {
    let mut settings = ControllerSettings::DEFAULT;
    settings.radial_deadzone = 49;
    assert!(ControllerMapper::new(settings).is_err());

    let mut settings = ControllerSettings::DEFAULT;
    settings.trigger_chord_window_micros = 1;
    assert!(ControllerMapper::new(settings).is_err());

    let mut settings = ControllerSettings::DEFAULT;
    settings.forward_release_threshold = settings.forward_activation_threshold;
    assert!(ControllerMapper::new(settings).is_err());

    let mut settings = ControllerSettings::DEFAULT;
    settings.sprint_gesture_window_micros = u64::MAX;
    assert!(ControllerMapper::new(settings).is_err());
}

#[test]
fn inventory_context_defers_trigger_actions_until_chord_resolution() {
    let mut mapper = ControllerMapper::default();
    mapper.switch_context(InputContext::PlayerInventory, Buttons::NONE);
    let pending = press(&mut mapper, Buttons::L_TRIGGER, 0);
    assert!(!pending.inventory_pick_stack);
    let resolved = mapper.update(sample(Buttons::L_TRIGGER, Buttons::NONE, 128, 128), 80_001);
    assert!(resolved.inventory_pick_stack);
    let held = mapper.update(sample(Buttons::L_TRIGGER, Buttons::NONE, 128, 128), 90_000);
    assert!(!held.inventory_pick_stack);
    let released = release(&mut mapper, 100_000);
    assert!(!released.inventory_pick_stack);

    let one = press(&mut mapper, Buttons::CROSS, 110_000);
    assert!(one.inventory_pick_one);
    assert!(!one.attack_pressed);
    release(&mut mapper, 110_001);
    let quick = mapper.update(
        sample(
            Buttons::CROSS | Buttons::SQUARE,
            Buttons::CROSS | Buttons::SQUARE,
            128,
            128,
        ),
        110_002,
    );
    assert!(quick.inventory_quick_transfer);
    assert!(!quick.inventory_pick_one);
}

#[test]
fn inventory_clicks_are_suppressed_while_trigger_chords_are_pending_or_active() {
    let mut mapper = ControllerMapper::default();
    mapper.switch_context(InputContext::PlayerInventory, Buttons::NONE);
    press(&mut mapper, Buttons::L_TRIGGER, 0);

    let pending = mapper.update(
        sample(
            Buttons::L_TRIGGER | Buttons::CROSS,
            Buttons::CROSS,
            128,
            128,
        ),
        20_000,
    );
    assert!(!pending.inventory_pick_one);
    assert!(!pending.inventory_quick_transfer);

    let active = mapper.update(
        sample(
            Buttons::L_TRIGGER | Buttons::R_TRIGGER | Buttons::CROSS | Buttons::SQUARE,
            Buttons::R_TRIGGER | Buttons::CROSS | Buttons::SQUARE,
            128,
            128,
        ),
        30_000,
    );
    assert!(!active.inventory_pick_one);
    assert!(!active.inventory_quick_transfer);
    assert!(!active.inventory_pick_stack);
    assert!(!active.inventory_split_stack);

    let mut release_mapper = ControllerMapper::default();
    release_mapper.switch_context(InputContext::PlayerInventory, Buttons::NONE);
    press(&mut release_mapper, Buttons::L_TRIGGER, 0);
    let simultaneous_release_and_cross = release_mapper.update(
        InputState {
            held: Buttons::CROSS,
            pressed: Buttons::CROSS,
            released: Buttons::L_TRIGGER,
            analog_x: 128,
            analog_y: 128,
        },
        10_000,
    );
    assert!(!simultaneous_release_and_cross.inventory_pick_one);
    assert!(simultaneous_release_and_cross.inventory_pick_stack);
}

#[test]
fn inventory_cursor_uses_analog_stick_and_points_right_and_up() {
    let mut mapper = ControllerMapper::default();
    mapper.switch_context(InputContext::PlayerInventory, Buttons::NONE);
    let moved = mapper.update(sample(Buttons::NONE, Buttons::NONE, 255, 0), 0);
    assert_eq!((moved.cursor_x, moved.cursor_y), (90, -90));
    assert_eq!((moved.move_forward, moved.move_strafe), (0, 0));
}

#[test]
fn suspend_blocks_held_buttons_and_analog_until_release_and_center() {
    let mut mapper = ControllerMapper::default();
    mapper.reset_after_suspend();
    let held = mapper.update(
        sample(Buttons::TRIANGLE | Buttons::CROSS, Buttons::NONE, 255, 0),
        0,
    );
    assert_eq!((held.move_forward, held.move_strafe), (0, 0));
    assert!(!held.jump_held && !held.attack_held);
    let centered = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 128), 1);
    assert_eq!((centered.move_forward, centered.move_strafe), (0, 0));
    let released = mapper.update(sample(Buttons::NONE, Buttons::NONE, 128, 0), 2);
    assert_eq!(released.move_forward, 127);
}
