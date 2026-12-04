use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::{ChunkMesh, ChunkMeshError};
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome};
use rustcraft_core::texture_atlas::TextureTile;
use rustcraft_core::world::{BlockPos, ChunkPos};

fn ready_chunk_with(state: BlockState) -> (ChunkStore, rustcraft_core::chunks::ChunkHandle) {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks.set_block(BlockPos::new(1, 1, 1), state).unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
    (chunks, handle)
}

#[test]
fn saved_world_block_faces_get_original_152_material_tiles() {
    let cases = [
        (1, TextureTile::Stone),
        (3, TextureTile::Dirt),
        (7, TextureTile::Bedrock),
        (12, TextureTile::Sand),
        (13, TextureTile::Gravel),
        (14, TextureTile::GoldOre),
        (15, TextureTile::IronOre),
        (16, TextureTile::CoalOre),
        (21, TextureTile::LapisOre),
        (56, TextureTile::DiamondOre),
        (73, TextureTile::RedstoneOre),
        (82, TextureTile::Clay),
    ];
    for (id, expected) in cases {
        let (chunks, handle) = ready_chunk_with(BlockState::from_raw(id));
        let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
        assert_eq!(mesh.vertices().chunks_exact(6).len(), 6, "legacy ID {id}");
        assert!(
            mesh.vertices()
                .iter()
                .all(|vertex| vertex.texture == expected),
            "legacy ID {id}"
        );
    }
}

#[test]
fn grass_and_sandstone_faces_select_their_face_specific_tiles() {
    let (chunks, handle) = ready_chunk_with(BlockState::from_raw(2));
    let grass = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    let grass_tiles: Vec<_> = grass
        .vertices()
        .chunks_exact(6)
        .map(|face| face[0].texture)
        .collect();
    assert_eq!(
        grass_tiles,
        [
            TextureTile::GrassSide,
            TextureTile::GrassSide,
            TextureTile::Dirt,
            TextureTile::GrassTop,
            TextureTile::GrassSide,
            TextureTile::GrassSide,
        ]
    );

    let (chunks, handle) = ready_chunk_with(BlockState::from_raw(24));
    let sandstone = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    let sandstone_tiles: Vec<_> = sandstone
        .vertices()
        .chunks_exact(6)
        .map(|face| face[0].texture)
        .collect();
    assert_eq!(
        sandstone_tiles,
        [
            TextureTile::SandstoneSide,
            TextureTile::SandstoneSide,
            TextureTile::SandstoneBottom,
            TextureTile::SandstoneTop,
            TextureTile::SandstoneSide,
            TextureTile::SandstoneSide,
        ]
    );
}

#[test]
fn grass_side_top_of_texture_maps_to_top_of_block() {
    let (chunks, handle) = ready_chunk_with(BlockState::from_raw(2));
    let mesh = ChunkMesh::build(&chunks, handle, 0, 36).unwrap();
    let side_vertices: Vec<_> = mesh
        .vertices()
        .iter()
        .filter(|vertex| vertex.texture == TextureTile::GrassSide)
        .collect();
    let top_y = side_vertices
        .iter()
        .map(|vertex| vertex.position[1])
        .fold(f32::NEG_INFINITY, f32::max);
    let bottom_y = side_vertices
        .iter()
        .map(|vertex| vertex.position[1])
        .fold(f32::INFINITY, f32::min);

    assert_eq!(side_vertices.len(), 24);
    for vertex in side_vertices {
        let atlas_v = vertex.texture.atlas_uv(vertex.uv)[1];
        if vertex.position[1] == top_y {
            assert_eq!(
                atlas_v,
                0.5 / 128.0,
                "upper block edge must sample the top texels"
            );
        } else if vertex.position[1] == bottom_y {
            assert_eq!(
                atlas_v,
                15.5 / 128.0,
                "lower block edge must sample the bottom texels"
            );
        }
    }
}

#[test]
fn block_states_without_a_verified_texture_do_not_fall_back_silently() {
    let bad_double_slab = BlockState::from_raw((8 << 12) | 43);
    let (chunks, handle) = ready_chunk_with(bad_double_slab);
    assert_eq!(
        ChunkMesh::build(&chunks, handle, 0, 36),
        Err(ChunkMeshError::UnsupportedBlockTexture(bad_double_slab))
    );
}
