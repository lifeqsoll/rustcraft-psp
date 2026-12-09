use rustcraft_core::world::ChunkPos;
use rustcraft_core::worldgen::village::{
    VillageStartPieceKind, village_start_bootstrap, village_start_geometry,
};

const JAVA_ROOT_ROADS: &str = include_str!("fixtures/mc152-village-start-root-roads-v1.tsv");

#[derive(Debug, Eq, PartialEq)]
struct ExpectedPiece {
    kind: VillageStartPieceKind,
    direction: i32,
    bounds: [i32; 6],
}

struct Fixture {
    world_seed: i64,
    source_chunk: ChunkPos,
    size: i32,
    root_direction: i32,
    pieces: Vec<ExpectedPiece>,
    road_rolls: Vec<i32>,
    next_draw: [i32; 2],
    bounds: [i32; 6],
}

fn fixture() -> Fixture {
    let mut case = None;
    let mut pieces = Vec::new();
    let mut road_rolls = Vec::new();
    let mut next_draw = [0; 2];
    let mut bounds = [0; 6];
    for line in JAVA_ROOT_ROADS
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => {
                assert_eq!(fields.len(), 6, "fixture row: {line}");
                case = Some((
                    fields[1].parse().unwrap(),
                    ChunkPos::new(fields[2].parse().unwrap(), fields[3].parse().unwrap()),
                    fields[4].parse().unwrap(),
                    fields[5].parse().unwrap(),
                ));
            }
            "PIECE" => {
                assert_eq!(fields.len(), 10, "fixture row: {line}");
                pieces.push(ExpectedPiece {
                    kind: match fields[2] {
                        "ROOT" => VillageStartPieceKind::Root,
                        "ROAD" => VillageStartPieceKind::Road,
                        other => panic!("unexpected Village piece kind {other}"),
                    },
                    direction: fields[3].parse().unwrap(),
                    bounds: std::array::from_fn(|i| fields[4 + i].parse().unwrap()),
                });
            }
            "ROADROLL" => {
                assert_eq!(fields.len(), 3, "fixture row: {line}");
                road_rolls.push(fields[2].parse().unwrap());
            }
            "NEXT" => next_draw = [fields[1].parse().unwrap(), fields[2].parse().unwrap()],
            "BOUNDS" => bounds = std::array::from_fn(|i| fields[1 + i].parse().unwrap()),
            other => panic!("unexpected fixture row kind {other}"),
        }
    }
    let (world_seed, source_chunk, size, root_direction) = case.expect("fixture CASE row");
    Fixture {
        world_seed,
        source_chunk,
        size,
        root_direction,
        pieces,
        road_rolls,
        next_draw,
        bounds,
    }
}

#[test]
fn village_root_and_initial_roads_match_original_pre_ground_geometry() {
    let fixture = fixture();
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .expect("original Village bootstrap uses valid RNG bounds");
    assert_eq!(bootstrap.root_direction, fixture.root_direction);
    let mut expected_random = bootstrap.random;

    let mut biome_queries = Vec::new();
    let geometry = village_start_geometry(
        fixture.source_chunk,
        &mut bootstrap,
        |center_x, center_z, radius| {
            biome_queries.push((center_x, center_z, radius));
            true
        },
    )
    .expect("original Village road RNG bounds are valid");

    assert_eq!(geometry.pieces.len(), fixture.pieces.len());
    assert_eq!(
        biome_queries,
        [
            (-684, 820, 17),
            (-650, 820, 17),
            (-668, 807, 14),
            (-668, 837, 17)
        ]
    );
    for (index, (actual, expected)) in geometry.pieces.iter().zip(fixture.pieces).enumerate() {
        assert_eq!(actual.kind, expected.kind, "piece {index}");
        assert_eq!(actual.direction, expected.direction, "piece {index}");
        assert_eq!(
            [
                actual.bounds.min_x,
                actual.bounds.min_y,
                actual.bounds.min_z,
                actual.bounds.max_x,
                actual.bounds.max_y,
                actual.bounds.max_z,
            ],
            expected.bounds,
            "piece {index}"
        );
    }
    assert_eq!(
        [
            geometry.bounds.min_x,
            geometry.bounds.min_y,
            geometry.bounds.min_z,
            geometry.bounds.max_x,
            geometry.bounds.max_y,
            geometry.bounds.max_z,
        ],
        fixture.bounds
    );

    for expected in fixture.road_rolls {
        assert_eq!(expected_random.next_int_bound(3).unwrap(), expected);
    }
    assert_eq!(
        expected_random
            .next_int_bound(fixture.next_draw[0])
            .unwrap(),
        fixture.next_draw[1],
        "the next Java draw selects the first queued start piece"
    );
    assert_eq!(
        bootstrap
            .random
            .next_int_bound(fixture.next_draw[0])
            .unwrap(),
        fixture.next_draw[1],
        "geometry consumes the same Java RNG calls as the oracle"
    );
}

#[test]
fn rejected_road_is_not_added_and_does_not_change_following_rng_position() {
    let fixture = fixture();
    let mut bootstrap = village_start_bootstrap(
        fixture.world_seed,
        fixture.source_chunk.x,
        fixture.source_chunk.z,
        fixture.size,
    )
    .unwrap();

    let geometry =
        village_start_geometry(fixture.source_chunk, &mut bootstrap, |center_x, _, _| {
            center_x != -684
        })
        .unwrap();

    assert_eq!(geometry.pieces.len(), 4);
    assert_eq!(geometry.pieces[1].direction, 3);
    assert_eq!(geometry.pieces[2].direction, 2);
    assert_eq!(geometry.pieces[3].direction, 0);
    assert_eq!(geometry.bounds.min_x, -670);
    assert_eq!(geometry.bounds.min_z, 797);
    let mut following = bootstrap.random;
    assert_eq!(
        following.next_int_bound(fixture.next_draw[0]).unwrap(),
        fixture.next_draw[1]
    );
}
