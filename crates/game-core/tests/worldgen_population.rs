use rustcraft_core::worldgen::{
    population::{MapGeneratorSourceSeed, overworld_population_seed},
    structure::MineshaftStartPredicate,
};

const POPULATION_SEEDS: &str = include_str!("fixtures/mc152-population-seeds-v1.tsv");
const MAPGEN_SOURCE_SEEDS: &str = include_str!("fixtures/mc152-mapgen-source-seeds-v1.tsv");
const MINESHAFT_CANDIDATES: &str = include_str!("fixtures/mc152-mineshaft-candidates-v1.tsv");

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
