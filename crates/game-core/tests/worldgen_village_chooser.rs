use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::worldgen::village::{
    VillagePieceChoice, VillagePieceClass, VillagePieceWeight, choose_village_piece,
};

fn weight(
    piece: VillagePieceClass,
    weight: i32,
    placed_count: i32,
    max_count: i32,
) -> VillagePieceWeight {
    VillagePieceWeight {
        piece,
        weight,
        placed_count,
        max_count,
    }
}

#[test]
fn rejected_factory_keeps_the_ticket_and_scans_later_weights() {
    let mut weights = vec![
        weight(VillagePieceClass::Ahi, 90, 0, 10),
        weight(VillagePieceClass::Ahk, 1, 0, 10),
    ];
    let mut random = JavaRandom::new(0);
    let mut attempted = Vec::new();
    let mut fallback_calls = 0;
    let choice = choose_village_piece(
        &mut weights,
        None,
        &mut random,
        |piece, _| {
            attempted.push(piece);
            Ok(piece == VillagePieceClass::Ahk)
        },
        |_| {
            fallback_calls += 1;
            Ok(false)
        },
    )
    .expect("valid Java weight sum");

    assert_eq!(attempted, [VillagePieceClass::Ahi, VillagePieceClass::Ahk]);
    assert_eq!(fallback_calls, 0);
    assert_eq!(
        choice,
        Some(VillagePieceChoice::Weighted {
            weight_index: 1,
            piece: VillagePieceClass::Ahk,
            total_weight: 91,
            ticket: 5,
        })
    );
    assert_eq!(weights[0].placed_count, 0);
    assert_eq!(weights[1].placed_count, 1);
}

#[test]
fn exhausted_and_previous_entries_end_each_attempt_without_constructor_calls() {
    for (placed, previous) in [(1, None), (0, Some(VillagePieceClass::Ahi))] {
        let mut weights = vec![
            weight(VillagePieceClass::Ahi, 90, placed, 1),
            weight(VillagePieceClass::Ahk, 1, 0, 10),
        ];
        let mut random = JavaRandom::new(0);
        let mut expected_random = random;
        let mut expected_ahk_calls = 0;
        for _ in 0..5 {
            if expected_random.next_int_bound(91).unwrap() == 90 {
                expected_ahk_calls += 1;
            }
        }
        let mut attempted = Vec::new();
        let mut fallback_calls = 0;
        let choice = choose_village_piece(
            &mut weights,
            previous,
            &mut random,
            |piece, _| {
                attempted.push(piece);
                Ok(false)
            },
            |_| {
                fallback_calls += 1;
                Ok(true)
            },
        )
        .expect("valid Java weight sum");

        assert_eq!(choice, Some(VillagePieceChoice::FallbackAhf));
        assert_eq!(fallback_calls, 1);
        assert_eq!(attempted.len(), expected_ahk_calls);
        assert!(
            attempted
                .iter()
                .all(|piece| *piece == VillagePieceClass::Ahk)
        );
        assert_eq!(random.next_long(), expected_random.next_long());
    }
}

#[test]
fn sole_previous_entry_can_succeed_and_is_removed_at_its_limit() {
    let mut weights = vec![weight(VillagePieceClass::Ahi, 4, 0, 1)];
    let mut random = JavaRandom::new(0);
    let choice = choose_village_piece(
        &mut weights,
        Some(VillagePieceClass::Ahi),
        &mut random,
        |piece, _| Ok(piece == VillagePieceClass::Ahi),
        |_| Ok(false),
    )
    .expect("valid Java weight sum");

    assert!(matches!(
        choice,
        Some(VillagePieceChoice::Weighted {
            piece: VillagePieceClass::Ahi,
            ticket,
            ..
        }) if ticket < 4
    ));
    assert!(weights.is_empty());
}

#[test]
fn five_failed_component_attempts_reach_the_fallback_once() {
    let mut weights = vec![weight(VillagePieceClass::Ahi, 4, 0, 99)];
    let mut random = JavaRandom::new(91);
    let mut expected_random = random;
    for _ in 0..5 {
        expected_random.next_int_bound(4).unwrap();
    }
    let mut factory_calls = 0;
    let mut fallback_calls = 0;
    let choice = choose_village_piece(
        &mut weights,
        None,
        &mut random,
        |_, _| {
            factory_calls += 1;
            Ok(false)
        },
        |_| {
            fallback_calls += 1;
            Ok(true)
        },
    )
    .expect("valid Java weight sum");

    assert_eq!(choice, Some(VillagePieceChoice::FallbackAhf));
    assert_eq!(factory_calls, 5);
    assert_eq!(fallback_calls, 1);
    assert_eq!(random.next_long(), expected_random.next_long());
}
