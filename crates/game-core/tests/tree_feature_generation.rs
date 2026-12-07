use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::tree::{
    LegacyTreeKind, TreeBlockAccess, TreeBlockWrite, TreeFeatureError, generate_tree,
};

const JAVA_TREE_FEATURES: &str = include_str!("fixtures/mc152-tree-feature-v1.tsv");

struct FlatWorld;

impl TreeBlockAccess for FlatWorld {
    fn block_id_at(&self, position: BlockPos) -> Option<u8> {
        match position.y {
            0..=59 => Some(1),
            60..=62 => Some(3),
            63 => Some(2),
            64..=255 => Some(0),
            _ => None,
        }
    }
}

struct MissingWorld;

impl TreeBlockAccess for MissingWorld {
    fn block_id_at(&self, _position: BlockPos) -> Option<u8> {
        None
    }
}

struct StoneObstruction(BlockPos);

impl TreeBlockAccess for StoneObstruction {
    fn block_id_at(&self, position: BlockPos) -> Option<u8> {
        if position == self.0 {
            Some(1)
        } else {
            FlatWorld.block_id_at(position)
        }
    }
}

struct TreeCase {
    kind: LegacyTreeKind,
    seed: i64,
    origin: BlockPos,
    placed: bool,
    expected: Vec<(i32, i32, i32, u8, u8)>,
}

#[test]
fn common_tree_features_match_java_152_block_and_metadata_fixtures() {
    let cases = parse_fixture(JAVA_TREE_FEATURES);
    assert_eq!(cases.len(), 7);

    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let generated = generate_tree(case.kind, &mut random, case.origin, &FlatWorld)
            .expect("controlled world contains all queried blocks");
        assert_eq!(
            generated.placed, case.placed,
            "kind {:?}, seed {}",
            case.kind, case.seed
        );
        assert_eq!(
            normalized(generated.writes),
            case.expected,
            "kind {:?}, seed {}",
            case.kind,
            case.seed
        );
    }
}

#[test]
fn tree_canopies_cross_chunk_edges_in_the_java_fixtures() {
    let cases = parse_fixture(JAVA_TREE_FEATURES);
    for case in cases
        .iter()
        .filter(|case| case.origin.x == 14 || case.origin.x == -1)
    {
        let mut random = JavaRandom::new(case.seed);
        let generated = generate_tree(case.kind, &mut random, case.origin, &FlatWorld).unwrap();
        assert!(
            generated
                .writes
                .iter()
                .any(|write| { write.position.chunk() != case.origin.chunk() }),
            "fixture tree {:?} at {:?} should cross a chunk boundary",
            case.kind,
            case.origin
        );
    }
}

#[test]
fn missing_chunks_are_not_treated_as_air() {
    let mut random = JavaRandom::new(1);
    assert_eq!(
        generate_tree(
            LegacyTreeKind::Oak,
            &mut random,
            BlockPos::new(7, 64, 7),
            &MissingWorld,
        )
        .unwrap_err(),
        TreeFeatureError::UnavailableBlock(BlockPos::new(7, 64, 7))
    );
}

#[test]
fn obstruction_rejects_the_tree_without_staged_writes_or_extra_random_draws() {
    let origin = BlockPos::new(7, 64, 7);
    let mut random = JavaRandom::new(1);
    let result = generate_tree(
        LegacyTreeKind::Oak,
        &mut random,
        origin,
        &StoneObstruction(BlockPos::new(6, 65, 6)),
    )
    .unwrap();
    assert!(!result.placed);
    assert!(result.writes.is_empty());

    let mut expected_random = JavaRandom::new(1);
    expected_random.next_int_bound(3).unwrap();
    assert_eq!(random.next_int(), expected_random.next_int());
}

fn parse_fixture(contents: &str) -> Vec<TreeCase> {
    let mut cases = Vec::new();
    let mut current: Option<TreeCase> = None;

    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "TREE" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                let kind = match fields[1] {
                    "oak" => LegacyTreeKind::Oak,
                    "birch" => LegacyTreeKind::Birch,
                    other => panic!("unexpected tree kind {other}"),
                };
                current = Some(TreeCase {
                    kind,
                    seed: fields[2].parse().unwrap(),
                    origin: BlockPos::new(
                        fields[3].parse().unwrap(),
                        fields[4].parse().unwrap(),
                        fields[5].parse().unwrap(),
                    ),
                    placed: fields[6].parse().unwrap(),
                    expected: Vec::with_capacity(fields[7].parse().unwrap()),
                });
            }
            "BLOCK" => {
                let case = current.as_mut().expect("TREE row precedes block rows");
                case.expected.push((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                    fields[5].parse().unwrap(),
                ));
            }
            "END" => {
                cases.push(current.take().expect("TREE row precedes END"));
            }
            other => panic!("unexpected tree fixture row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    cases
}

fn normalized(writes: Vec<TreeBlockWrite>) -> Vec<(i32, i32, i32, u8, u8)> {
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
