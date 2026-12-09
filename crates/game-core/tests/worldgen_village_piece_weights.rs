use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::worldgen::village::{VillagePieceClass, village_piece_weights};

const JAVA_VILLAGE_WEIGHTS: &str = include_str!("fixtures/mc152-village-piece-weights-v1.tsv");

#[derive(Debug)]
struct JavaCase {
    seed: i64,
    size: i32,
    next_long: i64,
    entries: Vec<JavaWeight>,
}

#[derive(Debug, PartialEq, Eq)]
struct JavaWeight {
    class_id: String,
    weight: i32,
    placed_count: i32,
    max_count: i32,
}

fn cases() -> Vec<JavaCase> {
    let mut result = Vec::new();
    for line in JAVA_VILLAGE_WEIGHTS
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                result.push(JavaCase {
                    seed: fields[1].parse().unwrap(),
                    size: fields[2].parse().unwrap(),
                    next_long: fields[4].parse().unwrap(),
                    entries: Vec::new(),
                });
            }
            "WEIGHT" => {
                assert_eq!(fields.len(), 8, "fixture row: {line}");
                let case = result.last_mut().expect("CASE precedes WEIGHT rows");
                assert_eq!(case.seed, fields[1].parse::<i64>().unwrap());
                assert_eq!(case.size, fields[2].parse::<i32>().unwrap());
                assert_eq!(case.entries.len(), fields[3].parse::<usize>().unwrap());
                case.entries.push(JavaWeight {
                    class_id: fields[4].to_owned(),
                    weight: fields[5].parse().unwrap(),
                    placed_count: fields[6].parse().unwrap(),
                    max_count: fields[7].parse().unwrap(),
                });
            }
            other => panic!("unexpected fixture row kind {other}: {line}"),
        }
    }
    result
}

#[test]
fn village_piece_weights_match_the_original_server_and_rng_state() {
    let cases = cases();
    assert_eq!(cases.len(), 35);

    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let weights = village_piece_weights(&mut random, case.size).expect("valid vanilla size");
        let actual: Vec<_> = weights
            .iter()
            .map(|weight| JavaWeight {
                class_id: weight.piece.java_class_id().to_owned(),
                weight: weight.weight,
                placed_count: weight.placed_count,
                max_count: weight.max_count,
            })
            .collect();
        assert_eq!(
            actual, case.entries,
            "seed={} size={}",
            case.seed, case.size
        );
        assert_eq!(
            random.next_long(),
            case.next_long,
            "seed={} size={}",
            case.seed,
            case.size
        );
    }
}

#[test]
fn zero_maximum_entries_are_filtered_without_changing_following_rng() {
    let case = cases()
        .into_iter()
        .find(|case| case.seed == 0 && case.size == 0)
        .unwrap();
    assert!(case.entries.iter().all(|entry| entry.max_count > 0));
    assert!(case.entries.len() < 9);
}

#[test]
fn village_piece_class_ids_are_the_original_registered_order() {
    let registered = [
        VillagePieceClass::Ahi,
        VillagePieceClass::Ahk,
        VillagePieceClass::Ahc,
        VillagePieceClass::Ahj,
        VillagePieceClass::Ahh,
        VillagePieceClass::Ahd,
        VillagePieceClass::Ahe,
        VillagePieceClass::Ahl,
        VillagePieceClass::Aho,
    ];
    let ids = registered.map(VillagePieceClass::java_class_id);
    assert_eq!(
        ids,
        [
            "ahi", "ahk", "ahc", "ahj", "ahh", "ahd", "ahe", "ahl", "aho"
        ]
    );
}

#[test]
fn overflowed_java_random_bounds_are_reported() {
    let mut random = JavaRandom::new(0);
    assert!(village_piece_weights(&mut random, i32::MAX).is_err());
}
