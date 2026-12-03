use rustcraft_core::chunks::ChunkLifecycle;
use rustcraft_core::debug_world::ChunkBackedDebugScene;
use rustcraft_core::world::ChunkPos;

#[test]
fn chunk_backed_debug_scene_reports_ready_storage_and_mesh_provenance() {
    let mut scene = ChunkBackedDebugScene::build().unwrap();
    let record = scene.record().unwrap();

    assert_eq!(record.chunk_position, ChunkPos::new(0, 0));
    assert_eq!(record.section_y, 0);
    assert_eq!(record.lifecycle, ChunkLifecycle::Ready);
    assert_eq!(record.block_revision, 10);
    assert_eq!(record.occupied_blocks, 10);
    assert_eq!(record.vertex_count, 150);
    assert!(!record.mesh_stale);
    assert_eq!(scene.mesh().vertices().len(), 150);

    let encoded = record.encode();
    assert_eq!(&encoded[..8], b"B03CHN1\0");
    assert_eq!(i32::from_le_bytes(encoded[8..12].try_into().unwrap()), 0);
    assert_eq!(i32::from_le_bytes(encoded[12..16].try_into().unwrap()), 0);
    assert_eq!(encoded[16], 0);
    assert_eq!(encoded[17], 5);
    assert_eq!(u16::from_le_bytes(encoded[18..20].try_into().unwrap()), 10);
    assert_eq!(u32::from_le_bytes(encoded[20..24].try_into().unwrap()), 150);
    assert_eq!(u64::from_le_bytes(encoded[24..32].try_into().unwrap()), 10);
    assert_eq!(encoded[32], 0);

    assert!(!scene.refresh_mesh_if_stale().unwrap());
    assert!(
        scene
            .set_block(
                rustcraft_core::world::BlockPos::new(7, 2, 7),
                rustcraft_core::blocks::BlockState::from_raw(1),
            )
            .unwrap()
    );
    let stale_record = scene.record().unwrap();
    assert_eq!(stale_record.block_revision, 11);
    assert_eq!(stale_record.occupied_blocks, 11);
    assert_eq!(stale_record.vertex_count, 150);
    assert!(stale_record.mesh_stale);

    assert!(scene.refresh_mesh_if_stale().unwrap());
    assert!(!scene.refresh_mesh_if_stale().unwrap());
    let refreshed_record = scene.record().unwrap();
    assert_eq!(refreshed_record.block_revision, 11);
    assert_eq!(refreshed_record.occupied_blocks, 11);
    assert_eq!(refreshed_record.vertex_count, 174);
    assert!(!refreshed_record.mesh_stale);
}
