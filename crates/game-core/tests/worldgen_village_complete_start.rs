use rustcraft_core::world::ChunkPos;
use rustcraft_core::worldgen::village::{
    VillageBounds, VillageExpandedPieceClass, VillageStartPieceKind, VillageStartPlanPiece,
    generate_village_start_plan,
};

const JAVA_TRACE_1522013: &str = include_str!("fixtures/mc152-village-complete-start-v1.tsv");
const JAVA_TRACE_2434: &str = include_str!("fixtures/mc152-village-complete-start-v2.tsv");

#[derive(Clone, Copy)]
struct BiomeQuery {
    x: i32,
    z: i32,
    radius: i32,
    allowed: bool,
}

struct Piece {
    class: String,
    direction: i32,
    depth: i32,
    bounds: VillageBounds,
}

struct Trace {
    world_seed: i64,
    source_chunk: ChunkPos,
    size: i32,
    biome_queries: Vec<BiomeQuery>,
    pieces: Vec<Piece>,
    alignment: (i32, i32, i32, i32),
    aligned_bounds: VillageBounds,
    following_long: i64,
}

fn parse_trace(java_trace: &str) -> Trace {
    let mut trace = Trace {
        world_seed: 0,
        source_chunk: ChunkPos::new(0, 0),
        size: 0,
        biome_queries: Vec::new(),
        pieces: Vec::new(),
        alignment: (0, 0, 0, 0),
        aligned_bounds: VillageBounds {
            min_x: 0,
            min_y: 0,
            min_z: 0,
            max_x: 0,
            max_y: 0,
            max_z: 0,
        },
        following_long: 0,
    };

    for line in java_trace
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                trace.world_seed = fields[1].parse().unwrap();
                trace.source_chunk =
                    ChunkPos::new(fields[2].parse().unwrap(), fields[3].parse().unwrap());
                trace.size = fields[4].parse().unwrap();
            }
            "BIOME" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                trace.biome_queries.push(BiomeQuery {
                    x: fields[1].parse().unwrap(),
                    z: fields[2].parse().unwrap(),
                    radius: fields[3].parse().unwrap(),
                    allowed: fields[4].parse().unwrap(),
                });
            }
            "PIECE" => {
                assert_eq!(fields.len(), 11, "fixture row: {line}");
                trace.pieces.push(Piece {
                    class: fields[2].to_owned(),
                    direction: fields[3].parse().unwrap(),
                    depth: fields[4].parse().unwrap(),
                    bounds: VillageBounds {
                        min_x: fields[5].parse().unwrap(),
                        min_y: fields[6].parse().unwrap(),
                        min_z: fields[7].parse().unwrap(),
                        max_x: fields[8].parse().unwrap(),
                        max_y: fields[9].parse().unwrap(),
                        max_z: fields[10].parse().unwrap(),
                    },
                });
            }
            "ALIGN" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                trace.alignment = (
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                );
            }
            "ALIGNED" => {
                assert_eq!(fields.len(), 7, "fixture row: {line}");
                trace.aligned_bounds = VillageBounds {
                    min_x: fields[1].parse().unwrap(),
                    min_y: fields[2].parse().unwrap(),
                    min_z: fields[3].parse().unwrap(),
                    max_x: fields[4].parse().unwrap(),
                    max_y: fields[5].parse().unwrap(),
                    max_z: fields[6].parse().unwrap(),
                };
            }
            "RANDOM_NEXT_LONG" => {
                assert_eq!(fields.len(), 2, "fixture row: {line}");
                trace.following_long = fields[1].parse().unwrap();
            }
            _ => panic!("unknown fixture row: {line}"),
        }
    }
    trace
}

fn piece_class(piece: VillageStartPlanPiece) -> (&'static str, i32, i32, VillageBounds) {
    match piece {
        VillageStartPlanPiece::Start(start) => (
            match start.kind {
                VillageStartPieceKind::Root => "ahm",
                VillageStartPieceKind::Road => "ahn",
            },
            start.direction,
            start.depth,
            start.bounds,
        ),
        VillageStartPlanPiece::Expanded(expanded) => (
            match expanded.class {
                VillageExpandedPieceClass::Weighted(class) => class.java_class_id(),
                VillageExpandedPieceClass::FallbackAhf => "ahf",
            },
            expanded.direction,
            expanded.depth,
            expanded.bounds,
        ),
    }
}

fn assert_start_matches_java_trace(java_trace: &str) {
    let trace = parse_trace(java_trace);
    assert!(!trace.biome_queries.is_empty());
    assert!(!trace.pieces.is_empty());

    let mut query_index = 0;
    let mut plan = generate_village_start_plan(
        trace.world_seed,
        trace.source_chunk,
        trace.size,
        |x, z, radius| {
            let query = trace.biome_queries[query_index];
            query_index += 1;
            assert_eq!((x, z, radius), (query.x, query.z, query.radius));
            query.allowed
        },
    )
    .unwrap();

    assert_eq!(query_index, trace.biome_queries.len());
    assert_eq!(plan.pieces.len(), trace.pieces.len());
    assert_eq!(plan.alignment.y_shift, trace.alignment.3);
    assert_eq!(plan.alignment.random_bound, Some(trace.alignment.1));
    assert_eq!(plan.alignment.random_value, Some(trace.alignment.2));
    assert_eq!(trace.alignment.0, 10);
    for (index, (actual, expected)) in plan.pieces.iter().copied().zip(&trace.pieces).enumerate() {
        let (class, direction, depth, bounds) = piece_class(actual);
        assert_eq!(class, expected.class, "piece {index} class");
        assert_eq!(direction, expected.direction, "piece {index} direction");
        assert_eq!(depth, expected.depth, "piece {index} depth");
        assert_eq!(bounds, expected.bounds, "piece {index} bounds");
    }

    assert_eq!(plan.bounds, trace.aligned_bounds);
    assert_eq!(plan.final_random.next_long(), trace.following_long);
}

#[test]
fn village_start_plan_matches_seed_1522013_size_zero_java_trace() {
    assert_start_matches_java_trace(JAVA_TRACE_1522013);
}

#[test]
fn village_start_plan_matches_seed_2434_size_zero_java_trace() {
    assert_start_matches_java_trace(JAVA_TRACE_2434);
}
