use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::{ChunkMesh, ChunkMeshError};
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome};
use rustcraft_core::inventory::CREATIVE_CATALOG;
use rustcraft_core::texture_atlas::{
    BlockTextureFace, HOTBAR_BACKGROUND_RECT, HOTBAR_SELECTED_RECT, HOTBAR_SLOT_SPACING,
    HotbarBlockFace, TextureTile, project_legacy_152_item_block_vertex,
};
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
fn every_starter_catalog_item_has_a_dropped_sprite_tile() {
    assert_eq!(
        TextureTile::for_dropped_item(4),
        Some(TextureTile::Cobblestone)
    );
    assert_eq!(
        TextureTile::for_dropped_item(5),
        Some(TextureTile::OakPlanks)
    );
    for state in CREATIVE_CATALOG {
        assert!(
            TextureTile::for_dropped_item_state(state).is_some(),
            "legacy block state {:#06x} must have a dropped-item atlas tile",
            state.raw()
        );
    }
    assert_eq!(TextureTile::for_dropped_item(999), None);
}

#[test]
fn every_creative_catalog_state_has_all_original_icon_faces() {
    for state in CREATIVE_CATALOG {
        for face in [
            HotbarBlockFace::Top,
            HotbarBlockFace::Left,
            HotbarBlockFace::Right,
        ] {
            assert!(
                TextureTile::for_hotbar_block_state_face(state, face).is_some(),
                "legacy block state {:#06x} is missing {face:?} icon texture",
                state.raw()
            );
        }
    }
}

#[test]
fn hotbar_cube_faces_use_the_original_top_and_side_tiles() {
    assert_eq!(
        TextureTile::for_hotbar_block_face(2, HotbarBlockFace::Top),
        Some(TextureTile::GrassTop)
    );
    assert_eq!(
        TextureTile::for_hotbar_block_face(2, HotbarBlockFace::Left),
        Some(TextureTile::GrassSide)
    );
    assert_eq!(
        TextureTile::for_hotbar_block_face(2, HotbarBlockFace::Right),
        Some(TextureTile::GrassSide)
    );
    for id in [1, 3, 4, 5, 7, 12, 13, 14, 15, 16] {
        for face in [
            HotbarBlockFace::Top,
            HotbarBlockFace::Left,
            HotbarBlockFace::Right,
        ] {
            assert!(
                TextureTile::for_hotbar_block_face(id, face).is_some(),
                "legacy ID {id} must map all hotbar cube faces"
            );
        }
    }
    assert_eq!(
        TextureTile::for_hotbar_block_face(999, HotbarBlockFace::Top),
        None
    );
}

#[test]
fn vanilla_hotbar_uses_the_original_gui_sprite_rectangles_and_slot_spacing() {
    assert_eq!(HOTBAR_BACKGROUND_RECT, [0, 0, 182, 22]);
    assert_eq!(HOTBAR_SELECTED_RECT, [0, 22, 24, 22]);
    assert_eq!(HOTBAR_SLOT_SPACING, 20);
}

#[test]
fn hotbar_block_faces_use_original_152_directional_shading() {
    assert_eq!(
        [
            HotbarBlockFace::Top.legacy_152_shade(),
            HotbarBlockFace::Left.legacy_152_shade(),
            HotbarBlockFace::Right.legacy_152_shade(),
        ],
        [255, 153, 204]
    );
}

#[test]
fn hotbar_cube_projection_matches_the_original_full_block_icon_transform() {
    let projected = [
        project_legacy_152_item_block_vertex([0.0, 0.0, 0.0]),
        project_legacy_152_item_block_vertex([0.0, 0.0, 1.0]),
        project_legacy_152_item_block_vertex([0.0, 1.0, 0.0]),
        project_legacy_152_item_block_vertex([0.0, 1.0, 1.0]),
        project_legacy_152_item_block_vertex([1.0, 0.0, 0.0]),
        project_legacy_152_item_block_vertex([1.0, 0.0, 1.0]),
        project_legacy_152_item_block_vertex([1.0, 1.0, 0.0]),
        project_legacy_152_item_block_vertex([1.0, 1.0, 1.0]),
    ];
    let min_x = projected
        .iter()
        .map(|point| point[0])
        .fold(f32::INFINITY, f32::min);
    let max_x = projected
        .iter()
        .map(|point| point[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = projected
        .iter()
        .map(|point| point[1])
        .fold(f32::INFINITY, f32::min);
    let max_y = projected
        .iter()
        .map(|point| point[1])
        .fold(f32::NEG_INFINITY, f32::max);

    assert!((max_x - min_x - 14.142_136).abs() < 0.001);
    assert!((max_y - min_y - 15.732_05).abs() < 0.001);
}

#[test]
fn saved_world_block_faces_get_original_152_material_tiles() {
    let cases = [
        (1, TextureTile::Stone),
        (4, TextureTile::Cobblestone),
        (5, TextureTile::OakPlanks),
        (3, TextureTile::Dirt),
        (7, TextureTile::Bedrock),
        (12, TextureTile::Sand),
        (13, TextureTile::Gravel),
        (14, TextureTile::GoldOre),
        (15, TextureTile::IronOre),
        (16, TextureTile::CoalOre),
        (21, TextureTile::LapisOre),
        (48, TextureTile::MossyCobblestone),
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
    assert_eq!(TextureTile::Cobblestone.name(), "cobblestone");
    assert_eq!(TextureTile::MossyCobblestone.name(), "mossy_cobblestone");
}

#[test]
fn crafting_table_faces_match_original_152_sprite_selection() {
    let faces = [
        (BlockTextureFace::Bottom, TextureTile::OakPlanks),
        (BlockTextureFace::Top, TextureTile::WorkbenchTop),
        (BlockTextureFace::North, TextureTile::WorkbenchFront),
        (BlockTextureFace::South, TextureTile::WorkbenchSide),
        (BlockTextureFace::West, TextureTile::WorkbenchSide),
        (BlockTextureFace::East, TextureTile::WorkbenchSide),
    ];

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(58 | (metadata << 12));
        for (face, expected) in faces {
            assert_eq!(
                TextureTile::for_block_state_face(state, face),
                Some(expected),
                "metadata {metadata}, face {face:?}"
            );
        }
    }
}

#[test]
fn sponge_faces_select_the_original_sponge_sprite_for_all_metadata() {
    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(19 | (metadata << 12));
        for face in [
            BlockTextureFace::Bottom,
            BlockTextureFace::Top,
            BlockTextureFace::North,
            BlockTextureFace::South,
            BlockTextureFace::West,
            BlockTextureFace::East,
        ] {
            assert_eq!(
                TextureTile::for_block_state_face(state, face).map(TextureTile::name),
                Some("sponge"),
                "metadata {metadata}, face {face:?}"
            );
        }
    }
}

#[test]
fn lapis_block_faces_select_the_original_sprite_for_all_metadata() {
    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(22 | (metadata << 12));
        for face in [
            BlockTextureFace::Bottom,
            BlockTextureFace::Top,
            BlockTextureFace::North,
            BlockTextureFace::South,
            BlockTextureFace::West,
            BlockTextureFace::East,
        ] {
            assert_eq!(
                TextureTile::for_block_state_face(state, face).map(TextureTile::name),
                Some("blockLapis"),
                "metadata {metadata}, face {face:?}"
            );
        }
    }
}

#[test]
fn torch_faces_select_the_original_sprite_for_all_metadata() {
    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(50 | (metadata << 12));
        for face in [
            BlockTextureFace::Bottom,
            BlockTextureFace::Top,
            BlockTextureFace::North,
            BlockTextureFace::South,
            BlockTextureFace::West,
            BlockTextureFace::East,
        ] {
            assert_eq!(
                TextureTile::for_block_state_face(state, face).map(TextureTile::name),
                Some("torch"),
                "metadata {metadata}, face {face:?}"
            );
        }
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
fn mushroom_block_faces_match_legacy_152_metadata_textures() {
    use rustcraft_core::texture_atlas::BlockTextureFace::{
        Bottom, East, North, Side, South, Top, West,
    };

    let faces = [Bottom, Top, North, South, West, East];
    let inside = 72;
    let brown_skin = 73;
    let stem = 74;
    let red_skin = 75;
    let cases = [
        [inside; 6],
        [inside, brown_skin, brown_skin, inside, brown_skin, inside],
        [inside, brown_skin, brown_skin, inside, inside, inside],
        [inside, brown_skin, brown_skin, inside, inside, brown_skin],
        [inside, brown_skin, inside, inside, brown_skin, inside],
        [inside, brown_skin, inside, inside, inside, inside],
        [inside, brown_skin, inside, inside, inside, brown_skin],
        [inside, brown_skin, inside, brown_skin, brown_skin, inside],
        [inside, brown_skin, inside, brown_skin, inside, inside],
        [inside, brown_skin, inside, brown_skin, inside, brown_skin],
        [inside, inside, stem, stem, stem, stem],
        [inside; 6],
        [inside; 6],
        [inside; 6],
        [brown_skin; 6],
        [stem; 6],
    ];

    for (legacy_id, skin_index) in [(39_u16, brown_skin), (40_u16, red_skin)] {
        for (metadata, expected_brown) in cases.iter().enumerate() {
            let expected =
                expected_brown.map(|tile| if tile == brown_skin { skin_index } else { tile });
            for (face, expected_tile) in faces.into_iter().zip(expected) {
                let state = BlockState::from_raw(legacy_id | ((metadata as u16) << 12));
                assert_eq!(
                    TextureTile::for_block_state_face(state, face).map(|tile| tile as u8),
                    Some(expected_tile),
                    "block {legacy_id}, metadata {metadata}, face {face:?}"
                );
            }
        }
    }
    assert_eq!(
        TextureTile::for_block_state_face(BlockState::from_raw(39), Side).map(|tile| tile as u8),
        Some(inside)
    );
}

#[test]
fn tree_log_faces_match_legacy_152_axis_and_species_metadata() {
    use rustcraft_core::texture_atlas::BlockTextureFace::{
        Bottom, East, North, Side, South, Top, West,
    };

    let faces = [Bottom, Top, North, South, West, East];
    for metadata in 0_u16..=15 {
        let side_tile = 77 + (metadata & 3) as u8;
        let expected = match metadata & 12 {
            0 => [76, 76, side_tile, side_tile, side_tile, side_tile],
            4 => [side_tile, side_tile, side_tile, side_tile, 76, 76],
            8 => [side_tile, side_tile, 76, 76, side_tile, side_tile],
            _ => [side_tile; 6],
        };
        let state = BlockState::from_raw(17 | (metadata << 12));
        for (face, expected_tile) in faces.into_iter().zip(expected) {
            assert_eq!(
                TextureTile::for_block_state_face(state, face).map(|tile| tile as u8),
                Some(expected_tile),
                "metadata {metadata}, face {face:?}"
            );
        }
    }
    assert_eq!(
        TextureTile::for_block_state_face(BlockState::from_raw(17), Side).map(|tile| tile as u8),
        Some(77)
    );
}

#[test]
fn tnt_faces_match_legacy_152_top_bottom_and_side_textures() {
    use rustcraft_core::texture_atlas::BlockTextureFace::{Bottom, East, North, South, Top, West};

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(46 | (metadata << 12));
        assert_eq!(
            TextureTile::for_block_state_face(state, Top),
            Some(TextureTile::TntTop)
        );
        assert_eq!(
            TextureTile::for_block_state_face(state, Bottom),
            Some(TextureTile::TntBottom)
        );
        for face in [North, South, West, East] {
            assert_eq!(
                TextureTile::for_block_state_face(state, face),
                Some(TextureTile::TntSide),
                "metadata {metadata}, face {face:?}"
            );
        }
    }
}

#[test]
fn bookshelf_faces_match_legacy_152_plank_ends_and_book_spines() {
    use rustcraft_core::texture_atlas::BlockTextureFace::{Bottom, East, North, South, Top, West};

    for metadata in 0_u16..=15 {
        let state = BlockState::from_raw(47 | (metadata << 12));
        assert_eq!(
            TextureTile::for_block_state_face(state, Top),
            Some(TextureTile::OakPlanks)
        );
        assert_eq!(
            TextureTile::for_block_state_face(state, Bottom),
            Some(TextureTile::OakPlanks)
        );
        for face in [North, South, West, East] {
            assert_eq!(
                TextureTile::for_block_state_face(state, face),
                Some(TextureTile::BookshelfSide),
                "metadata {metadata}, face {face:?}"
            );
        }
    }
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
