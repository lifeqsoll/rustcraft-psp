use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::rebuild_resident_chunk_block_light;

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
