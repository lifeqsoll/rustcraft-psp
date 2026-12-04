use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;
use rustcraft_core::worldgen::{BiomeQuery, BiomeSource, LegacyWorldType};

#[test]
fn generated_chunk_biome_bytes_match_152_block_biome_fixture() {
    let row = include_str!("fixtures/mc152-biome-layers-v1.tsv")
        .lines()
        .find(|line| line.starts_with("default-negative-blocks-voronoi|"))
        .expect("the pinned server fixture includes a block-resolution chunk");
    let fields: Vec<_> = row.split('|').collect();
    assert_eq!(fields[3], "1");
    assert_eq!(fields[6..8], ["16", "16"]);
    let seed = fields[1].parse::<i64>().unwrap();
    let world_type = match fields[2] {
        "default" => LegacyWorldType::Default,
        "largeBiomes" => LegacyWorldType::LargeBiomes,
        "default_1_1" => LegacyWorldType::Default1_1,
        other => panic!("unknown world type {other}"),
    };
    let chunk_x = fields[4].parse::<i32>().unwrap().div_euclid(16);
    let chunk_z = fields[5].parse::<i32>().unwrap().div_euclid(16);
    let expected: Vec<u8> = fields[8]
        .split(',')
        .map(|value| value.parse().unwrap())
        .collect();
    let mut generator = LegacyOverworldGenerator::new(seed, world_type).unwrap();

    assert_eq!(
        generator.biome_ids_for_chunk(chunk_x, chunk_z).unwrap(),
        expected
    );
}

#[test]
fn biome_layer_outputs_match_152_reference_fixtures() {
    let fixture_text = include_str!("fixtures/mc152-biome-layers-v1.tsv");
    let mut cases = 0;

    for line in fixture_text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('|').collect();
        assert_eq!(fields.len(), 9, "fixture row {}", cases + 1);
        let seed = fields[1].parse::<i64>().unwrap();
        let world_type = match fields[2] {
            "default" => LegacyWorldType::Default,
            "largeBiomes" => LegacyWorldType::LargeBiomes,
            "default_1_1" => LegacyWorldType::Default1_1,
            other => panic!("unknown world type {other}"),
        };
        let query = match fields[3].parse::<u8>().unwrap() {
            0 => BiomeQuery::Noise,
            1 => BiomeQuery::Block,
            other => panic!("unknown biome layer root {other}"),
        };
        let x = fields[4].parse::<i32>().unwrap();
        let z = fields[5].parse::<i32>().unwrap();
        let width = fields[6].parse::<usize>().unwrap();
        let height = fields[7].parse::<usize>().unwrap();
        let expected: Vec<u8> = fields[8]
            .split(',')
            .map(|value| value.parse::<u8>().unwrap())
            .collect();
        assert_eq!(expected.len(), width * height, "fixture {}", fields[0]);

        let mut source = BiomeSource::new(seed, world_type);
        let actual = source.biome_ids(query, x, z, width, height).unwrap();
        assert_eq!(actual, expected, "vanilla biome mismatch in {}", fields[0]);
        cases += 1;
    }

    assert_eq!(cases, 9, "reference fixture coverage changed");
}

#[test]
fn biome_queries_reject_empty_and_unbounded_areas() {
    let mut source = BiomeSource::new(1, LegacyWorldType::Default);
    assert_eq!(
        source.biome_ids(BiomeQuery::Noise, 0, 0, 0, 1),
        Err(rustcraft_core::worldgen::BiomeGenerationError::EmptyArea)
    );
    assert_eq!(
        source.biome_ids(BiomeQuery::Block, 0, 0, usize::MAX, 2),
        Err(rustcraft_core::worldgen::BiomeGenerationError::AreaTooLarge)
    );
}
