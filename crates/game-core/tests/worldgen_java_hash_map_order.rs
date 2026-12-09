use rustcraft_core::worldgen::java_hash_map_order::{JavaLongHashMapOrder, java_chunk_key};
use rustcraft_core::{
    streaming::ChunkWindow, world::ChunkPos, worldgen::structure::MineshaftStartWindow,
};

const FIXTURE: &str = include_str!("fixtures/mc152-hashmap-mineshaft-order-v1.tsv");
const STREAM_ROUTE_FIXTURE: &str =
    include_str!("fixtures/mc152-hashmap-mineshaft-stream-route-v1.tsv");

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

#[derive(Default)]
struct StreamRouteCheckpoint {
    name: String,
    stream_loads: usize,
    mineshaft_scans: usize,
    size: usize,
    capacity: usize,
    max_bin: usize,
    tree_bins: usize,
    additions: Vec<(i32, i32)>,
    iteration: Vec<(i32, i32)>,
}

fn parse_stream_route_fixture() -> Vec<StreamRouteCheckpoint> {
    let mut checkpoints: Vec<StreamRouteCheckpoint> = Vec::new();
    for line in STREAM_ROUTE_FIXTURE
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CHECKPOINT" => checkpoints.push(StreamRouteCheckpoint {
                name: fields[1].to_owned(),
                stream_loads: fields[2].parse().unwrap(),
                mineshaft_scans: fields[3].parse().unwrap(),
                size: fields[4].parse().unwrap(),
                capacity: fields[5].parse().unwrap(),
                max_bin: fields[6].parse().unwrap(),
                tree_bins: fields[7].parse().unwrap(),
                ..StreamRouteCheckpoint::default()
            }),
            "ADD" => {
                let checkpoint = checkpoints.last_mut().expect("checkpoint before ADD");
                assert_eq!(fields[1], checkpoint.name);
                if !fields[2].is_empty() {
                    checkpoint.additions = parse_pairs(fields[2]);
                }
            }
            "ITER" => {
                let checkpoint = checkpoints.last_mut().expect("checkpoint before ITER");
                assert_eq!(fields[1], checkpoint.name);
                checkpoint.iteration = parse_pairs(fields[2]);
            }
            other => panic!("unknown streamed HashMap oracle row {other}"),
        }
    }
    checkpoints
}

fn stream_window(
    window: ChunkWindow,
    center: ChunkPos,
    resident: &mut Vec<ChunkPos>,
    map: &mut JavaLongHashMapOrder,
) -> (usize, Vec<(i32, i32)>) {
    let mut loads = [ChunkPos::new(0, 0); 25];
    let mut evictions = [ChunkPos::new(0, 0); 25];
    let delta = window
        .plan(center, resident, &mut loads, &mut evictions)
        .expect("radius-two streamed window fits test buffers");
    let mut additions = Vec::new();
    // The original cache calls placeStructures after both fresh generation
    // and a successful Anvil read, so revisited chunks scan this window again.
    for position in loads[..delta.load_count].iter().copied() {
        for candidate in MineshaftStartWindow::new(3, position.x, position.z) {
            let source = (candidate.source_x, candidate.source_z);
            if map
                .insert(java_chunk_key(source.0, source.1))
                .expect("Java oracle route does not create a tree bin")
            {
                additions.push(source);
            }
        }
    }

    resident.retain(|position| !evictions[..delta.evict_count].contains(position));
    resident.extend_from_slice(&loads[..delta.load_count]);
    (delta.load_count, additions)
}

fn assert_stream_route_checkpoint(
    checkpoint: &StreamRouteCheckpoint,
    name: &str,
    stream_load_count: usize,
    mineshaft_scan_count: usize,
    additions: Vec<(i32, i32)>,
    map: &JavaLongHashMapOrder,
) {
    assert_eq!(name, checkpoint.name);
    assert_eq!(stream_load_count, checkpoint.stream_loads);
    assert_eq!(mineshaft_scan_count, checkpoint.mineshaft_scans);
    assert_eq!(map.len(), checkpoint.size, "checkpoint {name}");
    assert_eq!(map.capacity(), checkpoint.capacity, "checkpoint {name}");
    assert_eq!(map.max_bin_len(), checkpoint.max_bin, "checkpoint {name}");
    assert_eq!(checkpoint.tree_bins, 0, "checkpoint {name}");
    assert_eq!(additions, checkpoint.additions, "new starts at {name}");
    let actual = map.iter().map(unpack_java_chunk_key).collect::<Vec<_>>();
    assert_eq!(actual, checkpoint.iteration, "values() order at {name}");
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

#[test]
fn java_long_hashmap_matches_mineshaft_map_on_streamed_window_route() {
    let checkpoints = parse_stream_route_fixture();
    assert_eq!(
        checkpoints
            .iter()
            .map(|case| case.name.as_str())
            .collect::<Vec<_>>(),
        ["initial", "E100", "S100", "W100", "N100", "final"]
    );

    let window = ChunkWindow::new(2).unwrap();
    let mut resident = Vec::new();
    let mut map = JavaLongHashMapOrder::new();
    let mut stream_load_count = 0;
    let mut mineshaft_scan_count = 0;
    let mut center = ChunkPos::new(0, 0);

    let (loaded, additions) = stream_window(window, center, &mut resident, &mut map);
    stream_load_count += loaded;
    mineshaft_scan_count += loaded;
    assert_eq!(loaded, 25);
    assert_stream_route_checkpoint(
        &checkpoints[0],
        "initial",
        stream_load_count,
        mineshaft_scan_count,
        additions,
        &map,
    );

    for (checkpoint_index, (label, dx, dz, steps)) in [
        ("E100", 1, 0, 100),
        ("S100", 0, 1, 100),
        ("W100", -1, 0, 100),
        ("N100", 0, -1, 100),
    ]
    .into_iter()
    .enumerate()
    {
        let mut additions = Vec::new();
        for _ in 0..steps {
            center = ChunkPos::new(center.x + dx, center.z + dz);
            let (loaded, mut new_starts) = stream_window(window, center, &mut resident, &mut map);
            stream_load_count += loaded;
            mineshaft_scan_count += loaded;
            additions.append(&mut new_starts);
        }
        assert_stream_route_checkpoint(
            &checkpoints[checkpoint_index + 1],
            label,
            stream_load_count,
            mineshaft_scan_count,
            additions,
            &map,
        );
    }

    assert_stream_route_checkpoint(
        &checkpoints[5],
        "final",
        stream_load_count,
        mineshaft_scan_count,
        Vec::new(),
        &map,
    );
}
