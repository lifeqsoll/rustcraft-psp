use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    BlockQuery, ChunkBlockWrite, ChunkError, ChunkStore, ChunkStoreConfig, SectionStorageKind,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

fn store(max_chunks: usize, max_sections: usize, max_section_bytes: usize) -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(
        max_chunks,
        max_sections,
        max_section_bytes,
        max_chunks,
    ))
    .unwrap()
}

#[test]
fn block_batch_commits_cross_chunk_updates_and_revisions_once_per_chunk() {
    let mut chunks = store(2, 2, 16 * 16 * 16 * 2 * 2);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let writes = [BlockPos::new(15, 20, 4), BlockPos::new(16, 20, 4)];

    assert_eq!(
        chunks.set_blocks_atomic(&[
            ChunkBlockWrite::new(writes[0], BlockState::from_raw(1)),
            ChunkBlockWrite::new(writes[1], BlockState::from_raw(2)),
        ]),
        Ok(2)
    );
    assert_eq!(
        chunks.resident_block(west, writes[0]),
        Ok(BlockQuery::Loaded(BlockState::from_raw(1)))
    );
    assert_eq!(
        chunks.resident_block(east, writes[1]),
        Ok(BlockQuery::Loaded(BlockState::from_raw(2)))
    );
    assert_eq!(chunks.revision(west), Ok(1));
    assert_eq!(chunks.revision(east), Ok(1));
    assert_eq!(chunks.section_revision(west, 1), Ok(1));
    assert_eq!(chunks.section_revision(east, 1), Ok(1));
    assert_ne!(chunks.dirty_light_sections(west).unwrap(), 0);
    assert_ne!(chunks.dirty_light_sections(east).unwrap(), 0);
}

#[test]
fn missing_chunk_rejects_the_whole_block_batch_without_mutation() {
    let mut chunks = store(2, 2, 16 * 16 * 16 * 2 * 2);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let first = BlockPos::new(15, 20, 4);

    assert_eq!(
        chunks.set_blocks_atomic(&[
            ChunkBlockWrite::new(first, BlockState::from_raw(1)),
            ChunkBlockWrite::new(BlockPos::new(16, 20, 4), BlockState::from_raw(2),),
        ]),
        Err(ChunkError::ChunkNotResident)
    );
    assert_eq!(
        chunks.resident_block(west, first),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(chunks.revision(west), Ok(0));
}

#[test]
fn section_budget_failure_rejects_all_batch_writes() {
    let mut chunks = store(2, 2, 16 * 16 * 16 * 2);
    let west = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
    let first = BlockPos::new(15, 20, 4);
    let second = BlockPos::new(16, 20, 4);

    assert_eq!(
        chunks.set_blocks_atomic(&[
            ChunkBlockWrite::new(first, BlockState::from_raw(1)),
            ChunkBlockWrite::new(second, BlockState::from_raw(2)),
        ]),
        Err(ChunkError::SectionBudgetExceeded)
    );
    assert_eq!(
        chunks.resident_block(west, first),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(
        chunks.resident_block(east, second),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(chunks.revision(west), Ok(0));
    assert_eq!(chunks.revision(east), Ok(0));
    assert_eq!(chunks.section_count(), 0);
    assert_eq!(chunks.section_bytes(), 0);
}

#[test]
fn duplicate_positions_are_rejected_before_any_write() {
    let mut chunks = store(1, 1, 16 * 16 * 16 * 2);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let position = BlockPos::new(3, 20, 4);

    assert_eq!(
        chunks.set_blocks_atomic(&[
            ChunkBlockWrite::new(position, BlockState::from_raw(1)),
            ChunkBlockWrite::new(position, BlockState::from_raw(2)),
        ]),
        Err(ChunkError::DuplicateBlockWrite)
    );
    assert_eq!(
        chunks.resident_block(handle, position),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(chunks.revision(handle), Ok(0));
}

#[test]
fn block_batch_replaces_packed_sections_without_losing_unedited_blocks() {
    let mut chunks = store(1, 1, 16 * 16 * 16 * 2);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let first = BlockPos::new(3, 20, 4);
    let second = BlockPos::new(4, 20, 4);
    chunks.set_block(first, BlockState::from_raw(1)).unwrap();
    chunks.set_block(second, BlockState::from_raw(2)).unwrap();
    assert_eq!(chunks.compact_sections(handle), Ok(1));
    assert_eq!(
        chunks.section_storage_kind(handle, 1),
        Ok(Some(SectionStorageKind::Palette))
    );

    assert_eq!(
        chunks.set_blocks_atomic(&[
            ChunkBlockWrite::new(first, BlockState::from_raw(3)),
            ChunkBlockWrite::new(second, BlockState::from_raw(0)),
        ]),
        Ok(2)
    );
    assert_eq!(
        chunks.resident_block(handle, first),
        Ok(BlockQuery::Loaded(BlockState::from_raw(3)))
    );
    assert_eq!(
        chunks.resident_block(handle, second),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(
        chunks.section_storage_kind(handle, 1),
        Ok(Some(SectionStorageKind::Dense))
    );
    assert_eq!(chunks.revision(handle), Ok(3));
}

#[test]
fn block_batch_removes_a_section_when_its_last_block_is_cleared() {
    let mut chunks = store(1, 1, 16 * 16 * 16 * 2);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let position = BlockPos::new(3, 20, 4);
    chunks.set_block(position, BlockState::from_raw(1)).unwrap();
    assert_eq!(chunks.section_count(), 1);

    assert_eq!(
        chunks.set_blocks_atomic(&[ChunkBlockWrite::new(position, BlockState::from_raw(0))]),
        Ok(1)
    );
    assert_eq!(chunks.section_count(), 0);
    assert_eq!(chunks.section_storage_kind(handle, 1), Ok(None));
    assert_eq!(chunks.revision(handle), Ok(2));
}

#[test]
fn packed_replacement_budget_failure_preserves_existing_and_new_sections() {
    let mut chunks = store(1, 2, 16_000);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let first = BlockPos::new(3, 20, 4);
    let second = BlockPos::new(4, 20, 4);
    let new_section = BlockPos::new(3, 36, 4);
    chunks.set_block(first, BlockState::from_raw(1)).unwrap();
    chunks.set_block(second, BlockState::from_raw(2)).unwrap();
    assert_eq!(chunks.compact_sections(handle), Ok(1));
    let bytes_before = chunks.section_bytes();
    assert!(bytes_before < 16 * 16 * 16 * 2);

    assert_eq!(
        chunks.set_blocks_atomic(&[
            ChunkBlockWrite::new(first, BlockState::from_raw(3)),
            ChunkBlockWrite::new(new_section, BlockState::from_raw(4)),
        ]),
        Err(ChunkError::SectionBudgetExceeded)
    );
    assert_eq!(
        chunks.resident_block(handle, first),
        Ok(BlockQuery::Loaded(BlockState::from_raw(1)))
    );
    assert_eq!(
        chunks.resident_block(handle, second),
        Ok(BlockQuery::Loaded(BlockState::from_raw(2)))
    );
    assert_eq!(
        chunks.resident_block(handle, new_section),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(chunks.section_count(), 1);
    assert_eq!(chunks.section_bytes(), bytes_before);
    assert_eq!(chunks.revision(handle), Ok(2));
}
