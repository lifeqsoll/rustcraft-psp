use rustcraft_core::{
    blocks::BlockState,
    chunks::{BlockQuery, ChunkStore, ChunkStoreConfig},
    java_compat::JavaRandom,
    world::{BlockPos, ChunkPos},
    worldgen::{
        mineshaft_piece::plan_mineshaft_feature_chunk_writes,
        population::overworld_population_seed,
        structure::{MineshaftBoundingBox, MineshaftStartPredicate, MineshaftStartTopology},
    },
};

const FIXTURE: &str = include_str!("fixtures/mc152-mineshaft-multi-start-place-v1.tsv");

#[derive(Clone, Copy)]
struct Candidate {
    seed: i64,
    x: i32,
    z: i32,
    piece_count: usize,
    bounds: MineshaftBoundingBox,
}

#[test]
fn multiple_mineshaft_starts_match_java_hashmap_order_and_shared_rng() {
    let mut candidates = Vec::new();
    let mut order = Vec::new();
    let mut intersecting = Vec::new();
    let mut expected_blocks = Vec::new();
    let mut case = None;

    for line in FIXTURE
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CANDIDATE" => candidates.push(Candidate {
                seed: fields[1].parse().unwrap(),
                x: fields[2].parse().unwrap(),
                z: fields[3].parse().unwrap(),
                piece_count: fields[4].parse().unwrap(),
                bounds: MineshaftBoundingBox {
                    min_x: fields[5].parse().unwrap(),
                    min_y: fields[6].parse().unwrap(),
                    min_z: fields[7].parse().unwrap(),
                    max_x: fields[8].parse().unwrap(),
                    max_y: fields[9].parse().unwrap(),
                    max_z: fields[10].parse().unwrap(),
                },
            }),
            "ORDER" => order.push((
                fields[1].parse::<usize>().unwrap(),
                fields[2].parse::<i32>().unwrap(),
                fields[3].parse::<i32>().unwrap(),
                MineshaftBoundingBox {
                    min_x: fields[4].parse().unwrap(),
                    min_y: fields[5].parse().unwrap(),
                    min_z: fields[6].parse().unwrap(),
                    max_x: fields[7].parse().unwrap(),
                    max_y: fields[8].parse().unwrap(),
                    max_z: fields[9].parse().unwrap(),
                },
            )),
            "CASE" => {
                case = Some((
                    fields[1].parse::<i64>().unwrap(),
                    fields[2].parse::<i32>().unwrap(),
                    fields[3].parse::<i32>().unwrap(),
                    fields[4].parse::<i64>().unwrap(),
                    fields[5].parse::<u8>().unwrap() == 1,
                    fields[6].parse::<i64>().unwrap(),
                    fields[7].parse::<usize>().unwrap(),
                    fields[8].parse::<usize>().unwrap(),
                    fields[9].parse::<usize>().unwrap(),
                ));
            }
            "INTERSECTING_START" => intersecting.push((
                fields[1].parse::<usize>().unwrap(),
                fields[2].parse::<i32>().unwrap(),
                fields[3].parse::<i32>().unwrap(),
            )),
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
            other => panic!("unknown mineshaft multi-start fixture row {other}"),
        }
    }

    let (
        world_seed,
        target_x,
        target_z,
        population_seed,
        expected_placed,
        expected_rng_next,
        expected_state_count,
        expected_spawned_entities,
        expected_map_size,
    ) = case.expect("CASE row required");
    assert!(expected_placed);
    assert_eq!(candidates.len(), expected_map_size);
    assert_eq!(order.len(), expected_map_size);
    assert_eq!(intersecting.len(), expected_map_size);
    assert_eq!(expected_blocks.len(), expected_state_count);

    let mut starts = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        let mut source_random = JavaRandom::new(candidate.seed);
        let _structure_feature_skip = source_random.next_int();
        assert!(MineshaftStartPredicate::default().is_feature_chunk(
            &mut source_random,
            candidate.x,
            candidate.z,
        ));
        let start = MineshaftStartTopology::generate(candidate.x, candidate.z, &mut source_random);
        assert_eq!(start.pieces.len(), candidate.piece_count);
        assert_eq!(start.bounds, candidate.bounds);
        starts.push((candidate.x, candidate.z, start));
    }

    let mut java_ordered_starts = Vec::with_capacity(order.len());
    for (expected_index, (index, x, z, expected_bounds)) in order.iter().copied().enumerate() {
        assert_eq!(index, expected_index);
        let (_, _, start) = starts
            .iter()
            .find(|(source_x, source_z, _)| (*source_x, *source_z) == (x, z))
            .expect("Java map order must refer to a reconstructed candidate");
        assert_eq!(start.bounds, expected_bounds);
        java_ordered_starts.push(start.clone());
    }
    assert_eq!(
        intersecting,
        order
            .iter()
            .map(|(index, x, z, _)| (*index, *x, *z))
            .collect::<Vec<_>>()
    );

    let clip = MineshaftBoundingBox {
        min_x: target_x * 16 + 8,
        min_y: 1,
        min_z: target_z * 16 + 8,
        max_x: target_x * 16 + 23,
        max_y: 512,
        max_z: target_z * 16 + 23,
    };
    assert_eq!(
        overworld_population_seed(world_seed, target_x, target_z).seed,
        population_seed
    );
    let mut population_random = JavaRandom::new(population_seed);
    let plan = plan_mineshaft_feature_chunk_writes(
        &java_ordered_starts,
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
    .expect("all Java-ordered starts must be supported by the composed planner");

    expected_blocks.sort_unstable_by_key(|entry| (entry.0.x, entry.0.y, entry.0.z));
    assert_eq!(
        plan.writes
            .iter()
            .map(|write| (write.position, write.state))
            .collect::<Vec<_>>(),
        expected_blocks
    );
    assert_eq!(population_random.next_long(), expected_rng_next);
    assert_eq!(plan.minecart_chests.len(), expected_spawned_entities);
    assert!(plan.intersects_clip);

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
            ChunkPos::new(90, -77),
            ChunkPos::new(90, -76),
            ChunkPos::new(91, -77),
            ChunkPos::new(91, -76),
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
            .expect("all clipped destinations were loaded before commit");
        assert_eq!(
            chunks.resident_block(handle, write.position),
            Ok(BlockQuery::Loaded(write.state)),
            "committed state at {:?}",
            write.position
        );
    }
}
