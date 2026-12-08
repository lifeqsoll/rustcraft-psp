use rustcraft_core::blocks::BlockState;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::mineshaft_piece::{
    MineshaftPieceWriteError, plan_mineshaft_room_piece_writes,
};
use rustcraft_core::worldgen::structure::MineshaftBoundingBox;

#[test]
fn room_piece_writes_match_java_152_blocks_and_entrances() {
    let mut case: Option<(String, MineshaftBoundingBox, usize)> = None;
    let mut expected = Vec::new();
    let mut openings = Vec::new();
    let mut cases = 0;

    let verify = |case: (String, MineshaftBoundingBox, usize),
                  expected: &mut Vec<(BlockPos, u16)>,
                  openings: &mut Vec<MineshaftBoundingBox>| {
        let (label, bounds, expected_count) = case;
        let actual = plan_mineshaft_room_piece_writes(bounds, bounds, openings, |position| {
            Some(BlockState::from_raw(if (0..64).contains(&position.y) {
                1
            } else {
                0
            }))
        })
        .expect("loaded controlled room world");
        expected.sort_unstable_by_key(|entry| (entry.0.x, entry.0.y, entry.0.z));
        assert_eq!(actual.len(), expected_count, "write count {label}");
        let actual: Vec<_> = actual
            .into_iter()
            .map(|write| (write.position, write.state.raw()))
            .collect();
        assert_eq!(actual, *expected, "Java 1.5.2 room writes {label}");
        expected.clear();
        openings.clear();
    };

    for line in include_str!("fixtures/mc152-mineshaft-rooms-v1.tsv").lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                if let Some(previous) = case.take() {
                    verify(previous, &mut expected, &mut openings);
                }
                let bounds = MineshaftBoundingBox {
                    min_x: fields[5].parse().unwrap(),
                    min_y: fields[6].parse().unwrap(),
                    min_z: fields[7].parse().unwrap(),
                    max_x: fields[8].parse().unwrap(),
                    max_y: fields[9].parse().unwrap(),
                    max_z: fields[10].parse().unwrap(),
                };
                case = Some((
                    format!("constructor-seed-{}", fields[2]),
                    bounds,
                    fields[13].parse().unwrap(),
                ));
                cases += 1;
            }
            "BLOCK" => expected.push((
                BlockPos::new(
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                ),
                (fields[5].parse::<u16>().unwrap() << 12) | fields[4].parse::<u16>().unwrap(),
            )),
            "OPENING" => openings.push(MineshaftBoundingBox {
                min_x: fields[1].parse().unwrap(),
                min_y: fields[2].parse().unwrap(),
                min_z: fields[3].parse().unwrap(),
                max_x: fields[4].parse().unwrap(),
                max_y: fields[5].parse().unwrap(),
                max_z: fields[6].parse().unwrap(),
            }),
            "END" => verify(
                case.take().expect("CASE row precedes room data"),
                &mut expected,
                &mut openings,
            ),
            other => panic!("unexpected room fixture row {other}"),
        }
    }
    assert_eq!(cases, 3);
}

#[test]
fn room_writes_from_chunk_clips_recombine_to_the_full_plan() {
    let bounds = MineshaftBoundingBox {
        min_x: 13,
        min_y: 20,
        min_z: 30,
        max_x: 20,
        max_y: 28,
        max_z: 38,
    };
    let openings = [MineshaftBoundingBox {
        min_x: 19,
        min_y: 24,
        min_z: 33,
        max_x: 22,
        max_y: 26,
        max_z: 35,
    }];
    let full_clip = MineshaftBoundingBox {
        min_x: 12,
        min_y: 19,
        min_z: 29,
        max_x: 23,
        max_y: 29,
        max_z: 39,
    };
    let first_clip = MineshaftBoundingBox {
        max_x: 15,
        ..full_clip
    };
    let second_clip = MineshaftBoundingBox {
        min_x: 16,
        ..full_clip
    };
    let read_world = |_: BlockPos| Some(BlockState::from_raw(1));
    let full = plan_mineshaft_room_piece_writes(bounds, full_clip, &openings, read_world).unwrap();
    let mut combined =
        plan_mineshaft_room_piece_writes(bounds, first_clip, &openings, read_world).unwrap();
    combined.extend(
        plan_mineshaft_room_piece_writes(bounds, second_clip, &openings, read_world).unwrap(),
    );
    combined.sort_unstable_by_key(|write| (write.position.x, write.position.y, write.position.z));
    let expected: Vec<_> = full
        .into_iter()
        .map(|write| (write.position, write.state))
        .collect();
    let actual: Vec<_> = combined
        .into_iter()
        .map(|write| (write.position, write.state))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn room_liquid_and_missing_block_checks_match_the_piece_shell() {
    let bounds = MineshaftBoundingBox {
        min_x: 0,
        min_y: 20,
        min_z: 0,
        max_x: 4,
        max_y: 28,
        max_z: 4,
    };
    let clip = MineshaftBoundingBox {
        min_x: -1,
        min_y: 19,
        min_z: -1,
        max_x: 5,
        max_y: 29,
        max_z: 5,
    };
    let liquid_position = BlockPos::new(-1, 19, -1);
    let liquid = plan_mineshaft_room_piece_writes(bounds, clip, &[], |position| {
        Some(BlockState::from_raw(if position == liquid_position {
            9
        } else {
            1
        }))
    });
    assert_eq!(liquid, Err(MineshaftPieceWriteError::LiquidBoundary));

    let missing = plan_mineshaft_room_piece_writes(bounds, clip, &[], |_| None);
    assert_eq!(missing, Err(MineshaftPieceWriteError::MissingBlockData));
}

#[test]
fn room_rejects_invalid_bounds_before_reading_world() {
    let bounds = MineshaftBoundingBox {
        min_x: 4,
        min_y: 20,
        min_z: 0,
        max_x: 3,
        max_y: 28,
        max_z: 4,
    };
    assert_eq!(
        plan_mineshaft_room_piece_writes(bounds, bounds, &[], |_| {
            panic!("invalid bounds must fail before reading world data")
        }),
        Err(MineshaftPieceWriteError::InvalidBounds)
    );
}
