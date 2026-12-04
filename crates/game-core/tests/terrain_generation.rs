use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::{LegacyOverworldGenerator, biome_terrain_properties};

#[test]
fn terrain_density_and_biome_weights_match_152_fixtures() {
    let fixture = include_str!("fixtures/mc152-terrain-density-v1.tsv");
    let mut current: Option<Case> = None;
    let mut cases = 0;

    for line in fixture
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CHUNK" => {
                if let Some(case) = current.take() {
                    compare_case(case);
                    cases += 1;
                }
                current = Some(Case::from_header(&fields));
            }
            "BIOMES" => current.as_mut().unwrap().biome_ids = parse_u8_values(&fields[2..]),
            "WEIGHTS" => current.as_mut().unwrap().weights = parse_f32_bits(&fields[2..]),
            "DENSITY" => current.as_mut().unwrap().density = parse_f64_bits(&fields[2..]),
            other => panic!("unexpected terrain fixture row {other}"),
        }
    }
    if let Some(case) = current {
        compare_case(case);
        cases += 1;
    }
    assert_eq!(cases, 6);
}

#[test]
fn biome_terrain_parameters_match_all_152_registry_entries() {
    let fixture = include_str!("fixtures/mc152-biome-properties-v1.tsv");
    let mut count = 0;
    for line in fixture
        .lines()
        .filter(|line| line.starts_with("BIOMEDEF\t"))
    {
        let fields: Vec<_> = line.split('\t').collect();
        let id = fields[1].parse::<u8>().unwrap();
        let (base_height, height_variation) = biome_terrain_properties(id).unwrap();
        let surface = rustcraft_core::worldgen::terrain::biome_surface_properties(id).unwrap();
        assert_eq!(
            base_height.to_bits(),
            u32::from_str_radix(fields[2], 16).unwrap(),
            "biome {id}"
        );
        assert_eq!(
            height_variation.to_bits(),
            u32::from_str_radix(fields[3], 16).unwrap(),
            "biome {id}"
        );
        assert_eq!(
            surface.top_block_id,
            fields[4].parse::<u8>().unwrap(),
            "biome {id}"
        );
        assert_eq!(
            surface.filler_block_id,
            fields[5].parse::<u8>().unwrap(),
            "biome {id}"
        );
        assert_eq!(
            surface.temperature.to_bits(),
            u32::from_str_radix(fields[6], 16).unwrap(),
            "biome {id}"
        );
        count += 1;
    }
    assert_eq!(count, 23);
}

struct Case {
    seed: i64,
    world_type: LegacyWorldType,
    chunk_x: i32,
    chunk_z: i32,
    biome_ids: Vec<u8>,
    weights: Vec<u32>,
    density: Vec<u64>,
}

impl Case {
    fn from_header(fields: &[&str]) -> Self {
        assert_eq!(fields.len(), 9);
        Self {
            seed: fields[1].parse().unwrap(),
            world_type: match fields[2] {
                "default" => LegacyWorldType::Default,
                "large_biomes" => LegacyWorldType::LargeBiomes,
                "default_1_1" => LegacyWorldType::Default1_1,
                other => panic!("unknown fixture world type {other}"),
            },
            chunk_x: fields[3].parse().unwrap(),
            chunk_z: fields[4].parse().unwrap(),
            biome_ids: Vec::new(),
            weights: Vec::new(),
            density: Vec::new(),
        }
    }
}

fn compare_case(case: Case) {
    assert_eq!(case.biome_ids.len(), 100);
    assert_eq!(case.weights.len(), 25);
    assert_eq!(case.density.len(), 425);
    let mut generator = LegacyOverworldGenerator::new(case.seed, case.world_type).unwrap();
    let actual = generator
        .density_map_for_chunk(case.chunk_x, case.chunk_z)
        .unwrap();
    assert_eq!(
        actual.biome_ids, case.biome_ids,
        "biome IDs at seed {}, chunk {},{}",
        case.seed, case.chunk_x, case.chunk_z
    );
    assert_eq!(
        actual
            .biome_weights
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>(),
        case.weights,
        "biome weights at seed {}, chunk {},{}",
        case.seed,
        case.chunk_x,
        case.chunk_z
    );
    for (index, (actual, expected)) in actual.density.iter().zip(&case.density).enumerate() {
        assert_eq!(
            actual.to_bits(),
            *expected,
            "density at seed {}, chunk {},{}, lattice x={}, z={}, y={} (sample {})",
            case.seed,
            case.chunk_x,
            case.chunk_z,
            index / (5 * 17),
            (index / 17) % 5,
            index % 17,
            index
        );
    }
}

fn parse_u8_values(fields: &[&str]) -> Vec<u8> {
    fields.iter().map(|value| value.parse().unwrap()).collect()
}

fn parse_f32_bits(fields: &[&str]) -> Vec<u32> {
    fields
        .iter()
        .map(|value| u32::from_str_radix(value, 16).unwrap())
        .collect()
}

fn parse_f64_bits(fields: &[&str]) -> Vec<u64> {
    fields
        .iter()
        .map(|value| u64::from_str_radix(value, 16).unwrap())
        .collect()
}
