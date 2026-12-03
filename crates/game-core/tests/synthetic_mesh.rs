use rustcraft_core::{
    debug_world::{BlockQuery, SYNTHETIC_AIR},
    debug_world::{MeshBuildError, SYNTHETIC_STONE, SyntheticFlatWorld, WorldMesh},
    world::BlockPos,
};
use std::collections::BTreeSet;

#[test]
fn flat_fixture_culls_interior_and_world_bottom_faces_with_stable_mesh_view() {
    let world = SyntheticFlatWorld::new();
    let mesh = WorldMesh::build(&world, 576).unwrap();
    assert_eq!(mesh.vertices().len(), 576);
    assert_eq!(mesh.vertices().len() % 3, 0);
    assert_eq!(mesh.origin(), BlockPos::new(-4, 0, -4));
    assert_eq!(mesh.source_revision(), world.revision());
    assert!(!mesh.is_stale(&world));

    let view = mesh.view();
    assert_eq!(view.origin, mesh.origin());
    assert_eq!(view.vertices, mesh.vertices());
    assert_eq!(mesh.draw_command().mesh, view);
    assert!(mesh.vertices().iter().all(|vertex| {
        (0.0..=1.0).contains(&vertex.uv[0]) && (0.0..=1.0).contains(&vertex.uv[1])
    }));
    assert_eq!(
        WorldMesh::build(&world, 576).unwrap().vertices(),
        mesh.vertices()
    );
}

#[test]
fn one_interior_cube_emits_six_outward_wound_unit_faces() {
    let mut world = SyntheticFlatWorld::empty();
    world
        .set_block(BlockPos::new(0, 1, 0), SYNTHETIC_STONE)
        .unwrap();
    let mesh = WorldMesh::build(&world, 36).unwrap();
    assert_eq!(mesh.vertices().len(), 36);

    let block_center = [4.5_f32, 1.5, 4.5];
    let mut face_seen = [false; 6];
    for triangle in mesh.vertices().chunks_exact(3) {
        let a = triangle[0].position;
        let b = triangle[1].position;
        let c = triangle[2].position;
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let normal = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let centroid = [
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ];
        let outward = [
            centroid[0] - block_center[0],
            centroid[1] - block_center[1],
            centroid[2] - block_center[2],
        ];
        let dot = normal[0] * outward[0] + normal[1] * outward[1] + normal[2] * outward[2];
        assert!(dot > 0.0, "triangle winding points inward: {triangle:?}");
        let axis = if normal[0] != 0.0 {
            0
        } else if normal[1] != 0.0 {
            1
        } else {
            2
        };
        let direction = usize::from(normal[axis] > 0.0);
        face_seen[axis * 2 + direction] = true;
    }
    assert!(face_seen.into_iter().all(|seen| seen));
}

#[test]
fn vertex_budget_fails_without_returning_a_partial_mesh_and_mutations_stale_old_meshes() {
    let mut world = SyntheticFlatWorld::new();
    assert_eq!(
        WorldMesh::build(&world, 575).err(),
        Some(MeshBuildError::VertexBudgetExceeded)
    );
    assert_eq!(
        WorldMesh::build(&world, usize::MAX).err(),
        Some(MeshBuildError::VertexBudgetTooLarge)
    );
    let mesh = WorldMesh::build(&world, 576).unwrap();
    world
        .set_block(
            BlockPos::new(0, 0, 0),
            rustcraft_core::debug_world::SYNTHETIC_AIR,
        )
        .unwrap();
    assert!(mesh.is_stale(&world));
}

#[test]
fn deterministic_edit_patterns_match_an_independent_exposed_face_reference() {
    for seed in 0..12_i32 {
        let mut world = SyntheticFlatWorld::empty();
        for y in 0..4_i32 {
            for z in 0..8_i32 {
                for x in 0..8_i32 {
                    let pattern = (x * 31 + y * 17 + z * 13 + seed * 7 + x * z) % 11;
                    if pattern < 4 {
                        world
                            .set_block(BlockPos::new(x - 4, y, z - 4), SYNTHETIC_STONE)
                            .unwrap();
                    }
                }
            }
        }

        let expected = reference_exposed_faces(&world);
        let mesh = WorldMesh::build(&world, 9_216).unwrap();
        let actual = emitted_face_centers(&mesh);
        assert_eq!(
            actual.len(),
            mesh.vertices().len() / 6,
            "duplicate face: seed={seed}"
        );
        assert_eq!(actual, expected, "face mismatch: seed={seed}");
    }
}

fn reference_exposed_faces(world: &SyntheticFlatWorld) -> BTreeSet<(i32, i32, i32, u8)> {
    let directions = [
        (-1, 0, 0, 0),
        (1, 0, 0, 1),
        (0, -1, 0, 2),
        (0, 1, 0, 3),
        (0, 0, -1, 4),
        (0, 0, 1, 5),
    ];
    let mut faces = BTreeSet::new();
    for y in 0..4_i32 {
        for z in 0..8_i32 {
            for x in 0..8_i32 {
                let block = BlockPos::new(x - 4, y, z - 4);
                let BlockQuery::Loaded(state) = world.block(block) else {
                    continue;
                };
                if state == SYNTHETIC_AIR {
                    continue;
                }
                for (dx, dy, dz, face) in directions {
                    let neighbor = block.offset_checked(dx, dy, dz).unwrap();
                    let visible = match world.block(neighbor) {
                        BlockQuery::Loaded(neighbor_state) => neighbor_state == SYNTHETIC_AIR,
                        BlockQuery::Unloaded => true,
                        BlockQuery::OutOfBounds => false,
                    };
                    if visible {
                        faces.insert((
                            block.x * 2 + 1 + dx,
                            block.y * 2 + 1 + dy,
                            block.z * 2 + 1 + dz,
                            face,
                        ));
                    }
                }
            }
        }
    }
    faces
}

fn emitted_face_centers(mesh: &WorldMesh) -> BTreeSet<(i32, i32, i32, u8)> {
    let mut faces = BTreeSet::new();
    let origin = mesh.origin();
    for quad in mesh.vertices().chunks_exact(6) {
        let corners = [
            quad[0].position,
            quad[1].position,
            quad[2].position,
            quad[5].position,
        ];
        let a = corners[0];
        let b = corners[1];
        let c = corners[2];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let normal = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let axis = if normal[0] != 0.0 {
            0
        } else if normal[1] != 0.0 {
            1
        } else {
            2
        };
        let face = (axis * 2 + usize::from(normal[axis] > 0.0)) as u8;
        let center = [
            corners.iter().map(|point| point[0]).sum::<f32>() / 4.0 + origin.x as f32,
            corners.iter().map(|point| point[1]).sum::<f32>() / 4.0 + origin.y as f32,
            corners.iter().map(|point| point[2]).sum::<f32>() / 4.0 + origin.z as f32,
        ];
        faces.insert((
            (center[0] * 2.0).round() as i32,
            (center[1] * 2.0).round() as i32,
            (center[2] * 2.0).round() as i32,
            face,
        ));
    }
    faces
}
