use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    BlockQuery, ChunkError, ChunkLifecycle, ChunkStore, ChunkStoreConfig,
};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::{
    LEGACY_BASE_CHUNK_HEIGHT, LegacyOverworldGenerator, TerrainGenerationError,
};

const CHUNK_EDGE: usize = 16;
const BLOCK_COUNT: usize = CHUNK_EDGE * CHUNK_EDGE * LEGACY_BASE_CHUNK_HEIGHT;

#[test]
fn interpolated_base_block_ids_match_152_server_fixtures() {
    compare_block_fixture(include_str!("fixtures/mc152-base-blocks-v1.tsv"), false);
}

#[test]
fn biome_surface_replacement_matches_152_server_fixtures() {
    compare_block_fixture(include_str!("fixtures/mc152-surface-blocks-v1.tsv"), true);
}

#[test]
fn generated_java_carvers_load_into_an_unpublished_signed_chunk() {
    let fixture = include_str!("fixtures/mc152-carver-stage-v1.tsv");
    let case = fixture
        .lines()
        .filter(|line| line.starts_with("CASE\t"))
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .find(|fields| fields[1] == "-987654321" && fields[3] == "-4" && fields[4] == "-7")
        .expect("signed Java carver case exists");
    let seed = case[1].parse::<i64>().unwrap();
    let expected_combined_crc = u32::from_str_radix(case[8], 16).unwrap();
    let position = ChunkPos::new(-4, -7);
    let mut generator = LegacyOverworldGenerator::new(seed, LegacyWorldType::Default).unwrap();
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 8, 8 * 8192, 1)).unwrap();
    let handle = chunks.request_chunk(position).unwrap();

    generator
        .populate_chunk_store(&mut chunks, handle, position)
        .unwrap();

    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Loading));
    assert!(!chunks.is_dirty(handle).unwrap());
    assert_eq!(
        chunks.block(BlockPos::new(-64, 0, -112)),
        BlockQuery::Unloaded
    );
    let mut generated = Vec::with_capacity(BLOCK_COUNT);
    for local_x in 0..CHUNK_EDGE {
        for local_z in 0..CHUNK_EDGE {
            for y in 0..LEGACY_BASE_CHUNK_HEIGHT {
                let block_position =
                    BlockPos::new(-64 + local_x as i32, y as i32, -112 + local_z as i32);
                let BlockQuery::Loaded(state) = chunks
                    .resident_block(handle, block_position)
                    .expect("generated block is resident")
                else {
                    panic!("generated block was not loaded at {block_position:?}");
                };
                generated.push(state.raw() as u8);
            }
        }
    }
    assert_eq!(generated.len(), BLOCK_COUNT);
    assert_eq!(crc32(&generated), expected_combined_crc);
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    assert_eq!(
        chunks.block(BlockPos::new(-64, 0, -112)),
        BlockQuery::Loaded(BlockState::from_raw(7))
    );
    assert_eq!(
        chunks.block(BlockPos::new(-64, 128, -112)),
        BlockQuery::Loaded(BlockState::from_raw(0))
    );
    assert!(!chunks.is_dirty(handle).unwrap());
}

#[test]
fn bounded_generation_matches_java_fixtures_without_early_publication() {
    for (seed, position, expected_crc) in [
        (-987_654_321, ChunkPos::new(-4, -7), 0x7dfefd1a),
        (3, ChunkPos::new(-6, -2), 0xb97b11dc),
    ] {
        let mut results = [0_u32; 4];
        for (result, budget) in results.iter_mut().zip([1, 17, 64, 289]) {
            *result = generate_with_work_budget(seed, position, budget);
        }
        assert_eq!(results, [expected_crc; 4]);
    }
}

fn generate_with_work_budget(seed: i64, position: ChunkPos, budget: usize) -> u32 {
    let mut generator = LegacyOverworldGenerator::new(seed, LegacyWorldType::Default).unwrap();
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 8, 8 * 8192, 1)).unwrap();
    let handle = chunks.request_chunk(position).unwrap();
    let mut pending = generator.begin_chunk_generation(position).unwrap();
    assert_eq!(pending.processed_work_units(), 0);
    assert!(!generator.advance_chunk_generation(&mut pending, 0).unwrap());
    assert_eq!(pending.processed_work_units(), 0);

    assert_eq!(
        generator.publish_chunk_generation(&mut chunks, handle, &pending),
        Err(TerrainGenerationError::GenerationIncomplete)
    );
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Requested));

    assert!(
        !generator
            .advance_chunk_generation(&mut pending, budget)
            .unwrap()
    );
    assert_eq!(pending.processed_work_units(), budget);
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Requested));
    let origin = position.block_origin().unwrap();
    assert_eq!(
        chunks.block(BlockPos::new(origin.x, 0, origin.z)),
        BlockQuery::Unloaded
    );

    while !generator
        .advance_chunk_generation(&mut pending, budget)
        .unwrap()
    {}
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Requested));
    generator
        .publish_chunk_generation(&mut chunks, handle, &pending)
        .unwrap();

    let mut generated = Vec::with_capacity(BLOCK_COUNT);
    for local_x in 0..CHUNK_EDGE {
        for local_z in 0..CHUNK_EDGE {
            for y in 0..LEGACY_BASE_CHUNK_HEIGHT {
                let position = BlockPos::new(
                    origin.x + local_x as i32,
                    y as i32,
                    origin.z + local_z as i32,
                );
                let BlockQuery::Loaded(state) = chunks
                    .resident_block(handle, position)
                    .expect("generated block is resident")
                else {
                    panic!("generated block was not loaded at {position:?}");
                };
                generated.push(state.raw() as u8);
            }
        }
    }
    crc32(&generated)
}

#[test]
fn generated_chunk_fill_refuses_to_replace_user_edits() {
    let position = ChunkPos::new(-1, 0);
    let edited_position = BlockPos::new(-15, 5, 2);
    let edited_state = BlockState::from_raw(42);
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 8, 8 * 8192, 1)).unwrap();
    let handle = chunks.request_chunk(position).unwrap();
    chunks.set_block(edited_position, edited_state).unwrap();
    let mut generator = LegacyOverworldGenerator::new(-1, LegacyWorldType::Default).unwrap();

    assert_eq!(
        generator.populate_chunk_store(&mut chunks, handle, position),
        Err(TerrainGenerationError::Chunk(ChunkError::DirtyChunk))
    );
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Requested));
    assert_eq!(
        chunks.resident_block(handle, edited_position),
        Ok(BlockQuery::Loaded(edited_state))
    );
    assert!(chunks.is_dirty(handle).unwrap());
}

fn compare_block_fixture(fixture: &str, include_surface: bool) {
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
                    compare_case(case, include_surface);
                    cases += 1;
                }
                current = Some(Case::from_header(&fields));
            }
            "BASE_BLOCKS" | "SURFACE_BLOCKS" => {
                let case = current
                    .as_mut()
                    .expect("chunk header precedes its block row");
                assert_eq!(fields.len(), 2);
                case.block_ids = decode_runs(fields[1]);
            }
            other => panic!("unexpected base-terrain fixture row {other}"),
        }
    }
    if let Some(case) = current {
        compare_case(case, include_surface);
        cases += 1;
    }
    assert_eq!(cases, 6);
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

struct Case {
    seed: i64,
    world_type: LegacyWorldType,
    chunk_x: i32,
    chunk_z: i32,
    block_ids: Vec<u8>,
}

impl Case {
    fn from_header(fields: &[&str]) -> Self {
        assert_eq!(fields.len(), 6);
        assert_eq!(fields[5].parse::<usize>().unwrap(), BLOCK_COUNT);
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
            block_ids: Vec::new(),
        }
    }
}

fn compare_case(case: Case, include_surface: bool) {
    assert_eq!(case.block_ids.len(), BLOCK_COUNT);
    let mut generator = LegacyOverworldGenerator::new(case.seed, case.world_type).unwrap();
    let actual = if include_surface {
        generator.surface_block_ids_for_chunk(case.chunk_x, case.chunk_z)
    } else {
        generator.base_block_ids_for_chunk(case.chunk_x, case.chunk_z)
    }
    .unwrap();
    for (index, (actual, expected)) in actual.iter().zip(&case.block_ids).enumerate() {
        assert_eq!(
            actual,
            expected,
            "block ID at seed {}, chunk {},{}, local x={}, z={}, y={}",
            case.seed,
            case.chunk_x,
            case.chunk_z,
            index / (CHUNK_EDGE * LEGACY_BASE_CHUNK_HEIGHT),
            (index / LEGACY_BASE_CHUNK_HEIGHT) % CHUNK_EDGE,
            index % LEGACY_BASE_CHUNK_HEIGHT
        );
    }

    let repeat = if include_surface {
        generator.surface_block_ids_for_chunk(case.chunk_x, case.chunk_z)
    } else {
        generator.base_block_ids_for_chunk(case.chunk_x, case.chunk_z)
    }
    .unwrap();
    assert_eq!(
        repeat, actual,
        "generation changed on a repeated chunk request"
    );
}

fn decode_runs(encoded: &str) -> Vec<u8> {
    let mut output = Vec::with_capacity(BLOCK_COUNT);
    for run in encoded.split(',') {
        let (count, value) = run.split_once(':').expect("count:value RLE");
        let count = count.parse::<usize>().unwrap();
        let value = value.parse::<u8>().unwrap();
        assert!(count > 0);
        assert!(
            output
                .len()
                .checked_add(count)
                .is_some_and(|end| end <= BLOCK_COUNT)
        );
        output.resize(output.len() + count, value);
    }
    assert_eq!(output.len(), BLOCK_COUNT);
    output
}
