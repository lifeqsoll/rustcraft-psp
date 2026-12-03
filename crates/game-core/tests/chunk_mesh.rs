use std::collections::BTreeSet;

use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::{ChunkMesh, ChunkMeshError, MAX_SECTION_MESH_VERTICES};
use rustcraft_core::chunks::{
    ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

fn store(chunks: usize, sections: usize, section_bytes: usize) -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(
        chunks,
        sections,
        section_bytes,
        chunks,
    ))
    .unwrap()
}

fn make_ready(chunks: &mut ChunkStore, handle: ChunkHandle) {
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for state in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, state).unwrap();
    }
}

fn visible_faces(solids: &[(i32, i32, i32)]) -> BTreeSet<(i32, i32, i32, u8)> {
    let mut faces = BTreeSet::new();
    for &(x, y, z) in solids {
        for (dx, dy, dz, face) in [
            (-1, 0, 0, 0),
            (1, 0, 0, 1),
            (0, -1, 0, 2),
            (0, 1, 0, 3),
            (0, 0, -1, 4),
            (0, 0, 1, 5),
        ] {
            let neighbor = (x + dx, y + dy, z + dz);
            if (0..256).contains(&neighbor.1) && !solids.contains(&neighbor) {
                faces.insert((x, y, z, face));
            }
        }
    }
    faces
}

fn mesh_faces(mesh: &ChunkMesh) -> BTreeSet<(i32, i32, i32, u8)> {
    let mut faces = BTreeSet::new();
    let origin = mesh.origin();
    for vertices in mesh.vertices().chunks_exact(6) {
        let p0 = vertices[0].position;
        let p1 = vertices[1].position;
        let p2 = vertices[2].position;
        let u = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let v = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let normal = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let mut block = [
            origin.x
                + vertices
                    .iter()
                    .map(|vertex| vertex.position[0])
                    .fold(f32::INFINITY, f32::min) as i32,
            origin.y
                + vertices
                    .iter()
                    .map(|vertex| vertex.position[1])
                    .fold(f32::INFINITY, f32::min) as i32,
            origin.z
                + vertices
                    .iter()
                    .map(|vertex| vertex.position[2])
                    .fold(f32::INFINITY, f32::min) as i32,
        ];
        let face = if normal[0].abs() > 0.5 {
            if normal[0] > 0.0 {
                block[0] -= 1;
                1
            } else {
                0
            }
        } else if normal[1].abs() > 0.5 {
            if normal[1] > 0.0 {
                block[1] -= 1;
                3
            } else {
                2
            }
        } else if normal[2] > 0.0 {
            block[2] -= 1;
            5
        } else {
            4
        };
        faces.insert((block[0], block[1], block[2], face));
    }
    faces
}

#[test]
fn chunk_mesh_rejects_unready_chunks_and_empty_sections_are_empty() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, 36),
        Err(ChunkMeshError::ChunkNotReady)
    );

    make_ready(&mut chunks, handle);
    let mesh = ChunkMesh::build(&chunks, handle, 0, 0).unwrap();
    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.view().origin, BlockPos::new(0, 0, 0));
}

#[test]
fn chunk_mesh_culls_shared_faces_and_tracks_block_revision() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(0, 1, 0), BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 0), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 60).unwrap();
    assert_eq!(mesh.vertices().len(), 60);
    assert_eq!(mesh.source_revision(), 2);
    assert!(!mesh.is_stale(&chunks));
    chunks
        .set_block(BlockPos::new(1, 1, 0), BlockState::from_raw(2))
        .unwrap();
    assert!(mesh.is_stale(&chunks));
}

#[test]
fn chunk_mesh_faces_match_an_independent_voxel_reference() {
    let solids = [
        (0, 2, 0),
        (1, 2, 0),
        (1, 3, 0),
        (8, 2, 7),
        (8, 2, 8),
        (15, 2, 15),
    ];
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for &(x, y, z) in &solids {
        chunks
            .set_block(BlockPos::new(x, y, z), BlockState::from_raw(1))
            .unwrap();
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, MAX_SECTION_MESH_VERTICES).unwrap();
    assert_eq!(mesh_faces(&mesh), visible_faces(&solids));
}

#[test]
fn chunk_mesh_keeps_unloaded_chunk_faces_and_culls_ready_neighbors() {
    let mut chunks = store(2, 2, 16_384);
    let left = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 1, 0), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, left);
    let boundary_mesh = ChunkMesh::build(&chunks, left, 0, 36).unwrap();
    assert_eq!(boundary_mesh.vertices().len(), 36);
    assert!(!boundary_mesh.is_stale(&chunks));

    let right = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    assert!(boundary_mesh.is_stale(&chunks));
    chunks
        .set_block(BlockPos::new(16, 1, 0), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, right);
    assert_eq!(
        ChunkMesh::build(&chunks, left, 0, 30)
            .unwrap()
            .vertices()
            .len(),
        30
    );
}

#[test]
fn chunk_mesh_culls_faces_across_section_boundaries() {
    let mut chunks = store(1, 2, 16_384);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(3, 15, 4), BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(BlockPos::new(3, 16, 4), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, 30)
            .unwrap()
            .vertices()
            .len(),
        30
    );
    assert_eq!(
        ChunkMesh::build(&chunks, handle, 1, 30)
            .unwrap()
            .vertices()
            .len(),
        30
    );
}

#[test]
fn negative_chunk_mesh_uses_signed_world_origin_and_local_vertices() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(-1, -1)).unwrap();
    chunks
        .set_block(BlockPos::new(-1, 0, -1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    assert_eq!(mesh.view().origin, BlockPos::new(-16, 0, -16));
    assert_eq!(mesh.vertices().len(), 30);
    assert!(
        mesh.vertices()
            .iter()
            .all(|vertex| vertex.position[0] >= 15.0 && vertex.position[2] >= 15.0)
    );
}

#[test]
fn chunk_mesh_rejects_invalid_section_and_vertex_budgets() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    assert_eq!(
        ChunkMesh::build(&chunks, handle, 16, 36),
        Err(ChunkMeshError::Chunk(ChunkError::InvalidSectionY))
    );
    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, 35),
        Err(ChunkMeshError::VertexBudgetExceeded)
    );
    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, MAX_SECTION_MESH_VERTICES + 1),
        Err(ChunkMeshError::VertexBudgetTooLarge)
    );
}
