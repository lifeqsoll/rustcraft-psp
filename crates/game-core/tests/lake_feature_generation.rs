use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::lake::{
    LakeBlock, LakeBlockAccess, LakeFeatureError, generate_lake_feature,
    generate_standard_lake_stage,
};
use rustcraft_core::worldgen::population::overworld_population_seed;
use std::collections::BTreeMap;

const JAVA_LAKES: &str = include_str!("fixtures/mc152-lake-feature-v1.tsv");
const JAVA_LAKE_STAGES: &str = include_str!("fixtures/mc152-lake-stage-v1.tsv");

struct FlatStoneWorld;

impl LakeBlockAccess for FlatStoneWorld {
    fn block_at(&self, position: BlockPos) -> Option<LakeBlock> {
        let block_id = if (0..128).contains(&position.y) { 1 } else { 0 };
        Some(LakeBlock {
            block_id,
            is_liquid: false,
            is_solid: block_id == 1,
            blocks_movement: block_id == 1,
        })
    }

    fn biome_top_block_at(&self, _x: i32, _z: i32) -> Option<u8> {
        Some(2)
    }

    fn skylight_at(&self, _position: BlockPos) -> Option<u8> {
        Some(15)
    }

    fn can_freeze_at(&self, _position: BlockPos) -> Option<bool> {
        Some(false)
    }
}

struct PlainsSurfaceWorld;

impl LakeBlockAccess for PlainsSurfaceWorld {
    fn block_at(&self, position: BlockPos) -> Option<LakeBlock> {
        let block_id = if position.y < 0 {
            0
        } else if position.y < 61 {
            1
        } else if position.y < 64 {
            3
        } else if position.y == 64 {
            2
        } else {
            0
        };
        Some(LakeBlock {
            block_id,
            is_liquid: false,
            is_solid: matches!(block_id, 1..=3),
            blocks_movement: matches!(block_id, 1..=3),
        })
    }

    fn biome_top_block_at(&self, _x: i32, _z: i32) -> Option<u8> {
        Some(2)
    }

    fn skylight_at(&self, _position: BlockPos) -> Option<u8> {
        Some(15)
    }

    fn can_freeze_at(&self, _position: BlockPos) -> Option<bool> {
        Some(false)
    }
}

struct WaterObstacleWorld;

impl LakeBlockAccess for WaterObstacleWorld {
    fn block_at(&self, position: BlockPos) -> Option<LakeBlock> {
        if position == BlockPos::new(1, 72, 5) {
            Some(LakeBlock {
                block_id: 9,
                is_liquid: true,
                is_solid: false,
                blocks_movement: false,
            })
        } else {
            FlatStoneWorld.block_at(position)
        }
    }

    fn biome_top_block_at(&self, x: i32, z: i32) -> Option<u8> {
        FlatStoneWorld.biome_top_block_at(x, z)
    }

    fn skylight_at(&self, position: BlockPos) -> Option<u8> {
        FlatStoneWorld.skylight_at(position)
    }

    fn can_freeze_at(&self, position: BlockPos) -> Option<bool> {
        FlatStoneWorld.can_freeze_at(position)
    }
}

struct MissingWorld;

impl LakeBlockAccess for MissingWorld {
    fn block_at(&self, _position: BlockPos) -> Option<LakeBlock> {
        None
    }

    fn biome_top_block_at(&self, _x: i32, _z: i32) -> Option<u8> {
        None
    }

    fn skylight_at(&self, _position: BlockPos) -> Option<u8> {
        None
    }

    fn can_freeze_at(&self, _position: BlockPos) -> Option<bool> {
        None
    }
}

struct LakeCase {
    block_id: u8,
    seed: i64,
    origin: BlockPos,
    profile: u8,
    placed: bool,
    next_random_int: i32,
    expected: Vec<(i32, i32, i32, u8, u8)>,
}

#[test]
fn lake_geometry_matches_java_152_feature_fixtures() {
    let cases = parse_fixture(JAVA_LAKES);
    assert_eq!(cases.len(), 11);

    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let generated = if case.profile == 2 {
            generate_lake_feature(case.block_id, &mut random, case.origin, &WaterObstacleWorld)
        } else if case.profile == 0 {
            generate_lake_feature(case.block_id, &mut random, case.origin, &FlatStoneWorld)
        } else {
            generate_lake_feature(case.block_id, &mut random, case.origin, &PlainsSurfaceWorld)
        }
        .expect("controlled lake source world is fully available");
        let next_random_int = random.next_int();
        assert_eq!(generated.placed, case.placed, "lake seed {}", case.seed);
        let actual = normalized(generated.writes);
        if actual != case.expected {
            let missing: Vec<_> = case
                .expected
                .iter()
                .filter(|write| !actual.contains(write))
                .take(12)
                .collect();
            let extra: Vec<_> = actual
                .iter()
                .filter(|write| !case.expected.contains(write))
                .take(12)
                .collect();
            panic!(
                "lake block {} seed {} at {:?}: expected {} writes, got {}; next RNG expected {}, got {}; missing={missing:?}; extra={extra:?}",
                case.block_id,
                case.seed,
                case.origin,
                case.expected.len(),
                actual.len(),
                case.next_random_int,
                next_random_int
            );
        }
        assert_eq!(next_random_int, case.next_random_int);
    }
}

#[test]
fn lake_feature_rejects_unavailable_neighbor_data() {
    let mut random = JavaRandom::new(1);
    assert_eq!(
        generate_lake_feature(9, &mut random, BlockPos::new(8, 72, 8), &MissingWorld).unwrap_err(),
        LakeFeatureError::UnavailableWorldData
    );
}

#[test]
fn outer_population_lake_attempts_match_java_152_shared_rng_traces() {
    let cases = parse_stage_fixture(JAVA_LAKE_STAGES);
    assert_eq!(cases.len(), 20);

    for case in cases {
        let seed = overworld_population_seed(case.world_seed, case.chunk_x, case.chunk_z);
        assert_eq!(seed.seed, case.population_seed);
        let mut random = seed.random();
        let generated = generate_standard_lake_stage(
            &mut random,
            case.chunk_x,
            case.chunk_z,
            case.village_generated,
            &FlatStoneWorld,
        )
        .expect("all feature blocks and biome data are available");
        assert_eq!(generated.water_attempted, case.water_attempted);
        assert_eq!(generated.water_placed, case.water_placed);
        assert_eq!(generated.lava_attempted, case.lava_attempted);
        assert_eq!(generated.lava_placed, case.lava_placed);
        assert_eq!(normalized_final(generated.writes), case.expected);
        assert_eq!(random.next_int(), case.next_random_int);
    }
}

fn parse_fixture(contents: &str) -> Vec<LakeCase> {
    let mut cases = Vec::new();
    let mut current: Option<LakeCase> = None;
    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "LAKE" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                current = Some(LakeCase {
                    block_id: fields[1].parse().unwrap(),
                    seed: fields[2].parse().unwrap(),
                    origin: BlockPos::new(
                        fields[3].parse().unwrap(),
                        fields[4].parse().unwrap(),
                        fields[5].parse().unwrap(),
                    ),
                    profile: fields[9].parse().unwrap(),
                    placed: fields[6].parse().unwrap(),
                    next_random_int: fields[8].parse().unwrap(),
                    expected: Vec::with_capacity(fields[7].parse().unwrap()),
                });
            }
            "BLOCK" => current
                .as_mut()
                .expect("LAKE row precedes blocks")
                .expected
                .push((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                    fields[5].parse().unwrap(),
                )),
            "END" => cases.push(current.take().expect("LAKE row precedes END")),
            other => panic!("unexpected fixture row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    cases
}

fn normalized(
    writes: Vec<rustcraft_core::worldgen::lake::LakeBlockWrite>,
) -> Vec<(i32, i32, i32, u8, u8)> {
    let mut actual: Vec<_> = writes
        .into_iter()
        .map(|write| {
            (
                write.position.x,
                write.position.y,
                write.position.z,
                write.block_id,
                write.metadata,
            )
        })
        .collect();
    actual.sort_unstable();
    actual
}

struct LakeStageCase {
    world_seed: i64,
    chunk_x: i32,
    chunk_z: i32,
    village_generated: bool,
    population_seed: i64,
    water_attempted: bool,
    water_placed: bool,
    lava_attempted: bool,
    lava_placed: bool,
    next_random_int: i32,
    expected: Vec<(i32, i32, i32, u8, u8)>,
}

fn parse_stage_fixture(contents: &str) -> Vec<LakeStageCase> {
    let mut cases = Vec::new();
    let mut current: Option<LakeStageCase> = None;
    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "LAKE_STAGE" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                current = Some(LakeStageCase {
                    world_seed: fields[1].parse().unwrap(),
                    chunk_x: fields[2].parse().unwrap(),
                    chunk_z: fields[3].parse().unwrap(),
                    village_generated: fields[4].parse().unwrap(),
                    population_seed: fields[5].parse().unwrap(),
                    water_attempted: fields[6].parse().unwrap(),
                    water_placed: fields[7].parse().unwrap(),
                    lava_attempted: fields[8].parse().unwrap(),
                    lava_placed: fields[9].parse().unwrap(),
                    next_random_int: fields[11].parse().unwrap(),
                    expected: Vec::with_capacity(fields[10].parse().unwrap()),
                });
            }
            "BLOCK" => current
                .as_mut()
                .expect("LAKE_STAGE row precedes blocks")
                .expected
                .push((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                    fields[5].parse().unwrap(),
                )),
            "END" => cases.push(current.take().expect("LAKE_STAGE row precedes END")),
            other => panic!("unexpected fixture row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    cases
}

fn normalized_final(
    writes: Vec<rustcraft_core::worldgen::lake::LakeBlockWrite>,
) -> Vec<(i32, i32, i32, u8, u8)> {
    let mut final_blocks = BTreeMap::new();
    for write in writes {
        final_blocks.insert(
            (write.position.x, write.position.y, write.position.z),
            (write.block_id, write.metadata),
        );
    }
    final_blocks
        .into_iter()
        .map(|((x, y, z), (block_id, metadata))| (x, y, z, block_id, metadata))
        .collect()
}
