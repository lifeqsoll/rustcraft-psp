use rustcraft_core::{
    blocks::BlockState,
    chunks::{BlockQuery, ChunkStore, ChunkStoreConfig},
    java_compat::JavaRandom,
    world::{BlockPos, ChunkPos},
    worldgen::{
        mineshaft_piece::plan_mineshaft_start_chunk_writes,
        structure::{MineshaftBoundingBox, MineshaftStartPredicate, MineshaftStartTopology},
    },
};

const FIXTURE: &str = include_str!("fixtures/mc152-mineshaft-feature-place-v1.tsv");

#[test]
fn start_feature_place_matches_java_target_clip_and_shared_population_rng() {
    let mut case = None;
    let mut expected_openings = Vec::new();
    let mut expected_blocks = Vec::new();
    for line in FIXTURE
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                case = Some((
                    fields[1].parse::<i64>().unwrap(),
                    fields[2].parse::<i32>().unwrap(),
                    fields[3].parse::<i32>().unwrap(),
                    fields[4].parse::<i32>().unwrap(),
                    fields[5].parse::<i32>().unwrap(),
                    fields[6].parse::<i64>().unwrap(),
                    fields[7].parse::<bool>().unwrap(),
                    fields[8].parse::<i64>().unwrap(),
                    fields[9].parse::<usize>().unwrap(),
                ));
            }
            "OPENING" => expected_openings.push(MineshaftBoundingBox {
                min_x: fields[1].parse().unwrap(),
                min_y: fields[2].parse().unwrap(),
                min_z: fields[3].parse().unwrap(),
                max_x: fields[4].parse().unwrap(),
                max_y: fields[5].parse().unwrap(),
                max_z: fields[6].parse().unwrap(),
            }),
            "BLOCK" => expected_blocks.push((
                BlockPos::new(
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                ),
                BlockState::from_raw(
                    (fields[5].parse::<u16>().unwrap() << 12) | fields[4].parse::<u16>().unwrap(),
                ),
            )),
            "END" => break,
            other => panic!("unknown mineshaft feature fixture row {other}"),
        }
    }
    let (
        source_seed,
        source_x,
        source_z,
        target_x,
        target_z,
        population_seed,
        placed,
        expected_rng_next,
        expected_count,
    ) = case.expect("CASE row required");
    assert!(placed);
    assert_eq!(expected_blocks.len(), expected_count);

    let mut source_random = JavaRandom::new(source_seed);
    let _structure_feature_skip = source_random.next_int();
    assert!(MineshaftStartPredicate::default().is_feature_chunk(
        &mut source_random,
        source_x,
        source_z,
    ));
    let start = MineshaftStartTopology::generate(source_x, source_z, &mut source_random);
    assert_eq!(start.room_openings, expected_openings);

    let clip = MineshaftBoundingBox {
        min_x: target_x * 16 + 8,
        min_y: 1,
        min_z: target_z * 16 + 8,
        max_x: target_x * 16 + 23,
        max_y: 512,
        max_z: target_z * 16 + 23,
    };
    let mut population_random = JavaRandom::new(population_seed);
    let plan = plan_mineshaft_start_chunk_writes(
        &start,
        clip,
        &mut population_random,
        |position| {
            Some(BlockState::from_raw(if (0..64).contains(&position.y) {
                1
            } else {
                0
            }))
        },
        |state| state.legacy_id().raw() == 1,
    )
    .expect("all 1.5.2 mineshaft pieces intersecting this controlled clip are supported");

    expected_blocks.sort_unstable_by_key(|entry| (entry.0.x, entry.0.y, entry.0.z));
    let actual_blocks: Vec<_> = plan
        .writes
        .iter()
        .map(|write| (write.position, write.state))
        .collect();
    assert_eq!(actual_blocks, expected_blocks);
    assert_eq!(population_random.next_long(), expected_rng_next);

    let mut touched_chunks: Vec<_> = plan
        .writes
        .iter()
        .map(|write| write.position.chunk())
        .collect();
    touched_chunks.sort_unstable_by_key(|chunk| (chunk.x, chunk.z));
    touched_chunks.dedup();
    assert_eq!(
        touched_chunks,
        [
            ChunkPos::new(79, -1),
            ChunkPos::new(79, 0),
            ChunkPos::new(80, -1),
            ChunkPos::new(80, 0),
        ]
    );

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(4, 8, 8 * 16 * 16 * 16 * 2, 4)).unwrap();
    let handles: Vec<_> = touched_chunks
        .iter()
        .map(|&position| (position, chunks.request_chunk(position).unwrap()))
        .collect();
    let changed_blocks = plan
        .writes
        .iter()
        .filter(|write| write.state.legacy_id().raw() != 0)
        .count();
    assert_eq!(chunks.set_blocks_atomic(&plan.writes), Ok(changed_blocks));
    for write in &plan.writes {
        let handle = handles
            .iter()
            .find(|(position, _)| *position == write.position.chunk())
            .map(|(_, handle)| *handle)
            .expect("all cross-chunk destinations were preloaded");
        assert_eq!(
            chunks.resident_block(handle, write.position),
            Ok(BlockQuery::Loaded(write.state)),
            "atomic final state at {:?}",
            write.position
        );
    }
}
