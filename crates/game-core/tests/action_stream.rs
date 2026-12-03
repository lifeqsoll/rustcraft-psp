use rustcraft_core::{ActionStream, ActionStreamError, InputAction, SemanticButton};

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
