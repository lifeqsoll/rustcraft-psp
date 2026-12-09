use std::collections::BTreeMap;

use rustcraft_core::world::ChunkPos;
use rustcraft_core::worldgen::population::MapGeneratorSourceSeed;
use rustcraft_core::worldgen::village::village_start_candidate;
use rustcraft_core::worldgen::{BiomeSource, LegacyWorldType};

const JAVA_VILLAGE_CANDIDATES: &str = include_str!("fixtures/mc152-village-candidates-v1.tsv");

#[derive(Clone, Copy)]
struct JavaCase {
    world_seed: i64,
    source: ChunkPos,
    region: ChunkPos,
    candidate: ChunkPos,
    biome_allowed: bool,
    is_candidate: bool,
    source_rng_next_long: i64,
}

fn cases() -> Vec<JavaCase> {
    JAVA_VILLAGE_CANDIDATES
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            assert_eq!(fields.len(), 11, "fixture row: {line}");
            assert_eq!(fields[0], "CASE");
            JavaCase {
                world_seed: fields[1].parse().unwrap(),
                source: ChunkPos::new(fields[2].parse().unwrap(), fields[3].parse().unwrap()),
                region: ChunkPos::new(fields[4].parse().unwrap(), fields[5].parse().unwrap()),
                candidate: ChunkPos::new(fields[6].parse().unwrap(), fields[7].parse().unwrap()),
                biome_allowed: fields[8] == "1",
                is_candidate: fields[9] == "1",
                source_rng_next_long: fields[10].parse().unwrap(),
            }
        })
        .collect()
}

#[test]
fn village_spacing_candidates_and_biome_gate_match_the_original_152_server() {
    let cases = cases();
    assert_eq!(cases.len(), 16_641);
    let world_seed = cases[0].world_seed;
    assert!(cases.iter().all(|case| case.world_seed == world_seed));
    let source_seed = MapGeneratorSourceSeed::new(world_seed);
    let mut biomes = BiomeSource::new(world_seed, LegacyWorldType::Default);
    let mut biome_by_region = BTreeMap::new();

    for case in cases {
        let candidate =
            village_start_candidate(world_seed, case.source.x, case.source.z, case.biome_allowed);
        assert_eq!(candidate.region, case.region, "source {:?}", case.source);
        assert_eq!(candidate.chunk, case.candidate, "source {:?}", case.source);
        assert_eq!(
            candidate.is_start_chunk, case.is_candidate,
            "source {:?}",
            case.source
        );

        let biome_allowed = *biome_by_region
            .entry((case.region.x, case.region.z))
            .or_insert_with(|| {
                biomes
                    .is_village_biome_at_chunk(case.candidate)
                    .expect("single biome point query is valid")
            });
        assert_eq!(
            biome_allowed, case.biome_allowed,
            "region {:?}",
            case.region
        );

        let mut structure_random =
            source_seed.random_for_source_chunk(case.source.x, case.source.z);
        let _structure_feature_skip = structure_random.next_int();
        assert_eq!(
            structure_random.next_long(),
            case.source_rng_next_long,
            "source {:?}",
            case.source
        );
    }
}

#[test]
fn village_start_candidate_is_rejected_when_biome_is_not_allowed() {
    let result = village_start_candidate(1522013, 8, 3, false);
    assert_eq!(result.chunk, ChunkPos::new(8, 3));
    assert!(!result.is_start_chunk);
}
