use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{BlockQuery, ChunkBlockWrite, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::mineshaft_piece::plan_mineshaft_crossing_piece_writes;
use rustcraft_core::worldgen::structure::MineshaftBoundingBox;

#[test]
fn crossing_piece_writes_match_java_152_for_low_and_tall_shapes() {
    let mut case_id = String::new();
    let mut bounds = MineshaftBoundingBox::default();
    let mut expected = Vec::new();
    let mut expected_count = 0;
    let mut cases = 0;

    let check_case = |case_id: &str,
                      bounds: MineshaftBoundingBox,
                      expected: &mut Vec<(BlockPos, u16)>,
                      expected_count: usize| {
        if case_id.is_empty() {
            return;
        }
        expected.sort_unstable_by_key(|entry| (entry.0.x, entry.0.y, entry.0.z));
        let actual = plan_mineshaft_crossing_piece_writes(bounds, bounds, |position| {
            Some(if (0..64).contains(&position.y) {
                BlockState::from_raw(1)
            } else {
                BlockState::from_raw(0)
            })
        })
        .expect("all source blocks are resident in the controlled test world");
        assert_eq!(actual.len(), expected_count, "write count in {case_id}");
        let actual: Vec<_> = actual
            .into_iter()
            .map(|write| (write.position, write.state.raw()))
            .collect();
        assert_eq!(actual, *expected, "Java 1.5.2 crossing writes in {case_id}");
        expected.clear();
    };

    for line in include_str!("fixtures/mc152-mineshaft-crossings-v1.tsv").lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                case_id = format!("dir-{}-seed-{}", fields[4], fields[2]);
                bounds = MineshaftBoundingBox {
                    min_x: fields[5].parse().unwrap(),
                    min_y: fields[6].parse().unwrap(),
                    min_z: fields[7].parse().unwrap(),
                    max_x: fields[8].parse().unwrap(),
                    max_y: fields[9].parse().unwrap(),
                    max_z: fields[10].parse().unwrap(),
                };
                expected_count = fields[13].parse().unwrap();
                cases += 1;
            }
            "BLOCK" => {
                let position = BlockPos::new(
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                );
                let legacy_id: u16 = fields[4].parse().unwrap();
                let metadata: u16 = fields[5].parse().unwrap();
                expected.push((position, (metadata << 12) | legacy_id));
            }
            "END" => check_case(&case_id, bounds, &mut expected, expected_count),
            other => panic!("unexpected mineshaft fixture row {other}"),
        }
    }
    assert_eq!(cases, 8, "four facings each for low and tall crossings");
}

#[test]
fn crossing_piece_writes_commit_across_resident_chunk_boundary() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 4, 4 * 16 * 16 * 16 * 2, 2)).unwrap();
    let west = chunks
        .request_chunk(rustcraft_core::world::ChunkPos::new(0, 2))
        .unwrap();
    let east = chunks
        .request_chunk(rustcraft_core::world::ChunkPos::new(1, 2))
        .unwrap();
    let bounds = MineshaftBoundingBox {
        min_x: 13,
        min_y: 32,
        min_z: 40,
        max_x: 17,
        max_y: 34,
        max_z: 44,
    };

    let floor: Vec<_> = (bounds.min_x..=bounds.max_x)
        .flat_map(|x| {
            (bounds.min_z..=bounds.max_z).map(move |z| {
                ChunkBlockWrite::new(
                    BlockPos::new(x, bounds.min_y - 1, z),
                    BlockState::from_raw(1),
                )
            })
        })
        .collect();
    assert_eq!(chunks.set_blocks_atomic(&floor), Ok(25));

    let writes = plan_mineshaft_crossing_piece_writes(bounds, bounds, |position| {
        let handle = if position.x < 16 { west } else { east };
        match chunks.resident_block(handle, position) {
            Ok(BlockQuery::Loaded(state)) => Some(state),
            _ => None,
        }
    })
    .unwrap();
    assert_eq!(chunks.set_blocks_atomic(&writes), Ok(12));
    assert_eq!(chunks.revision(west), Ok(2));
    assert_eq!(chunks.revision(east), Ok(2));
    assert_eq!(
        chunks.resident_block(west, BlockPos::new(14, 33, 41)),
        Ok(BlockQuery::Loaded(BlockState::from_raw(5)))
    );
    assert_eq!(
        chunks.resident_block(east, BlockPos::new(16, 33, 43)),
        Ok(BlockQuery::Loaded(BlockState::from_raw(5)))
    );
}
