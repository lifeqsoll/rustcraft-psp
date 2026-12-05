use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES, LightChannel,
    LightSectionUpdate,
};
use rustcraft_core::world::{BlockPos, ChunkPos, RegionPos};
use rustcraft_save_anvil::{
    LegacyChunkNbtMetadata, NbtLimits, REGION_HEADER_BYTES, RegionWriteLimits,
    build_legacy_chunk_nbt, export_chunk_block_arrays, export_chunk_light_arrays,
    import_region_chunk, prepare_chunk_write, rebuild_legacy_height_map,
    rebuild_resident_chunk_block_light,
};

const CHUNK: ChunkPos = ChunkPos::new(0, 0);

fn store() -> ChunkStore {
    ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * 8192, 0)
            .with_light_budget(16, 16 * LIGHT_NIBBLE_BYTES * 2),
    )
    .unwrap()
}

fn make_ready_with_block(chunks: &mut ChunkStore, handle: rustcraft_core::chunks::ChunkHandle) {
    chunks.begin_chunk_load(handle).unwrap();
    chunks
        .load_block(handle, BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Lighting)
        .unwrap();
    chunks.clear_dirty_light_sections(handle, u16::MAX).unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::MeshPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Ready)
        .unwrap();
}

fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
    let byte = &mut bytes[index / 2];
    if index & 1 == 0 {
        *byte = (*byte & 0xf0) | value;
    } else {
        *byte = (*byte & 0x0f) | (value << 4);
    }
}

fn region_with_chunk(document: &rustcraft_save_anvil::NamedTag) -> Vec<u8> {
    let mut snapshot = vec![0; REGION_HEADER_BYTES];
    let plan = prepare_chunk_write(
        &snapshot,
        RegionPos::new(0, 0),
        CHUNK,
        document,
        1,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();
    snapshot.extend_from_slice(plan.append_sectors());
    let location_offset = plan.header_index() * 4;
    snapshot[location_offset..location_offset + 4].copy_from_slice(&plan.location_entry());
    let timestamp_offset = 4096 + location_offset;
    snapshot[timestamp_offset..timestamp_offset + 4].copy_from_slice(&plan.timestamp_entry());
    snapshot
}

#[test]
fn runtime_block_and_sky_light_round_trip_through_anvil_into_chunk_store() {
    let mut source = store();
    let source_handle = source.request_chunk(CHUNK).unwrap();
    make_ready_with_block(&mut source, source_handle);

    let mut block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut block_light, 17, 12);
    set_nibble(&mut sky_light, 17, 9);
    let mut air_block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let air_sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut air_block_light, 31, 5);
    source
        .replace_section_lights_many(&[
            LightSectionUpdate::new(source_handle, 0, &block_light, &sky_light),
            LightSectionUpdate::new(source_handle, 8, &air_block_light, &air_sky_light),
        ])
        .unwrap();

    let blocks = export_chunk_block_arrays(&source, source_handle).unwrap();
    let lighting = export_chunk_light_arrays(&source, source_handle, &blocks).unwrap();
    assert_eq!(
        lighting.iter().map(|section| section.y).collect::<Vec<_>>(),
        [0, 8]
    );
    assert_eq!(lighting[0].block_light, block_light);
    assert_eq!(lighting[0].sky_light, sky_light);
    assert_eq!(lighting[1].block_light, air_block_light);
    assert_eq!(lighting[1].sky_light, air_sky_light);

    let opacity = [0; 4096];
    let height_map = rebuild_legacy_height_map(&blocks, &opacity).unwrap();
    let document = build_legacy_chunk_nbt(
        blocks,
        lighting,
        LegacyChunkNbtMetadata {
            last_update: 0,
            terrain_populated: false,
            height_map: height_map.to_vec(),
            biomes: vec![1; 256],
            entities: Vec::new(),
            tile_entities: Vec::new(),
            pending_ticks: None,
        },
        NbtLimits::DEFAULT,
    )
    .unwrap();
    let region = region_with_chunk(&document);

    let mut reopened = store();
    let imported = import_region_chunk(&region, CHUNK, &mut reopened).unwrap();
    assert_eq!(imported.section_count, 2);
    let mut block_roundtrip = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_roundtrip = vec![0; LIGHT_NIBBLE_BYTES];
    reopened
        .copy_section_lights(imported.handle, 0, &mut block_roundtrip, &mut sky_roundtrip)
        .unwrap();
    assert_eq!(block_roundtrip, block_light);
    assert_eq!(sky_roundtrip, sky_light);
    reopened
        .copy_section_lights(imported.handle, 8, &mut block_roundtrip, &mut sky_roundtrip)
        .unwrap();
    assert_eq!(block_roundtrip, air_block_light);
    assert_eq!(sky_roundtrip, air_sky_light);
}

#[test]
fn persisted_light_export_rejects_block_arrays_from_another_chunk() {
    let mut chunks = store();
    let handle = chunks.request_chunk(CHUNK).unwrap();
    make_ready_with_block(&mut chunks, handle);
    let mut blocks = export_chunk_block_arrays(&chunks, handle).unwrap();
    blocks.position = ChunkPos::new(1, 0);
    assert!(export_chunk_light_arrays(&chunks, handle, &blocks).is_err());
}

#[test]
fn pending_runtime_light_update_survives_anvil_save_and_reload() {
    let mut source = store();
    let handle = source.request_chunk(CHUNK).unwrap();
    source.begin_chunk_load(handle).unwrap();
    source
        .load_block(handle, BlockPos::new(1, 1, 1), BlockState::from_raw(1))
        .unwrap();

    let block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    set_nibble(&mut sky_light, 17, 9);
    source
        .replace_section_lights(handle, 0, &block_light, &sky_light)
        .unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::Lighting)
        .unwrap();
    source.clear_dirty_light_sections(handle, u16::MAX).unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::MeshPending)
        .unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::Ready)
        .unwrap();

    let torch = BlockPos::new(8, 15, 8);
    source.set_block(torch, BlockState::from_raw(50)).unwrap();
    let pending_mask = source.dirty_light_sections(handle).unwrap();
    assert_ne!(pending_mask, 0, "the block edit must queue relighting");

    let rebuilt = rebuild_resident_chunk_block_light(&source, handle).unwrap();
    let updates: Vec<_> = rebuilt
        .iter()
        .map(|section| {
            LightSectionUpdate::new(handle, section.y, &section.block_light, &section.sky_light)
        })
        .collect();
    source.replace_section_lights_many(&updates).unwrap();
    source
        .clear_dirty_light_sections(handle, pending_mask)
        .unwrap();
    assert_eq!(source.dirty_light_sections(handle).unwrap(), 0);
    assert!(source.is_dirty(handle).unwrap());
    assert_eq!(
        source.section_light(handle, 0, LightChannel::Sky, 17),
        Ok(9),
        "block-light recalculation must leave SkyLight intact"
    );
    assert_eq!(
        source.section_light(handle, 1, LightChannel::Block, 8 * 16 + 8),
        Ok(13),
        "torch light must propagate into the neighboring all-air section"
    );

    let blocks = export_chunk_block_arrays(&source, handle).unwrap();
    assert_eq!(
        blocks
            .sections
            .iter()
            .map(|section| section.y)
            .collect::<Vec<_>>(),
        [0]
    );
    let lighting = export_chunk_light_arrays(&source, handle, &blocks).unwrap();
    assert_eq!(
        lighting.iter().map(|section| section.y).collect::<Vec<_>>(),
        [0, 1]
    );
    let source_block_light = lighting[1].block_light.clone();
    let source_sky_light = lighting[0].sky_light.clone();
    let height_map = rebuild_legacy_height_map(&blocks, &[0; 4096]).unwrap();
    let document = build_legacy_chunk_nbt(
        blocks,
        lighting,
        LegacyChunkNbtMetadata {
            last_update: 0,
            terrain_populated: false,
            height_map: height_map.to_vec(),
            biomes: vec![1; 256],
            entities: Vec::new(),
            tile_entities: Vec::new(),
            pending_ticks: None,
        },
        NbtLimits::DEFAULT,
    )
    .unwrap();

    let region = region_with_chunk(&document);
    source
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    source
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    source.mark_saved_after_commit(handle).unwrap();
    assert!(!source.is_dirty(handle).unwrap());

    let mut reopened = store();
    let imported = import_region_chunk(&region, CHUNK, &mut reopened).unwrap();
    assert_eq!(imported.section_count, 2);
    let mut reloaded_block_light = vec![0; LIGHT_NIBBLE_BYTES];
    let mut reloaded_sky_light = vec![0; LIGHT_NIBBLE_BYTES];
    reopened
        .copy_section_lights(
            imported.handle,
            1,
            &mut reloaded_block_light,
            &mut reloaded_sky_light,
        )
        .unwrap();
    assert_eq!(reloaded_block_light, source_block_light);
    assert!(reloaded_sky_light.iter().all(|byte| *byte == 0));
    reopened
        .copy_section_lights(
            imported.handle,
            0,
            &mut reloaded_block_light,
            &mut reloaded_sky_light,
        )
        .unwrap();
    assert_eq!(reloaded_sky_light, source_sky_light);
    assert_eq!(reloaded_block_light, rebuilt[0].block_light);
}
