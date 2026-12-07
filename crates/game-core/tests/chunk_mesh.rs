use std::collections::{BTreeSet, HashMap};

use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::{
    ChunkMesh, ChunkMeshError, ChunkMeshYRange, MAX_SECTION_MESH_VERTICES,
    section_may_depend_on_block_edit,
};
use rustcraft_core::chunks::{
    ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome,
    LIGHT_NIBBLE_BYTES, LightChannel,
};
use rustcraft_core::debug_world::ChunkBackedDebugScene;
use rustcraft_core::math::{Aabb, DVec3};
use rustcraft_core::texture_atlas::TextureTile;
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

#[test]
fn block_edit_invalidation_covers_adjacent_chunks_and_sections() {
    let edit = BlockPos::new(15, 15, 15);

    assert!(section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(0, 0),
        0
    ));
    assert!(section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(1, 0),
        0
    ));
    assert!(section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(0, 1),
        0
    ));
    assert!(section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(1, 1),
        1
    ));
    assert!(!section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(2, 1),
        1
    ));
    assert!(!section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(1, 1),
        2
    ));
}

#[test]
fn block_edit_invalidation_respects_negative_chunk_coordinates() {
    let edit = BlockPos::new(-1, 16, -1);

    assert!(section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(-1, -1),
        1
    ));
    assert!(section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(0, 0),
        1
    ));
    assert!(!section_may_depend_on_block_edit(
        edit,
        ChunkPos::new(-2, -1),
        1
    ));
}

#[test]
fn block_edit_mesh_rebuild_scope_is_bounded_at_chunk_and_section_edges() {
    // Match the runtime's radius-two 5x5 visible chunk window centered at 0,0.
    let affected_sections = |edited: BlockPos| {
        let mut affected = Vec::new();
        for chunk_z in -2..=2 {
            for chunk_x in -2..=2 {
                let chunk = ChunkPos::new(chunk_x, chunk_z);
                for section_y in 0..16 {
                    if section_may_depend_on_block_edit(edited, chunk, section_y) {
                        affected.push((chunk_x, chunk_z, section_y));
                    }
                }
            }
        }
        affected
    };

    assert_eq!(
        affected_sections(BlockPos::new(8, 40, 8)),
        [(0, 0, 2)],
        "an interior edit queues one section"
    );
    assert_eq!(
        affected_sections(BlockPos::new(15, 40, 8)),
        [(0, 0, 2), (1, 0, 2)],
        "an edit at a chunk edge queues both chunks"
    );
    assert_eq!(
        affected_sections(BlockPos::new(-1, 40, -1)),
        [(-1, -1, 2), (0, -1, 2), (-1, 0, 2), (0, 0, 2)],
        "negative-coordinate chunk edges use the same bounded scope"
    );
    assert_eq!(
        affected_sections(BlockPos::new(15, 15, 15)),
        [
            (0, 0, 0),
            (0, 0, 1),
            (1, 0, 0),
            (1, 0, 1),
            (0, 1, 0),
            (0, 1, 1),
            (1, 1, 0),
            (1, 1, 1),
        ],
        "a three-axis corner edit queues four chunks across two sections"
    );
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

type FluidOraclePlacement = (i32, i32, i32, u16);
type FluidOracleCase = (&'static str, &'static [FluidOraclePlacement]);

fn java_152_liquid_vertices(case: &str) -> Vec<[f32; 8]> {
    let mut vertices = Vec::new();
    let mut expected_count = None;
    for line in include_str!("fixtures/mc152_fluid_mesh_vertices_v1.tsv").lines() {
        let mut fields = line.split('\t');
        match fields.next() {
            Some("CASE") if fields.next() == Some(case) => {
                let _emitted = fields.next().expect("emitted flag");
                expected_count = Some(
                    fields
                        .next()
                        .expect("vertex count")
                        .parse::<usize>()
                        .expect("valid vertex count"),
                );
            }
            Some("V") if fields.next() == Some(case) => {
                let _index = fields.next().expect("vertex index");
                let x = fields.next().expect("x").parse().expect("valid x");
                let y = fields.next().expect("y").parse().expect("valid y");
                let z = fields.next().expect("z").parse().expect("valid z");
                let u = fields.next().expect("u").parse().expect("valid u");
                let v = fields.next().expect("v").parse().expect("valid v");
                let red = fields.next().expect("red").parse().expect("valid red");
                let green = fields.next().expect("green").parse().expect("valid green");
                let blue = fields.next().expect("blue").parse().expect("valid blue");
                vertices.push([x, y, z, u, v, red, green, blue]);
            }
            _ => {}
        }
    }
    let expected_count = expected_count.unwrap_or_else(|| panic!("missing Java fluid case {case}"));
    assert_eq!(
        vertices.len(),
        expected_count,
        "incomplete Java fixture case {case}"
    );
    vertices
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

type TileFace = (u8, i32, i32, i32);

fn half_grid(value: f32) -> i32 {
    (value * 2.0).round() as i32
}

fn mesh_tile_faces(mesh: &ChunkMesh) -> BTreeSet<TileFace> {
    let mut faces = BTreeSet::new();
    let origin = mesh.origin();
    for quad in mesh.vertices().chunks_exact(6) {
        let p0 = quad[0].position;
        let p1 = quad[1].position;
        let p2 = quad[2].position;
        let u = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let v = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let normal = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let (face, normal_axis, u_axis, v_axis) = if normal[0].abs() > 0.0001 {
            if normal[0] > 0.0 {
                (1, 0, 2, 1)
            } else {
                (0, 0, 2, 1)
            }
        } else if normal[1].abs() > 0.0001 {
            if normal[1] > 0.0 {
                (3, 1, 0, 2)
            } else {
                (2, 1, 0, 2)
            }
        } else if normal[2] > 0.0 {
            (5, 2, 0, 1)
        } else {
            (4, 2, 0, 1)
        };
        let global = |vertex: &rustcraft_core::mesh::MeshVertex, axis: usize| {
            let world_origin = [origin.x, origin.y, origin.z][axis];
            half_grid(vertex.position[axis] + world_origin as f32)
        };
        let plane = global(&quad[0], normal_axis);
        let u_min = quad
            .iter()
            .map(|vertex| global(vertex, u_axis))
            .min()
            .unwrap();
        let u_max = quad
            .iter()
            .map(|vertex| global(vertex, u_axis))
            .max()
            .unwrap();
        let v_min = quad
            .iter()
            .map(|vertex| global(vertex, v_axis))
            .min()
            .unwrap();
        let v_max = quad
            .iter()
            .map(|vertex| global(vertex, v_axis))
            .max()
            .unwrap();
        for v in v_min..v_max {
            for u in u_min..u_max {
                faces.insert((face, plane, u, v));
            }
        }
    }
    faces
}

fn build_block_scene(blocks: &[(BlockPos, u16)]) -> ChunkMesh {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for &(position, raw_state) in blocks {
        chunks
            .set_block(position, BlockState::from_raw(raw_state))
            .unwrap();
    }
    make_ready(&mut chunks, handle);
    ChunkMesh::build(&chunks, handle, 0, 4096).unwrap()
}

fn build_glass_scene(blocks: &[(BlockPos, u16)]) -> ChunkMesh {
    build_block_scene(blocks)
}

fn build_pane_scene(blocks: &[(BlockPos, u16)]) -> Result<ChunkMesh, ChunkMeshError> {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for &(position, raw_state) in blocks {
        chunks
            .set_block(position, BlockState::from_raw(raw_state))
            .unwrap();
    }
    make_ready(&mut chunks, handle);
    ChunkMesh::build(&chunks, handle, 0, 4096)
}

fn build_fence_scene(blocks: &[(BlockPos, u16)]) -> Result<ChunkMesh, ChunkMeshError> {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for &(position, raw_state) in blocks {
        chunks
            .set_block(position, BlockState::from_raw(raw_state))
            .unwrap();
    }
    make_ready(&mut chunks, handle);
    ChunkMesh::build(&chunks, handle, 0, 4096)
}

#[test]
fn glass_uses_translucent_pass_instead_of_opaque_geometry() {
    let mesh = build_glass_scene(&[(BlockPos::new(1, 1, 1), 20)]);

    assert!(mesh.vertices().is_empty());
    assert!(mesh.cutout_vertices().is_empty());
    assert_eq!(mesh.translucent_vertices().len(), 36);
    assert!(
        mesh.translucent_vertices()
            .iter()
            .all(|vertex| vertex.texture == rustcraft_core::texture_atlas::TextureTile::Glass)
    );
}

#[test]
fn adjacent_glass_blocks_cull_their_shared_translucent_face() {
    let mesh = build_glass_scene(&[(BlockPos::new(1, 1, 1), 20), (BlockPos::new(2, 1, 1), 20)]);

    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.translucent_vertices().len(), 60);
}

#[test]
fn opaque_face_adjacent_to_glass_remains_visible() {
    let mesh = build_glass_scene(&[(BlockPos::new(1, 1, 1), 20), (BlockPos::new(2, 1, 1), 1)]);

    assert_eq!(mesh.vertices().len(), 36);
    assert_eq!(mesh.translucent_vertices().len(), 36);
}

#[test]
fn ice_uses_translucent_pass_and_original_ice_texture() {
    let mesh = build_block_scene(&[(BlockPos::new(1, 1, 1), 79)]);

    assert!(mesh.vertices().is_empty());
    assert!(mesh.cutout_vertices().is_empty());
    assert_eq!(mesh.translucent_vertices().len(), 36);
    assert!(
        mesh.translucent_vertices()
            .iter()
            .all(|vertex| { vertex.texture == rustcraft_core::texture_atlas::TextureTile::Ice })
    );
}

#[test]
fn adjacent_ice_blocks_cull_their_shared_translucent_face() {
    let mesh = build_block_scene(&[(BlockPos::new(1, 1, 1), 79), (BlockPos::new(2, 1, 1), 79)]);

    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.translucent_vertices().len(), 60);
}

#[test]
fn ice_and_glass_keep_both_faces_at_their_translucent_interface() {
    let mesh = build_block_scene(&[(BlockPos::new(1, 1, 1), 79), (BlockPos::new(2, 1, 1), 20)]);

    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.translucent_vertices().len(), 72);
}

#[test]
fn ice_hides_its_face_against_stone_but_stone_keeps_its_face() {
    let mesh = build_block_scene(&[(BlockPos::new(1, 1, 1), 79), (BlockPos::new(2, 1, 1), 1)]);

    assert_eq!(mesh.vertices().len(), 36);
    assert_eq!(mesh.translucent_vertices().len(), 30);
}

#[test]
fn iron_bars_use_the_cutout_pass_and_original_fence_sprite() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 101)])
        .expect("legacy iron bars must produce a pane mesh");

    assert!(mesh.vertices().is_empty());
    assert!(mesh.translucent_vertices().is_empty());
    assert_eq!(mesh.cutout_vertices().len(), 36);
    assert!(
        mesh.cutout_vertices()
            .iter()
            .all(|vertex| vertex.texture as u8 == 91)
    );
}

#[test]
fn glass_panes_use_the_default_alpha_cutout_pass_with_side_and_top_sprites() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 102)])
        .expect("legacy glass panes must produce a pane mesh");

    assert!(mesh.vertices().is_empty());
    assert!(mesh.translucent_vertices().is_empty());
    assert_eq!(mesh.cutout_vertices().len(), 36);
    assert_eq!(
        mesh.cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture as u8 == 92)
            .count(),
        12
    );
    assert_eq!(
        mesh.cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture as u8 == 62)
            .count(),
        24
    );
}

#[test]
fn pane_bounds_extend_to_an_opaque_cardinal_neighbor() {
    let cases = [
        ((-1, 0, 0), [1.0, 1.0, 1.4375], [1.5625, 2.0, 1.5625]),
        ((1, 0, 0), [1.4375, 1.0, 1.4375], [2.0, 2.0, 1.5625]),
        ((0, 0, -1), [1.4375, 1.0, 1.0], [1.5625, 2.0, 1.5625]),
        ((0, 0, 1), [1.4375, 1.0, 1.4375], [1.5625, 2.0, 2.0]),
    ];
    for ((dx, dy, dz), expected_min, expected_max) in cases {
        let mesh = build_pane_scene(&[
            (BlockPos::new(1, 1, 1), 101),
            (BlockPos::new(1 + dx, 1 + dy, 1 + dz), 1),
        ])
        .expect("legacy iron bars next to a full block must mesh");
        let pane_vertices: Vec<_> = mesh
            .cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture as u8 == 91)
            .collect();
        assert!(!pane_vertices.is_empty());

        let min = core::array::from_fn::<_, 3, _>(|axis| {
            pane_vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .fold(f32::INFINITY, f32::min)
        });
        let max = core::array::from_fn::<_, 3, _>(|axis| {
            pane_vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .fold(f32::NEG_INFINITY, f32::max)
        });

        assert_eq!(min, expected_min, "neighbor offset ({dx}, {dy}, {dz})");
        assert_eq!(max, expected_max, "neighbor offset ({dx}, {dy}, {dz})");
    }
}

#[test]
fn identical_adjacent_panes_connect_without_an_internal_end_face() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 101), (BlockPos::new(2, 1, 1), 101)])
        .expect("adjacent legacy panes must mesh");

    assert_eq!(mesh.cutout_vertices().len(), 60);
    assert!(
        mesh.cutout_vertices()
            .iter()
            .all(|vertex| vertex.texture as u8 == 91)
    );
}

#[test]
fn vertically_adjacent_same_panes_cull_shared_faces_like_java_152() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 101), (BlockPos::new(1, 2, 1), 101)])
        .expect("vertically adjacent legacy panes must mesh");

    assert_eq!(mesh.cutout_vertices().len(), 60);
}

#[test]
fn pane_top_face_culling_respects_solid_render_neighbors() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 101), (BlockPos::new(1, 2, 1), 1)])
        .expect("legacy pane next to a solid-render block must mesh");
    let pane_vertices = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 91)
        .count();

    assert_eq!(pane_vertices, 30);
}

#[test]
fn glass_pane_connects_to_the_original_full_glass_block() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 102), (BlockPos::new(2, 1, 1), 20)])
        .expect("glass pane next to full glass must mesh");
    let pane_vertices: Vec<_> = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 92)
        .collect();

    assert!(!pane_vertices.is_empty());
    assert_eq!(
        pane_vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .fold(f32::NEG_INFINITY, f32::max),
        2.0
    );
}

#[test]
fn pane_does_not_connect_to_a_nonopaque_half_slab() {
    let mesh = build_pane_scene(&[(BlockPos::new(1, 1, 1), 101), (BlockPos::new(2, 1, 1), 44)])
        .expect("iron bars next to a half slab must mesh");
    let pane_vertices: Vec<_> = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 91)
        .collect();

    assert_eq!(pane_vertices.len(), 36);
    assert_eq!(
        pane_vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .fold(f32::NEG_INFINITY, f32::max),
        1.5625
    );
}

#[test]
fn pane_connects_to_an_opaque_neighbor_across_a_chunk_boundary() {
    let mut chunks = store(2, 2, 16384);
    let pane_chunk = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east_chunk = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 1, 1), BlockState::from_raw(101))
        .unwrap();
    chunks
        .set_block(BlockPos::new(16, 1, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, pane_chunk);
    make_ready(&mut chunks, east_chunk);

    let mesh = ChunkMesh::build(&chunks, pane_chunk, 0, 4096)
        .expect("pane mesh must read a loaded neighbor chunk");
    let pane_vertices: Vec<_> = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 91)
        .collect();

    assert!(!pane_vertices.is_empty());
    assert_eq!(
        pane_vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .fold(f32::NEG_INFINITY, f32::max),
        16.0
    );
}

#[test]
fn pane_mesh_becomes_stale_when_its_cross_chunk_neighbor_changes() {
    let mut chunks = store(2, 2, 16 * 1024);
    let pane_chunk = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east_chunk = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 1, 1), BlockState::from_raw(101))
        .unwrap();
    make_ready(&mut chunks, pane_chunk);
    make_ready(&mut chunks, east_chunk);

    let mesh = ChunkMesh::build(&chunks, pane_chunk, 0, 4096).unwrap();
    assert!(!mesh.is_stale(&chunks));

    chunks
        .set_block(BlockPos::new(16, 1, 1), BlockState::from_raw(1))
        .unwrap();
    assert!(mesh.is_stale(&chunks));
}

fn reference_tile_faces(shapes: &HashMap<BlockPos, u8>) -> BTreeSet<TileFace> {
    let mut faces = BTreeSet::new();
    let directions = [
        (-1, 0, 0, 0, 0, 2, 1),
        (1, 0, 0, 1, 0, 2, 1),
        (0, -1, 0, 2, 1, 0, 2),
        (0, 1, 0, 3, 1, 0, 2),
        (0, 0, -1, 4, 2, 0, 1),
        (0, 0, 1, 5, 2, 0, 1),
    ];
    for (&block, &shape) in shapes {
        for y in 0..2 {
            for z in 0..2 {
                for x in 0..2 {
                    let bit = 1 << (y * 4 + z * 2 + x);
                    if shape & bit == 0 {
                        continue;
                    }
                    let cell = [x, y, z];
                    for &(dx, dy, dz, face, normal_axis, u_axis, v_axis) in &directions {
                        let mut neighbor_cell = [x + dx, y + dy, z + dz];
                        let occupied = if neighbor_cell.iter().all(|axis| (0..2).contains(axis)) {
                            let neighbor_bit = 1
                                << (neighbor_cell[1] * 4 + neighbor_cell[2] * 2 + neighbor_cell[0]);
                            shape & neighbor_bit != 0
                        } else {
                            let neighbor_pos = block.offset_checked(dx, dy, dz).unwrap();
                            neighbor_cell[0] = if dx < 0 {
                                1
                            } else if dx > 0 {
                                0
                            } else {
                                x
                            };
                            neighbor_cell[1] = if dy < 0 {
                                1
                            } else if dy > 0 {
                                0
                            } else {
                                y
                            };
                            neighbor_cell[2] = if dz < 0 {
                                1
                            } else if dz > 0 {
                                0
                            } else {
                                z
                            };
                            let neighbor_bit = 1
                                << (neighbor_cell[1] * 4 + neighbor_cell[2] * 2 + neighbor_cell[0]);
                            shapes
                                .get(&neighbor_pos)
                                .is_some_and(|mask| mask & neighbor_bit != 0)
                        };
                        if occupied {
                            continue;
                        }
                        let block_axes = [block.x, block.y, block.z];
                        let plane = block_axes[normal_axis] * 2
                            + cell[normal_axis]
                            + i32::from([dx, dy, dz][normal_axis] > 0);
                        faces.insert((
                            face,
                            plane,
                            block_axes[u_axis] * 2 + cell[u_axis],
                            block_axes[v_axis] * 2 + cell[v_axis],
                        ));
                    }
                }
            }
        }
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
fn chunk_mesh_uses_the_legacy_stone_slab_metadata_for_vertical_shape() {
    for (metadata, expected_min, expected_max) in [(0, 0.0, 0.5), (8, 0.5, 1.0)] {
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks
            .set_block(
                BlockPos::new(1, 1, 1),
                BlockState::from_raw(44 | (metadata << 12)),
            )
            .unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 72).unwrap();
        let min_y = mesh
            .vertices()
            .iter()
            .map(|vertex| vertex.position[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = mesh
            .vertices()
            .iter()
            .map(|vertex| vertex.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(min_y, 1.0 + expected_min);
        assert_eq!(max_y, 1.0 + expected_max);
        assert_eq!(mesh.vertices().len(), 36);
    }
}

#[test]
fn chunk_mesh_applies_legacy_directional_shading_to_full_cube_faces() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    assert_eq!(mesh.vertices().len(), 36);
    let mut face_vertex_counts = [0; 6];
    for triangle in mesh.vertices().chunks_exact(3) {
        let axis = (0..3)
            .find(|&axis| {
                triangle[0].position[axis] == triangle[1].position[axis]
                    && triangle[1].position[axis] == triangle[2].position[axis]
            })
            .expect("each cube triangle lies on one block face");
        let minimum = triangle[0].position[axis] == 1.0;
        let (face_index, expected_color) = match (axis, minimum) {
            (0, true) => (0, 0xff99_9999),  // west, 0.6
            (0, false) => (1, 0xff99_9999), // east, 0.6
            (1, true) => (2, 0xff7f_7f7f),  // down, 0.5
            (1, false) => (3, 0xffff_ffff), // up, 1.0
            (2, true) => (4, 0xffcc_cccc),  // north, 0.8
            (2, false) => (5, 0xffcc_cccc), // south, 0.8
            _ => unreachable!(),
        };
        face_vertex_counts[face_index] += 3;
        assert!(triangle.iter().all(|vertex| vertex.color == expected_color));
    }
    assert_eq!(face_vertex_counts, [6; 6]);
}

#[test]
fn chunk_mesh_treats_the_legacy_double_stone_slab_as_a_full_cube() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(43 | (7 << 12)))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    assert_eq!(mesh.vertices().len(), 36);
    assert!(mesh.vertices().iter().all(|vertex| {
        (1.0..=2.0).contains(&vertex.position[0])
            && (1.0..=2.0).contains(&vertex.position[1])
            && (1.0..=2.0).contains(&vertex.position[2])
    }));
}

#[test]
fn chunk_mesh_renders_legacy_wooden_slab_states_with_original_plank_tiles() {
    let cases = [
        (0_u8, TextureTile::OakPlanks, 0.0, 0.5),
        (1, TextureTile::SprucePlanks, 0.0, 0.5),
        (2, TextureTile::BirchPlanks, 0.0, 0.5),
        (3, TextureTile::JunglePlanks, 0.0, 0.5),
        (8, TextureTile::OakPlanks, 0.5, 1.0),
        (9, TextureTile::SprucePlanks, 0.5, 1.0),
        (10, TextureTile::BirchPlanks, 0.5, 1.0),
        (11, TextureTile::JunglePlanks, 0.5, 1.0),
    ];
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for (index, (metadata, _, _, _)) in cases.iter().enumerate() {
        let x = 1 + index as i32 * 2;
        chunks
            .set_block(
                BlockPos::new(x, 1, 1),
                BlockState::from_raw(126 | (u16::from(*metadata) << 12)),
            )
            .unwrap();
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 8 * 36).unwrap();
    for (index, (metadata, tile, expected_min_y, expected_max_y)) in cases.iter().enumerate() {
        let x = (1 + index * 2) as f32;
        let vertices: Vec<_> = mesh
            .vertices()
            .iter()
            .filter(|vertex| vertex.position[0] >= x && vertex.position[0] <= x + 1.0)
            .collect();
        assert_eq!(vertices.len(), 36, "metadata {metadata}");
        assert!(vertices.iter().all(|vertex| vertex.texture == *tile));
        assert_eq!(
            vertices
                .iter()
                .map(|vertex| vertex.position[1])
                .fold(f32::INFINITY, f32::min),
            1.0 + expected_min_y,
            "metadata {metadata} minimum Y"
        );
        assert_eq!(
            vertices
                .iter()
                .map(|vertex| vertex.position[1])
                .fold(f32::NEG_INFINITY, f32::max),
            1.0 + expected_max_y,
            "metadata {metadata} maximum Y"
        );
    }
}

#[test]
fn chunk_mesh_renders_legacy_double_wooden_slabs_as_full_cubes() {
    let cases = [
        (0_u8, TextureTile::OakPlanks),
        (1, TextureTile::SprucePlanks),
        (2, TextureTile::BirchPlanks),
        (3, TextureTile::JunglePlanks),
    ];
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for (index, (metadata, _)) in cases.iter().enumerate() {
        let x = 1 + index as i32 * 3;
        chunks
            .set_block(
                BlockPos::new(x, 1, 1),
                BlockState::from_raw(125 | (u16::from(*metadata) << 12)),
            )
            .unwrap();
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 4 * 36).unwrap();
    for (index, (metadata, tile)) in cases.iter().enumerate() {
        let x = (1 + index * 3) as f32;
        let vertices: Vec<_> = mesh
            .vertices()
            .iter()
            .filter(|vertex| vertex.position[0] >= x && vertex.position[0] <= x + 1.0)
            .collect();
        assert_eq!(vertices.len(), 36, "metadata {metadata}");
        assert!(vertices.iter().all(|vertex| vertex.texture == *tile));
        assert!(
            vertices
                .iter()
                .all(|vertex| (1.0..=2.0).contains(&vertex.position[1]))
        );
    }
}

#[test]
fn wooden_slab_states_reject_unregistered_material_metadata() {
    for (id, metadata) in [
        (125_u16, 4_u8),
        (125, 15),
        (126, 4),
        (126, 7),
        (126, 12),
        (126, 15),
    ] {
        let state = BlockState::from_raw(id | (u16::from(metadata) << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        assert_eq!(
            ChunkMesh::build(&chunks, handle, 0, 36),
            Err(ChunkMeshError::UnsupportedBlockState(state)),
            "block {id}, metadata {metadata}"
        );
    }
}

#[test]
fn wooden_slab_collision_boxes_follow_upper_half_metadata() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(2, 2, 2), BlockState::from_raw(126))
        .unwrap();
    chunks
        .set_block(
            BlockPos::new(4, 2, 2),
            BlockState::from_raw(126 | (8_u16 << 12)),
        )
        .unwrap();
    make_ready(&mut chunks, handle);

    for (x, expected_min_y, expected_max_y) in [(2.0, 2.0, 2.5), (4.0, 2.5, 3.0)] {
        let query = Aabb::new(DVec3::new(x, 2.0, 2.0), DVec3::new(x + 0.99, 2.99, 2.99)).unwrap();
        let mut output = [Aabb::EMPTY; 2];
        let count =
            ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut output)
                .unwrap();
        assert_eq!(count, 1);
        assert_eq!(output[0].min(), DVec3::new(x, expected_min_y, 2.0));
        assert_eq!(output[0].max(), DVec3::new(x + 1.0, expected_max_y, 3.0));
    }
}

#[test]
fn chunk_mesh_renders_legacy_snow_layer_metadata_in_eighth_block_steps() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for metadata in 0_u16..8 {
        let x = 1 + i32::from(metadata) * 2;
        chunks
            .set_block(
                BlockPos::new(x, 1, 1),
                BlockState::from_raw(78 | (metadata << 12)),
            )
            .unwrap();
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 8 * 36).unwrap();
    for metadata in 0_u16..8 {
        let x = (1 + i32::from(metadata) * 2) as f32;
        let vertices: Vec<_> = mesh
            .vertices()
            .iter()
            .filter(|vertex| vertex.position[0] >= x && vertex.position[0] <= x + 1.0)
            .collect();
        let height = f32::from(metadata + 1) / 8.0;
        assert_eq!(vertices.len(), 36, "metadata {metadata}");
        assert!(
            vertices
                .iter()
                .all(|vertex| vertex.texture == TextureTile::Snow)
        );
        assert_eq!(
            vertices
                .iter()
                .map(|vertex| vertex.position[1])
                .fold(f32::NEG_INFINITY, f32::max),
            1.0 + height,
            "metadata {metadata} top"
        );
    }
}

#[test]
fn snow_mesh_skips_side_faces_against_modeled_normal_cubes_only() {
    for (neighbor, expected_snow_vertices) in [(1_u16, 30_usize), (20, 36), (44, 36), (79, 36)] {
        let mesh = build_block_scene(&[
            (BlockPos::new(1, 1, 1), 78 | (3 << 12)),
            (BlockPos::new(2, 1, 1), neighbor),
        ]);
        let snow_vertices = mesh
            .vertices()
            .iter()
            .filter(|vertex| vertex.texture == TextureTile::Snow)
            .count();

        assert_eq!(
            snow_vertices, expected_snow_vertices,
            "neighbor ID {neighbor}"
        );
    }
}

#[test]
fn snow_layer_uvs_match_legacy_block_renderer_faces_and_height_crop() {
    let triangle_order = [0, 1, 2, 0, 2, 3];

    for metadata in [0_u16, 3, 7] {
        let height = f32::from(metadata + 1) / 8.0;
        let state = BlockState::from_raw(78 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "metadata {metadata}");
        let expected_corners = [
            // BlockFace::ALL: West, East, Down, Up, North, South.
            [
                [0.0, 1.0],
                [1.0, 1.0],
                [1.0, 1.0 - height],
                [0.0, 1.0 - height],
            ],
            [[0.0, 0.0], [1.0, 0.0], [1.0, height], [0.0, height]],
            [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            [
                [0.0, 1.0],
                [1.0, 1.0],
                [1.0, 1.0 - height],
                [0.0, 1.0 - height],
            ],
            [
                [0.0, 1.0],
                [1.0, 1.0],
                [1.0, 1.0 - height],
                [0.0, 1.0 - height],
            ],
        ];

        for (face_index, corners) in expected_corners.into_iter().enumerate() {
            let actual: Vec<_> = mesh.vertices()[face_index * 6..face_index * 6 + 6]
                .iter()
                .map(|vertex| vertex.uv)
                .collect();
            let expected: Vec<_> = triangle_order
                .iter()
                .map(|corner| corners[*corner])
                .collect();
            assert_eq!(
                actual, expected,
                "metadata {metadata}, face index {face_index}"
            );
        }
    }
}

#[test]
fn snow_layer_keeps_shared_faces_against_snow_and_stairs() {
    let snow = BlockState::from_raw(78 | (3 << 12));
    for (neighbor, expected_snow_vertices) in [
        (BlockState::from_raw(78 | (6 << 12)), 72_usize),
        (BlockState::from_raw(53), 36),
    ] {
        let mesh = build_block_scene(&[
            (BlockPos::new(1, 1, 1), snow.raw()),
            (BlockPos::new(2, 1, 1), neighbor.raw()),
        ]);
        let snow_vertices = mesh
            .vertices()
            .iter()
            .filter(|vertex| vertex.texture == TextureTile::Snow)
            .count();

        assert_eq!(
            snow_vertices,
            expected_snow_vertices,
            "neighbor state {:#06x}",
            neighbor.raw()
        );
    }
}

#[test]
fn snow_layer_always_keeps_its_top_face_visible_like_java_152() {
    for metadata in 0_u16..=7 {
        let mesh = build_block_scene(&[
            (BlockPos::new(1, 1, 1), 78 | (metadata << 12)),
            (BlockPos::new(1, 2, 1), 1),
        ]);
        let snow_vertices = mesh
            .vertices()
            .iter()
            .filter(|vertex| vertex.texture == TextureTile::Snow)
            .count();

        assert_eq!(snow_vertices, 36, "metadata {metadata}");
    }
}

#[test]
fn snow_layer_collision_height_tracks_layer_metadata() {
    for metadata in 0_u16..8 {
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks
            .set_block(
                BlockPos::new(2, 2, 2),
                BlockState::from_raw(78 | (metadata << 12)),
            )
            .unwrap();
        make_ready(&mut chunks, handle);

        let query = Aabb::new(DVec3::new(2.0, 2.0, 2.0), DVec3::new(2.99, 2.99, 2.99)).unwrap();
        let mut output = [Aabb::EMPTY; 2];
        let count =
            ChunkBackedDebugScene::collision_shapes_in_chunk_store(&chunks, query, &mut output)
                .unwrap();
        let height = f64::from(metadata) / 8.0;
        assert_eq!(count, 1, "metadata {metadata}");
        assert_eq!(output[0].min(), DVec3::new(2.0, 2.0, 2.0));
        assert_eq!(output[0].max(), DVec3::new(3.0, 2.0 + height, 3.0));
    }
}

#[test]
fn saved_world_cube_and_fluid_shapes_match_the_152_collision_oracle() {
    let fixture = include_str!("fixtures/mc152-saved-world-collision-shapes.csv");
    let rows: Vec<_> = fixture
        .lines()
        .skip(1)
        .map(|line| line.split(',').collect::<Vec<_>>())
        .collect();
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let mut blocks = Vec::new();
    let mut full_cube_count = 0;
    let mut fluid_count = 0;

    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.len(), 8);
        let legacy_id = row[0].parse::<u16>().unwrap();
        let position = BlockPos::new(1 + (index as i32 % 4) * 3, 1, 1 + (index as i32 / 4) * 3);
        chunks
            .set_block(position, BlockState::from_raw(legacy_id))
            .unwrap();
        blocks.push((position, row));
        if row[1] == "full_cube" {
            full_cube_count += 1;
        }
        if matches!(legacy_id, 8..=11) {
            fluid_count += 1;
        }
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, (full_cube_count + fluid_count) * 36).unwrap();
    assert_eq!(mesh.vertices().len(), full_cube_count * 36);
    let mut collision_shapes = [Aabb::EMPTY; 2];
    for (position, row) in blocks {
        let query = Aabb::new(
            DVec3::new(
                f64::from(position.x) + 0.1,
                f64::from(position.y) + 0.1,
                f64::from(position.z) + 0.1,
            ),
            DVec3::new(
                f64::from(position.x) + 0.9,
                f64::from(position.y) + 0.9,
                f64::from(position.z) + 0.9,
            ),
        )
        .unwrap();
        let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(
            &chunks,
            query,
            &mut collision_shapes,
        )
        .unwrap();
        if row[1] == "null" {
            assert_eq!(count, 0, "legacy block ID {}", row[0]);
            continue;
        }

        assert_eq!(count, 1, "legacy block ID {}", row[0]);
        let expected: Vec<f64> = row[2..8]
            .iter()
            .map(|value| value.parse().unwrap())
            .collect();
        let shape = collision_shapes[0];
        let actual = [
            shape.min().x,
            shape.min().y,
            shape.min().z,
            shape.max().x,
            shape.max().y,
            shape.max().z,
        ];
        let origin = [
            f64::from(position.x),
            f64::from(position.y),
            f64::from(position.z),
        ];
        for axis in 0..6 {
            let expected_world = expected[axis] + origin[axis % 3];
            assert_eq!(
                actual[axis], expected_world,
                "legacy block ID {} axis {axis}",
                row[0]
            );
        }
    }
}

#[test]
fn chunk_mesh_matches_original_stair_masks_for_all_directions_and_stair_ids() {
    let stair_ids = [53, 67, 108, 109, 114, 128, 134, 135, 136, 156];
    let expected_direction_masks = [0xaf, 0x5f, 0xcf, 0x3f, 0xfa, 0xf5, 0xfc, 0xf3];
    let positions = [
        BlockPos::new(1, 4, 1),
        BlockPos::new(4, 4, 1),
        BlockPos::new(7, 4, 1),
        BlockPos::new(10, 4, 1),
        BlockPos::new(1, 4, 4),
        BlockPos::new(4, 4, 4),
        BlockPos::new(7, 4, 4),
        BlockPos::new(10, 4, 4),
        BlockPos::new(1, 4, 7),
        BlockPos::new(4, 4, 7),
        BlockPos::new(7, 4, 7),
        BlockPos::new(10, 4, 7),
        BlockPos::new(1, 4, 10),
        BlockPos::new(4, 4, 10),
        BlockPos::new(7, 4, 10),
        BlockPos::new(10, 4, 10),
        BlockPos::new(13, 4, 1),
        BlockPos::new(13, 4, 4),
    ];
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let mut expected = HashMap::new();
    for (index, id) in stair_ids.into_iter().enumerate() {
        let position = positions[index];
        chunks
            .set_block(position, BlockState::from_raw(id))
            .unwrap();
        expected.insert(position, 0xaf);
    }
    for (metadata, &shape) in expected_direction_masks.iter().enumerate() {
        let position = positions[10 + metadata];
        chunks
            .set_block(
                position,
                BlockState::from_raw(67 | ((metadata as u16) << 12)),
            )
            .unwrap();
        expected.insert(position, shape);
    }
    let adjacent_cube = BlockPos::new(11, 4, 1);
    chunks
        .set_block(adjacent_cube, BlockState::from_raw(1))
        .unwrap();
    expected.insert(adjacent_cube, u8::MAX);
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 4096).unwrap();
    let actual = mesh_tile_faces(&mesh);
    let reference = reference_tile_faces(&expected);
    assert!(
        actual.difference(&reference).next().is_none()
            && reference.difference(&actual).next().is_none(),
        "mesh-only: {:?}; reference-only: {:?}",
        actual.difference(&reference).collect::<Vec<_>>(),
        reference.difference(&actual).collect::<Vec<_>>(),
    );
}

#[test]
fn chunk_mesh_matches_original_stair_inner_and_outer_corner_masks() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let expected: HashMap<BlockPos, u8> = HashMap::from([
        (BlockPos::new(3, 4, 3), 0x8f), // lower outer corner, metadata 0 + 2
        (BlockPos::new(4, 4, 3), 0xcf),
        (BlockPos::new(8, 4, 3), 0xef), // lower inner corner
        (BlockPos::new(7, 4, 3), 0xcf),
        (BlockPos::new(3, 4, 8), 0xf8), // upper outer corner, metadata 4 + 6
        (BlockPos::new(4, 4, 8), 0xfc),
        (BlockPos::new(8, 4, 8), 0xfe), // upper inner corner
        (BlockPos::new(7, 4, 8), 0xfc),
    ]);
    for (&position, &shape) in &expected {
        let metadata = match shape {
            0x8f | 0xcf | 0xef => {
                if position.x == 3 || position.x == 8 {
                    0
                } else {
                    2
                }
            }
            0xf8 | 0xfc | 0xfe => {
                if position.x == 3 || position.x == 8 {
                    4
                } else {
                    6
                }
            }
            _ => unreachable!(),
        };
        chunks
            .set_block(
                position,
                BlockState::from_raw(67 | ((metadata as u16) << 12)),
            )
            .unwrap();
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 2048).unwrap();
    assert_eq!(mesh_tile_faces(&mesh), reference_tile_faces(&expected));
}

#[test]
fn chunk_mesh_honors_original_stair_corner_blockers_and_half_matching() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let states = [
        (BlockPos::new(3, 4, 3), 0, 0xaf), // exact metadata blocks outer corner
        (BlockPos::new(4, 4, 3), 2, 0xcf),
        (BlockPos::new(3, 4, 2), 0, 0xaf),
        (BlockPos::new(8, 4, 3), 0, 0xaf), // blocked inner corner
        (BlockPos::new(7, 4, 3), 2, 0xcf),
        (BlockPos::new(8, 4, 4), 0, 0xaf),
        (BlockPos::new(13, 4, 3), 0, 0x8f), // blocker metadata must match exactly
        (BlockPos::new(14, 4, 3), 2, 0xcf),
        (BlockPos::new(13, 4, 2), 8, 0xaf),
        (BlockPos::new(3, 4, 8), 0, 0xaf), // opposite half does not connect
        (BlockPos::new(4, 4, 8), 6, 0xfc),
    ];
    let mut expected = HashMap::new();
    for (position, metadata, shape) in states {
        chunks
            .set_block(
                position,
                BlockState::from_raw(67 | ((metadata as u16) << 12)),
            )
            .unwrap();
        expected.insert(position, shape);
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 4096).unwrap();
    let actual = mesh_tile_faces(&mesh);
    let reference = reference_tile_faces(&expected);
    assert!(
        actual.difference(&reference).next().is_none()
            && reference.difference(&actual).next().is_none(),
        "mesh-only: {:?}; reference-only: {:?}",
        actual.difference(&reference).collect::<Vec<_>>(),
        reference.difference(&actual).collect::<Vec<_>>(),
    );
}

#[test]
fn chunk_mesh_culls_only_the_slab_covered_half_of_a_full_block_face() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(44))
        .unwrap();
    chunks
        .set_block(BlockPos::new(2, 1, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 96).unwrap();
    let mut lower_shared_quads = 0;
    let mut upper_shared_quads = 0;
    for quad in mesh.vertices().chunks_exact(6) {
        if quad.iter().any(|vertex| vertex.position[0] != 2.0) {
            continue;
        }
        let min_y = quad
            .iter()
            .map(|vertex| vertex.position[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = quad
            .iter()
            .map(|vertex| vertex.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        if min_y == 1.0 && max_y == 1.5 {
            lower_shared_quads += 1;
        }
        if min_y == 1.5 && max_y == 2.0 {
            upper_shared_quads += 1;
        }
    }
    assert_eq!(lower_shared_quads, 0);
    assert_eq!(upper_shared_quads, 1);
    assert_eq!(mesh.vertices().len(), 66);
}

#[test]
fn chunk_mesh_rejects_block_states_without_a_verified_shape() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        // Leaves have a non-cube shape that this verified set does not cover.
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(18))
        .unwrap();
    make_ready(&mut chunks, handle);

    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, 128),
        Err(ChunkMeshError::UnsupportedBlockState(BlockState::from_raw(
            18
        )))
    );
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
        .set_block(BlockPos::new(1, 1, 0), BlockState::from_raw(0))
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

    let mesh = ChunkMesh::build(&chunks, handle, 0, 4096).unwrap();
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
fn chunk_mesh_ignores_remote_edits_in_adjacent_chunks_but_tracks_boundary_edits() {
    let mut chunks = store(2, 2, 16_384);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 1, 8), BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(BlockPos::new(16, 1, 8), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, west);
    make_ready(&mut chunks, east);

    let mesh = ChunkMesh::build(&chunks, west, 0, 4096).unwrap();
    assert!(!mesh.is_stale(&chunks));

    chunks
        .set_block(BlockPos::new(30, 1, 8), BlockState::from_raw(1))
        .unwrap();
    assert!(
        !mesh.is_stale(&chunks),
        "an edit 14 blocks inside the adjacent chunk cannot change this mesh"
    );

    chunks
        .set_block(BlockPos::new(16, 1, 8), BlockState::from_raw(0))
        .unwrap();
    assert!(
        mesh.is_stale(&chunks),
        "a boundary edit changes the shared face"
    );
}

#[test]
fn chunk_mesh_ignores_block_edits_in_unrelated_sections_of_its_chunk() {
    let mut chunks = store(1, 4, 32_768);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(4, 4, 4), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 4096).unwrap();
    chunks
        .set_block(BlockPos::new(4, 36, 4), BlockState::from_raw(1))
        .unwrap();
    assert!(
        !mesh.is_stale(&chunks),
        "a block edit 32 layers above this mesh cannot change its vertices"
    );

    chunks
        .set_block(BlockPos::new(4, 5, 4), BlockState::from_raw(1))
        .unwrap();
    assert!(
        mesh.is_stale(&chunks),
        "an edit in the source section must invalidate it"
    );
}

#[test]
fn chunk_mesh_tracks_block_edits_across_a_vertical_section_face() {
    let mut chunks = store(1, 2, 16_384);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(4, 16, 4), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 1, 4096).unwrap();
    assert_eq!(mesh.vertices().len(), 36);
    chunks
        .set_block(BlockPos::new(4, 15, 4), BlockState::from_raw(1))
        .unwrap();
    assert!(mesh.is_stale(&chunks));
}

#[test]
fn chunk_mesh_vertical_revision_scope_matches_the_two_block_dependency_radius() {
    for edited_y in 0..48 {
        let mut chunks = store(1, 3, 24_576);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        let edited = BlockPos::new(8, edited_y, 8);
        chunks.set_block(edited, BlockState::from_raw(1)).unwrap();
        make_ready(&mut chunks, handle);
        let meshes: Vec<_> = (0..3)
            .map(|section_y| ChunkMesh::build(&chunks, handle, section_y, 4096).unwrap())
            .collect();

        chunks.set_block(edited, BlockState::from_raw(2)).unwrap();
        for (section_y, mesh) in meshes.iter().enumerate() {
            assert_eq!(
                mesh.is_stale(&chunks),
                section_may_depend_on_block_edit(edited, ChunkPos::new(0, 0), section_y as u8),
                "edit at y={edited_y} should invalidate section {section_y} exactly"
            );
        }
    }
}

#[test]
fn chunk_mesh_boundary_tokens_cover_all_neighbor_directions() {
    for (dx, dz) in [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ] {
        let mut chunks = store(2, 2, 16_384);
        let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        let neighbor_position = ChunkPos::new(dx, dz);
        let neighbor = chunks.request_chunk(neighbor_position).unwrap();
        make_ready(&mut chunks, center);
        make_ready(&mut chunks, neighbor);

        let mesh = ChunkMesh::build(&chunks, center, 0, 4096).unwrap();
        let remote = BlockPos::new(dx * 16 + 8, 4, dz * 16 + 8);
        chunks.set_block(remote, BlockState::from_raw(1)).unwrap();
        assert!(
            !mesh.is_stale(&chunks),
            "remote edit in neighbor ({dx},{dz}) must not invalidate this mesh"
        );

        let mesh = ChunkMesh::build(&chunks, center, 0, 4096).unwrap();
        let local_x = match dx {
            -1 => 15,
            1 => 0,
            _ => 8,
        };
        let local_z = match dz {
            -1 => 15,
            1 => 0,
            _ => 8,
        };
        let boundary = BlockPos::new(dx * 16 + local_x, 4, dz * 16 + local_z);
        chunks.set_block(boundary, BlockState::from_raw(1)).unwrap();
        assert!(
            mesh.is_stale(&chunks),
            "boundary edit in neighbor ({dx},{dz}) must invalidate this mesh"
        );
    }
}

fn approximate_vertex_sets(vertices: &[[f32; 5]]) -> Vec<[f32; 5]> {
    const EPSILON: f32 = 0.000_1;
    let mut unique = Vec::new();
    for &vertex in vertices {
        if !unique.iter().any(|known: &[f32; 5]| {
            known
                .iter()
                .zip(vertex)
                .all(|(left, right)| (left - right).abs() <= EPSILON)
        }) {
            unique.push(vertex);
        }
    }
    unique
}

fn approximate_shaded_vertex_sets(vertices: &[[f32; 8]]) -> Vec<[f32; 8]> {
    const EPSILON: f32 = 0.000_1;
    let mut unique = Vec::new();
    for &vertex in vertices {
        if !unique.iter().any(|known: &[f32; 8]| {
            known
                .iter()
                .zip(vertex)
                .all(|(left, right)| (left - right).abs() <= EPSILON)
        }) {
            unique.push(vertex);
        }
    }
    unique
}

#[test]
fn liquid_mesh_vertices_match_the_minecraft_152_render_oracle() {
    let cases: [FluidOracleCase; 11] = [
        ("water_source", &[(8, 64, 8, 9)]),
        (
            "water_flow_east",
            &[(8, 64, 8, 8 | (1 << 12)), (9, 64, 8, 9)],
        ),
        ("lava_source", &[(8, 64, 8, 11)]),
        ("water_fall", &[(8, 64, 8, 8 | (8 << 12)), (8, 65, 8, 9)]),
        ("water_source_seam", &[(8, 64, 8, 9), (9, 64, 8, 9)]),
        ("water_lava_seam", &[(8, 64, 8, 9), (9, 64, 8, 11)]),
        (
            "water_flow_south",
            &[(8, 64, 8, 8 | (1 << 12)), (8, 64, 9, 9)],
        ),
        (
            "water_flow_west",
            &[(8, 64, 8, 8 | (1 << 12)), (7, 64, 8, 9)],
        ),
        (
            "water_level_gradient",
            &[
                (8, 64, 8, 8 | (4 << 12)),
                (8, 64, 7, 8 | (1 << 12)),
                (9, 64, 8, 8 | (7 << 12)),
                (8, 64, 9, 8 | (2 << 12)),
                (7, 64, 8, 8 | (8 << 12)),
            ],
        ),
        (
            "water_stone_occlusion",
            &[(8, 64, 8, 9), (8, 64, 7, 1), (8, 63, 8, 1)],
        ),
        (
            "lava_flow_east",
            &[(8, 64, 8, 10 | (2 << 12)), (9, 64, 8, 11)],
        ),
    ];

    for (case, placements) in cases {
        let mut chunks = store(1, 16, 16 * 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        for &(x, y, z, raw_state) in placements {
            chunks
                .set_block(BlockPos::new(x, y, z), BlockState::from_raw(raw_state))
                .unwrap();
        }
        make_ready(&mut chunks, handle);
        let mesh = ChunkMesh::build(&chunks, handle, 4, 512).unwrap();
        let rust_vertices = mesh.translucent_vertices();
        let java_vertices = java_152_liquid_vertices(case);
        let rust_vertices: Vec<_> = rust_vertices
            .iter()
            .map(|vertex| {
                [
                    vertex.position[0],
                    vertex.position[1],
                    vertex.position[2],
                    vertex.uv[0],
                    vertex.uv[1],
                    ((vertex.color >> 16) & 0xff) as f32 / 255.0,
                    ((vertex.color >> 8) & 0xff) as f32 / 255.0,
                    (vertex.color & 0xff) as f32 / 255.0,
                ]
            })
            .collect();
        let java_vertices: Vec<_> = java_vertices
            .iter()
            .map(|vertex| {
                [
                    vertex[0],
                    vertex[1] - 64.0,
                    vertex[2],
                    vertex[3],
                    vertex[4],
                    vertex[5],
                    vertex[6],
                    vertex[7],
                ]
            })
            .collect();
        let rust_positions_uv: Vec<_> = rust_vertices
            .iter()
            .map(|vertex| [vertex[0], vertex[1], vertex[2], vertex[3], vertex[4]])
            .collect();
        let java_positions_uv: Vec<_> = java_vertices
            .iter()
            .map(|vertex| [vertex[0], vertex[1], vertex[2], vertex[3], vertex[4]])
            .collect();
        let rust_unique = approximate_vertex_sets(&rust_positions_uv);
        let java_unique = approximate_vertex_sets(&java_positions_uv);
        let rust_shaded_unique = approximate_shaded_vertex_sets(&rust_vertices);
        let java_shaded_unique = approximate_shaded_vertex_sets(&java_vertices);
        assert_eq!(
            rust_unique.len(),
            java_unique.len(),
            "{case}: unique Rust/Java position+UV vertex count differs"
        );
        assert_eq!(
            rust_shaded_unique.len(),
            java_shaded_unique.len(),
            "{case}: unique Rust/Java shaded vertex count differs"
        );
        for expected in &java_shaded_unique {
            let has_matching_color = rust_shaded_unique.iter().any(|actual| {
                actual[..5]
                    .iter()
                    .zip(&expected[..5])
                    .all(|(left, right)| (left - right).abs() <= 0.000_1)
                    && actual[5..]
                        .iter()
                        .zip(&expected[5..])
                        .all(|(left, right)| (left - right).abs() <= 1.0 / 255.0)
            });
            assert!(
                has_matching_color,
                "{case}: missing Java position/UV/color tuple {expected:?}"
            );
        }
        for expected in &java_unique {
            let nearest = rust_unique.iter().min_by(|left, right| {
                let left_distance = left
                    .iter()
                    .zip(expected)
                    .map(|(left, right)| (left - right).abs())
                    .sum::<f32>();
                let right_distance = right
                    .iter()
                    .zip(expected)
                    .map(|(left, right)| (left - right).abs())
                    .sum::<f32>();
                left_distance.total_cmp(&right_distance)
            });
            assert!(
                rust_unique.iter().any(|actual| {
                    actual
                        .iter()
                        .zip(expected)
                        .all(|(left, right)| (left - right).abs() <= 0.000_1)
                }),
                "{case}: missing Java 1.5.2 vertex {expected:?}; nearest Rust vertex {nearest:?}"
            );
        }
    }
}

#[test]
fn isolated_water_block_emits_original_layered_top_and_side_mesh() {
    let mut chunks = store(1, 16, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 8), BlockState::from_raw(9))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 4, 512).unwrap();

    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.translucent_vertices().len(), 36);
    assert!(
        mesh.translucent_vertices()
            .iter()
            .any(|vertex| (0.6973..=0.6976).contains(&vertex.position[1]))
    );
    assert!(
        mesh.translucent_vertices()[12..]
            .iter()
            .all(|vertex| vertex.uv[0] <= 0.5001 && vertex.uv[1] <= 0.5001)
    );
}

#[test]
fn same_material_water_neighbors_hide_the_shared_side() {
    let mut chunks = store(1, 16, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 8), BlockState::from_raw(9))
        .unwrap();
    chunks
        .set_block(BlockPos::new(9, 64, 8), BlockState::from_raw(8))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 4, 512).unwrap();

    assert_eq!(mesh.translucent_vertices().len(), 60);
}

#[test]
fn flowing_water_uses_the_flow_tile_for_its_surface() {
    let mut chunks = store(1, 16, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 8), BlockState::from_raw(8 | (1 << 12)))
        .unwrap();
    chunks
        .set_block(BlockPos::new(9, 64, 8), BlockState::from_raw(8))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 4, 512).unwrap();

    assert_eq!(mesh.translucent_vertices().len(), 60);
    assert!(
        mesh.translucent_vertices()[..6]
            .iter()
            .all(|vertex| vertex.texture == TextureTile::WaterFlow)
    );
    assert!(
        mesh.translucent_vertices()[..6]
            .iter()
            .all(|vertex| vertex.uv.iter().all(|uv| (0.0..=1.0).contains(uv)))
    );
}

#[test]
fn water_keeps_its_side_visible_against_glass_and_ice() {
    let mut chunks = store(1, 16, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 8), BlockState::from_raw(9))
        .unwrap();
    chunks
        .set_block(BlockPos::new(9, 64, 8), BlockState::from_raw(20))
        .unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 9), BlockState::from_raw(79))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 4, 512).unwrap();

    assert_eq!(mesh.translucent_vertices().len(), 108);
    assert_eq!(
        mesh.translucent_vertices()
            .iter()
            .filter(|vertex| vertex.texture == TextureTile::WaterFlow)
            .count(),
        24,
        "water retains all four sides while glass and ice meshes are also emitted"
    );
}

#[test]
fn isolated_lava_uses_its_original_still_and_flowing_texture_tiles() {
    let mut chunks = store(1, 16, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 8), BlockState::from_raw(11))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 4, 512).unwrap();

    assert_eq!(mesh.translucent_vertices().len(), 36);
    assert!(
        mesh.translucent_vertices()[..12]
            .iter()
            .all(|vertex| vertex.texture == TextureTile::LavaStill)
    );
    assert!(
        mesh.translucent_vertices()[12..]
            .iter()
            .all(|vertex| vertex.texture == TextureTile::LavaFlow)
    );
}

#[test]
fn chunk_mesh_boundary_tokens_cover_exactly_two_horizontal_dependency_blocks() {
    for (dx, dz) in [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ] {
        let mut chunks = store(2, 1, 8192);
        let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        let neighbor = chunks.request_chunk(ChunkPos::new(dx, dz)).unwrap();
        make_ready(&mut chunks, center);
        make_ready(&mut chunks, neighbor);

        let local_x = match dx {
            -1 => 14,
            1 => 1,
            _ => 8,
        };
        let local_z = match dz {
            -1 => 14,
            1 => 1,
            _ => 8,
        };
        let within_radius = BlockPos::new(dx * 16 + local_x, 4, dz * 16 + local_z);
        let mesh = ChunkMesh::build(&chunks, center, 0, 4096).unwrap();
        chunks
            .set_block(within_radius, BlockState::from_raw(1))
            .unwrap();
        assert!(
            mesh.is_stale(&chunks),
            "two-block dependency edge in neighbor ({dx},{dz}) was missed"
        );

        let beyond_radius_x = match dx {
            -1 => 13,
            1 => 2,
            _ => local_x,
        };
        let beyond_radius_z = match dz {
            -1 => 13,
            1 => 2,
            _ => local_z,
        };
        let beyond_radius = BlockPos::new(dx * 16 + beyond_radius_x, 4, dz * 16 + beyond_radius_z);
        let mesh = ChunkMesh::build(&chunks, center, 0, 4096).unwrap();
        chunks
            .set_block(beyond_radius, BlockState::from_raw(1))
            .unwrap();
        assert!(
            !mesh.is_stale(&chunks),
            "three-block remote edit in neighbor ({dx},{dz}) caused a false invalidation"
        );
    }
}

#[test]
fn chunk_mesh_tracks_diagonal_chunks_used_by_neighbor_stair_shapes() {
    let mut chunks = store(3, 3, 24_576);
    let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 4, 15), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, center);
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    chunks
        .set_block(
            BlockPos::new(16, 4, 15),
            BlockState::from_raw(67 | (2 << 12)),
        )
        .unwrap();
    make_ready(&mut chunks, east);

    let mesh = ChunkMesh::build(&chunks, center, 0, 4096).unwrap();
    assert!(!mesh.is_stale(&chunks));

    let southeast = chunks.request_chunk(ChunkPos::new(1, 1)).unwrap();
    chunks
        .set_block(BlockPos::new(16, 4, 16), BlockState::from_raw(67))
        .unwrap();
    make_ready(&mut chunks, southeast);
    assert!(mesh.is_stale(&chunks));
}

#[test]
fn mushroom_blocks_mesh_as_full_cubes_for_all_metadata() {
    for block_id in [39_u16, 40] {
        for metadata in 0_u16..=15 {
            let state = BlockState::from_raw(block_id | (metadata << 12));
            let mut chunks = store(1, 1, 8192);
            let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
            chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
            make_ready(&mut chunks, handle);

            let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
            assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
            assert!(mesh.cutout_vertices().is_empty());
        }
    }
}

#[test]
fn tree_log_blocks_mesh_as_full_cubes_for_all_metadata() {
    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(17 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        assert!(mesh.cutout_vertices().is_empty());
    }
}

#[test]
fn horizontal_log_uvs_match_legacy_152_axis_face_corners() {
    // BlockFace::ALL is ordered West, East, Down, Up, North, South.
    type FaceUvCase = (usize, [[f32; 2]; 4]);
    let cases: &[(u16, &[FaceUvCase])] = &[
        (
            4,
            &[
                (2, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
                (3, [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]),
                (4, [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]),
                (5, [[1.0, 1.0], [1.0, 0.0], [0.0, 0.0], [0.0, 1.0]]),
            ],
        ),
        (
            8,
            &[
                (0, [[1.0, 1.0], [1.0, 0.0], [0.0, 0.0], [0.0, 1.0]]),
                (1, [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]),
            ],
        ),
    ];
    let triangle_order = [0, 1, 2, 0, 2, 3];

    for &(axis, faces) in cases {
        let state = BlockState::from_raw(17 | (axis << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "axis metadata {axis}");

        for &(face_index, corners) in faces {
            let actual: Vec<_> = mesh.vertices()[face_index * 6..face_index * 6 + 6]
                .iter()
                .map(|vertex| vertex.uv)
                .collect();
            let expected: Vec<_> = triangle_order
                .iter()
                .map(|corner| corners[*corner])
                .collect();
            assert_eq!(
                actual, expected,
                "axis metadata {axis}, face index {face_index}"
            );
        }
    }
}

#[test]
fn tnt_blocks_mesh_as_full_cubes_with_legacy_face_materials() {
    use rustcraft_core::texture_atlas::TextureTile;

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(46 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        assert_eq!(
            mesh.vertices()
                .iter()
                .filter(|vertex| vertex.texture == TextureTile::TntTop)
                .count(),
            6,
            "state {:#06x}",
            state.raw()
        );
        assert_eq!(
            mesh.vertices()
                .iter()
                .filter(|vertex| vertex.texture == TextureTile::TntBottom)
                .count(),
            6,
            "state {:#06x}",
            state.raw()
        );
        assert_eq!(
            mesh.vertices()
                .iter()
                .filter(|vertex| vertex.texture == TextureTile::TntSide)
                .count(),
            24,
            "state {:#06x}",
            state.raw()
        );
    }
}

#[test]
fn bookshelf_blocks_mesh_as_full_cubes_with_legacy_face_materials() {
    use rustcraft_core::texture_atlas::TextureTile;

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(47 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        assert_eq!(
            mesh.vertices()
                .iter()
                .filter(|vertex| vertex.texture == TextureTile::OakPlanks)
                .count(),
            12,
            "state {:#06x}",
            state.raw()
        );
        assert_eq!(
            mesh.vertices()
                .iter()
                .filter(|vertex| vertex.texture == TextureTile::BookshelfSide)
                .count(),
            24,
            "state {:#06x}",
            state.raw()
        );
    }
}

#[test]
fn mossy_cobblestone_blocks_mesh_as_full_cubes_with_legacy_material() {
    use rustcraft_core::texture_atlas::TextureTile;

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(48 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        assert!(
            mesh.vertices()
                .iter()
                .all(|vertex| vertex.texture == TextureTile::MossyCobblestone)
        );
    }
}

#[test]
fn crafting_table_blocks_mesh_as_full_cubes_with_legacy_face_materials() {
    use rustcraft_core::texture_atlas::TextureTile;

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(58 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        for (tile, expected_vertices) in [
            (TextureTile::OakPlanks, 6),
            (TextureTile::WorkbenchTop, 6),
            (TextureTile::WorkbenchFront, 6),
            (TextureTile::WorkbenchSide, 18),
        ] {
            assert_eq!(
                mesh.vertices()
                    .iter()
                    .filter(|vertex| vertex.texture == tile)
                    .count(),
                expected_vertices,
                "state {:#06x}, tile {tile:?}",
                state.raw()
            );
        }
    }
}

#[test]
fn sponge_blocks_mesh_as_full_cubes_with_the_legacy_sponge_material() {
    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(19 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        assert!(
            mesh.vertices()
                .iter()
                .all(|vertex| vertex.texture.name() == "sponge")
        );
    }
}

#[test]
fn lapis_block_meshes_as_a_full_cube_with_the_legacy_lapis_material() {
    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(22 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().len(), 36, "state {:#06x}", state.raw());
        assert!(
            mesh.vertices()
                .iter()
                .all(|vertex| vertex.texture.name() == "blockLapis")
        );
    }
}

#[test]
fn glowing_redstone_ore_meshes_as_a_full_cube_with_the_original_redstone_material() {
    let state = BlockState::from_raw(74);
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    assert_eq!(mesh.vertices().len(), 36);
    assert!(
        mesh.vertices()
            .iter()
            .all(|vertex| vertex.texture.name() == "oreRedstone")
    );
}

#[test]
fn snow_block_id_80_meshes_as_a_full_cube_with_the_original_snow_material() {
    let state = BlockState::from_raw(80);
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    assert_eq!(mesh.vertices().len(), 36);
    assert!(
        mesh.vertices()
            .iter()
            .all(|vertex| vertex.texture.name() == "snow")
    );
}

#[test]
fn torches_use_the_legacy_cutout_geometry_and_wall_offsets() {
    // Ordered 24-vertex centered torch fixture from the already-inspected
    // Minecraft 1.5.2 BlockRenderer path. Wall metadata applies the bytecode's
    // distinct top, base, upper-shaft, and leaned-base offsets below.
    let centered_vertices = [
        [1.4375, 1.625, 1.4375],
        [1.4375, 1.625, 1.5625],
        [1.5625, 1.625, 1.5625],
        [1.4375, 1.625, 1.4375],
        [1.5625, 1.625, 1.5625],
        [1.5625, 1.625, 1.4375],
        [1.5625, 1.0, 1.4375],
        [1.5625, 1.0, 1.5625],
        [1.4375, 1.0, 1.5625],
        [1.5625, 1.0, 1.4375],
        [1.4375, 1.0, 1.5625],
        [1.4375, 1.0, 1.4375],
        [1.4375, 2.0, 1.4375],
        [1.4375, 1.0, 1.4375],
        [1.4375, 1.0, 1.5625],
        [1.4375, 2.0, 1.4375],
        [1.4375, 1.0, 1.5625],
        [1.4375, 2.0, 1.5625],
        [1.5625, 2.0, 1.5625],
        [1.5625, 1.0, 1.5625],
        [1.5625, 1.0, 1.4375],
        [1.5625, 2.0, 1.5625],
        [1.5625, 1.0, 1.4375],
        [1.5625, 2.0, 1.4375],
    ];

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(50 | (metadata << 12));
        let mut chunks = store(1, 1, 8192);
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
        make_ready(&mut chunks, handle);

        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert!(mesh.vertices().is_empty(), "state {:#06x}", state.raw());
        let cutout = mesh.cutout_vertices();
        assert_eq!(cutout.len(), 24, "state {:#06x}", state.raw());
        assert!(cutout.iter().all(|vertex| vertex.texture.name() == "torch"));

        let (top_shift, base_shift, shaft_top_shift, shaft_base_shift) = match metadata {
            1 => (
                [-0.25, 0.2, 0.0],
                [-0.5, 0.2, 0.0],
                [-0.1, 0.2, 0.0],
                [-0.5, 0.2, 0.0],
            ),
            2 => (
                [0.25, 0.2, 0.0],
                [0.5, 0.2, 0.0],
                [0.1, 0.2, 0.0],
                [0.5, 0.2, 0.0],
            ),
            3 => (
                [0.0, 0.2, -0.25],
                [0.0, 0.2, -0.5],
                [0.0, 0.2, -0.1],
                [0.0, 0.2, -0.5],
            ),
            4 => (
                [0.0, 0.2, 0.25],
                [0.0, 0.2, 0.5],
                [0.0, 0.2, 0.1],
                [0.0, 0.2, 0.5],
            ),
            _ => ([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]),
        };
        for (index, (actual, centered)) in cutout.iter().zip(centered_vertices).enumerate() {
            let shift = match index {
                0..6 => top_shift,
                6..12 => base_shift,
                _ if centered[1] == 2.0 => shaft_top_shift,
                _ => shaft_base_shift,
            };
            for axis in 0..3 {
                let expected = centered[axis] + shift[axis];
                assert!(
                    (f64::from(actual.position[axis]) - expected).abs() < 0.0001,
                    "metadata {metadata}, ordered vertex {index}, axis {axis}: {} != {expected}",
                    actual.position[axis]
                );
            }
        }
        let expected_uvs = [
            [7.0 / 16.0, 6.0 / 16.0],
            [7.0 / 16.0, 8.0 / 16.0],
            [9.0 / 16.0, 8.0 / 16.0],
            [7.0 / 16.0, 6.0 / 16.0],
            [9.0 / 16.0, 8.0 / 16.0],
            [9.0 / 16.0, 6.0 / 16.0],
            [9.0 / 16.0, 13.0 / 16.0],
            [9.0 / 16.0, 15.0 / 16.0],
            [7.0 / 16.0, 15.0 / 16.0],
            [9.0 / 16.0, 13.0 / 16.0],
            [7.0 / 16.0, 15.0 / 16.0],
            [7.0 / 16.0, 13.0 / 16.0],
            [0.0, 0.0],
            [0.0, 1.0],
            [1.0, 1.0],
            [0.0, 0.0],
            [1.0, 1.0],
            [1.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
            [1.0, 0.0],
            [0.0, 1.0],
            [0.0, 0.0],
        ];
        assert_eq!(
            cutout.iter().map(|vertex| vertex.uv).collect::<Vec<_>>(),
            expected_uvs,
            "metadata {metadata}"
        );
    }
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
fn crossed_plant_mesh_uses_the_original_152_geometry_and_materials() {
    let mut chunks = store(1, 2, 16_384);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let deadbush_pos = BlockPos::new(1, 2, 1);
    let tallgrass_pos = BlockPos::new(3, 2, 1);
    let fern_pos = BlockPos::new(5, 2, 1);
    let reeds_pos = BlockPos::new(7, 2, 1);
    chunks
        .set_block(deadbush_pos, BlockState::from_raw(31))
        .unwrap();
    chunks
        .set_block(tallgrass_pos, BlockState::from_raw(31 | (1 << 12)))
        .unwrap();
    chunks
        .set_block(fern_pos, BlockState::from_raw(31 | (2 << 12)))
        .unwrap();
    chunks
        .set_block(reeds_pos, BlockState::from_raw(83))
        .unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 8192).unwrap();
    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.cutout_vertices().len(), 96);

    let vertices_for = |tile| {
        mesh.cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture == tile)
            .collect::<Vec<_>>()
    };
    let deadbush = vertices_for(rustcraft_core::texture_atlas::TextureTile::DeadBush);
    let tallgrass = vertices_for(rustcraft_core::texture_atlas::TextureTile::TallGrass);
    let fern = vertices_for(rustcraft_core::texture_atlas::TextureTile::Fern);
    let reeds = vertices_for(rustcraft_core::texture_atlas::TextureTile::Reeds);
    assert_eq!(deadbush.len(), 24);
    assert_eq!(tallgrass.len(), 24);
    assert_eq!(fern.len(), 24);
    assert_eq!(reeds.len(), 24);
    assert!(deadbush.iter().all(|vertex| vertex.color == 0xffff_ffff));
    assert!(tallgrass.iter().all(|vertex| vertex.color == 0xff7cbd6b));
    assert!(fern.iter().all(|vertex| vertex.color == 0xff7cbd6b));
    assert!(reeds.iter().all(|vertex| vertex.color == 0xffff_ffff));

    // BlockRenderer.tesselateCross (bgf.k) offsets only tall grass. The
    // coordinates and Java-long hash below follow that 1.5.2 bytecode.
    let mut hash = (fern_pos.x.wrapping_mul(3_129_871) as i64)
        ^ (i64::from(fern_pos.z).wrapping_mul(116_129_781))
        ^ i64::from(fern_pos.y);
    hash = hash
        .wrapping_mul(hash)
        .wrapping_mul(42_317_861)
        .wrapping_add(hash.wrapping_mul(11));
    let x_jitter = ((hash >> 16) & 15) as f32 / 15.0;
    let x_jitter = (f64::from(x_jitter) - 0.5) * 0.5;
    let y_jitter = ((hash >> 20) & 15) as f32 / 15.0;
    let y_jitter = (f64::from(y_jitter) - 1.0) * 0.2;
    let z_jitter = ((hash >> 24) & 15) as f32 / 15.0;
    let z_jitter = (f64::from(z_jitter) - 0.5) * 0.5;
    let origin = mesh.origin();
    let fern_x = fern
        .iter()
        .map(|vertex| vertex.position[0])
        .fold(f32::INFINITY, f32::min);
    let fern_x_max = fern
        .iter()
        .map(|vertex| vertex.position[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let fern_y = fern
        .iter()
        .map(|vertex| vertex.position[1])
        .fold(f32::INFINITY, f32::min);
    let fern_y_max = fern
        .iter()
        .map(|vertex| vertex.position[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let fern_z = fern
        .iter()
        .map(|vertex| vertex.position[2])
        .fold(f32::INFINITY, f32::min);
    let fern_z_max = fern
        .iter()
        .map(|vertex| vertex.position[2])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (f64::from(fern_x) - (f64::from(fern_pos.x - origin.x) + x_jitter + 0.05)).abs() < 1e-6
    );
    assert!(
        (f64::from(fern_x_max) - (f64::from(fern_pos.x - origin.x) + x_jitter + 0.95)).abs() < 1e-6
    );
    assert!((f64::from(fern_y) - (f64::from(fern_pos.y - origin.y) + y_jitter)).abs() < 1e-6);
    assert!(
        (f64::from(fern_y_max) - (f64::from(fern_pos.y - origin.y) + y_jitter + 1.0)).abs() < 1e-6
    );
    assert!(
        (f64::from(fern_z) - (f64::from(fern_pos.z - origin.z) + z_jitter + 0.05)).abs() < 1e-6
    );
    assert!(
        (f64::from(fern_z_max) - (f64::from(fern_pos.z - origin.z) + z_jitter + 0.95)).abs() < 1e-6
    );

    for vertex in reeds {
        assert!((2.0..=3.0).contains(&vertex.position[1]));
        assert!(vertex.position[0] >= 7.05 && vertex.position[0] <= 7.95);
        assert!(vertex.position[2] >= 1.05 && vertex.position[2] <= 1.95);
    }
}

#[test]
fn yellow_and_red_flowers_use_original_cutout_sprites_and_plant_geometry() {
    use rustcraft_core::texture_atlas::TextureTile;

    let mut chunks = store(1, 2, 16_384);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let yellow_pos = BlockPos::new(1, 2, 1);
    let red_pos = BlockPos::new(3, 2, 1);
    chunks
        .set_block(yellow_pos, BlockState::from_raw(37))
        .unwrap();
    chunks.set_block(red_pos, BlockState::from_raw(38)).unwrap();
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 8192).unwrap();
    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.cutout_vertices().len(), 48);

    for (position, tile) in [
        (yellow_pos, TextureTile::YellowFlower),
        (red_pos, TextureTile::RedFlower),
    ] {
        let vertices: Vec<_> = mesh
            .cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture == tile)
            .collect();
        assert_eq!(vertices.len(), 24);
        assert!(vertices.iter().all(|vertex| vertex.color == 0xffff_ffff));

        let origin = mesh.origin();
        let min = |axis| {
            vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .fold(f32::INFINITY, f32::min)
        };
        let max = |axis| {
            vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .fold(f32::NEG_INFINITY, f32::max)
        };
        let x = (position.x - origin.x) as f32;
        let y = (position.y - origin.y) as f32;
        let z = (position.z - origin.z) as f32;
        // Feather Gen2 maps the flower path to BlockRenderer.tesselateCross;
        // its two planes follow the X diagonals, not axis-aligned plus planes.
        for vertex in &vertices {
            let local_x = vertex.position[0] - x;
            let local_z = vertex.position[2] - z;
            assert!(
                (local_x - local_z).abs() < 1e-6 || (local_x + local_z - 1.0).abs() < 1e-6,
                "flower vertex is outside the two Java 1.5.2 crossed planes: {:?}",
                vertex.position
            );
        }
        assert!((min(0) - (x + 0.05)).abs() < 1e-6);
        assert!((max(0) - (x + 0.95)).abs() < 1e-6);
        assert!((min(1) - y).abs() < 1e-6);
        assert!((max(1) - (y + 1.0)).abs() < 1e-6);
        assert!((min(2) - (z + 0.05)).abs() < 1e-6);
        assert!((max(2) - (z + 0.95)).abs() < 1e-6);
    }
}

#[test]
fn sapling_species_use_original_cutout_sprites_and_crossed_planes() {
    use rustcraft_core::texture_atlas::TextureTile;

    let mut chunks = store(1, 2, 16_384);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let variants = [
        (0_u16, TextureTile::OakSapling, BlockPos::new(1, 2, 1)),
        (1, TextureTile::SpruceSapling, BlockPos::new(3, 2, 1)),
        (2, TextureTile::BirchSapling, BlockPos::new(5, 2, 1)),
        (3, TextureTile::JungleSapling, BlockPos::new(7, 2, 1)),
    ];
    for (metadata, _, position) in variants {
        chunks
            .set_block(position, BlockState::from_raw(6 | (metadata << 12)))
            .unwrap();
    }
    make_ready(&mut chunks, handle);

    let mesh = ChunkMesh::build(&chunks, handle, 0, 8192).unwrap();
    assert!(mesh.vertices().is_empty());
    assert_eq!(mesh.cutout_vertices().len(), 96);

    for (_, tile, position) in variants {
        let vertices: Vec<_> = mesh
            .cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture == tile)
            .collect();
        assert_eq!(vertices.len(), 24);
        assert!(vertices.iter().all(|vertex| vertex.color == 0xffff_ffff));

        let x = (position.x - mesh.origin().x) as f32;
        let y = (position.y - mesh.origin().y) as f32;
        let z = (position.z - mesh.origin().z) as f32;
        for vertex in vertices {
            let local_x = vertex.position[0] - x;
            let local_z = vertex.position[2] - z;
            assert!(
                (local_x - local_z).abs() < 1e-6 || (local_x + local_z - 1.0).abs() < 1e-6,
                "sapling vertex is outside the mapped crossed planes: {:?}",
                vertex.position
            );
            assert!((y..=y + 1.0).contains(&vertex.position[1]));
        }
    }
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

#[test]
fn dense_section_stays_complete_when_rendered_as_triangle_aligned_batches() {
    const RENDER_VERTEX_LIMIT: usize = 8192;
    const BATCH_VERTEX_LIMIT: usize = RENDER_VERTEX_LIMIT / 3 * 3;
    const SECTION_BUILD_BUDGET: usize = BATCH_VERTEX_LIMIT * 3;

    let mut chunks = store(1, 1, 64 * 1024);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for y in (0..16).step_by(2) {
        for z in (0..16).step_by(2) {
            for x in (0..16).step_by(2) {
                chunks
                    .set_block(BlockPos::new(x, y, z), BlockState::from_raw(1))
                    .unwrap();
            }
        }
    }
    make_ready(&mut chunks, handle);

    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, RENDER_VERTEX_LIMIT),
        Err(ChunkMeshError::VertexBudgetExceeded),
        "the original one-mesh budget rejects this dense but valid section"
    );
    let mesh = ChunkMesh::build(&chunks, handle, 0, SECTION_BUILD_BUDGET)
        .expect("the larger bounded section budget must preserve all visible faces");
    let vertices = mesh.vertices();
    assert!(vertices.len() > RENDER_VERTEX_LIMIT);
    assert!(vertices.len() <= SECTION_BUILD_BUDGET);

    let batches: Vec<_> = vertices.chunks(BATCH_VERTEX_LIMIT).collect();
    assert!(batches.len() > 1);
    assert!(
        batches
            .iter()
            .all(|batch| { batch.len() <= RENDER_VERTEX_LIMIT && batch.len().is_multiple_of(3) })
    );
    assert_eq!(
        batches.iter().map(|batch| batch.len()).sum::<usize>(),
        vertices.len()
    );
}

#[test]
fn incremental_chunk_mesh_matches_full_build_across_render_passes_and_chunk_edges() {
    let mut chunks = store(2, 4, 16_384);
    let center = ChunkPos::new(0, 0);
    let handle = chunks.request_chunk(center).unwrap();
    let east = ChunkPos::new(1, 0);
    let east_handle = chunks.request_chunk(east).unwrap();
    for (position, state) in [
        (BlockPos::new(1, 1, 1), BlockState::from_raw(1)),
        (BlockPos::new(2, 2, 1), BlockState::from_raw(20)),
        (BlockPos::new(3, 3, 1), BlockState::from_raw(50)),
        (BlockPos::new(4, 4, 1), BlockState::from_raw(85)),
        (BlockPos::new(5, 5, 1), BlockState::from_raw(102)),
        (BlockPos::new(6, 6, 1), BlockState::from_raw(78)),
        (BlockPos::new(7, 7, 1), BlockState::from_raw(31)),
        (BlockPos::new(15, 8, 1), BlockState::from_raw(1)),
        (BlockPos::new(16, 8, 1), BlockState::from_raw(1)),
    ] {
        chunks.set_block(position, state).unwrap();
    }
    make_ready(&mut chunks, handle);
    make_ready(&mut chunks, east_handle);

    let window = rustcraft_core::streaming::ChunkWindow::new(1).unwrap();
    let expected = ChunkMesh::build_in_window(&chunks, handle, 0, 8192, window, center).unwrap();
    let mut actual = ChunkMesh::build_in_window_y_range(
        &chunks,
        handle,
        0,
        8192,
        ChunkMeshYRange::new(0, 1),
        window,
        center,
    )
    .unwrap();

    while !actual.is_complete() {
        let next_y = actual.next_local_y();
        let part = ChunkMesh::build_in_window_y_range(
            &chunks,
            handle,
            0,
            8192,
            ChunkMeshYRange::new(next_y, next_y + 1),
            window,
            center,
        )
        .unwrap();
        actual.append_slice(part, 8192).unwrap();
    }

    assert_eq!(actual, expected);
}

#[test]
fn incremental_chunk_mesh_rejects_source_changes_between_slices() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 2, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let window = rustcraft_core::streaming::ChunkWindow::new(0).unwrap();
    let mut mesh = ChunkMesh::build_in_window_y_range(
        &chunks,
        handle,
        0,
        8192,
        ChunkMeshYRange::new(0, 1),
        window,
        ChunkPos::new(0, 0),
    )
    .unwrap();
    chunks
        .set_block(BlockPos::new(2, 2, 1), BlockState::from_raw(1))
        .unwrap();
    let stale_part = ChunkMesh::build_in_window_y_range(
        &chunks,
        handle,
        0,
        8192,
        ChunkMeshYRange::new(1, 2),
        window,
        ChunkPos::new(0, 0),
    )
    .unwrap();
    assert_eq!(
        mesh.append_slice(stale_part, 8192),
        Err(ChunkMeshError::SourceChanged)
    );
}

#[test]
fn incremental_chunk_mesh_enforces_total_budget_without_partial_append() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 0, 1), BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let window = rustcraft_core::streaming::ChunkWindow::new(0).unwrap();
    let mut mesh = ChunkMesh::build_in_window_y_range(
        &chunks,
        handle,
        0,
        8192,
        ChunkMeshYRange::new(0, 1),
        window,
        ChunkPos::new(0, 0),
    )
    .unwrap();
    let next = ChunkMesh::build_in_window_y_range(
        &chunks,
        handle,
        0,
        8192,
        ChunkMeshYRange::new(1, 2),
        window,
        ChunkPos::new(0, 0),
    )
    .unwrap();
    let previous_vertices = mesh.vertices().to_vec();

    assert_eq!(mesh.vertices().len(), 24);
    assert_eq!(
        mesh.append_slice(next, 36),
        Err(ChunkMeshError::VertexBudgetExceeded)
    );
    assert_eq!(mesh.vertices(), previous_vertices);
    assert_eq!(mesh.next_local_y(), 1);
}

#[test]
fn incremental_chunk_mesh_reports_reserved_vertex_capacity_bytes() {
    let mut chunks = store(1, 1, 8192);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);
    let window = rustcraft_core::streaming::ChunkWindow::new(0).unwrap();

    let mesh = ChunkMesh::build_in_window_y_range(
        &chunks,
        handle,
        0,
        8192,
        ChunkMeshYRange::new(1, 2),
        window,
        ChunkPos::new(0, 0),
    )
    .unwrap();

    assert!(mesh.memory_bytes() >= core::mem::size_of_val(mesh.vertices()));
    assert!(mesh.memory_bytes() > core::mem::size_of_val(mesh.vertices()));
}

#[test]
fn isolated_wood_fence_uses_reserved_cutout_tile_and_center_post() {
    let mesh = build_fence_scene(&[(BlockPos::new(1, 1, 1), 85)])
        .expect("legacy wood fence must produce connected fence geometry");
    let fence_vertices: Vec<_> = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 93)
        .collect();

    assert!(mesh.vertices().is_empty());
    assert!(mesh.translucent_vertices().is_empty());
    // Vanilla still emits the two short, centered rail boxes for an isolated fence.
    assert_eq!(fence_vertices.len(), 108);
    let min = core::array::from_fn::<_, 3, _>(|axis| {
        fence_vertices
            .iter()
            .map(|vertex| vertex.position[axis])
            .fold(f32::INFINITY, f32::min)
    });
    let max = core::array::from_fn::<_, 3, _>(|axis| {
        fence_vertices
            .iter()
            .map(|vertex| vertex.position[axis])
            .fold(f32::NEG_INFINITY, f32::max)
    });

    assert_eq!(min, [1.375, 1.0, 1.375]);
    assert_eq!(max, [1.625, 2.0, 1.625]);
}

#[test]
fn fences_extend_rails_only_toward_matching_connected_neighbors() {
    let center = BlockPos::new(1, 1, 1);
    let cases = [
        ((-1, 0, 0), 1, [1.0, 1.0, 1.375], [1.625, 2.0, 1.625]),
        ((1, 0, 0), 1, [1.375, 1.0, 1.375], [2.0, 2.0, 1.625]),
        ((0, 0, -1), 1, [1.375, 1.0, 1.0], [1.625, 2.0, 1.625]),
        ((0, 0, 1), 1, [1.375, 1.0, 1.375], [1.625, 2.0, 2.0]),
    ];
    for ((dx, dy, dz), neighbor_id, expected_min, expected_max) in cases {
        let mesh = build_fence_scene(&[
            (center, 85),
            (
                BlockPos::new(center.x + dx, center.y + dy, center.z + dz),
                neighbor_id,
            ),
        ])
        .expect("fence and its neighbor must mesh");
        let fence_vertices: Vec<_> = mesh
            .cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture as u8 == 93)
            .collect();

        assert_eq!(fence_vertices.len(), 108);
        let min = core::array::from_fn::<_, 3, _>(|axis| {
            fence_vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .fold(f32::INFINITY, f32::min)
        });
        let max = core::array::from_fn::<_, 3, _>(|axis| {
            fence_vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .fold(f32::NEG_INFINITY, f32::max)
        });

        assert_eq!(min, expected_min, "neighbor ID {neighbor_id}");
        assert_eq!(max, expected_max, "neighbor ID {neighbor_id}");
    }

    let mismatched_fences = build_fence_scene(&[(center, 85), (BlockPos::new(2, 1, 1), 113)])
        .expect("different fence families must still mesh independently");
    let wood_vertices: Vec<_> = mismatched_fences
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 93)
        .collect();
    assert_eq!(wood_vertices.len(), 108);
}

#[test]
fn nether_fences_use_distinct_reserved_tiles_and_connect_to_the_same_family() {
    let mesh = build_fence_scene(&[(BlockPos::new(1, 1, 1), 113), (BlockPos::new(2, 1, 1), 113)])
        .expect("matching nether fences must produce connected geometry");
    let fence_vertices: Vec<_> = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 94)
        .collect();

    assert_eq!(fence_vertices.len(), 216);
    assert!(
        fence_vertices
            .iter()
            .all(|vertex| vertex.color == 0xffff_ffff)
    );
}

#[test]
fn fence_uses_and_invalidates_a_neighbor_across_the_chunk_boundary() {
    let mut chunks = store(2, 2, 16384);
    let fence_chunk = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east_chunk = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let fence = BlockPos::new(15, 1, 1);
    let neighbor = BlockPos::new(16, 1, 1);
    chunks.set_block(fence, BlockState::from_raw(85)).unwrap();
    chunks.set_block(neighbor, BlockState::from_raw(1)).unwrap();
    make_ready(&mut chunks, fence_chunk);
    make_ready(&mut chunks, east_chunk);

    let connected = ChunkMesh::build(&chunks, fence_chunk, 0, 4096)
        .expect("fence mesh must query a loaded neighboring chunk");
    let connected_vertices: Vec<_> = connected
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 93)
        .collect();
    assert_eq!(connected_vertices.len(), 108);
    assert_eq!(
        connected_vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .fold(f32::NEG_INFINITY, f32::max),
        16.0
    );

    chunks.set_block(neighbor, BlockState::from_raw(0)).unwrap();
    assert!(connected.is_stale(&chunks));
    let isolated = ChunkMesh::build(&chunks, fence_chunk, 0, 4096)
        .expect("fence mesh must rebuild after its neighboring block is removed");
    assert_eq!(
        isolated
            .cutout_vertices()
            .iter()
            .filter(|vertex| vertex.texture as u8 == 93)
            .map(|vertex| vertex.position[0])
            .fold(f32::NEG_INFINITY, f32::max),
        15.625
    );
}

#[test]
fn fence_connects_to_a_gate_across_the_chunk_boundary() {
    let mut chunks = store(2, 2, 16384);
    let fence_chunk = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east_chunk = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(15, 1, 1), BlockState::from_raw(85))
        .unwrap();
    chunks
        .set_block(BlockPos::new(16, 1, 1), BlockState::from_raw(107))
        .unwrap();
    make_ready(&mut chunks, fence_chunk);
    make_ready(&mut chunks, east_chunk);

    let mesh = ChunkMesh::build(&chunks, fence_chunk, 0, 4096)
        .expect("fence renderer must read a neighboring gate");
    let fence_vertices: Vec<_> = mesh
        .cutout_vertices()
        .iter()
        .filter(|vertex| vertex.texture as u8 == 93)
        .collect();
    assert_eq!(fence_vertices.len(), 108);
    assert_eq!(
        fence_vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .fold(f32::NEG_INFINITY, f32::max),
        16.0
    );
}

#[test]
fn lightmapped_chunk_mesh_samples_both_chunk_light_channels_and_keeps_face_shading() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(1, 1, 1);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();

    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    for (dx, dy, dz) in [
        (0, 0, 0),
        (-1, 0, 0),
        (1, 0, 0),
        (0, -1, 0),
        (0, 1, 0),
        (0, 0, -1),
        (0, 0, 1),
    ] {
        let position = block.offset_checked(dx, dy, dz).unwrap();
        let packed_index = position.local().section_index();
        block_light[packed_index / 2] |= 4 << ((packed_index % 2) * 4);
        sky_light[packed_index / 2] |= 12 << ((packed_index % 2) * 4);
    }
    let packed_index = block.local().section_index();
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    make_ready(&mut chunks, handle);

    let mut lightmap = [0xff00_0000; 256];
    lightmap[12 * 16 + 4] = 0xff80_6040;
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();
    let face_colors = mesh
        .vertices()
        .chunks_exact(6)
        .map(|face| face[0].color)
        .collect::<Vec<_>>();

    assert_eq!(
        face_colors,
        [
            0xff4d_3a26,
            0xff4d_3a26,
            0xff40_3020,
            0xff80_6040,
            0xff66_4d33,
            0xff66_4d33,
        ]
    );
    assert_eq!(
        chunks.light_at(block, LightChannel::Sky),
        Ok(12),
        "test fixture uses the intended sky coordinate"
    );
    assert_eq!(
        chunks.light_at(block, LightChannel::Block),
        Ok(4),
        "test fixture uses the intended block coordinate"
    );
    assert!(!mesh.is_stale(&chunks));

    sky_light[packed_index / 2] = (sky_light[packed_index / 2]
        & !(0x0f << ((packed_index % 2) * 4)))
        | (13 << ((packed_index % 2) * 4));
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    assert!(
        mesh.is_stale(&chunks),
        "light changes invalidate tinted mesh data"
    );
}

#[test]
fn liquid_mesh_uses_chunk_light_channels_and_rebuilds_after_light_changes() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(1, 1, 1);
    chunks.set_block(block, BlockState::from_raw(9)).unwrap();

    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    let packed_index = block.local().section_index();
    block_light[packed_index / 2] |= 15 << ((packed_index % 2) * 4);
    sky_light[packed_index / 2] |= 15 << ((packed_index % 2) * 4);
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    make_ready(&mut chunks, handle);

    let mut lightmap = [0xff00_0000; 256];
    lightmap[15 * 16 + 15] = 0xff80_6040;
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();
    assert_eq!(mesh.translucent_vertices().len(), 36);
    assert!(
        mesh.translucent_vertices()[..6]
            .iter()
            .all(|vertex| vertex.color == 0xff80_6040)
    );
    assert!(!mesh.is_stale(&chunks));

    block_light[packed_index / 2] = (block_light[packed_index / 2]
        & !(0x0f << ((packed_index % 2) * 4)))
        | (7 << ((packed_index % 2) * 4));
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    assert!(mesh.is_stale(&chunks));

    lightmap[15 * 16 + 7] = 0xff40_3020;
    let rebuilt = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();
    assert!(
        rebuilt.translucent_vertices()[..6]
            .iter()
            .all(|vertex| vertex.color == 0xff40_3020)
    );
}

#[test]
fn full_cube_mesh_samples_light_from_the_adjacent_cell_for_each_face() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(1, 1, 1);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();

    let block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    let center_index = block.local().section_index();
    sky_light[center_index / 2] |= 15 << ((center_index % 2) * 4);
    for ((dx, dy, dz), level) in [
        ((-1, 0, 0), 1_u8),
        ((1, 0, 0), 2),
        ((0, -1, 0), 3),
        ((0, 1, 0), 4),
        ((0, 0, -1), 5),
        ((0, 0, 1), 6),
    ] {
        let neighbor = block.offset_checked(dx, dy, dz).unwrap();
        let index = neighbor.local().section_index();
        sky_light[index / 2] |= level << ((index % 2) * 4);
    }
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    make_ready(&mut chunks, handle);

    let mut lightmap = [0xff00_0000; 256];
    for level in 1..=15_u32 {
        let shade = level * 0x11;
        lightmap[(level as usize) * 16] = 0xff00_0000 | (shade << 16) | (shade << 8) | shade;
    }
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();
    let face_colors = mesh
        .vertices()
        .chunks_exact(6)
        .map(|face| face[0].color)
        .collect::<Vec<_>>();

    assert_eq!(
        face_colors,
        [
            0xff0a_0a0a,
            0xff14_1414,
            0xff19_1919,
            0xff44_4444,
            0xff44_4444,
            0xff52_5252,
        ]
    );
}

#[test]
fn full_cube_ambient_occlusion_darkens_only_the_occluded_corner() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();
    chunks
        .set_block(BlockPos::new(2, 2, 2), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let lightmap = [0xffff_ffff; 256];
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();

    // The center block's top face is face 3 in the original face order.
    // Vertex 2 is the (+X,+Z) corner, whose diagonal AO sample is the second cube.
    assert_eq!(mesh.vertices()[3 * 6 + 2].position, [2.0, 2.0, 2.0]);
    assert_eq!(mesh.vertices()[3 * 6 + 2].color, 0xffcc_cccc);
    assert_eq!(mesh.vertices()[3 * 6 + 1].color, 0xffff_ffff);
    assert_eq!(mesh.vertices()[11].color, 0xff7a_7a7a);
    assert_eq!(mesh.vertices()[5 * 6 + 2].color, 0xffa3_a3a3);
}

#[test]
fn lower_slab_partial_ambient_occlusion_matches_original_side_corner() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks
        .set_block(BlockPos::new(8, 64, 8), BlockState::from_raw(44))
        .unwrap();
    chunks
        .set_block(BlockPos::new(9, 65, 9), BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, handle);

    let lightmap = [0xffff_ffff; 256];
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 4, 4096, &lightmap).unwrap();
    let corner_colors = mesh
        .vertices()
        .iter()
        .filter(|vertex| vertex.position == [9.0, 0.5, 9.0])
        .map(|vertex| vertex.color)
        .collect::<Vec<_>>();
    assert!(
        corner_colors.contains(&0xffff_ffff),
        "corner colors: {corner_colors:08x?}"
    );
    assert!(
        corner_colors.contains(&0xffb8_b8b8),
        "corner colors: {corner_colors:08x?}"
    );
    assert!(
        corner_colors.contains(&0xff8a_8a8a),
        "corner colors: {corner_colors:08x?}"
    );
}

#[test]
fn full_cube_ambient_occlusion_averages_two_side_occluders_at_corner() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    for block in [
        BlockPos::new(1, 1, 1),
        BlockPos::new(2, 2, 1),
        BlockPos::new(1, 2, 2),
    ] {
        chunks.set_block(block, BlockState::from_raw(1)).unwrap();
    }
    make_ready(&mut chunks, handle);

    let lightmap = [0xffff_ffff; 256];
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();
    assert_eq!(mesh.vertices()[3 * 6 + 2].color, 0xff99_9999);
}

#[test]
fn diagonal_chunk_occluder_darkens_and_invalidates_full_cube_ambient_occlusion() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(2, 2, 16384, 2).with_light_budget(2, LIGHT_NIBBLE_BYTES * 4),
    )
    .unwrap();
    let owner = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let diagonal = chunks.request_chunk(ChunkPos::new(1, 1)).unwrap();
    let block = BlockPos::new(15, 1, 15);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();
    let diagonal_corner = BlockPos::new(16, 2, 16);
    chunks
        .set_block(diagonal_corner, BlockState::from_raw(1))
        .unwrap();
    make_ready(&mut chunks, owner);
    make_ready(&mut chunks, diagonal);

    let mesh = ChunkMesh::build(&chunks, owner, 0, 4096).unwrap();
    assert_eq!(mesh.vertices()[3 * 6 + 2].color, 0xffcc_cccc);
    assert!(!mesh.is_stale(&chunks));

    chunks
        .set_block(diagonal_corner, BlockState::from_raw(0))
        .unwrap();
    assert!(mesh.is_stale(&chunks));
}

#[test]
fn full_cube_top_corner_ambient_occlusion_matches_all_java_sample_masks() {
    let occluders = [
        BlockPos::new(2, 2, 1),
        BlockPos::new(1, 2, 2),
        BlockPos::new(2, 2, 2),
    ];
    let expected_colors = [
        0xffff_ffff,
        0xffcc_cccc,
        0xffcc_cccc,
        0xff99_9999,
        0xffcc_cccc,
        0xff99_9999,
        0xff99_9999,
        0xff66_6666,
    ];

    for mask in 0_u8..8 {
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
        )
        .unwrap();
        let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        chunks
            .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(1))
            .unwrap();
        for (bit, block) in occluders.iter().enumerate() {
            if mask & (1 << bit) != 0 {
                chunks.set_block(*block, BlockState::from_raw(1)).unwrap();
            }
        }
        make_ready(&mut chunks, handle);

        let lightmap = [0xffff_ffff; 256];
        let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();
        assert_eq!(
            mesh.vertices()[3 * 6 + 2].color,
            expected_colors[usize::from(mask)],
            "top (+X,+Z) corner with sample mask {mask:03b}"
        );
    }
}

#[test]
fn full_cube_corner_light_uses_java_packed_light_interpolation() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(1, 1, 1);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();

    let mut block_light = vec![0xff; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0xff; LIGHT_NIBBLE_BYTES];
    let dim_corner = block.offset_checked(1, 1, 1).unwrap();
    let index = dim_corner.local().section_index();
    let shift = (index % 2) * 4;
    block_light[index / 2] = (block_light[index / 2] & !(0x0f << shift)) | (1 << shift);
    sky_light[index / 2] = (sky_light[index / 2] & !(0x0f << shift)) | (1 << shift);
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    make_ready(&mut chunks, handle);

    // A linear lightmap makes Java's packed 0xb8/0xb8 corner blend visible:
    // level 11.5 maps between rows 11 (187) and 12 (204), yielding 196.
    let lightmap = core::array::from_fn(|index| {
        let sky = index / 16;
        let value = (sky * 17) as u32;
        0xff00_0000 | (value << 16) | (value << 8) | value
    });
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();

    assert_eq!(mesh.vertices()[3 * 6 + 2].position, [2.0, 2.0, 2.0]);
    let shared_corner_colors = mesh
        .vertices()
        .iter()
        .filter(|vertex| vertex.position == [2.0, 2.0, 2.0])
        .map(|vertex| vertex.color)
        .collect::<Vec<_>>();
    assert_eq!(shared_corner_colors.len(), 5);
    assert_eq!(
        shared_corner_colors,
        [
            0xff76_7676,
            0xffc4_c4c4,
            0xffc4_c4c4,
            0xff9d_9d9d,
            0xff9d_9d9d,
        ]
    );
    assert_eq!(mesh.vertices()[3 * 6].color, 0xffff_ffff);
}

#[test]
fn full_cube_corner_light_uses_face_light_when_a_sample_is_zero() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 1, 8192, 1).with_light_budget(1, LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(1, 1, 1);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();

    let mut block_light = vec![0xff; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0xff; LIGHT_NIBBLE_BYTES];
    for (offset, level) in [((1, 1, 0), 0), ((0, 1, 1), 12), ((1, 1, 1), 9)] {
        let sample = block.offset_checked(offset.0, offset.1, offset.2).unwrap();
        let index = sample.local().section_index();
        let shift = (index % 2) * 4;
        let mask = !(0x0f << shift);
        block_light[index / 2] = (block_light[index / 2] & mask) | (level << shift);
        sky_light[index / 2] = (sky_light[index / 2] & mask) | (level << shift);
    }
    chunks
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    make_ready(&mut chunks, handle);

    // Java substitutes the face-center brightness for the zero side sample:
    // (15 + 12 + 9 + 15) / 4 = 12.75, or 217 in this linear lightmap.
    let lightmap = core::array::from_fn(|index| {
        let sky = index / 16;
        let value = (sky * 17) as u32;
        0xff00_0000 | (value << 16) | (value << 8) | value
    });
    let mesh = ChunkMesh::build_with_lightmap(&chunks, handle, 0, 4096, &lightmap).unwrap();

    assert_eq!(mesh.vertices()[3 * 6 + 2].color, 0xffd9_d9d9);
}

#[test]
fn diagonal_chunk_corner_light_changes_invalidate_neighbor_mesh() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(2, 2, 16384, 2).with_light_budget(2, LIGHT_NIBBLE_BYTES * 4),
    )
    .unwrap();
    let owner = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let diagonal = chunks.request_chunk(ChunkPos::new(1, 1)).unwrap();
    let block = BlockPos::new(15, 1, 15);
    let sample = BlockPos::new(16, 2, 16);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();

    let owner_block = vec![0xff; LIGHT_NIBBLE_BYTES];
    let owner_sky = vec![0xff; LIGHT_NIBBLE_BYTES];
    chunks
        .replace_section_lights(owner, 0, &owner_block, &owner_sky)
        .unwrap();

    let mut diagonal_block = vec![0xff; LIGHT_NIBBLE_BYTES];
    let mut diagonal_sky = vec![0xff; LIGHT_NIBBLE_BYTES];
    let index = sample.local().section_index();
    let shift = (index % 2) * 4;
    diagonal_block[index / 2] = (diagonal_block[index / 2] & !(0x0f << shift)) | (1 << shift);
    diagonal_sky[index / 2] = (diagonal_sky[index / 2] & !(0x0f << shift)) | (1 << shift);
    chunks
        .replace_section_lights(diagonal, 0, &diagonal_block, &diagonal_sky)
        .unwrap();
    make_ready(&mut chunks, owner);
    make_ready(&mut chunks, diagonal);

    let lightmap = core::array::from_fn(|index| {
        let sky = (index / 16) as u32;
        let value = sky * 17;
        0xff00_0000 | (value << 16) | (value << 8) | value
    });
    let mesh = ChunkMesh::build_with_lightmap(&chunks, owner, 0, 4096, &lightmap).unwrap();
    assert_eq!(mesh.vertices()[3 * 6 + 2].position, [16.0, 2.0, 16.0]);
    assert_eq!(mesh.vertices()[3 * 6 + 2].color, 0xffc4_c4c4);
    assert!(!mesh.is_stale(&chunks));

    diagonal_block[index / 2] = (diagonal_block[index / 2] & !(0x0f << shift)) | (2 << shift);
    diagonal_sky[index / 2] = (diagonal_sky[index / 2] & !(0x0f << shift)) | (2 << shift);
    chunks
        .replace_section_lights(diagonal, 0, &diagonal_block, &diagonal_sky)
        .unwrap();
    assert!(mesh.is_stale(&chunks));
}

#[test]
fn full_cube_mesh_tracks_neighbor_chunk_light_revision() {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(2, 2, 8192, 1).with_light_budget(2, LIGHT_NIBBLE_BYTES * 4),
    )
    .unwrap();
    let owner = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let neighbor = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let block = BlockPos::new(15, 1, 1);
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();
    let adjacent = block.offset_checked(1, 0, 0).unwrap();
    let adjacent_index = adjacent.local().section_index();

    let block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let owner_sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut neighbor_sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    neighbor_sky_light[adjacent_index / 2] |= 8 << ((adjacent_index % 2) * 4);
    chunks
        .replace_section_lights(owner, 0, &block_light, &owner_sky_light)
        .unwrap();
    chunks
        .replace_section_lights(neighbor, 0, &block_light, &neighbor_sky_light)
        .unwrap();
    make_ready(&mut chunks, owner);
    make_ready(&mut chunks, neighbor);

    let mut lightmap = [0xff00_0000; 256];
    lightmap[8 * 16] = 0xffff_ffff;
    let window = rustcraft_core::streaming::ChunkWindow::new(0).unwrap();
    let mesh = ChunkMesh::build_in_window_with_lightmap(
        &chunks,
        owner,
        0,
        4096,
        window,
        ChunkPos::new(0, 0),
        &lightmap,
    )
    .unwrap();
    let face_colors = mesh
        .vertices()
        .chunks_exact(6)
        .map(|face| face[0].color)
        .collect::<Vec<_>>();
    assert_eq!(
        face_colors[1], 0xff99_9999,
        "east face samples the resident neighbor chunk"
    );
    assert!(!mesh.is_stale(&chunks));

    neighbor_sky_light[adjacent_index / 2] = (neighbor_sky_light[adjacent_index / 2]
        & !(0x0f << ((adjacent_index % 2) * 4)))
        | (9 << ((adjacent_index % 2) * 4));
    chunks
        .replace_section_lights(neighbor, 0, &block_light, &neighbor_sky_light)
        .unwrap();
    assert!(
        mesh.is_stale(&chunks),
        "neighbor light revisions invalidate dependent meshes"
    );
}
