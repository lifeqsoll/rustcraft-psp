use rustcraft_core::worldgen::{
    population::{MapGeneratorSourceSeed, overworld_population_seed},
    structure::{MapGeneratorSourceWindow, MineshaftStartPredicate, MineshaftStartWindow},
};

const POPULATION_SEEDS: &str = include_str!("fixtures/mc152-population-seeds-v1.tsv");
const MAPGEN_SOURCE_SEEDS: &str = include_str!("fixtures/mc152-mapgen-source-seeds-v1.tsv");
const MINESHAFT_CANDIDATES: &str = include_str!("fixtures/mc152-mineshaft-candidates-v1.tsv");
const MINESHAFT_SOURCE_WINDOWS: &str =
    include_str!("fixtures/mc152-mineshaft-source-windows-v1.tsv");

#[test]
fn overworld_population_seed_matches_java_152_server_vectors() {
    let mut cases = 0;
    for line in POPULATION_SEEDS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 6, "fixture row: {line}");
        let world_seed = fields[0].parse().unwrap();
        let chunk_x = fields[1].parse().unwrap();
        let chunk_z = fields[2].parse().unwrap();
        let expected_multiplier_x = fields[3].parse().unwrap();
        let expected_multiplier_z = fields[4].parse().unwrap();
        let expected_seed = fields[5].parse().unwrap();

        let actual = overworld_population_seed(world_seed, chunk_x, chunk_z);
        assert_eq!(actual.multiplier_x, expected_multiplier_x, "{line}");
        assert_eq!(actual.multiplier_z, expected_multiplier_z, "{line}");
        assert_eq!(actual.seed, expected_seed, "{line}");
        cases += 1;
    }
    assert_eq!(cases, 14);
}

#[test]
fn map_generator_source_random_matches_java_152_vectors() {
    let mut cases = 0;
    for line in MAPGEN_SOURCE_SEEDS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 5, "fixture row: {line}");
        let world_seed = fields[0].parse().unwrap();
        let source_x = fields[1].parse().unwrap();
        let source_z = fields[2].parse().unwrap();
        let expected_seed: i64 = fields[3].parse().unwrap();
        let expected_first_int: i32 = fields[4].parse().unwrap();

        let source_seed = MapGeneratorSourceSeed::new(world_seed);
        assert_eq!(
            source_seed.for_source_chunk(source_x, source_z),
            expected_seed,
            "{line}"
        );
        assert_eq!(
            source_seed
                .random_for_source_chunk(source_x, source_z)
                .next_int(),
            expected_first_int,
            "{line}"
        );
        cases += 1;
    }
    assert_eq!(cases, 8);
}

#[test]
fn mineshaft_source_candidate_matches_java_152_server_vectors() {
    let predicate = MineshaftStartPredicate::default();
    let mut cases = 0;
    let mut candidates = 0;
    for line in MINESHAFT_CANDIDATES
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 6, "fixture row: {line}");
        let world_seed = fields[0].parse().unwrap();
        let source_x = fields[1].parse().unwrap();
        let source_z = fields[2].parse().unwrap();
        let expected_seed: i64 = fields[3].parse().unwrap();
        let expected_candidate = fields[4] == "1";
        let expected_next_long: i64 = fields[5].parse().unwrap();

        let source = MapGeneratorSourceSeed::new(world_seed);
        let actual_seed = source.for_source_chunk(source_x, source_z);
        assert_eq!(actual_seed, expected_seed, "{line}");
        let mut random = source.random_for_source_chunk(source_x, source_z);
        let _structure_feature_skip = random.next_int();
        let actual_candidate = predicate.is_feature_chunk(&mut random, source_x, source_z);
        assert_eq!(actual_candidate, expected_candidate, "{line}");
        assert_eq!(random.next_long(), expected_next_long, "{line}");
        assert_eq!(
            predicate.is_source_chunk(world_seed, source_x, source_z),
            expected_candidate,
            "source chunk: {line}"
        );
        candidates += usize::from(actual_candidate);
        cases += 1;
    }
    assert_eq!(cases, 660);
    assert!(candidates > 0, "fixture must cover successful candidates");
}

#[test]
fn map_generator_source_window_matches_the_original_x_major_scan() {
    for (target_x, target_z) in [(0, 0), (-12, 7), (90, -80)] {
        let positions: Vec<_> = MapGeneratorSourceWindow::new(target_x, target_z).collect();
        assert_eq!(positions.len(), 289);
        assert_eq!(positions[0], (target_x - 8, target_z - 8));
        assert_eq!(positions[16], (target_x - 8, target_z + 8));
        assert_eq!(positions[17], (target_x - 7, target_z - 8));
        assert_eq!(positions[288], (target_x + 8, target_z + 8));
    }

    assert_eq!(MineshaftStartWindow::new(0, 0, 0).count(), 0);
    assert_eq!(MineshaftStartWindow::new(0, -12, 7).count(), 0);
}

#[test]
fn mineshaft_start_window_candidates_match_java_152_server_vectors() {
    use std::collections::BTreeMap;

    let mut expected = BTreeMap::<(i64, i32, i32), Vec<(i32, i32, i64, i64)>>::new();
    for line in MINESHAFT_SOURCE_WINDOWS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 7, "fixture row: {line}");
        let key = (
            fields[0].parse().unwrap(),
            fields[1].parse().unwrap(),
            fields[2].parse().unwrap(),
        );
        expected.entry(key).or_default().push((
            fields[3].parse().unwrap(),
            fields[4].parse().unwrap(),
            fields[5].parse().unwrap(),
            fields[6].parse().unwrap(),
        ));
    }

    let candidate_count: usize = expected.values().map(Vec::len).sum();
    assert_eq!(expected.len(), 7);
    assert_eq!(candidate_count, 21);
    for ((world_seed, target_x, target_z), expected_candidates) in expected {
        let actual_candidates: Vec<_> = MineshaftStartWindow::new(world_seed, target_x, target_z)
            .map(|candidate| {
                let next_long = candidate.into_random().next_long();
                (
                    candidate.source_x,
                    candidate.source_z,
                    candidate.source_seed,
                    next_long,
                )
            })
            .collect();
        assert_eq!(actual_candidates, expected_candidates);
    }
}
