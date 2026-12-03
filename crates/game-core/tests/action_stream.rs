use rustcraft_core::{
    ActionStream, ActionStreamError, InputAction, PlayerActionEdge, SemanticButton,
    TICK_DURATION_MICROS, TickButtonInput, TickButtonInputError, TickClock,
};

fn jump(pressed: bool) -> InputAction {
    InputAction::SetButton {
        button: SemanticButton::Jump,
        pressed,
    }
}

#[test]
fn action_stream_preserves_tick_and_sequence_order() {
    let mut stream = ActionStream::<4>::new();
    assert_eq!(stream.enqueue(3, jump(true)), Ok(0));
    assert_eq!(stream.enqueue(3, jump(false)), Ok(1));
    assert_eq!(
        stream.enqueue(
            5,
            InputAction::SetMoveAxes {
                forward: 1,
                strafe: 0
            }
        ),
        Ok(2)
    );

    assert_eq!(stream.pop_due(2), None);
    let first = stream.pop_due(3).unwrap();
    let second = stream.pop_due(3).unwrap();
    assert_eq!(
        (first.sequence, first.tick, first.action),
        (0, 3, jump(true))
    );
    assert_eq!(
        (second.sequence, second.tick, second.action),
        (1, 3, jump(false))
    );
    assert_eq!(stream.pop_due(3), None);
    assert_eq!(stream.pop_due(4), None);
    assert_eq!(stream.pop_due(5).unwrap().sequence, 2);
}

#[test]
fn action_stream_rejects_out_of_order_events_without_resequencing() {
    let mut stream = ActionStream::<4>::new();
    assert_eq!(stream.enqueue(7, jump(true)), Ok(0));
    assert_eq!(
        stream.enqueue(6, jump(false)),
        Err(ActionStreamError::TickOrder)
    );
    assert_eq!(stream.enqueue(7, jump(false)), Ok(1));
    assert_eq!(stream.pop_due(7).unwrap().sequence, 0);
    assert_eq!(stream.pop_due(7).unwrap().sequence, 1);
}

#[test]
fn full_action_stream_reports_backpressure_without_losing_queued_events() {
    let mut stream = ActionStream::<2>::new();
    assert_eq!(stream.enqueue(1, jump(true)), Ok(0));
    assert_eq!(stream.enqueue(2, jump(false)), Ok(1));
    assert_eq!(stream.enqueue(3, jump(true)), Err(ActionStreamError::Full));

    assert_eq!(stream.pop_due(1).unwrap().sequence, 0);
    assert_eq!(stream.pop_due(2).unwrap().sequence, 1);
    assert_eq!(stream.pop_due(3), None);
}

#[test]
fn action_stream_rejects_tick_zero_without_consuming_a_sequence() {
    let mut stream = ActionStream::<2>::new();
    assert_eq!(
        stream.enqueue(0, jump(true)),
        Err(ActionStreamError::InvalidTick)
    );
    assert_eq!(stream.enqueue(1, jump(true)), Ok(0));
}

#[test]
fn input_edge_scheduled_for_next_tick_survives_frames_with_no_simulation_tick() {
    let mut clock = TickClock::new();
    clock.advance_to(0, 4).unwrap();
    let mut stream = ActionStream::<4>::new();
    assert_eq!(
        stream.enqueue_next_tick(clock.tick_index(), jump(true)),
        Ok(0)
    );

    let no_tick = clock.advance_to(TICK_DURATION_MICROS - 1, 4).unwrap();
    assert_eq!(no_tick.executed_ticks, 0);
    assert_eq!(stream.pop_due(clock.tick_index()), None);
    assert_eq!(stream.len(), 1);

    let due_tick = clock.advance_to(TICK_DURATION_MICROS, 4).unwrap();
    assert_eq!(due_tick.first_tick, Some(1));
    let event = stream.pop_due(due_tick.first_tick.unwrap()).unwrap();
    assert_eq!((event.tick, event.action), (1, jump(true)));
    assert!(stream.is_empty());
}

#[test]
fn action_stream_next_tick_schedule_rejects_tick_index_overflow() {
    let mut stream = ActionStream::<1>::new();
    assert_eq!(
        stream.enqueue_next_tick(u64::MAX, jump(true)),
        Err(ActionStreamError::TickOverflow)
    );
    assert!(stream.is_empty());
}

#[test]
fn clearing_for_a_context_switch_discards_events_without_reusing_sequences() {
    let mut stream = ActionStream::<4>::new();
    assert_eq!(stream.enqueue(1, jump(true)), Ok(0));
    stream.clear();
    assert!(stream.is_empty());
    assert_eq!(stream.enqueue(1, jump(false)), Ok(1));
}

#[test]
fn tick_input_preserves_a_jump_tap_even_when_press_and_release_share_one_tick() {
    let mut input = TickButtonInput::<4>::new();
    input.begin_tick();
    input.apply(jump(true)).unwrap();
    input.apply(jump(false)).unwrap();

    assert!(input.jump_requested());
    assert!(!input.jump_held());
    assert!(!input.sneak_held());
}

#[test]
fn tick_input_preserves_repeated_interaction_edges_in_sequence() {
    let mut input = TickButtonInput::<4>::new();
    input.begin_tick();
    input.apply(button(SemanticButton::Attack, true)).unwrap();
    input.apply(button(SemanticButton::Attack, false)).unwrap();
    input.apply(button(SemanticButton::Use, true)).unwrap();
    input.apply(button(SemanticButton::Use, false)).unwrap();
    input.apply(button(SemanticButton::Attack, true)).unwrap();

    assert_eq!(input.interaction_edge_count(), 3);
    assert_eq!(input.interaction_edge(0), Some(PlayerActionEdge::Attack));
    assert_eq!(input.interaction_edge(1), Some(PlayerActionEdge::Use));
    assert_eq!(input.interaction_edge(2), Some(PlayerActionEdge::Attack));
    assert!(input.attack_held());

    input.begin_tick();
    assert_eq!(input.interaction_edge_count(), 0);
    assert!(input.attack_held());
}

#[test]
fn tick_input_rejects_excess_edges_without_losing_held_button_state() {
    let mut input = TickButtonInput::<1>::new();
    input.begin_tick();
    input.apply(button(SemanticButton::Attack, true)).unwrap();
    input.apply(button(SemanticButton::Attack, false)).unwrap();
    assert_eq!(
        input.apply(button(SemanticButton::Use, true)),
        Err(TickButtonInputError::InteractionEdgeCapacityExceeded)
    );

    assert_eq!(input.interaction_edge_count(), 1);
    assert!(!input.use_held());
}

#[test]
fn resetting_after_a_context_switch_clears_edges_and_prevents_stuck_buttons() {
    let mut input = TickButtonInput::<2>::new();
    input.begin_tick();
    input.apply(jump(true)).unwrap();
    input.apply(button(SemanticButton::Sneak, true)).unwrap();
    input.apply(button(SemanticButton::Attack, true)).unwrap();
    input.reset();

    assert!(!input.jump_requested());
    assert!(!input.sneak_held());
    assert!(!input.attack_held());
    assert_eq!(input.interaction_edge_count(), 0);
}

#[test]
fn sprint_request_survives_the_action_queue_until_its_tick_then_resets() {
    let mut stream = ActionStream::<2>::new();
    let mut input = TickButtonInput::<2>::new();
    stream
        .enqueue_next_tick(0, InputAction::SprintRequest)
        .unwrap();
    input.begin_tick();
    input.apply(stream.pop_due(1).unwrap().action).unwrap();
    assert!(input.sprint_requested());

    input.begin_tick();
    assert!(!input.sprint_requested());
}

fn button(button: SemanticButton, pressed: bool) -> InputAction {
    InputAction::SetButton { button, pressed }
}
