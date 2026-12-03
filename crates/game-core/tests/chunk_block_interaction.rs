use rustcraft_core::{
    blocks::BlockState,
    chunk_mesh::ChunkMesh,
    chunks::{ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome},
    debug_world::SYNTHETIC_AIR,
    math::{DVec3, Ray, RayError, RayFace},
    world::{BlockPos, ChunkPos},
};
use serde_json::Value;

use rustcraft_core::block_interaction::{
    BlockInteractionError, break_chunk_block, place_chunk_block, ray_trace_chunk_blocks,
};

const STONE: BlockState = BlockState::from_raw(1);

fn ready_oracle_world(blocks: &[[i32; 3]]) -> (ChunkStore, ChunkHandle) {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(9, 9, 9 * 4096, 9)).unwrap();
    let mut center = None;
    for z in -1..=1 {
        for x in -1..=1 {
            let position = ChunkPos::new(x, z);
            let handle = chunks.request_chunk(position).unwrap();
            if position == ChunkPos::new(0, 0) {
                center = Some(handle);
            }
        }
    }
    for [x, y, z] in blocks {
        chunks.set_block(BlockPos::new(*x, *y, *z), STONE).unwrap();
    }

    for z in -1..=1 {
        for x in -1..=1 {
            let handle = chunks.request_chunk(ChunkPos::new(x, z)).unwrap();
            chunks.enqueue_generation(handle).unwrap();
        }
    }
    for _ in 0..9 {
        let job = chunks.take_generation_job().unwrap();
        chunks
            .finish_generation_job(job, GenerationOutcome::Succeeded)
            .unwrap();
        for lifecycle in [
            ChunkLifecycle::Lighting,
            ChunkLifecycle::MeshPending,
            ChunkLifecycle::Ready,
        ] {
            chunks.advance_lifecycle(job.chunk(), lifecycle).unwrap();
        }
    }
    (chunks, center.unwrap())
}

fn face_from_java_id(id: u64) -> RayFace {
    match id {
        0 => RayFace::Down,
        1 => RayFace::Up,
        2 => RayFace::North,
        3 => RayFace::South,
        4 => RayFace::West,
        5 => RayFace::East,
        _ => panic!("invalid 1.5.2 side id {id}"),
    }
}

fn vec3(value: &Value) -> DVec3 {
    DVec3::new(
        value[0].as_f64().unwrap(),
        value[1].as_f64().unwrap(),
        value[2].as_f64().unwrap(),
    )
}

#[test]
fn chunk_ray_trace_matches_the_original_152_oracle_fixture() {
    for line in include_str!("fixtures/mc152-world-ray-trace.json").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let layout: Vec<[i32; 3]> = case["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|block| {
                [
                    block[0].as_i64().unwrap() as i32,
                    block[1].as_i64().unwrap() as i32,
                    block[2].as_i64().unwrap() as i32,
                ]
            })
            .collect();
        let (chunks, _) = ready_oracle_world(&layout);
        let start = vec3(&case["start"]);
        let end = vec3(&case["end"]);
        let ray = Ray::new(
            start,
            DVec3::new(end.x - start.x, end.y - start.y, end.z - start.z),
        )
        .unwrap();
        let direction = ray.direction();
        let hit = ray_trace_chunk_blocks(&chunks, ray, 1.0).unwrap();
        if case["hit"].is_null() {
            assert_eq!(hit, None, "case {}", case["case"]);
            continue;
        }

        let hit = hit.unwrap_or_else(|| panic!("case {} missed", case["case"]));
        assert_eq!(
            hit.block,
            BlockPos::new(
                case["hit"]["block"][0].as_i64().unwrap() as i32,
                case["hit"]["block"][1].as_i64().unwrap() as i32,
                case["hit"]["block"][2].as_i64().unwrap() as i32,
            ),
            "case {}",
            case["case"]
        );
        assert_eq!(
            hit.face,
            face_from_java_id(case["hit"]["face_id"].as_u64().unwrap())
        );
        assert_eq!(hit.state, STONE);
        let expected_point = vec3(&case["hit"]["point"]);
        assert!(
            (hit.point.x - expected_point.x).abs() <= 1.0e-9,
            "case {}",
            case["case"]
        );
        assert!(
            (hit.point.y - expected_point.y).abs() <= 1.0e-9,
            "case {}",
            case["case"]
        );
        assert!(
            (hit.point.z - expected_point.z).abs() <= 1.0e-9,
            "case {}",
            case["case"]
        );
        assert!((0.0..=1.0).contains(&hit.t), "case {}", case["case"]);
        assert!((start.x + direction.x * hit.t - hit.point.x).abs() <= 1.0e-9);
        assert!((start.y + direction.y * hit.t - hit.point.y).abs() <= 1.0e-9);
        assert!((start.z + direction.z * hit.t - hit.point.z).abs() <= 1.0e-9);
    }
}

#[test]
fn chunk_ray_trace_fails_explicitly_on_missing_invalid_or_unsupported_data() {
    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
    let missing = Ray::new(DVec3::new(48.5, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    assert_eq!(
        ray_trace_chunk_blocks(&chunks, missing, 2.0),
        Err(BlockInteractionError::UnloadedChunk)
    );
    let outside_height = Ray::new(DVec3::new(0.5, -1.0, 0.5), DVec3::new(0.0, 1.0, 0.0)).unwrap();
    assert_eq!(
        ray_trace_chunk_blocks(&chunks, outside_height, 3.0),
        Err(BlockInteractionError::OutOfWorldBounds)
    );
    let invalid_range = Ray::new(DVec3::new(0.5, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    assert_eq!(
        ray_trace_chunk_blocks(&chunks, invalid_range, f64::INFINITY),
        Err(BlockInteractionError::Ray(RayError::InvalidRange))
    );

    chunks
        .set_block(BlockPos::new(1, 33, 0), BlockState::from_raw(2))
        .unwrap();
    let unsupported = Ray::new(DVec3::new(1.5, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap();
    assert_eq!(
        ray_trace_chunk_blocks(&chunks, unsupported, 1.0),
        Err(BlockInteractionError::UnsupportedBlockState)
    );
}

#[test]
fn chunk_edits_reject_stale_hits_and_invalidate_the_mesh() {
    let (mut chunks, center) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
    let mesh = ChunkMesh::build(&chunks, center, 2, 4096).unwrap();
    let ray = Ray::new(DVec3::new(0.5, 33.5, 4.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 6.0).unwrap().unwrap();
    assert_eq!(hit.block, BlockPos::new(0, 33, 2));
    assert_eq!(hit.face, RayFace::South);
    assert_eq!(
        place_chunk_block(&mut chunks, hit, STONE),
        Ok(BlockPos::new(0, 33, 3))
    );
    assert!(mesh.is_stale(&chunks));
    assert_eq!(
        chunks.block(BlockPos::new(0, 33, 3)),
        rustcraft_core::chunks::BlockQuery::Loaded(STONE)
    );

    let inside_ray = Ray::new(DVec3::new(0.5, 33.5, 2.5), DVec3::new(0.0, 0.0, 1.0)).unwrap();
    let changed_again = ray_trace_chunk_blocks(&chunks, inside_ray, 2.0)
        .unwrap()
        .unwrap();
    assert_eq!(changed_again.block, BlockPos::new(0, 33, 2));
    assert_eq!(
        place_chunk_block(&mut chunks, changed_again, STONE),
        Err(BlockInteractionError::Occupied)
    );
    assert_eq!(
        place_chunk_block(&mut chunks, changed_again, SYNTHETIC_AIR),
        Err(BlockInteractionError::AirPlacement)
    );

    let stale = ray_trace_chunk_blocks(&chunks, inside_ray, 2.0)
        .unwrap()
        .unwrap();
    chunks.set_block(BlockPos::new(5, 33, 5), STONE).unwrap();
    assert_eq!(
        break_chunk_block(&mut chunks, stale),
        Err(BlockInteractionError::StaleSelection)
    );
}

#[test]
fn current_chunk_selection_can_be_broken_and_reselected_after_the_revision_changes() {
    let (mut chunks, center) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
    let mesh = ChunkMesh::build(&chunks, center, 2, 4096).unwrap();
    let ray = Ray::new(DVec3::new(-2.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    let first = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap().unwrap();
    assert_eq!(break_chunk_block(&mut chunks, first), Ok(()));
    assert_eq!(
        chunks.block(first.block),
        rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
    );
    assert!(mesh.is_stale(&chunks));

    let replacement = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap();
    assert_eq!(replacement, None);
}
