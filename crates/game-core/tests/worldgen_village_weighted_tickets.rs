use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::worldgen::village::{
    VillagePieceClass, VillagePieceWeight, draw_village_piece_ticket,
};

const JAVA_TICKETS: &str = include_str!("fixtures/mc152-village-weighted-tickets-v1.tsv");

#[derive(Debug)]
struct JavaCase {
    seed: i64,
    bound: i32,
    ticket: i32,
    class_id: String,
    result_class: String,
}

fn cases() -> Vec<JavaCase> {
    JAVA_TICKETS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            assert_eq!(fields.len(), 6, "fixture row: {line}");
            assert_eq!(fields[0], "CASE");
            JavaCase {
                seed: fields[1].parse().unwrap(),
                bound: fields[2].parse().unwrap(),
                ticket: fields[3].parse().unwrap(),
                class_id: fields[4].to_owned(),
                result_class: fields[5].to_owned(),
            }
        })
        .collect()
}

fn all_weights() -> Vec<VillagePieceWeight> {
    [
        (VillagePieceClass::Ahi, 4),
        (VillagePieceClass::Ahk, 20),
        (VillagePieceClass::Ahc, 20),
        (VillagePieceClass::Ahj, 3),
        (VillagePieceClass::Ahh, 15),
        (VillagePieceClass::Ahd, 3),
        (VillagePieceClass::Ahe, 3),
        (VillagePieceClass::Ahl, 15),
        (VillagePieceClass::Aho, 8),
    ]
    .into_iter()
    .map(|(piece, weight)| VillagePieceWeight {
        piece,
        weight,
        placed_count: 0,
        max_count: 99,
    })
    .collect()
}

#[test]
fn first_weight_tickets_match_the_original_java_rng_draws() {
    let cases = cases();
    assert_eq!(cases.len(), 256);
    assert_eq!(
        cases
            .iter()
            .map(|case| case.class_id.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        9
    );
    assert_eq!(
        cases
            .iter()
            .filter(|case| case.class_id == case.result_class)
            .count(),
        8
    );

    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let selected = draw_village_piece_ticket(&all_weights(), &mut random)
            .expect("bounded 1.5.2 weight sum")
            .expect("at least one weight remains available");
        assert_eq!(selected.total_weight, case.bound, "seed={}", case.seed);
        assert_eq!(selected.ticket, case.ticket, "seed={}", case.seed);
        assert_eq!(
            selected.piece.java_class_id(),
            case.class_id,
            "seed={}",
            case.seed
        );
        assert!(selected.available, "seed={}", case.seed);
    }
}

#[test]
fn unavailable_entries_remain_in_the_ticket_sum_but_report_unavailable() {
    let weights = [
        VillagePieceWeight {
            piece: VillagePieceClass::Ahi,
            weight: 90,
            placed_count: 1,
            max_count: 1,
        },
        VillagePieceWeight {
            piece: VillagePieceClass::Ahk,
            weight: 1,
            placed_count: 0,
            max_count: 2,
        },
    ];
    let mut random = JavaRandom::new(0);
    let selected = draw_village_piece_ticket(&weights, &mut random)
        .expect("positive sum")
        .expect("the second entry is still available");
    assert_eq!(selected.total_weight, 91);
    assert_eq!(selected.piece, VillagePieceClass::Ahi);
    assert!(!selected.available);
}

#[test]
fn chooser_does_not_consume_rng_when_no_positive_limit_is_available() {
    let weights = [VillagePieceWeight {
        piece: VillagePieceClass::Ahi,
        weight: 4,
        placed_count: 1,
        max_count: 1,
    }];
    let mut random = JavaRandom::new(77);
    let mut untouched = random;
    assert!(
        draw_village_piece_ticket(&weights, &mut random)
            .expect("no candidate does not need a bounded draw")
            .is_none()
    );
    assert_eq!(random.next_long(), untouched.next_long());
}
