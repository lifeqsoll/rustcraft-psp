use rustcraft_core::{
    blocks::BlockState,
    chunk_mesh::ChunkMesh,
    chunks::{
        ChunkBlockWrite, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig,
        GenerationOutcome,
    },
    debug_world::SYNTHETIC_AIR,
    inventory::{BucketKind, CREATIVE_CATALOG, CreativeHotbar},
    math::{DVec3, Ray, RayError, RayFace},
    player::{PlayerController, PlayerInput},
    world::{BlockPos, ChunkPos},
};
use serde_json::Value;

use rustcraft_core::block_interaction::{
    BlockInteractionError, CreativeBucketAction, PlayerInteractionAction, PlayerInteractionInput,
    SURVIVAL_BLOCK_REACH, break_chunk_block, bucket_pickup_kind, place_chunk_block,
    player_interaction_tick, player_interaction_tick_with_stop_on_liquid, prepare_bucket_placement,
    prepare_creative_bucket_action, ray_trace_chunk_blocks,
    ray_trace_chunk_blocks_with_stop_on_liquid,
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

    // Leaves have a non-cube historical collision shape and are not part of
    // the currently verified cube/slab/stair shape set.
    chunks
        .set_block(BlockPos::new(1, 33, 0), BlockState::from_raw(18))
        .unwrap();
    let unsupported = Ray::new(DVec3::new(1.5, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap();
    assert_eq!(
        ray_trace_chunk_blocks(&chunks, unsupported, 1.0),
        Err(BlockInteractionError::UnsupportedBlockState)
    );
}

#[test]
fn chunk_ray_trace_uses_stair_and_slab_selection_shapes() {
    for line in include_str!("fixtures/mc152-partial-block-ray-trace.json").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let (mut chunks, _) = ready_oracle_world(&[]);
        for block in case["blocks"].as_array().unwrap() {
            let position = BlockPos::new(
                block[0].as_i64().unwrap() as i32,
                block[1].as_i64().unwrap() as i32,
                block[2].as_i64().unwrap() as i32,
            );
            let id = block[3].as_u64().unwrap() as u16;
            let metadata = block[4].as_u64().unwrap() as u16;
            chunks
                .set_block(position, BlockState::from_raw(id | (metadata << 12)))
                .unwrap();
        }

        let start = vec3(&case["start"]);
        let end = vec3(&case["end"]);
        let ray = Ray::new(
            start,
            DVec3::new(end.x - start.x, end.y - start.y, end.z - start.z),
        )
        .unwrap();
        let actual = ray_trace_chunk_blocks(&chunks, ray, 1.0).unwrap();
        let Some(expected) = case["hit"].as_object() else {
            assert_eq!(actual, None, "case {}", case["case"]);
            continue;
        };
        let hit = actual.unwrap_or_else(|| panic!("case {} missed", case["case"]));
        assert_eq!(
            hit.block,
            BlockPos::new(
                expected["block"][0].as_i64().unwrap() as i32,
                expected["block"][1].as_i64().unwrap() as i32,
                expected["block"][2].as_i64().unwrap() as i32,
            ),
            "case {}",
            case["case"]
        );
        assert_eq!(
            hit.face,
            face_from_java_id(expected["face_id"].as_u64().unwrap())
        );
        let hit_state = case["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|block| {
                block[0].as_i64().unwrap() as i32 == hit.block.x
                    && block[1].as_i64().unwrap() as i32 == hit.block.y
                    && block[2].as_i64().unwrap() as i32 == hit.block.z
            })
            .unwrap();
        let expected_state = BlockState::from_raw(
            hit_state[3].as_u64().unwrap() as u16 | ((hit_state[4].as_u64().unwrap() as u16) << 12),
        );
        assert_eq!(hit.state, expected_state, "case {}", case["case"]);
        let expected_point = vec3(&expected["point"]);
        assert!((hit.point.x - expected_point.x).abs() <= 1.0e-9);
        assert!((hit.point.y - expected_point.y).abs() <= 1.0e-9);
        assert!((hit.point.z - expected_point.z).abs() <= 1.0e-9);
    }
}

#[test]
fn chunk_ray_trace_uses_wood_slab_metadata_for_upper_and_lower_selection() {
    for line in include_str!("fixtures/mc152-wood-slab-ray-trace.json").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let block = &case["blocks"][0];
        let position = BlockPos::new(
            block[0].as_i64().unwrap() as i32,
            block[1].as_i64().unwrap() as i32,
            block[2].as_i64().unwrap() as i32,
        );
        let state = BlockState::from_raw(
            block[3].as_u64().unwrap() as u16 | ((block[4].as_u64().unwrap() as u16) << 12),
        );
        let (mut chunks, _) = ready_oracle_world(&[]);
        chunks.set_block(position, state).unwrap();

        let start = vec3(&case["start"]);
        let end = vec3(&case["end"]);
        let ray = Ray::new(
            start,
            DVec3::new(end.x - start.x, end.y - start.y, end.z - start.z),
        )
        .unwrap();
        let hit = ray_trace_chunk_blocks(&chunks, ray, 1.0).unwrap();
        if case["hit"].is_null() {
            assert_eq!(hit, None, "case {}", case["case"]);
            continue;
        }

        let hit = hit.unwrap_or_else(|| panic!("case {} missed", case["case"]));
        let expected = &case["hit"];
        assert_eq!(
            hit.block,
            BlockPos::new(
                expected["block"][0].as_i64().unwrap() as i32,
                expected["block"][1].as_i64().unwrap() as i32,
                expected["block"][2].as_i64().unwrap() as i32,
            ),
            "case {}",
            case["case"]
        );
        assert_eq!(hit.state, state, "case {}", case["case"]);
        assert_eq!(
            hit.face,
            face_from_java_id(expected["face_id"].as_u64().unwrap()),
            "case {}",
            case["case"]
        );
        let expected_point = vec3(&expected["point"]);
        assert!((hit.point.x - expected_point.x).abs() <= 1.0e-9);
        assert!((hit.point.y - expected_point.y).abs() <= 1.0e-9);
        assert!((hit.point.z - expected_point.z).abs() <= 1.0e-9);
    }
}

#[test]
fn chunk_ray_trace_matches_original_snow_layer_heights() {
    for line in include_str!("fixtures/mc152-snow-layer-ray-trace.json").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let block = &case["blocks"][0];
        let position = BlockPos::new(
            block[0].as_i64().unwrap() as i32,
            block[1].as_i64().unwrap() as i32,
            block[2].as_i64().unwrap() as i32,
        );
        let state = BlockState::from_raw(
            block[3].as_u64().unwrap() as u16 | ((block[4].as_u64().unwrap() as u16) << 12),
        );
        let (mut chunks, _) = ready_oracle_world(&[]);
        chunks.set_block(position, state).unwrap();

        let start = vec3(&case["start"]);
        let end = vec3(&case["end"]);
        let ray = Ray::new(
            start,
            DVec3::new(end.x - start.x, end.y - start.y, end.z - start.z),
        )
        .unwrap();
        let hit = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap();
        if case["hit"].is_null() {
            assert_eq!(hit, None, "case {}", case["case"]);
            continue;
        }

        let hit = hit.unwrap_or_else(|| panic!("case {} missed", case["case"]));
        let expected = &case["hit"];
        assert_eq!(hit.block, position, "case {}", case["case"]);
        assert_eq!(hit.state, state, "case {}", case["case"]);
        assert_eq!(
            hit.face,
            face_from_java_id(expected["face_id"].as_u64().unwrap()),
            "case {}",
            case["case"]
        );
        let expected_point = vec3(&expected["point"]);
        assert!((hit.point.x - expected_point.x).abs() <= 1.0e-9);
        assert!((hit.point.y - expected_point.y).abs() <= 1.0e-9);
        assert!((hit.point.z - expected_point.z).abs() <= 1.0e-9);
    }
}

#[test]
fn isolated_pane_ray_selection_matches_original_full_block_bounds() {
    let (mut chunks, _) = ready_oracle_world(&[]);
    chunks
        .set_block(BlockPos::new(0, 33, 0), BlockState::from_raw(102))
        .unwrap();
    let ray = Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();

    let hit = ray_trace_chunk_blocks(&chunks, ray, 2.0)
        .unwrap()
        .expect("an isolated 1.5.2 pane uses the full-block selection bounds");

    assert_eq!(hit.block, BlockPos::new(0, 33, 0));
    assert_eq!(hit.state, BlockState::from_raw(102));
    assert_eq!(hit.face, RayFace::West);
    assert_eq!(hit.point, DVec3::new(0.0, 33.5, 0.5));
    assert_eq!(hit.t, 1.0);
}

#[test]
fn torch_ray_trace_uses_original_metadata_selection_bounds() {
    let block = BlockPos::new(0, 33, 0);
    for metadata in 0..=15_u16 {
        let (mut chunks, _) = ready_oracle_world(&[]);
        let torch = BlockState::from_raw(50 | (metadata << 12));
        chunks.set_block(block, torch).unwrap();

        let (hit_ray, miss_ray, expected_face, expected_t) = match metadata & 7 {
            1 => (
                Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap(),
                Ray::new(DVec3::new(-1.0, 33.5, 0.2), DVec3::new(1.0, 0.0, 0.0)).unwrap(),
                RayFace::West,
                1.0,
            ),
            2 => (
                Ray::new(DVec3::new(2.0, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap(),
                Ray::new(DVec3::new(2.0, 33.5, 0.2), DVec3::new(-1.0, 0.0, 0.0)).unwrap(),
                RayFace::East,
                1.0,
            ),
            3 => (
                Ray::new(DVec3::new(0.5, 33.5, -1.0), DVec3::new(0.0, 0.0, 1.0)).unwrap(),
                Ray::new(DVec3::new(0.2, 33.5, -1.0), DVec3::new(0.0, 0.0, 1.0)).unwrap(),
                RayFace::North,
                1.0,
            ),
            4 => (
                Ray::new(DVec3::new(0.5, 33.5, 2.0), DVec3::new(0.0, 0.0, -1.0)).unwrap(),
                Ray::new(DVec3::new(0.2, 33.5, 2.0), DVec3::new(0.0, 0.0, -1.0)).unwrap(),
                RayFace::South,
                1.0,
            ),
            _ => (
                Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap(),
                Ray::new(DVec3::new(-1.0, 33.9, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap(),
                RayFace::West,
                1.0 + f64::from(0.4_f32),
            ),
        };

        let hit = ray_trace_chunk_blocks(&chunks, hit_ray, 3.0)
            .unwrap()
            .unwrap_or_else(|| panic!("torch metadata {metadata} was not selectable"));
        assert_eq!(hit.block, block, "metadata {metadata}");
        assert_eq!(hit.state, torch, "metadata {metadata}");
        assert_eq!(hit.face, expected_face, "metadata {metadata}");
        assert!((hit.t - expected_t).abs() <= 1.0e-9, "metadata {metadata}");
        assert_eq!(
            ray_trace_chunk_blocks(&chunks, miss_ray, 3.0).unwrap(),
            None,
            "torch metadata {metadata} hit outside its selection bounds"
        );
    }
}

#[test]
fn torch_can_be_placed_and_broken_using_its_selection_bounds() {
    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 2]]);
    let stone_ray = Ray::new(DVec3::new(0.5, 33.5, 4.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
    let stone_hit = ray_trace_chunk_blocks(&chunks, stone_ray, 4.0)
        .unwrap()
        .unwrap();
    let torch = BlockState::from_raw(50);
    let placed_torch = BlockState::from_raw(50 | (3_u16 << 12));

    assert_eq!(
        place_chunk_block(&mut chunks, stone_hit, torch),
        Ok(BlockPos::new(0, 33, 3))
    );
    let torch_ray = Ray::new(DVec3::new(0.5, 33.5, 5.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
    let torch_hit = ray_trace_chunk_blocks(&chunks, torch_ray, 4.0)
        .unwrap()
        .unwrap();
    assert_eq!(torch_hit.block, BlockPos::new(0, 33, 3));
    assert_eq!(torch_hit.state, placed_torch);
    assert_eq!(torch_hit.face, RayFace::South);
    assert_eq!(break_chunk_block(&mut chunks, torch_hit), Ok(()));
    assert_eq!(
        chunks.block(BlockPos::new(0, 33, 3)),
        rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
    );
}

#[test]
fn torch_placement_uses_the_legacy_face_metadata() {
    let cases = [
        (
            Ray::new(DVec3::new(0.5, 35.0, 0.5), DVec3::new(0.0, -1.0, 0.0)).unwrap(),
            RayFace::Up,
            BlockPos::new(0, 34, 0),
            5,
        ),
        (
            Ray::new(DVec3::new(0.5, 33.5, -1.0), DVec3::new(0.0, 0.0, 1.0)).unwrap(),
            RayFace::North,
            BlockPos::new(0, 33, -1),
            4,
        ),
        (
            Ray::new(DVec3::new(0.5, 33.5, 2.0), DVec3::new(0.0, 0.0, -1.0)).unwrap(),
            RayFace::South,
            BlockPos::new(0, 33, 1),
            3,
        ),
        (
            Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap(),
            RayFace::West,
            BlockPos::new(-1, 33, 0),
            2,
        ),
        (
            Ray::new(DVec3::new(2.0, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap(),
            RayFace::East,
            BlockPos::new(1, 33, 0),
            1,
        ),
    ];

    for (ray, face, target, metadata) in cases {
        let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
        let hit = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap().unwrap();
        assert_eq!(hit.face, face);
        assert_eq!(
            place_chunk_block(&mut chunks, hit, BlockState::from_raw(50)),
            Ok(target)
        );
        assert_eq!(
            chunks.block(target),
            rustcraft_core::chunks::BlockQuery::Loaded(BlockState::from_raw(50 | (metadata << 12)))
        );
    }

    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
    let underside_ray = Ray::new(DVec3::new(0.5, 32.0, 0.5), DVec3::new(0.0, 1.0, 0.0)).unwrap();
    let underside_hit = ray_trace_chunk_blocks(&chunks, underside_ray, 4.0)
        .unwrap()
        .unwrap();
    assert_eq!(underside_hit.face, RayFace::Down);
    assert_eq!(
        place_chunk_block(&mut chunks, underside_hit, BlockState::from_raw(50)),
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
fn creative_block_edits_cross_chunk_boundary_and_rebuild_both_meshes() {
    let (mut chunks, left) = ready_oracle_world(&[[15, 33, 0]]);
    let right = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let left_before = ChunkMesh::build(&chunks, left, 2, 4096).unwrap();
    let right_before = ChunkMesh::build(&chunks, right, 2, 4096).unwrap();
    assert_eq!(left_before.vertices().len(), 36);
    assert!(right_before.vertices().is_empty());

    let look_from_right =
        Ray::new(DVec3::new(17.5, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, look_from_right, 4.0)
        .unwrap()
        .unwrap();
    assert_eq!(hit.block, BlockPos::new(15, 33, 0));
    assert_eq!(hit.face, RayFace::East);
    assert_eq!(
        place_chunk_block(&mut chunks, hit, STONE),
        Ok(BlockPos::new(16, 33, 0))
    );
    assert_eq!(
        chunks.block(BlockPos::new(16, 33, 0)),
        rustcraft_core::chunks::BlockQuery::Loaded(STONE)
    );
    assert!(left_before.is_stale(&chunks));
    assert!(right_before.is_stale(&chunks));

    let left_after_place = ChunkMesh::build(&chunks, left, 2, 4096).unwrap();
    let right_after_place = ChunkMesh::build(&chunks, right, 2, 4096).unwrap();
    assert_eq!(left_after_place.vertices().len(), 30);
    assert_eq!(right_after_place.vertices().len(), 30);

    let break_ray = Ray::new(DVec3::new(17.5, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap();
    let placed_hit = ray_trace_chunk_blocks(&chunks, break_ray, 4.0)
        .unwrap()
        .unwrap();
    assert_eq!(placed_hit.block, BlockPos::new(16, 33, 0));
    assert_eq!(break_chunk_block(&mut chunks, placed_hit), Ok(()));
    assert_eq!(
        chunks.block(BlockPos::new(16, 33, 0)),
        rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
    );
    assert!(left_after_place.is_stale(&chunks));
    assert!(right_after_place.is_stale(&chunks));

    let left_after_break = ChunkMesh::build(&chunks, left, 2, 4096).unwrap();
    let right_after_break = ChunkMesh::build(&chunks, right, 2, 4096).unwrap();
    assert_eq!(left_after_break.vertices().len(), 36);
    assert!(right_after_break.vertices().is_empty());
}

#[test]
fn creative_placement_preserves_the_selected_block_state() {
    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
    let ray = Ray::new(DVec3::new(0.5, 33.5, 4.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 6.0).unwrap().unwrap();
    let selected = BlockState::from_raw(3);

    assert_eq!(
        place_chunk_block(&mut chunks, hit, selected),
        Ok(BlockPos::new(0, 33, 3))
    );
    assert_eq!(
        chunks.block(BlockPos::new(0, 33, 3)),
        rustcraft_core::chunks::BlockQuery::Loaded(selected)
    );
}

#[test]
fn filled_buckets_prepare_the_correct_flowing_source_at_the_hit_face() {
    let (chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
    let ray = Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap().unwrap();

    let water = prepare_bucket_placement(&chunks, hit, BucketKind::Water).unwrap();
    let lava = prepare_bucket_placement(&chunks, hit, BucketKind::Lava).unwrap();
    assert_eq!(water.position, BlockPos::new(-1, 33, 0));
    assert_eq!(water.state, BlockState::from_raw(8));
    assert_eq!(lava.position, water.position);
    assert_eq!(lava.state, BlockState::from_raw(10));
    assert_eq!(
        prepare_bucket_placement(&chunks, hit, BucketKind::Empty),
        Err(BlockInteractionError::EmptyBucketPlacement)
    );
}

#[test]
fn empty_bucket_pickup_matches_java_material_and_zero_level_checks() {
    for id in [8_u16, 9] {
        assert_eq!(
            bucket_pickup_kind(BlockState::from_raw(id)),
            Some(BucketKind::Water)
        );
        assert_eq!(
            bucket_pickup_kind(BlockState::from_raw(id | (1 << 12))),
            None
        );
    }
    for id in [10_u16, 11] {
        assert_eq!(
            bucket_pickup_kind(BlockState::from_raw(id)),
            Some(BucketKind::Lava)
        );
        assert_eq!(
            bucket_pickup_kind(BlockState::from_raw(id | (1 << 12))),
            None
        );
    }
    assert_eq!(bucket_pickup_kind(STONE), None);
}

#[test]
fn creative_empty_bucket_pickup_removes_source_but_keeps_empty_item() {
    let source = BlockPos::new(0, 33, 0);
    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
    chunks.set_block(source, BlockState::from_raw(8)).unwrap();
    let ray = Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    let hit = ray_trace_chunk_blocks_with_stop_on_liquid(&chunks, ray, 4.0, true)
        .unwrap()
        .unwrap();

    let prepared = prepare_creative_bucket_action(&chunks, hit, BucketKind::Empty).unwrap();

    assert_eq!(prepared.held_bucket_after, BucketKind::Empty);
    assert_eq!(
        prepared.action,
        CreativeBucketAction::PickedUp(BucketKind::Water)
    );
    assert_eq!(
        prepared.edit,
        ChunkBlockWrite::new(source, BlockState::from_raw(0))
    );
}

#[test]
fn bucket_ray_can_hit_source_liquids_without_changing_normal_targeting() {
    let source = BlockPos::new(0, 33, 0);
    for id in [8_u16, 9, 10, 11] {
        let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
        let state = BlockState::from_raw(id);
        chunks.set_block(source, state).unwrap();
        let ray = Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();

        assert_eq!(ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap(), None);
        assert_eq!(
            ray_trace_chunk_blocks_with_stop_on_liquid(&chunks, ray, 4.0, true)
                .unwrap()
                .unwrap()
                .state,
            state
        );

        chunks
            .set_block(source, BlockState::from_raw(id | (1 << 12)))
            .unwrap();
        assert_eq!(
            ray_trace_chunk_blocks_with_stop_on_liquid(&chunks, ray, 4.0, true).unwrap(),
            None,
            "flowing liquid id={id} should not become a bucket ray target"
        );
    }
}

#[test]
fn empty_bucket_use_resolves_liquid_target_without_changing_normal_interactions() {
    let source = BlockPos::new(0, 33, 0);
    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
    chunks.set_block(source, BlockState::from_raw(8)).unwrap();
    let player = PlayerController::new(DVec3::new(0.5, 33.5, -1.0)).unwrap();
    let use_input = PlayerInteractionInput {
        attack_pressed: false,
        use_pressed: true,
    };

    assert_eq!(
        player_interaction_tick(&chunks, &player, use_input, 4.0)
            .unwrap()
            .action,
        PlayerInteractionAction::None
    );
    let bucket_use =
        player_interaction_tick_with_stop_on_liquid(&chunks, &player, use_input, 4.0, true)
            .unwrap();
    let PlayerInteractionAction::Use(hit) = bucket_use.action else {
        panic!("empty bucket should resolve a source-liquid target");
    };
    assert_eq!(hit.block, source);
    assert_eq!(hit.state, BlockState::from_raw(8));
}

#[test]
fn creative_filled_bucket_places_source_but_keeps_filled_item() {
    let (chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
    let ray = Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap().unwrap();

    for (bucket, action) in [
        (
            BucketKind::Water,
            CreativeBucketAction::Placed(BucketKind::Water),
        ),
        (
            BucketKind::Lava,
            CreativeBucketAction::Placed(BucketKind::Lava),
        ),
    ] {
        let prepared = prepare_creative_bucket_action(&chunks, hit, bucket).unwrap();

        assert_eq!(prepared.held_bucket_after, bucket);
        assert_eq!(prepared.action, action);
        assert_eq!(prepared.edit.position, BlockPos::new(-1, 33, 0));
        assert_eq!(
            prepared.edit.state,
            BlockState::from_raw(match bucket {
                BucketKind::Water => 8,
                BucketKind::Lava => 10,
                BucketKind::Empty => unreachable!(),
            })
        );
    }
}

#[test]
fn creative_empty_bucket_rejects_non_source_without_world_edit() {
    let (chunks, _) = ready_oracle_world(&[[0, 33, 0]]);
    let ray = Ray::new(DVec3::new(-1.0, 33.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 4.0).unwrap().unwrap();

    assert_eq!(
        prepare_creative_bucket_action(&chunks, hit, BucketKind::Empty),
        Err(BlockInteractionError::BucketSourceNotFound)
    );
}

#[test]
fn creative_placement_uses_the_selected_stack_without_decrementing_it() {
    let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
    let ray = Ray::new(DVec3::new(0.5, 33.5, 4.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 6.0).unwrap().unwrap();
    let mut hotbar = CreativeHotbar::default();
    hotbar.select(2).unwrap();
    let selected = hotbar.selected_stack().unwrap();

    assert_eq!(
        place_chunk_block(&mut chunks, hit, selected.block_state().unwrap(),),
        Ok(BlockPos::new(0, 33, 3))
    );
    assert_eq!(hotbar.selected_stack(), Some(selected));
    assert_eq!(selected.count(), 64);
}

#[test]
fn all_blocks_in_the_current_creative_catalog_are_placeable() {
    for expected in CREATIVE_CATALOG {
        let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
        let ray = Ray::new(DVec3::new(0.5, 33.5, 4.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
        let hit = ray_trace_chunk_blocks(&chunks, ray, 6.0).unwrap().unwrap();
        let target = BlockPos::new(0, 33, 3);
        let placed = if expected.legacy_id().raw() == 50 {
            BlockState::from_raw(50 | (3_u16 << 12))
        } else {
            expected
        };
        assert_eq!(place_chunk_block(&mut chunks, hit, expected), Ok(target));
        assert_eq!(
            chunks.block(target),
            rustcraft_core::chunks::BlockQuery::Loaded(placed),
            "legacy_id={}",
            expected.legacy_id().raw()
        );
    }
}

#[test]
fn creative_panes_can_be_placed_targeted_and_mined() {
    for state in [BlockState::from_raw(101), BlockState::from_raw(102)] {
        let (mut chunks, _) = ready_oracle_world(&[[0, 33, 0], [0, 33, 2]]);
        let setup_ray = Ray::new(DVec3::new(0.5, 33.5, 4.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
        let support = ray_trace_chunk_blocks(&chunks, setup_ray, 6.0)
            .unwrap()
            .unwrap();
        let pane_position = place_chunk_block(&mut chunks, support, state).unwrap();
        assert_eq!(pane_position, BlockPos::new(0, 33, 3));
        assert_eq!(
            chunks.block(pane_position),
            rustcraft_core::chunks::BlockQuery::Loaded(state)
        );

        let pane_ray = Ray::new(DVec3::new(0.5, 33.5, 5.0), DVec3::new(0.0, 0.0, -1.0)).unwrap();
        let pane_hit = ray_trace_chunk_blocks(&chunks, pane_ray, 6.0)
            .unwrap()
            .expect("placed pane should remain targetable beside its support block");
        assert_eq!(pane_hit.block, pane_position);
        assert_eq!(pane_hit.state, state);
        break_chunk_block(&mut chunks, pane_hit).unwrap();
        assert_eq!(
            chunks.block(pane_position),
            rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
        );
    }
}

#[test]
fn creative_panes_can_be_placed_and_mined_across_a_chunk_boundary() {
    for state in [BlockState::from_raw(101), BlockState::from_raw(102)] {
        let (mut chunks, _) = ready_oracle_world(&[[15, 33, 0]]);
        let eastward_ray =
            Ray::new(DVec3::new(18.5, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap();
        let support = ray_trace_chunk_blocks(&chunks, eastward_ray, 6.0)
            .unwrap()
            .unwrap();
        assert_eq!(support.block, BlockPos::new(15, 33, 0));

        let pane_position = place_chunk_block(&mut chunks, support, state).unwrap();
        assert_eq!(pane_position, BlockPos::new(16, 33, 0));
        let pane_ray = Ray::new(DVec3::new(18.5, 33.5, 0.5), DVec3::new(-1.0, 0.0, 0.0)).unwrap();
        let pane_hit = ray_trace_chunk_blocks(&chunks, pane_ray, 6.0)
            .unwrap()
            .expect("pane placed over the region edge remains targetable");
        assert_eq!(pane_hit.block, pane_position);
        assert_eq!(pane_hit.state, state);

        break_chunk_block(&mut chunks, pane_hit).unwrap();
        assert_eq!(
            chunks.block(pane_position),
            rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
        );
    }
}

#[test]
fn connected_fence_uses_original_bounds_for_selection_and_mining() {
    let (mut chunks, _) = ready_oracle_world(&[]);
    let fence = BlockPos::new(2, 33, 2);
    chunks.set_block(fence, BlockState::from_raw(85)).unwrap();
    chunks.set_block(BlockPos::new(3, 33, 2), STONE).unwrap();

    // Vanilla selects with FenceBlock's extended state bounds, including the
    // empty mid-height span beside an east-connected rail.
    let ray = Ray::new(DVec3::new(2.9, 33.7, 0.0), DVec3::new(0.0, 0.0, 1.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 4.0)
        .unwrap()
        .expect("the connected fence bounds should be targetable");
    assert_eq!(hit.block, fence);
    assert_eq!(hit.state, BlockState::from_raw(85));

    break_chunk_block(&mut chunks, hit).unwrap();
    assert_eq!(
        chunks.block(fence),
        rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
    );
}

#[test]
fn stair_selection_hit_survives_a_visual_corner_neighbor_change() {
    let (mut chunks, _) = ready_oracle_world(&[]);
    let stair = BlockPos::new(15, 33, 0);
    chunks.set_block(stair, BlockState::from_raw(67)).unwrap();
    let ray = Ray::new(DVec3::new(15.75, 33.75, -1.0), DVec3::new(0.0, 0.0, 1.0)).unwrap();
    let hit = ray_trace_chunk_blocks(&chunks, ray, 2.0).unwrap().unwrap();
    assert_eq!(hit.block, stair);

    chunks
        .set_block(
            BlockPos::new(16, 33, 0),
            BlockState::from_raw(67 | (2_u16 << 12)),
        )
        .unwrap();
    assert_eq!(break_chunk_block(&mut chunks, hit), Ok(()));
    assert_eq!(
        chunks.block(stair),
        rustcraft_core::chunks::BlockQuery::Loaded(SYNTHETIC_AIR)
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

fn set_player_angle(player: &mut PlayerController, yaw_units: i32, pitch_units: i32) {
    let mut yaw_remaining = yaw_units;
    let mut pitch_remaining = pitch_units;
    while yaw_remaining != 0 || pitch_remaining != 0 {
        let yaw_delta = yaw_remaining.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let pitch_delta = pitch_remaining.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        player
            .tick(PlayerInput::new(0, 0, yaw_delta, pitch_delta))
            .unwrap();
        yaw_remaining -= i32::from(yaw_delta);
        pitch_remaining -= i32::from(pitch_delta);
    }
}

#[test]
fn player_look_direction_matches_minecraft_152_reference_vectors() {
    for line in include_str!("fixtures/mc152-player-look-vectors.csv")
        .lines()
        .skip(1)
    {
        let fields: Vec<_> = line.split(',').collect();
        let yaw_units = fields[1].parse::<i32>().unwrap();
        let pitch_units = fields[2].parse::<i32>().unwrap();
        let expected = [
            fields[3].parse::<f64>().unwrap(),
            fields[4].parse::<f64>().unwrap(),
            fields[5].parse::<f64>().unwrap(),
        ];
        let mut player = PlayerController::new(DVec3::new(4.5, 33.5, -2.5)).unwrap();
        set_player_angle(&mut player, yaw_units, pitch_units);
        let ray = player.look_ray().unwrap();
        let actual = ray.direction();
        for (axis, (observed, expected)) in [actual.x, actual.y, actual.z]
            .into_iter()
            .zip(expected)
            .enumerate()
        {
            assert!(
                (observed - expected).abs() <= 2.0e-6,
                "case {} axis {axis}: {observed} != {expected}",
                fields[0]
            );
        }
        assert_eq!(ray.origin(), DVec3::new(4.5, 33.5, -2.5));
    }
}

#[test]
fn player_input_edges_route_attack_and_use_intents_from_current_look() {
    let (chunks, _) = ready_oracle_world(&[[0, 33, 2]]);
    let player = PlayerController::new(DVec3::new(0.5, 33.5, 0.5)).unwrap();
    let selection = player_interaction_tick(
        &chunks,
        &player,
        PlayerInteractionInput {
            attack_pressed: false,
            use_pressed: false,
        },
        4.5,
    )
    .unwrap();
    let hit = selection.target.unwrap();
    assert_eq!(hit.block, BlockPos::new(0, 33, 2));
    assert_eq!(selection.action, PlayerInteractionAction::None);

    let use_edge = player_interaction_tick(
        &chunks,
        &player,
        PlayerInteractionInput {
            attack_pressed: false,
            use_pressed: true,
        },
        4.5,
    )
    .unwrap();
    assert_eq!(use_edge.target, Some(hit));
    assert_eq!(use_edge.action, PlayerInteractionAction::Use(hit));

    let held_without_new_edge = player_interaction_tick(
        &chunks,
        &player,
        PlayerInteractionInput {
            attack_pressed: false,
            use_pressed: false,
        },
        4.5,
    )
    .unwrap();
    assert_eq!(held_without_new_edge.action, PlayerInteractionAction::None);

    let attack_edge = player_interaction_tick(
        &chunks,
        &player,
        PlayerInteractionInput {
            attack_pressed: true,
            use_pressed: false,
        },
        4.5,
    )
    .unwrap();
    assert_eq!(attack_edge.target, Some(hit));
    assert_eq!(attack_edge.action, PlayerInteractionAction::Attack(hit));
}

#[test]
fn player_block_input_rejects_simultaneous_edit_edges_without_mutation() {
    let (chunks, _) = ready_oracle_world(&[[0, 33, 2]]);
    let player = PlayerController::new(DVec3::new(0.5, 33.5, 0.5)).unwrap();
    assert_eq!(
        player_interaction_tick(
            &chunks,
            &player,
            PlayerInteractionInput {
                attack_pressed: true,
                use_pressed: true,
            },
            4.5,
        ),
        Err(BlockInteractionError::ConflictingPresses)
    );
    assert_eq!(
        chunks.block(BlockPos::new(0, 33, 2)),
        rustcraft_core::chunks::BlockQuery::Loaded(STONE)
    );
}

#[test]
fn survival_player_block_reach_includes_a_hit_exactly_at_four_point_five_blocks() {
    let (chunks, _) = ready_oracle_world(&[[0, 33, 5], [0, 33, 6]]);
    let player = PlayerController::new(DVec3::new(0.5, 33.5, 0.5)).unwrap();
    let selection = player_interaction_tick(
        &chunks,
        &player,
        PlayerInteractionInput {
            attack_pressed: false,
            use_pressed: false,
        },
        SURVIVAL_BLOCK_REACH,
    )
    .unwrap();
    assert_eq!(selection.target.unwrap().block, BlockPos::new(0, 33, 5));
}
