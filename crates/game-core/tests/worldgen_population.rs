use rustcraft_core::worldgen::population::overworld_population_seed;

const POPULATION_SEEDS: &str = include_str!("fixtures/mc152-population-seeds-v1.tsv");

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
