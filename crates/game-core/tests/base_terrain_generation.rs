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
fn generated_server_blocks_load_into_an_unpublished_signed_chunk() {
    let fixture = include_str!("fixtures/mc152-surface-blocks-v1.tsv");
    let case = find_case(fixture, -1, -1, 0);
    let position = ChunkPos::new(case.chunk_x, case.chunk_z);
    let mut generator = LegacyOverworldGenerator::new(case.seed, case.world_type).unwrap();
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 8, 8 * 8192, 1)).unwrap();
    let handle = chunks.request_chunk(position).unwrap();

    generator
        .populate_chunk_store(&mut chunks, handle, position)
        .unwrap();

    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Loading));
    assert!(!chunks.is_dirty(handle).unwrap());
    assert_eq!(chunks.block(BlockPos::new(-16, 0, 0)), BlockQuery::Unloaded);
    for local_x in 0..CHUNK_EDGE {
        for local_z in 0..CHUNK_EDGE {
            for y in 0..LEGACY_BASE_CHUNK_HEIGHT {
                let index = (local_x * CHUNK_EDGE + local_z) * LEGACY_BASE_CHUNK_HEIGHT + y;
                let position = BlockPos::new(-16 + local_x as i32, y as i32, local_z as i32);
                assert_eq!(
                    chunks.resident_block(handle, position),
                    Ok(BlockQuery::Loaded(BlockState::from_raw(u16::from(
                        case.block_ids[index],
                    )))),
                    "generated block mismatch at {position:?}"
                );
            }
        }
    }
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    assert_eq!(
        chunks.block(BlockPos::new(-16, 0, 0)),
        BlockQuery::Loaded(BlockState::from_raw(7))
    );
    assert_eq!(
        chunks.block(BlockPos::new(-16, 128, 0)),
        BlockQuery::Loaded(BlockState::from_raw(0))
    );
    assert!(!chunks.is_dirty(handle).unwrap());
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

fn find_case(fixture: &str, seed: i64, chunk_x: i32, chunk_z: i32) -> Case {
    let mut current = None;
    for line in fixture
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CHUNK" => {
                current = Some(Case::from_header(&fields));
            }
            "SURFACE_BLOCKS" => {
                let mut case = current.take().expect("chunk header precedes block row");
                case.block_ids = decode_runs(fields[1]);
                if case.seed == seed && case.chunk_x == chunk_x && case.chunk_z == chunk_z {
                    return case;
                }
            }
            other => panic!("unexpected surface fixture row {other}"),
        }
    }
    panic!("surface fixture lacks seed {seed}, chunk {chunk_x},{chunk_z}");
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
