use rustcraft_core::blocks::BlockState;
use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::mineshaft_piece::{
    MineshaftCorridorSpec, MineshaftPieceWriteError, plan_mineshaft_corridor_piece_writes,
};
use rustcraft_core::worldgen::structure::MineshaftBoundingBox;

#[test]
fn corridor_piece_writes_match_java_152_for_all_directions_and_flags() {
    let mut case: Option<(i64, i32, MineshaftBoundingBox, bool, bool, i64, usize)> = None;
    let mut expected = Vec::new();
    let mut cases = 0;

    let verify = |case: (i64, i32, MineshaftBoundingBox, bool, bool, i64, usize),
                  expected: &mut Vec<(BlockPos, u16)>| {
        let (seed, direction, bounds, has_rails, has_spiders, expected_next, expected_count) = case;
        let label = format!("seed={seed} dir={direction} rails={has_rails} spiders={has_spiders}");
        let clip = MineshaftBoundingBox {
            min_y: bounds.min_y - 1,
            ..bounds
        };
        let mut random = JavaRandom::new(seed);
        let actual = plan_mineshaft_corridor_piece_writes(
            MineshaftCorridorSpec {
                bounds,
                direction,
                has_rails,
                has_spiders,
                clip,
            },
            &mut random,
            |position| {
                Some(BlockState::from_raw(if (0..64).contains(&position.y) {
                    1
                } else {
                    0
                }))
            },
            |state| state.legacy_id().raw() == 1,
        )
        .expect("block-only corridor oracle case");

        expected.sort_unstable_by_key(|entry| (entry.0.x, entry.0.y, entry.0.z));
        let actual_writes: Vec<_> = actual
            .writes
            .into_iter()
            .map(|write| (write.position, write.state.raw()))
            .collect();
        assert_eq!(actual_writes.len(), expected_count, "write count {label}");
        assert_eq!(actual_writes, *expected, "block states {label}");
        assert_eq!(random.next_long(), expected_next, "Java RNG state {label}");
        let expected_spawner = expected
            .iter()
            .find(|(_, state)| state & 0x0fff == 52)
            .map(|(position, _)| *position);
        assert_eq!(
            actual.cave_spawner, expected_spawner,
            "spawner block {label}"
        );
        expected.clear();
    };

    for line in include_str!("fixtures/mc152-mineshaft-corridors-v1.tsv").lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                if let Some(previous) = case.take() {
                    verify(previous, &mut expected);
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
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                    bounds,
                    fields[11] == "1",
                    fields[12] == "1",
                    fields[15].parse().unwrap(),
                    fields[16].parse().unwrap(),
                ));
                cases += 1;
            }
            "BLOCK" => {
                expected.push((
                    BlockPos::new(
                        fields[1].parse().unwrap(),
                        fields[2].parse().unwrap(),
                        fields[3].parse().unwrap(),
                    ),
                    (fields[5].parse::<u16>().unwrap() << 12) | fields[4].parse::<u16>().unwrap(),
                ));
            }
            "END" => {
                verify(
                    case.take().expect("CASE row precedes block rows"),
                    &mut expected,
                );
            }
            other => panic!("unexpected mineshaft fixture row {other}"),
        }
    }
    assert_eq!(
        cases, 12,
        "four directions x three corridor flag combinations"
    );
}

#[test]
fn corridor_rejects_non_vanilla_bounds_before_reading_world() {
    let mut random = JavaRandom::new(101);
    let result = plan_mineshaft_corridor_piece_writes(
        MineshaftCorridorSpec {
            bounds: MineshaftBoundingBox {
                min_x: 40,
                min_y: 32,
                min_z: 40,
                max_x: 42,
                max_y: 33,
                max_z: 49,
            },
            direction: 0,
            has_rails: false,
            has_spiders: false,
            clip: MineshaftBoundingBox {
                min_x: 40,
                min_y: 31,
                min_z: 40,
                max_x: 42,
                max_y: 33,
                max_z: 49,
            },
        },
        &mut random,
        |_| panic!("invalid corridor must fail before reading world data"),
        |_| true,
    );
    assert_eq!(result, Err(MineshaftPieceWriteError::InvalidBounds));
}

#[test]
fn corridor_clips_recombine_without_changing_java_rng_consumption() {
    let bounds = MineshaftBoundingBox {
        min_x: 40,
        min_y: 32,
        min_z: 40,
        max_x: 42,
        max_y: 34,
        max_z: 49,
    };
    let full_clip = MineshaftBoundingBox {
        min_y: 31,
        ..bounds
    };
    let spec = |clip| MineshaftCorridorSpec {
        bounds,
        direction: 0,
        has_rails: false,
        has_spiders: false,
        clip,
    };
    let read_block = |position: BlockPos| {
        Some(BlockState::from_raw(if (0..64).contains(&position.y) {
            1
        } else {
            0
        }))
    };
    let mut full_rng = JavaRandom::new(101);
    let full =
        plan_mineshaft_corridor_piece_writes(spec(full_clip), &mut full_rng, read_block, |state| {
            state.legacy_id().raw() == 1
        })
        .unwrap();

    let first_clip = MineshaftBoundingBox {
        max_z: 47,
        ..full_clip
    };
    let second_clip = MineshaftBoundingBox {
        min_z: 48,
        ..full_clip
    };
    let mut first_rng = JavaRandom::new(101);
    let first = plan_mineshaft_corridor_piece_writes(
        spec(first_clip),
        &mut first_rng,
        read_block,
        |state| state.legacy_id().raw() == 1,
    )
    .unwrap();
    let mut second_rng = JavaRandom::new(101);
    let second = plan_mineshaft_corridor_piece_writes(
        spec(second_clip),
        &mut second_rng,
        read_block,
        |state| state.legacy_id().raw() == 1,
    )
    .unwrap();

    let mut combined = first.writes;
    combined.extend(second.writes);
    combined.sort_by_key(|write| (write.position.x, write.position.y, write.position.z));
    let expected: Vec<_> = full
        .writes
        .into_iter()
        .map(|write| (write.position, write.state))
        .collect();
    let actual: Vec<_> = combined
        .into_iter()
        .map(|write| (write.position, write.state))
        .collect();
    assert_eq!(
        actual, expected,
        "adjacent chunk clips reconstruct full writes"
    );
    let expected_rng = full_rng.next_long();
    assert_eq!(first_rng.next_long(), expected_rng);
    assert_eq!(second_rng.next_long(), expected_rng);
}

#[test]
fn corridor_rejects_liquid_on_the_clipped_outer_boundary() {
    let bounds = MineshaftBoundingBox {
        min_x: 40,
        min_y: 32,
        min_z: 40,
        max_x: 42,
        max_y: 34,
        max_z: 49,
    };
    let clip = MineshaftBoundingBox {
        min_x: 39,
        min_y: 31,
        min_z: 39,
        max_x: 43,
        max_y: 35,
        max_z: 50,
    };
    let mut random = JavaRandom::new(101);
    let result = plan_mineshaft_corridor_piece_writes(
        MineshaftCorridorSpec {
            bounds,
            direction: 0,
            has_rails: false,
            has_spiders: false,
            clip,
        },
        &mut random,
        |position| {
            Some(BlockState::from_raw(
                if position == BlockPos::new(39, 31, 39) {
                    8
                } else {
                    1
                },
            ))
        },
        |_| true,
    );
    assert_eq!(result, Err(MineshaftPieceWriteError::LiquidBoundary));
    assert_eq!(random.next_long(), JavaRandom::new(101).next_long());
}

#[test]
fn corridor_requires_loaded_blocks_for_liquid_boundary_checks() {
    let bounds = MineshaftBoundingBox {
        min_x: 40,
        min_y: 32,
        min_z: 40,
        max_x: 42,
        max_y: 34,
        max_z: 49,
    };
    let mut random = JavaRandom::new(101);
    let result = plan_mineshaft_corridor_piece_writes(
        MineshaftCorridorSpec {
            bounds,
            direction: 0,
            has_rails: false,
            has_spiders: false,
            clip: MineshaftBoundingBox {
                min_y: 31,
                ..bounds
            },
        },
        &mut random,
        |_| None,
        |_| true,
    );
    assert_eq!(result, Err(MineshaftPieceWriteError::MissingBlockData));
}
