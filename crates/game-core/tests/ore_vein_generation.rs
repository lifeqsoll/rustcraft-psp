use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::carver::LegacyOverworldCarver;
use rustcraft_core::worldgen::ore::{
    OreBlockAccess, OreBlockWrite, OreVeinError, generate_ore_vein, generate_standard_ore_stage,
};

const JAVA_ORE_VEINS: &str = include_str!("fixtures/mc152-ore-vein-v1.tsv");
const JAVA_ORE_STAGES: &str = include_str!("fixtures/mc152-ore-stage-v1.tsv");

struct FlatStoneWorld;

impl OreBlockAccess for FlatStoneWorld {
    fn block_id_at(&self, position: BlockPos) -> Option<u8> {
        Some(if (0..128).contains(&position.y) { 1 } else { 0 })
    }
}

struct MissingWorld;

impl OreBlockAccess for MissingWorld {
    fn block_id_at(&self, _position: BlockPos) -> Option<u8> {
        None
    }
}

struct VeinCase {
    block_id: u8,
    size: u8,
    seed: i64,
    origin: BlockPos,
    placed: bool,
    next_random_int: i32,
    expected: Vec<(i32, i32, i32, u8, u8)>,
}

struct OreStageCase {
    seed: i64,
    chunk_x: i32,
    chunk_z: i32,
    next_random_int: i32,
    expected: Vec<(i32, i32, i32, u8, u8)>,
}

#[test]
fn ore_vein_geometry_matches_java_152_feature_fixtures() {
    let cases = parse_fixture(JAVA_ORE_VEINS);
    assert_eq!(cases.len(), 12);
    let math = LegacyOverworldCarver::new().unwrap();

    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let generated = generate_ore_vein(
            &math,
            case.block_id,
            case.size,
            1,
            &mut random,
            case.origin,
            &FlatStoneWorld,
        )
        .expect("the controlled source world is fully available");
        assert_eq!(generated.placed, case.placed);
        assert_eq!(normalized(generated.writes), case.expected);
        assert_eq!(random.next_int(), case.next_random_int);
    }
}

#[test]
fn ore_veins_reject_missing_chunks_instead_of_treating_them_as_air() {
    let math = LegacyOverworldCarver::new().unwrap();
    let mut random = JavaRandom::new(1);
    assert_eq!(
        generate_ore_vein(
            &math,
            16,
            16,
            1,
            &mut random,
            BlockPos::new(7, 64, 7),
            &MissingWorld,
        )
        .unwrap_err(),
        OreVeinError::UnavailableBlock
    );
}

#[test]
fn complete_biome_ore_vein_stage_matches_java_152_blocks_and_rng_order() {
    let cases = parse_ore_stage_fixture(JAVA_ORE_STAGES);
    assert_eq!(cases.len(), 4);
    let math = LegacyOverworldCarver::new().unwrap();

    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let generated = generate_standard_ore_stage(
            &math,
            &mut random,
            case.chunk_x,
            case.chunk_z,
            &FlatStoneWorld,
        )
        .expect("controlled source world is fully available");
        assert_eq!(generated.attempted_veins, 82);
        assert_eq!(normalized(generated.writes), case.expected);
        assert_eq!(random.next_int(), case.next_random_int);
    }
}

fn parse_fixture(contents: &str) -> Vec<VeinCase> {
    let mut cases = Vec::new();
    let mut current: Option<VeinCase> = None;
    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "VEIN" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                current = Some(VeinCase {
                    block_id: fields[1].parse().unwrap(),
                    size: fields[2].parse().unwrap(),
                    seed: fields[3].parse().unwrap(),
                    origin: BlockPos::new(
                        fields[4].parse().unwrap(),
                        fields[5].parse().unwrap(),
                        fields[6].parse().unwrap(),
                    ),
                    placed: fields[7].parse().unwrap(),
                    next_random_int: fields[9].parse().unwrap(),
                    expected: Vec::with_capacity(fields[8].parse().unwrap()),
                });
            }
            "BLOCK" => {
                current
                    .as_mut()
                    .expect("VEIN row precedes blocks")
                    .expected
                    .push((
                        fields[1].parse().unwrap(),
                        fields[2].parse().unwrap(),
                        fields[3].parse().unwrap(),
                        fields[4].parse().unwrap(),
                        fields[5].parse().unwrap(),
                    ));
            }
            "END" => cases.push(current.take().expect("VEIN row precedes END")),
            other => panic!("unexpected fixture row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    cases
}

fn normalized(writes: Vec<OreBlockWrite>) -> Vec<(i32, i32, i32, u8, u8)> {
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

fn parse_ore_stage_fixture(contents: &str) -> Vec<OreStageCase> {
    let mut cases = Vec::new();
    let mut current: Option<OreStageCase> = None;
    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "ORE_STAGE" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                current = Some(OreStageCase {
                    seed: fields[1].parse().unwrap(),
                    chunk_x: fields[2].parse().unwrap(),
                    chunk_z: fields[3].parse().unwrap(),
                    next_random_int: fields[5].parse().unwrap(),
                    expected: Vec::with_capacity(fields[4].parse().unwrap()),
                });
            }
            "BLOCK" => current
                .as_mut()
                .expect("ORE_STAGE row precedes blocks")
                .expected
                .push((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                    fields[5].parse().unwrap(),
                )),
            "END" => cases.push(current.take().expect("ORE_STAGE row precedes END")),
            other => panic!("unexpected fixture row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    cases
}

#[test]
fn resident_ore_transaction_matches_all_java_stage_fixtures() {
    use rustcraft_core::{
        blocks::BlockState,
        chunks::{BlockQuery, ChunkLifecycle, ChunkStore, ChunkStoreConfig},
        world::ChunkPos,
        worldgen::population::PopulationBatch,
    };
    let math = LegacyOverworldCarver::new().unwrap();
    let cases = parse_ore_stage_fixture(JAVA_ORE_STAGES);
    assert_eq!(cases.len(), 4);
    for case in cases {
        let mut chunks = ChunkStore::new(ChunkStoreConfig::new(4, 32, 32 * 8192, 1)).unwrap();
        for z in case.chunk_z..=case.chunk_z + 1 {
            for x in case.chunk_x..=case.chunk_x + 1 {
                let h = chunks.request_chunk(ChunkPos::new(x, z)).unwrap();
                chunks.begin_chunk_load(h).unwrap();
                for y in 0..128 {
                    for dz in 0..16 {
                        for dx in 0..16 {
                            chunks
                                .load_block(
                                    h,
                                    BlockPos::new(x * 16 + dx, y, z * 16 + dz),
                                    BlockState::from_raw(1),
                                )
                                .unwrap();
                        }
                    }
                }
                for phase in [
                    ChunkLifecycle::Lighting,
                    ChunkLifecycle::MeshPending,
                    ChunkLifecycle::Ready,
                ] {
                    chunks.advance_lifecycle(h, phase).unwrap();
                }
            }
        }
        let target = ChunkPos::new(case.chunk_x, case.chunk_z);
        let mut job = PopulationBatch::begin(&chunks, target)
            .unwrap()
            .unwrap()
            .begin_ores(JavaRandom::new(case.seed));
        assert!(!job.advance(&chunks, &math, 0).unwrap());
        assert_eq!(job.attempted(), 0);
        let mut n = 0;
        for budget in [1, 19, 1, 9, 1, 19, 1, 19, 2, 8, 1, 1] {
            n += budget;
            assert_eq!(job.advance(&chunks, &math, budget).unwrap(), n == 82);
            assert_eq!(job.attempted(), n);
        }
        assert!(job.advance(&chunks, &math, usize::MAX).unwrap());
        let (sliced, mut after) = job.finish().unwrap();
        assert_eq!(after.next_int(), case.next_random_int);
        let mut batch = PopulationBatch::begin(&chunks, target).unwrap().unwrap();
        let mut random = JavaRandom::new(case.seed);
        assert_eq!(batch.stage_ores(&chunks, &math, &mut random).unwrap(), 82);
        assert_eq!(random.next_int(), case.next_random_int);
        assert_eq!(sliced.pending_writes(), batch.pending_writes());
        assert_eq!(sliced.commit(&mut chunks).unwrap(), case.expected.len());
        for (x, y, z, id, metadata) in case.expected {
            let BlockQuery::Loaded(state) = chunks.block(BlockPos::new(x, y, z)) else {
                panic!()
            };
            assert_eq!(
                (state.legacy_id().raw(), state.metadata()),
                (u16::from(id), metadata)
            );
        }
    }
}
