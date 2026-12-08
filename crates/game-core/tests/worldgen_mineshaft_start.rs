use rustcraft_core::{
    java_compat::JavaRandom,
    worldgen::structure::{
        MineshaftBoundingBox, MineshaftPieceKind, MineshaftStartPredicate, MineshaftStartTopology,
    },
};

const STARTS: &str = include_str!("fixtures/mc152-mineshaft-starts-v1.tsv");

#[test]
fn mineshaft_start_graph_matches_original_152_server_vectors() {
    let predicate = MineshaftStartPredicate::default();
    let mut expected_piece_rows = 0;
    let mut actual_starts = 0;
    let mut source_seed = 0_i64;
    let mut source_x = 0_i32;
    let mut source_z = 0_i32;
    let mut expected_rng_next_long = 0_i64;
    let mut expected_piece_count = 0_usize;
    let mut expected_bounds = MineshaftBoundingBox::default();
    let mut expected_pieces = Vec::new();

    let check_start = |source_seed: i64,
                       source_x: i32,
                       source_z: i32,
                       expected_rng_next_long: i64,
                       expected_bounds: MineshaftBoundingBox,
                       expected_pieces: &[(
        MineshaftPieceKind,
        i32,
        i32,
        i32,
        MineshaftBoundingBox,
    )]| {
        let mut random = JavaRandom::new(source_seed);
        let _structure_feature_skip = random.next_int();
        assert!(
            predicate.is_feature_chunk(&mut random, source_x, source_z),
            "fixture source must pass the original start predicate: {source_seed}/{source_x}/{source_z}"
        );

        let start = MineshaftStartTopology::generate(source_x, source_z, &mut random);
        let actual_root_y = start.pieces[0].bounds.min_y;
        let expected_root_y = expected_pieces[0].4.min_y;
        for (index, (actual, expected)) in start.pieces.iter().zip(expected_pieces).enumerate() {
            assert_eq!(
                actual.kind, expected.0,
                "piece {index}, source {source_seed}; actual={actual:?} expected={expected:?}"
            );
            assert_eq!(
                actual.depth, expected.1,
                "piece {index} depth, source {source_seed}; actual={actual:?} expected={expected:?}"
            );
            assert_eq!(
                actual.direction, expected.2,
                "piece {index}, source {source_seed}; actual={actual:?} expected={expected:?}"
            );
            if expected.0 == MineshaftPieceKind::Crossing {
                assert_eq!(
                    actual.expansion_direction(),
                    expected.3,
                    "piece {index} expansion direction, source {source_seed}"
                );
            }
            assert_eq!(
                actual.bounds.min_x, expected.4.min_x,
                "piece {index}, source {source_seed}; actual={:?} expected={:?}",
                actual.bounds, expected.4
            );
            assert_eq!(
                actual.bounds.min_z, expected.4.min_z,
                "piece {index}, source {source_seed}; actual={:?} expected={:?}",
                actual.bounds, expected.4
            );
            assert_eq!(actual.bounds.max_x, expected.4.max_x, "piece {index}");
            assert_eq!(actual.bounds.max_z, expected.4.max_z, "piece {index}");
            assert_eq!(
                actual.bounds.min_y - actual_root_y,
                expected.4.min_y - expected_root_y,
                "piece {index} min y, source {source_seed}; actual={:?} expected={:?}",
                actual.bounds,
                expected.4
            );
            assert_eq!(
                actual.bounds.max_y - actual_root_y,
                expected.4.max_y - expected_root_y,
                "piece {index} max y, source {source_seed}"
            );
        }
        assert_eq!(
            start.pieces.len(),
            expected_pieces.len(),
            "piece count for source {source_seed}"
        );
        assert_eq!(
            random.next_long(),
            expected_rng_next_long,
            "post-start random stream for source {source_seed}"
        );
        assert_eq!(
            start.bounds, expected_bounds,
            "start bounds for {source_seed}"
        );
    };

    for line in STARTS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "START" => {
                if actual_starts != 0 {
                    assert_eq!(expected_pieces.len(), expected_piece_count);
                    check_start(
                        source_seed,
                        source_x,
                        source_z,
                        expected_rng_next_long,
                        expected_bounds,
                        &expected_pieces,
                    );
                }
                assert_eq!(fields.len(), 12, "fixture row: {line}");
                source_seed = fields[1].parse().unwrap();
                source_x = fields[2].parse().unwrap();
                source_z = fields[3].parse().unwrap();
                expected_piece_count = fields[4].parse().unwrap();
                expected_bounds = MineshaftBoundingBox {
                    min_x: fields[5].parse().unwrap(),
                    min_y: fields[6].parse().unwrap(),
                    min_z: fields[7].parse().unwrap(),
                    max_x: fields[8].parse().unwrap(),
                    max_y: fields[9].parse().unwrap(),
                    max_z: fields[10].parse().unwrap(),
                };
                expected_rng_next_long = fields[11].parse().unwrap();
                expected_pieces.clear();
                actual_starts += 1;
            }
            "PIECE" => {
                assert_eq!(fields.len(), 12, "fixture row: {line}");
                let kind = match fields[2] {
                    "aep" => MineshaftPieceKind::Room,
                    "aen" => MineshaftPieceKind::Corridor,
                    "aeo" => MineshaftPieceKind::Crossing,
                    "aeq" => MineshaftPieceKind::Stairs,
                    other => panic!("unexpected Java piece class: {other}"),
                };
                let depth = fields[3].parse().unwrap();
                let direction = fields[4].parse().unwrap();
                let expansion_direction = fields[5].parse().unwrap();
                let bounds = MineshaftBoundingBox {
                    min_x: fields[6].parse().unwrap(),
                    min_y: fields[7].parse().unwrap(),
                    min_z: fields[8].parse().unwrap(),
                    max_x: fields[9].parse().unwrap(),
                    max_y: fields[10].parse().unwrap(),
                    max_z: fields[11].parse().unwrap(),
                };
                expected_pieces.push((kind, depth, direction, expansion_direction, bounds));
                expected_piece_rows += 1;
            }
            other => panic!("unexpected fixture row kind: {other}"),
        }
    }

    assert_eq!(expected_pieces.len(), expected_piece_count);
    check_start(
        source_seed,
        source_x,
        source_z,
        expected_rng_next_long,
        expected_bounds,
        &expected_pieces,
    );
    assert_eq!(actual_starts, 6);
    assert_eq!(expected_piece_rows, 718);
}

#[test]
fn mineshaft_room_entrances_match_original_152_start() {
    let source_seed = -8846659075683976896_i64;
    let source_x = 80;
    let source_z = 0;
    let mut random = JavaRandom::new(source_seed);
    let _structure_feature_skip = random.next_int();
    assert!(MineshaftStartPredicate::default().is_feature_chunk(&mut random, source_x, source_z));

    let start = MineshaftStartTopology::generate(source_x, source_z, &mut random);
    assert_eq!(
        start.room_openings,
        [
            MineshaftBoundingBox {
                min_x: 1287,
                min_y: 52,
                min_z: 2,
                max_x: 1289,
                max_y: 54,
                max_z: 3,
            },
            MineshaftBoundingBox {
                min_x: 1288,
                min_y: 52,
                min_z: 11,
                max_x: 1292,
                max_y: 54,
                max_z: 12,
            },
            MineshaftBoundingBox {
                min_x: 1282,
                min_y: 51,
                min_z: 6,
                max_x: 1283,
                max_y: 53,
                max_z: 10,
            },
        ]
    );
}
