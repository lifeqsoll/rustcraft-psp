use rustcraft_core::worldgen::java_hash_map_order::{JavaLongHashMapOrder, java_chunk_key};

const FIXTURE: &str = include_str!("fixtures/mc152-hashmap-mineshaft-order-v1.tsv");

#[derive(Default)]
struct Case {
    traversal: usize,
    size: usize,
    capacity: usize,
    insert: Vec<(i32, i32)>,
    iteration: Vec<(i32, i32)>,
}

fn parse_pairs(value: &str) -> Vec<(i32, i32)> {
    value
        .split(';')
        .map(|pair| {
            let (x, z) = pair.split_once(',').expect("x,z pair");
            (
                x.parse().expect("x coordinate"),
                z.parse().expect("z coordinate"),
            )
        })
        .collect()
}

fn unpack_java_chunk_key(key: i64) -> (i32, i32) {
    (key as u32 as i32, (key as u64 >> 32) as u32 as i32)
}

#[test]
fn java_long_hashmap_matches_mineshaft_resize_collision_and_order_traces() {
    let mut cases = Vec::new();
    let mut current: Option<Case> = None;
    for line in FIXTURE
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                current = Some(Case {
                    traversal: fields[1].parse().unwrap(),
                    size: fields[3].parse().unwrap(),
                    capacity: fields[4].parse().unwrap(),
                    ..Case::default()
                });
            }
            "INSERT" => {
                current.as_mut().expect("CASE before INSERT").insert = parse_pairs(fields[2])
            }
            "ITER" => {
                current.as_mut().expect("CASE before ITER").iteration = parse_pairs(fields[2])
            }
            other => panic!("unknown HashMap oracle row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    assert_eq!(cases.len(), 3);

    for case in cases {
        let mut map = JavaLongHashMapOrder::new();
        for &(x, z) in &case.insert {
            assert!(
                map.insert(java_chunk_key(x, z))
                    .expect("supported linked-bin case")
            );
        }
        assert_eq!(map.len(), case.size, "traversal {}", case.traversal);
        assert_eq!(
            map.capacity(),
            case.capacity,
            "traversal {}",
            case.traversal
        );
        let actual: Vec<_> = map.iter().map(unpack_java_chunk_key).collect();
        assert_eq!(actual, case.iteration, "traversal {}", case.traversal);
    }
}

#[test]
fn java_long_hashmap_ignores_duplicate_chunk_keys() {
    let mut map = JavaLongHashMapOrder::new();
    let key = java_chunk_key(-17, 29);
    assert!(map.insert(key).unwrap());
    assert!(!map.insert(key).unwrap());
    assert_eq!(map.len(), 1);
    assert_eq!(map.iter().collect::<Vec<_>>(), [key]);
}
