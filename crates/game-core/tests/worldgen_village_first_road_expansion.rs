use rustcraft_core::world::ChunkPos;
use rustcraft_core::worldgen::village::{
    VillageBounds, VillageExpandedPieceClass, VillagePieceClass, VillagePieceWeight,
    VillageRoadExpansionError, VillageStartPieceKind, expand_village_road_once,
    village_start_bootstrap, village_start_geometry,
};

const JAVA_FIRST_ROAD: &str = include_str!("fixtures/mc152-village-first-road-expansion-v1.tsv");
const JAVA_SECOND_ROAD: &str = include_str!("fixtures/mc152-village-second-road-expansion-v1.tsv");
const JAVA_THIRD_ROAD: &str = include_str!("fixtures/mc152-village-third-road-expansion-v1.tsv");
const JAVA_FOURTH_ROAD: &str = include_str!("fixtures/mc152-village-fourth-road-expansion-v1.tsv");
const JAVA_FIFTH_ROAD: &str = include_str!("fixtures/mc152-village-fifth-road-expansion-v1.tsv");

#[derive(Debug, Eq, PartialEq)]
struct Piece {
    class: String,
    direction: i32,
    depth: i32,
    bounds: [i32; 6],
}

#[derive(Debug, Eq, PartialEq)]
enum RandomEvent {
    Bounded { bound: i32, value: i32 },
    Boolean,
}

struct Fixture {
    world_seed: i64,
    source_chunk: ChunkPos,
    size: i32,
    selected_queue_len: usize,
    selected_queue_index: usize,
    selected_class: String,
    selected_direction: i32,
    selected_bounds: [i32; 6],
    children: Vec<Piece>,
    roads: Vec<Piece>,
    recursive_biome_query: [i32; 3],
    recursive_biome_allowed: bool,
    random_events: Vec<RandomEvent>,
    next_queue_len: i32,
    next_queue_index: i32,
}

struct RoadFixture {
    world_seed: i64,
    source_chunk: ChunkPos,
    size: i32,
    selected_queue_len: usize,
    selected_queue_index: usize,
    selected_class: String,
    selected_direction: i32,
    selected_bounds: [i32; 6],
    pieces: Vec<Piece>,
    random_events: Vec<RandomEvent>,
    next_queue_len: i32,
    next_queue_index: i32,
    biome_calls: usize,
    biome_queries: Vec<(i32, i32, i32, bool)>,
    following_draw: Option<(i32, i32)>,
}

fn fixture() -> Fixture {
    let mut case = None;
    let mut selected = None;
    let mut children = Vec::new();
    let mut roads = Vec::new();
    let mut recursive_biome_query = None;
    let mut recursive_biome_allowed = None;
    let mut random_events = Vec::new();
    let mut next = None;

    for line in JAVA_FIRST_ROAD
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                case = Some((
                    fields[1].parse().unwrap(),
                    ChunkPos::new(fields[2].parse().unwrap(), fields[3].parse().unwrap()),
                    fields[4].parse().unwrap(),
                ));
            }
            "SELECT" => {
                assert_eq!(fields.len(), 11, "fixture row: {line}");
                selected = Some((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].to_owned(),
                    fields[4].parse().unwrap(),
                    std::array::from_fn(|i| fields[5 + i].parse().unwrap()),
                ));
            }
            "CHILD" | "ROAD" => {
                assert_eq!(fields.len(), 10, "fixture row: {line}");
                let piece = Piece {
                    class: fields[1].to_owned(),
                    direction: fields[2].parse().unwrap(),
                    depth: fields[3].parse().unwrap(),
                    bounds: std::array::from_fn(|i| fields[4 + i].parse().unwrap()),
                };
                if fields[0] == "CHILD" {
                    children.push(piece);
                } else {
                    roads.push(piece);
                }
            }
            "DRAW" => {
                assert_eq!(fields.len(), 3, "fixture row: {line}");
                random_events.push(RandomEvent::Bounded {
                    bound: fields[1].parse().unwrap(),
                    value: fields[2].parse().unwrap(),
                });
            }
            "BIOME" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                recursive_biome_query =
                    Some(std::array::from_fn(|i| fields[1 + i].parse().unwrap()));
                recursive_biome_allowed = Some(fields[4].parse().unwrap());
            }
            "BOOL" => random_events.push(RandomEvent::Boolean),
            "NEXT" => {
                assert_eq!(fields.len(), 3, "fixture row: {line}");
                next = Some((fields[1].parse().unwrap(), fields[2].parse().unwrap()));
            }
            other => panic!("unexpected fixture row kind {other}"),
        }
    }

    let (world_seed, source_chunk, size) = case.expect("fixture CASE row");
    let (
        selected_queue_len,
        selected_queue_index,
        selected_class,
        selected_direction,
        selected_bounds,
    ) = selected.expect("fixture SELECT row");
    let (next_queue_len, next_queue_index) = next.expect("fixture NEXT row");
    Fixture {
        world_seed,
        source_chunk,
        size,
        selected_queue_len,
        selected_queue_index,
        selected_class,
        selected_direction,
        selected_bounds,
        children,
        roads,
        recursive_biome_query: recursive_biome_query.expect("fixture BIOME row"),
        recursive_biome_allowed: recursive_biome_allowed.expect("fixture biome result"),
        random_events,
        next_queue_len,
        next_queue_index,
    }
}

fn road_fixture(contents: &str) -> RoadFixture {
    let mut case = None;
    let mut selected = None;
    let mut pieces = Vec::new();
    let mut random_events = Vec::new();
    let mut next = None;
    let mut biome_calls = None;
    let mut biome_queries = Vec::new();
    let mut following_draw = None;

    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                case = Some((
                    fields[1].parse().unwrap(),
                    ChunkPos::new(fields[2].parse().unwrap(), fields[3].parse().unwrap()),
                    fields[4].parse().unwrap(),
                ));
            }
            "SELECT" => {
                assert_eq!(fields.len(), 11, "fixture row: {line}");
                selected = Some((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].to_owned(),
                    fields[4].parse().unwrap(),
                    std::array::from_fn(|i| fields[5 + i].parse().unwrap()),
                ));
            }
            "PIECE" => {
                assert_eq!(fields.len(), 10, "fixture row: {line}");
                pieces.push(Piece {
                    class: fields[1].to_owned(),
                    direction: fields[2].parse().unwrap(),
                    depth: fields[3].parse().unwrap(),
                    bounds: std::array::from_fn(|i| fields[4 + i].parse().unwrap()),
                });
            }
            "DRAW" => {
                assert_eq!(fields.len(), 3, "fixture row: {line}");
                random_events.push(RandomEvent::Bounded {
                    bound: fields[1].parse().unwrap(),
                    value: fields[2].parse().unwrap(),
                });
            }
            "BOOL" => random_events.push(RandomEvent::Boolean),
            "NEXT" => {
                assert_eq!(fields.len(), 3, "fixture row: {line}");
                next = Some((fields[1].parse().unwrap(), fields[2].parse().unwrap()));
            }
            "BIOME_CALLS" => {
                assert_eq!(fields.len(), 2, "fixture row: {line}");
                biome_calls = Some(fields[1].parse().unwrap());
            }
            "EMPTY" => {
                assert_eq!(fields.len(), 2, "fixture row: {line}");
                next = Some((fields[1].parse().unwrap(), -1));
            }
            "TAIL" => {
                assert_eq!(fields.len(), 3, "fixture row: {line}");
                following_draw = Some((fields[1].parse().unwrap(), fields[2].parse().unwrap()));
            }
            "BIOME" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                biome_queries.push((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                ));
            }
            other => panic!("unexpected road fixture row {other}"),
        }
    }

    let (world_seed, source_chunk, size) = case.expect("road fixture CASE row");
    let (
        selected_queue_len,
        selected_queue_index,
        selected_class,
        selected_direction,
        selected_bounds,
    ) = selected.expect("road fixture SELECT row");
    let (next_queue_len, next_queue_index) = next.expect("road fixture NEXT or EMPTY row");
    RoadFixture {
        world_seed,
        source_chunk,
        size,
        selected_queue_len,
        selected_queue_index,
        selected_class,
        selected_direction,
        selected_bounds,
        pieces,
        random_events,
        next_queue_len,
        next_queue_index,
        biome_calls: biome_calls.expect("road fixture BIOME_CALLS row"),
        biome_queries,
        following_draw,
    }
}

fn bounds(values: [i32; 6]) -> VillageBounds {
    VillageBounds {
        min_x: values[0],
        min_y: values[1],
        min_z: values[2],
        max_x: values[3],
        max_y: values[4],
        max_z: values[5],
    }
}

#[test]
fn first_queued_road_expansion_matches_java_geometry_and_rng() {
    let fixture = fixture();
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let root_bounds = geometry.pieces[0].bounds;
    let mut previous_piece = None;
    let mut biome_queries = Vec::new();

    let expansion = expand_village_road_once(
        &mut queue,
        &mut occupied,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        |x, z, radius| {
            biome_queries.push([x, z, radius]);
            fixture.recursive_biome_allowed
        },
    )
    .expect("the first road's concrete factories are covered by the oracle fixture")
    .expect("initial road queue is nonempty");

    assert_eq!(fixture.selected_queue_len, 4);
    assert_eq!(expansion.selected_queue_index, fixture.selected_queue_index);
    assert_eq!(
        expansion.selected_road.direction,
        fixture.selected_direction
    );
    assert_eq!(
        expansion.selected_road.bounds,
        bounds(fixture.selected_bounds)
    );
    assert_eq!(fixture.selected_class, "ahn");

    let actual_children: Vec<_> = expansion
        .children
        .iter()
        .map(|piece| Piece {
            class: piece.class.java_class_id().to_owned(),
            direction: piece.direction,
            depth: piece.depth,
            bounds: [
                piece.bounds.min_x,
                piece.bounds.min_y,
                piece.bounds.min_z,
                piece.bounds.max_x,
                piece.bounds.max_y,
                piece.bounds.max_z,
            ],
        })
        .collect();
    let actual_roads: Vec<_> = expansion
        .roads_added
        .iter()
        .map(|piece| Piece {
            class: "ahn".to_owned(),
            direction: piece.direction,
            depth: piece.depth,
            bounds: [
                piece.bounds.min_x,
                piece.bounds.min_y,
                piece.bounds.min_z,
                piece.bounds.max_x,
                piece.bounds.max_y,
                piece.bounds.max_z,
            ],
        })
        .collect();
    assert_eq!(actual_children, fixture.children);
    assert_eq!(actual_roads, fixture.roads);
    assert_eq!(biome_queries, [fixture.recursive_biome_query]);
    assert_eq!(queue.len() as i32, fixture.next_queue_len);

    let mut replay = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    village_start_geometry(fixture.source_chunk, &mut replay, |_, _, _| true).unwrap();
    for event in fixture.random_events {
        match event {
            RandomEvent::Bounded { bound, value } => {
                assert_eq!(replay.random.next_int_bound(bound).unwrap(), value);
            }
            RandomEvent::Boolean => {
                replay.random.next_boolean();
            }
        }
    }
    assert_eq!(
        replay
            .random
            .next_int_bound(fixture.next_queue_len)
            .unwrap(),
        fixture.next_queue_index
    );
    assert_eq!(
        bootstrap
            .random
            .next_int_bound(fixture.next_queue_len)
            .unwrap(),
        fixture.next_queue_index,
        "the Rust expansion must leave Java RNG at the next queue-selection boundary"
    );
}

#[test]
fn unsupported_factory_keeps_the_queued_worldgen_state_unchanged() {
    let fixture = fixture();
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    bootstrap.piece_weights = vec![VillagePieceWeight {
        piece: VillagePieceClass::Aho,
        weight: 1,
        placed_count: 0,
        max_count: 1,
    }];
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let mut previous_piece = None;
    let before_bootstrap = bootstrap.clone();
    let before_queue = queue.clone();
    let before_occupied = occupied.clone();

    let error = expand_village_road_once(
        &mut queue,
        &mut occupied,
        geometry.pieces[0].bounds,
        &mut bootstrap,
        &mut previous_piece,
        |_, _, _| true,
    )
    .expect_err("the unimplemented `aho` constructor must be reported explicitly");

    assert_eq!(
        error,
        VillageRoadExpansionError::UnsupportedFactory(VillagePieceClass::Aho)
    );
    assert_eq!(bootstrap, before_bootstrap);
    assert_eq!(queue, before_queue);
    assert_eq!(occupied, before_occupied);
    assert_eq!(previous_piece, None);
}

#[test]
fn rejected_continuation_biome_does_not_enqueue_a_road_or_consume_rng() {
    let fixture = fixture();
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let mut previous_piece = None;
    let mut biome_queries = Vec::new();

    let expansion = expand_village_road_once(
        &mut queue,
        &mut occupied,
        geometry.pieces[0].bounds,
        &mut bootstrap,
        &mut previous_piece,
        |x, z, radius| {
            biome_queries.push([x, z, radius]);
            false
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(biome_queries, [fixture.recursive_biome_query]);
    assert_eq!(expansion.children.len(), fixture.children.len());
    assert!(expansion.roads_added.is_empty());
    assert_eq!(queue.len(), 3);
    assert_eq!(occupied.len(), 9);

    let mut replay = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    village_start_geometry(fixture.source_chunk, &mut replay, |_, _, _| true).unwrap();
    for event in fixture.random_events {
        match event {
            RandomEvent::Bounded { bound, value } => {
                assert_eq!(replay.random.next_int_bound(bound).unwrap(), value);
            }
            RandomEvent::Boolean => {
                replay.random.next_boolean();
            }
        }
    }
    assert_eq!(
        bootstrap.random.next_int_bound(3).unwrap(),
        replay.random.next_int_bound(3).unwrap(),
        "biome rejection is a pure query and does not alter Java RNG"
    );
}

#[test]
fn second_queued_road_expansion_matches_java_fallback_and_rng() {
    let fixture = road_fixture(JAVA_SECOND_ROAD);
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let root_bounds = geometry.pieces[0].bounds;
    let mut previous_piece = None;
    let mut first_biome_calls = 0;
    expand_village_road_once(
        &mut queue,
        &mut occupied,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        |_, _, _| {
            first_biome_calls += 1;
            true
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(first_biome_calls, 1);

    let mut replay = bootstrap.random;
    let mut biome_calls = 0;
    let expansion = expand_village_road_once(
        &mut queue,
        &mut occupied,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        |_, _, _| {
            biome_calls += 1;
            true
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(fixture.selected_queue_len, 4);
    assert_eq!(fixture.selected_class, "ahn");
    assert_eq!(expansion.selected_queue_index, fixture.selected_queue_index);
    assert_eq!(
        expansion.selected_road.direction,
        fixture.selected_direction
    );
    assert_eq!(
        expansion.selected_road.bounds,
        bounds(fixture.selected_bounds)
    );
    let actual: Vec<_> = expansion
        .children
        .iter()
        .map(|piece| Piece {
            class: piece.class.java_class_id().to_owned(),
            direction: piece.direction,
            depth: piece.depth,
            bounds: [
                piece.bounds.min_x,
                piece.bounds.min_y,
                piece.bounds.min_z,
                piece.bounds.max_x,
                piece.bounds.max_y,
                piece.bounds.max_z,
            ],
        })
        .collect();
    assert_eq!(actual, fixture.pieces);
    assert_eq!(
        expansion.children[1].class,
        VillageExpandedPieceClass::FallbackAhf
    );
    assert!(expansion.roads_added.is_empty());
    assert_eq!(biome_calls, fixture.biome_calls);
    assert_eq!(queue.len() as i32, fixture.next_queue_len);

    for event in fixture.random_events {
        match event {
            RandomEvent::Bounded { bound, value } => {
                assert_eq!(replay.next_int_bound(bound).unwrap(), value);
            }
            RandomEvent::Boolean => {
                replay.next_boolean();
            }
        }
    }
    assert_eq!(
        replay.next_int_bound(fixture.next_queue_len).unwrap(),
        fixture.next_queue_index
    );
    assert_eq!(
        bootstrap
            .random
            .next_int_bound(fixture.next_queue_len)
            .unwrap(),
        fixture.next_queue_index,
        "the second expansion must leave Java RNG at the next queue boundary"
    );
}

#[test]
fn third_queued_road_expansion_matches_java_children_and_rng() {
    let fixture = road_fixture(JAVA_THIRD_ROAD);
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let root_bounds = geometry.pieces[0].bounds;
    let mut previous_piece = None;
    for _ in 0..2 {
        expand_village_road_once(
            &mut queue,
            &mut occupied,
            root_bounds,
            &mut bootstrap,
            &mut previous_piece,
            |_, _, _| true,
        )
        .unwrap()
        .unwrap();
    }

    let mut replay = bootstrap.random;
    let mut biome_calls = 0;
    let expansion = expand_village_road_once(
        &mut queue,
        &mut occupied,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        |_, _, _| {
            biome_calls += 1;
            true
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(fixture.selected_queue_len, 3);
    assert_eq!(fixture.selected_class, "ahn");
    assert_eq!(expansion.selected_queue_index, fixture.selected_queue_index);
    assert_eq!(
        expansion.selected_road.direction,
        fixture.selected_direction
    );
    assert_eq!(
        expansion.selected_road.bounds,
        bounds(fixture.selected_bounds)
    );
    let actual: Vec<_> = expansion
        .children
        .iter()
        .map(|piece| Piece {
            class: piece.class.java_class_id().to_owned(),
            direction: piece.direction,
            depth: piece.depth,
            bounds: [
                piece.bounds.min_x,
                piece.bounds.min_y,
                piece.bounds.min_z,
                piece.bounds.max_x,
                piece.bounds.max_y,
                piece.bounds.max_z,
            ],
        })
        .collect();
    assert_eq!(actual, fixture.pieces);
    assert!(expansion.roads_added.is_empty());
    assert_eq!(biome_calls, fixture.biome_calls);
    assert_eq!(queue.len() as i32, fixture.next_queue_len);

    for event in fixture.random_events {
        match event {
            RandomEvent::Bounded { bound, value } => {
                assert_eq!(replay.next_int_bound(bound).unwrap(), value);
            }
            RandomEvent::Boolean => {
                replay.next_boolean();
            }
        }
    }
    assert_eq!(
        replay.next_int_bound(fixture.next_queue_len).unwrap(),
        fixture.next_queue_index
    );
    assert_eq!(
        bootstrap
            .random
            .next_int_bound(fixture.next_queue_len)
            .unwrap(),
        fixture.next_queue_index,
        "the third expansion must leave Java RNG at the next queue boundary"
    );
}

#[test]
fn fourth_queued_road_expansion_matches_ahd_factory_and_rng() {
    let fixture = road_fixture(JAVA_FOURTH_ROAD);
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let root_bounds = geometry.pieces[0].bounds;
    let mut previous_piece = None;
    for _ in 0..3 {
        expand_village_road_once(
            &mut queue,
            &mut occupied,
            root_bounds,
            &mut bootstrap,
            &mut previous_piece,
            |_, _, _| true,
        )
        .unwrap()
        .unwrap();
    }

    let mut replay = bootstrap.random;
    let mut biome_calls = 0;
    let mut biome_queries = Vec::new();
    let expansion = expand_village_road_once(
        &mut queue,
        &mut occupied,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        |x, z, radius| {
            biome_calls += 1;
            biome_queries.push((x, z, radius, false));
            false
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(fixture.selected_queue_len, 2);
    assert_eq!(fixture.selected_class, "ahn");
    assert_eq!(expansion.selected_queue_index, fixture.selected_queue_index);
    assert_eq!(
        expansion.selected_road.direction,
        fixture.selected_direction
    );
    assert_eq!(
        expansion.selected_road.bounds,
        bounds(fixture.selected_bounds)
    );
    let actual: Vec<_> = expansion
        .children
        .iter()
        .map(|piece| Piece {
            class: piece.class.java_class_id().to_owned(),
            direction: piece.direction,
            depth: piece.depth,
            bounds: [
                piece.bounds.min_x,
                piece.bounds.min_y,
                piece.bounds.min_z,
                piece.bounds.max_x,
                piece.bounds.max_y,
                piece.bounds.max_z,
            ],
        })
        .collect();
    assert_eq!(actual, fixture.pieces);
    assert!(expansion.roads_added.is_empty());
    assert_eq!(biome_calls, fixture.biome_calls);
    assert_eq!(biome_queries, fixture.biome_queries);
    assert_eq!(queue.len() as i32, fixture.next_queue_len);

    for event in fixture.random_events {
        match event {
            RandomEvent::Bounded { bound, value } => {
                assert_eq!(replay.next_int_bound(bound).unwrap(), value);
            }
            RandomEvent::Boolean => {
                replay.next_boolean();
            }
        }
    }
    assert_eq!(
        replay.next_int_bound(fixture.next_queue_len).unwrap(),
        fixture.next_queue_index
    );
    assert_eq!(
        bootstrap
            .random
            .next_int_bound(fixture.next_queue_len)
            .unwrap(),
        fixture.next_queue_index,
        "the fourth expansion must leave Java RNG at the next queue boundary"
    );
}

#[test]
fn fifth_queued_road_drains_without_more_pieces_and_matches_post_queue_rng() {
    let fixture = road_fixture(JAVA_FIFTH_ROAD);
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();
    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |_, _, _| true).unwrap();
    let mut queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let root_bounds = geometry.pieces[0].bounds;
    let mut previous_piece = None;
    for step in 0..4 {
        expand_village_road_once(
            &mut queue,
            &mut occupied,
            root_bounds,
            &mut bootstrap,
            &mut previous_piece,
            |_, _, _| step != 3,
        )
        .unwrap()
        .unwrap();
    }

    let mut replay = bootstrap.random;
    let mut biome_calls = 0;
    let expansion = expand_village_road_once(
        &mut queue,
        &mut occupied,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        |_, _, _| {
            biome_calls += 1;
            false
        },
    )
    .unwrap()
    .unwrap();

    assert_eq!(fixture.selected_queue_len, 1);
    assert_eq!(fixture.selected_class, "ahn");
    assert_eq!(expansion.selected_queue_index, fixture.selected_queue_index);
    assert_eq!(
        expansion.selected_road.direction,
        fixture.selected_direction
    );
    assert_eq!(
        expansion.selected_road.bounds,
        bounds(fixture.selected_bounds)
    );
    assert!(expansion.children.is_empty());
    assert!(expansion.roads_added.is_empty());
    assert_eq!(biome_calls, fixture.biome_calls);
    assert!(queue.is_empty());
    assert_eq!(fixture.next_queue_len, 0);
    assert_eq!(fixture.next_queue_index, -1);

    for event in fixture.random_events {
        match event {
            RandomEvent::Bounded { bound, value } => {
                assert_eq!(replay.next_int_bound(bound).unwrap(), value);
            }
            RandomEvent::Boolean => {
                replay.next_boolean();
            }
        }
    }
    let (tail_bound, tail_value) = fixture
        .following_draw
        .expect("the pre-ground trace records a draw after the final road");
    assert_eq!(replay.next_int_bound(tail_bound).unwrap(), tail_value);
    assert_eq!(
        bootstrap.random.next_int_bound(tail_bound).unwrap(),
        tail_value,
        "the fifth expansion must match the following pre-ground RNG draw"
    );
}
