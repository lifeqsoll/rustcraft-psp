use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES, SECTION_BLOCK_COUNT,
    SECTIONS_PER_CHUNK,
};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::{
    LegacyBlockLightChunk, LegacyBlockLightRebuild, LegacyChunkBlockArrays,
    LegacySectionBlockArrays, LegacySectionLightArrays, ResidentBlockLightRebuild,
    export_chunk_block_arrays, legacy_152_block_light_properties,
    rebuild_resident_chunk_block_light,
};

fn ready_store_with(block_id: u16) -> (ChunkStore, rustcraft_core::chunks::ChunkHandle) {
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 1).with_light_budget(16, 64 * 1024),
    )
    .unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    chunks
        .load_block(
            handle,
            BlockPos::new(8, 8, 8),
            BlockState::from_raw(block_id),
        )
        .unwrap();
    let zero = vec![0; LIGHT_NIBBLE_BYTES];
    let sky = vec![0xff; LIGHT_NIBBLE_BYTES];
    chunks
        .replace_section_lights(handle, 0, &zero, &sky)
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
fn resident_rebuild_includes_empty_sections_and_preserves_stored_sky_light() {
    let (chunks, handle) = ready_store_with(74);
    let rebuilt = rebuild_resident_chunk_block_light(&chunks, handle).unwrap();

    assert_eq!(rebuilt.len(), 16);
    assert!(
        rebuilt
            .iter()
            .enumerate()
            .all(|(y, section)| section.y as usize == y)
    );
    assert_eq!(rebuilt[0].block_light.len(), LIGHT_NIBBLE_BYTES);
    assert_eq!(rebuilt[0].sky_light, vec![0xff; LIGHT_NIBBLE_BYTES]);
    let adjacent = (8 * 16 + 8) * 16 + 9;
    let byte = rebuilt[0].block_light[adjacent / 2];
    assert_eq!(
        if adjacent & 1 == 0 {
            byte & 0x0f
        } else {
            byte >> 4
        },
        8
    );
}

#[test]
fn unsupported_registered_block_fails_before_returning_partial_lighting() {
    let (chunks, handle) = ready_store_with(4095);
    let revision = chunks.light_revision(handle).unwrap();
    let result = rebuild_resident_chunk_block_light(&chunks, handle);
    assert!(result.is_err());
    assert_eq!(chunks.light_revision(handle), Ok(revision));
    assert_eq!(
        chunks.section_light(handle, 0, rustcraft_core::chunks::LightChannel::Sky, 0),
        Ok(15)
    );
}

#[test]
fn resident_snapshot_rejects_an_invalid_block_on_its_first_bounded_step() {
    let (mut chunks, handle) = ready_store_with(0);
    chunks
        .set_block(BlockPos::new(0, 0, 0), BlockState::from_raw(4095))
        .unwrap();
    let mut rebuild = ResidentBlockLightRebuild::new(&chunks, &[handle]).unwrap();

    assert_eq!(
        rebuild.step(&chunks, 1),
        Err(rustcraft_save_anvil::ResidentBlockLightError::Propagation(
            rustcraft_save_anvil::LegacyBlockLightError::UnregisteredBlockId {
                section_y: 0,
                block_id: 4095,
            }
        ))
    );
    assert_eq!(
        chunks.section_light(handle, 0, rustcraft_core::chunks::LightChannel::Sky, 0),
        Ok(15),
        "invalid block state must fail without publishing or modifying stored light"
    );
}

#[test]
fn resident_snapshot_validation_matches_legacy_output_without_a_second_cell_pass() {
    let (mut chunks, handle) = ready_store_with(50);
    for (position, block_id) in [
        (BlockPos::new(10, 8, 8), 89),
        (BlockPos::new(10, 8, 9), 1),
        (BlockPos::new(3, 3, 3), 10),
    ] {
        chunks
            .set_block(position, BlockState::from_raw(block_id))
            .unwrap();
    }

    let exported = export_chunk_block_arrays(&chunks, handle).unwrap();
    let blocks = LegacyChunkBlockArrays {
        position: exported.position,
        sections: (0..SECTIONS_PER_CHUNK)
            .map(|section_y| {
                exported
                    .sections
                    .iter()
                    .find(|section| usize::from(section.y) == section_y)
                    .cloned()
                    .unwrap_or_else(|| LegacySectionBlockArrays {
                        y: section_y as u8,
                        blocks: vec![0; SECTION_BLOCK_COUNT],
                        data: vec![0; LIGHT_NIBBLE_BYTES],
                        add: None,
                    })
            })
            .collect(),
    };
    let mut expected = (0..SECTIONS_PER_CHUNK)
        .map(|section_y| {
            let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
            let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
            if chunks
                .section_has_light_storage(handle, section_y as u8)
                .unwrap()
            {
                chunks
                    .copy_section_lights(handle, section_y as u8, &mut block_light, &mut sky_light)
                    .unwrap();
            }
            LegacySectionLightArrays {
                y: section_y as u8,
                block_light,
                sky_light,
            }
        })
        .collect::<Vec<_>>();
    let mut reference_chunks = [LegacyBlockLightChunk::new(&blocks, &mut expected)];
    let mut reference = LegacyBlockLightRebuild::new(reference_chunks.as_slice()).unwrap();
    let mut legacy_operations = 0;
    while !reference.is_complete() {
        legacy_operations += reference
            .step(reference_chunks.as_mut_slice(), usize::MAX)
            .unwrap()
            .processed_operations;
    }

    let mut resident = ResidentBlockLightRebuild::new(&chunks, &[handle]).unwrap();
    let mut duplicate_validation_operations = 0;
    let mut resident_operations = 0;
    while !resident.is_complete() {
        let progress = resident.step(&chunks, 4096).unwrap();
        resident_operations += progress.processed_operations;
        if progress.phase == rustcraft_save_anvil::LegacyBlockLightPhase::ValidateBlocks {
            duplicate_validation_operations += progress.processed_operations;
        }
    }
    let actual = resident.finish().unwrap();
    let snapshot_operations = (0..SECTIONS_PER_CHUNK)
        .filter(|&section_y| {
            chunks
                .section_storage_kind(handle, section_y as u8)
                .unwrap()
                .is_some()
        })
        .count()
        * SECTION_BLOCK_COUNT
        + (0..SECTIONS_PER_CHUNK)
            .filter(|&section_y| {
                chunks
                    .section_has_light_storage(handle, section_y as u8)
                    .unwrap()
            })
            .count();

    assert_eq!(actual.len(), 1);
    assert_eq!(actual[0].sections, expected);
    assert_eq!(duplicate_validation_operations, 0);
    assert_eq!(
        snapshot_operations + legacy_operations,
        resident_operations + SECTIONS_PER_CHUNK * SECTION_BLOCK_COUNT,
        "resident snapshot fusion removes one legacy cell-validation pass"
    );
}

#[test]
fn resident_rebuild_can_relight_skylight_with_a_per_step_budget() {
    let (mut chunks, handle) = ready_store_with(0);
    for z in 0..16 {
        for x in 0..16 {
            if (x, z) != (8, 8) {
                chunks
                    .set_block(BlockPos::new(x, 8, z), BlockState::from_raw(1))
                    .unwrap();
            }
        }
    }
    let opacity = core::array::from_fn(|id| {
        legacy_152_block_light_properties(id as u16)
            .map_or(0, |properties| properties.light_opacity)
    });
    let run_rebuild = |chunks: &ChunkStore, handle| {
        let mut rebuild =
            ResidentBlockLightRebuild::new_with_skylight(chunks, &[handle], &opacity).unwrap();
        let mut total_operations = 0;
        loop {
            let progress = rebuild.step(chunks, 64).unwrap();
            assert!(progress.processed_operations <= 64);
            total_operations += progress.processed_operations;
            if progress.complete {
                break;
            }
            assert!(progress.processed_operations > 0);
        }
        assert!(total_operations > 64);
        rebuild.finish().unwrap()
    };
    let below = 7 * 16 * 16 + 8 * 16 + 8;
    let above = 9 * 16 * 16 + 8 * 16 + 8;

    let opened = run_rebuild(&chunks, handle);
    assert_eq!(opened[0].sections[0].sky_light[below / 2] & 0x0f, 15);
    assert_eq!(opened[0].sections[0].sky_light[above / 2] & 0x0f, 15);

    chunks
        .set_block(BlockPos::new(8, 8, 8), BlockState::from_raw(1))
        .unwrap();
    let closed = run_rebuild(&chunks, handle);
    assert_eq!(closed[0].sections[0].sky_light[below / 2] & 0x0f, 0);

    chunks
        .set_block(BlockPos::new(8, 8, 8), BlockState::from_raw(0))
        .unwrap();
    let reopened = run_rebuild(&chunks, handle);
    assert_eq!(reopened[0].sections[0].sky_light[below / 2] & 0x0f, 15);
    assert!(
        reopened[0].sections[0]
            .block_light
            .iter()
            .all(|&value| value == 0)
    );
}
