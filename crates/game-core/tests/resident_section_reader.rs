use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    ChunkError, ChunkStore, ChunkStoreConfig, SECTION_BLOCK_COUNT, SectionStorageKind,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

fn store() -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(2, 32, 32 * 8192, 2)).unwrap()
}

fn section_index(x: usize, y: usize, z: usize) -> usize {
    (y * 16 + z) * 16 + x
}

#[test]
fn resident_section_reader_matches_dense_and_compacted_palette_states() {
    let mut chunks = store();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let first = BlockState::from_raw(0x1001);
    let second = BlockState::from_raw(0x2abc);
    chunks.set_block(BlockPos::new(1, 2, 3), first).unwrap();
    chunks.set_block(BlockPos::new(14, 5, 12), second).unwrap();
    assert_eq!(
        chunks.section_storage_kind(handle, 0).unwrap(),
        Some(SectionStorageKind::Dense)
    );

    let read_and_check = |chunks: &ChunkStore| {
        let reader = chunks
            .resident_section_block_reader(handle, 0)
            .unwrap()
            .unwrap();
        assert_eq!(reader.block_at(section_index(1, 2, 3)), Ok(first));
        assert_eq!(reader.block_at(section_index(14, 5, 12)), Ok(second));
        assert_eq!(
            reader.block_at(section_index(4, 4, 4)),
            Ok(BlockState::from_raw(0))
        );
        assert_eq!(
            reader.block_at(SECTION_BLOCK_COUNT),
            Err(ChunkError::SectionIndexOutOfBounds)
        );
    };
    read_and_check(&chunks);

    assert_eq!(chunks.compact_sections(handle), Ok(1));
    assert_eq!(
        chunks.section_storage_kind(handle, 0).unwrap(),
        Some(SectionStorageKind::Palette)
    );
    read_and_check(&chunks);
    assert!(
        chunks
            .resident_section_block_reader(handle, 1)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        chunks.resident_section_block_reader(handle, 16).err(),
        Some(ChunkError::InvalidSectionY)
    );
}
