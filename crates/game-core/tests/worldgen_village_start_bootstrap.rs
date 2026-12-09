use rustcraft_core::worldgen::village::{
    VillagePieceClass, VillageStartBootstrap, village_start_bootstrap,
};

const JAVA_BOOTSTRAP: &str = include_str!("fixtures/mc152-village-start-bootstrap-v1.tsv");

struct ExpectedWeight {
    index: usize,
    class_id: String,
    weight: i32,
    placed: i32,
    maximum: i32,
}

fn bootstrap_case() -> (Vec<String>, Vec<ExpectedWeight>) {
    let mut case = Vec::new();
    let mut weights = Vec::new();
    for line in JAVA_BOOTSTRAP.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => case = fields.iter().map(|field| (*field).to_owned()).collect(),
            "WEIGHT" => {
                assert_eq!(fields.len(), 6, "fixture row: {line}");
                weights.push(ExpectedWeight {
                    index: fields[1].parse().unwrap(),
                    class_id: fields[2].to_owned(),
                    weight: fields[3].parse().unwrap(),
                    placed: fields[4].parse().unwrap(),
                    maximum: fields[5].parse().unwrap(),
                });
            }
            other => panic!("unexpected fixture row kind {other}"),
        }
    }
    (case, weights)
}

#[test]
fn village_start_bootstrap_matches_original_seed_weights_and_root_direction() {
    let (case, expected_weights) = bootstrap_case();
    assert_eq!(case.len(), 10);
    assert_eq!(case[0], "CASE");
    let world_seed = case[1].parse().unwrap();
    let source_x = case[2].parse().unwrap();
    let source_z = case[3].parse().unwrap();
    let size = case[4].parse().unwrap();
    let expected_source_seed: i64 = case[5].parse().unwrap();
    let expected_skip: i32 = case[6].parse().unwrap();
    let expected_direction: i32 = case[7].parse().unwrap();
    let expected_total: i32 = case[8].parse().unwrap();
    let expected_next_long: i64 = case[9].parse().unwrap();

    let actual: VillageStartBootstrap =
        village_start_bootstrap(world_seed, source_x, source_z, size)
            .expect("original start RNG bounds are valid");
    assert_eq!(actual.source_seed, expected_source_seed);
    assert_eq!(actual.source_skip, expected_skip);
    assert_eq!(actual.root_direction, expected_direction);
    assert_eq!(actual.piece_weights.len(), expected_weights.len());
    assert_eq!(
        actual
            .piece_weights
            .iter()
            .map(|weight| weight.weight)
            .sum::<i32>(),
        expected_total
    );
    for (actual, expected) in actual.piece_weights.iter().zip(expected_weights) {
        assert_eq!(actual.piece.java_class_id(), expected.class_id);
        assert_eq!(
            actual.weight, expected.weight,
            "weight index {}",
            expected.index
        );
        assert_eq!(
            actual.placed_count, expected.placed,
            "weight index {}",
            expected.index
        );
        assert_eq!(
            actual.max_count, expected.maximum,
            "weight index {}",
            expected.index
        );
        assert_eq!(
            actual.piece,
            match expected.class_id.as_str() {
                "ahi" => VillagePieceClass::Ahi,
                "ahc" => VillagePieceClass::Ahc,
                "ahj" => VillagePieceClass::Ahj,
                "ahd" => VillagePieceClass::Ahd,
                "ahe" => VillagePieceClass::Ahe,
                "ahl" => VillagePieceClass::Ahl,
                other => panic!("unexpected class {other}"),
            },
            "weight index {}",
            expected.index
        );
    }
    let mut following = actual.random;
    assert_eq!(following.next_long(), expected_next_long);
}
