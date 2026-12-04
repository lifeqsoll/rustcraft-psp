use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{
    BlockQuery, ChunkError, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationFailure,
    GenerationOutcome, SectionStorageKind,
};
use rustcraft_core::world::{BlockPos, ChunkPos, LocalBlockPos};

fn store(
    max_chunks: usize,
    max_sections: usize,
    max_section_bytes: usize,
    max_jobs: usize,
) -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(
        max_chunks,
        max_sections,
        max_section_bytes,
        max_jobs,
    ))
    .unwrap()
}

fn position_for_index(index: usize) -> BlockPos {
    let x = (index % 16) as u8;
    let z = ((index / 16) % 16) as u8;
    let y = (index / 256) as u8;
    let local = LocalBlockPos::new(x, y, z).unwrap();
    BlockPos::new(
        i32::from(local.x()),
        i32::from(local.y()),
        i32::from(local.z()),
    )
}

#[test]
fn unloaded_chunks_are_not_air_and_signed_requests_are_idempotent() {
    let mut chunks = store(1, 1, 8192, 1);
    let pos = BlockPos::new(-1, 0, -1);
    assert_eq!(chunks.block(pos), BlockQuery::Unloaded);

    let handle = chunks.request_chunk(ChunkPos::new(-1, -1)).unwrap();
    assert_eq!(chunks.request_chunk(ChunkPos::new(-1, -1)), Ok(handle));
    assert_eq!(chunks.block(pos), BlockQuery::Unloaded);
    assert_eq!(
        chunks.resident_block(handle, pos),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    assert_eq!(chunks.block(pos), BlockQuery::Unloaded);
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    assert_eq!(
        chunks.block(pos),
        BlockQuery::Loaded(BlockState::from_raw(0))
    );
    assert_eq!(
        chunks.request_chunk(ChunkPos::new(0, 0)),
        Err(ChunkError::ChunkCapacityFull)
    );
    assert_eq!(
        chunks.block(BlockPos::new(0, 256, 0)),
        BlockQuery::OutOfBounds
    );
}

#[test]
fn disk_loading_stays_unpublished_and_clean_until_ready() {
    let mut chunks = store(1, 2, 16_384, 1);
    let handle = chunks.request_chunk(ChunkPos::new(-1, 0)).unwrap();
    let block = BlockPos::new(-1, 20, 3);
    let state = BlockState::from_raw(0xa123);

    chunks.begin_chunk_load(handle).unwrap();
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Loading));
    chunks.load_block(handle, block, state).unwrap();
    assert!(!chunks.is_dirty(handle).unwrap());
    assert_eq!(chunks.block(block), BlockQuery::Unloaded);
    assert_eq!(
        chunks.resident_block(handle, block),
        Ok(BlockQuery::Loaded(state))
    );

    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    assert_eq!(chunks.block(block), BlockQuery::Loaded(state));
    assert!(!chunks.is_dirty(handle).unwrap());
}

#[test]
fn retrying_a_failed_disk_load_discards_private_partial_sections() {
    let mut chunks = store(1, 1, 8192, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let old_block = BlockPos::new(1, 2, 3);
    let new_block = BlockPos::new(4, 5, 6);

    chunks.begin_chunk_load(handle).unwrap();
    chunks
        .load_block(handle, old_block, BlockState::from_raw(1))
        .unwrap();
    assert_eq!(chunks.section_count(), 1);
    chunks.fail_chunk_load(handle).unwrap();
    assert_eq!(chunks.block(old_block), BlockQuery::Unloaded);

    chunks.begin_chunk_load(handle).unwrap();
    assert_eq!(chunks.section_count(), 0);
    assert_eq!(
        chunks.resident_block(handle, old_block),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    chunks
        .load_block(handle, new_block, BlockState::from_raw(2))
        .unwrap();
    assert_eq!(
        chunks.resident_block(handle, old_block),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(
        chunks.resident_block(handle, new_block),
        Ok(BlockQuery::Loaded(BlockState::from_raw(2)))
    );
    assert!(!chunks.is_dirty(handle).unwrap());
}

#[test]
fn impossible_chunk_origins_and_out_of_bounds_writes_are_rejected() {
    let mut chunks = store(2, 1, 8192, 1);
    assert_eq!(
        chunks.request_chunk(ChunkPos::new(i32::MAX, 0)),
        Err(ChunkError::ChunkCoordinateOutOfRange)
    );
    chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    assert_eq!(
        chunks.set_block(BlockPos::new(16, 0, 0), BlockState::from_raw(1)),
        Err(ChunkError::ChunkNotResident)
    );
    assert_eq!(
        chunks.set_block(BlockPos::new(0, 256, 0), BlockState::from_raw(1)),
        Err(ChunkError::BlockOutOfBounds)
    );
    let handle = chunks.request_chunk(ChunkPos::new(-1, 0)).unwrap();
    assert_eq!(
        chunks.resident_block(handle, BlockPos::new(0, 0, 0)),
        Err(ChunkError::ChunkNotResident)
    );
}

#[test]
fn chunk_revision_changes_only_after_a_successful_block_change() {
    let mut chunks = store(1, 1, 8191, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(1, 2, 3);
    assert_eq!(chunks.revision(handle), Ok(0));
    assert_eq!(
        chunks.set_block(block, BlockState::from_raw(1)),
        Err(ChunkError::SectionBudgetExceeded)
    );
    assert_eq!(chunks.revision(handle), Ok(0));
    assert_eq!(chunks.set_block(block, BlockState::from_raw(0)), Ok(()));
    assert_eq!(chunks.revision(handle), Ok(0));

    let mut chunks = store(1, 1, 8192, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();
    assert_eq!(chunks.revision(handle), Ok(1));
    chunks.set_block(block, BlockState::from_raw(1)).unwrap();
    assert_eq!(chunks.revision(handle), Ok(1));
    chunks.set_block(block, BlockState::from_raw(2)).unwrap();
    assert_eq!(chunks.revision(handle), Ok(2));
}

#[test]
fn dirty_chunk_eviction_requires_a_save_commit_and_failed_saves_keep_dirty_state() {
    let mut chunks = store(1, 1, 8192, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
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
    chunks
        .set_block(BlockPos::new(1, 1, 1), BlockState::from_raw(4))
        .unwrap();
    assert_eq!(chunks.evict_clean(handle), Err(ChunkError::DirtyChunk));
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    assert_eq!(chunks.pin(handle), Err(ChunkError::InvalidTransition));
    chunks.finish_save_failure(handle).unwrap();
    assert!(chunks.is_dirty(handle).unwrap());
    assert_eq!(chunks.evict_clean(handle), Err(ChunkError::DirtyChunk));

    chunks
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    chunks.mark_saved_after_commit(handle).unwrap();
    assert!(!chunks.is_dirty(handle).unwrap());
    assert_eq!(
        chunks.block(BlockPos::new(1, 1, 1)),
        BlockQuery::Loaded(BlockState::from_raw(4))
    );
    chunks.evict_clean(handle).unwrap();
    assert_eq!(chunks.section_bytes(), 0);
}

#[test]
fn batch_eviction_checks_every_chunk_before_removing_any() {
    let mut chunks = store(2, 2, 16_384, 2);
    let first_position = ChunkPos::new(0, 0);
    let second_position = ChunkPos::new(1, 0);
    let first = ready_chunk(&mut chunks, first_position);
    let second = ready_chunk(&mut chunks, second_position);
    assert_eq!(
        chunks.evict_clean_many(&[first_position, first_position]),
        Err(ChunkError::DuplicateChunkPosition)
    );
    assert_eq!(chunks.position(first), Ok(first_position));
    chunks.mark_dirty(second).unwrap();

    assert_eq!(
        chunks.evict_clean_many(&[first_position, second_position]),
        Err(ChunkError::DirtyChunk)
    );
    assert_eq!(chunks.position(first), Ok(first_position));
    assert_eq!(chunks.position(second), Ok(second_position));
    assert_eq!(chunks.resident_chunk_count(), 2);
}

#[test]
fn batch_eviction_removes_all_prevalidated_clean_chunks() {
    let mut chunks = store(2, 2, 16_384, 2);
    let first = ready_chunk(&mut chunks, ChunkPos::new(0, 0));
    let second = ready_chunk(&mut chunks, ChunkPos::new(1, 0));

    chunks
        .evict_clean_many(&[ChunkPos::new(0, 0), ChunkPos::new(1, 0)])
        .unwrap();

    assert_eq!(chunks.position(first), Err(ChunkError::StaleChunkHandle));
    assert_eq!(chunks.position(second), Err(ChunkError::StaleChunkHandle));
    assert_eq!(chunks.resident_chunk_count(), 0);
}

fn ready_chunk(chunks: &mut ChunkStore, position: ChunkPos) -> rustcraft_core::chunks::ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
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
    handle
}

#[test]
fn empty_sections_are_sparse_and_section_quota_failure_preserves_state() {
    let mut chunks = store(1, 1, 8191, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    assert_eq!(chunks.section_count(), 0);
    assert_eq!(chunks.section_bytes(), 0);

    let block = BlockPos::new(2, 7, 3);
    assert_eq!(
        chunks.set_block(block, BlockState::from_raw(1)),
        Err(ChunkError::SectionBudgetExceeded)
    );
    assert_eq!(chunks.block(block), BlockQuery::Unloaded);
    assert_eq!(
        chunks.resident_block(handle, block),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert_eq!(chunks.section_count(), 0);
    assert_eq!(chunks.section_bytes(), 0);
    assert!(!chunks.is_dirty(handle).unwrap());
}

#[test]
fn clearing_the_last_block_frees_a_compacted_section_without_dense_growth() {
    let mut chunks = store(1, 1, 8192, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(8, 31, 12);
    chunks.set_block(block, BlockState::from_raw(7)).unwrap();
    assert_eq!(chunks.compact_sections(handle), Ok(1));
    assert!(chunks.section_bytes() < 8192);

    chunks.set_block(block, BlockState::from_raw(0)).unwrap();
    assert_eq!(chunks.section_count(), 0);
    assert_eq!(chunks.section_bytes(), 0);
    assert_eq!(
        chunks.resident_block(handle, block),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0)))
    );
    assert!(chunks.is_dirty(handle).unwrap());
}

#[test]
fn palette_compaction_and_dense_worst_case_preserve_all_section_states() {
    let mut chunks = store(1, 1, 8192, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();

    let expected: Vec<_> = (0..4096)
        .map(|index| BlockState::from_raw((index % 257 + 1) as u16))
        .collect();
    for (index, state) in expected.iter().copied().enumerate() {
        chunks.set_block(position_for_index(index), state).unwrap();
    }
    assert_eq!(
        chunks.section_storage_kind(handle, 0).unwrap(),
        Some(SectionStorageKind::Dense)
    );
    assert_eq!(chunks.section_bytes(), 8192);

    assert_eq!(chunks.compact_sections(handle).unwrap(), 1);
    assert_eq!(
        chunks.section_storage_kind(handle, 0).unwrap(),
        Some(SectionStorageKind::Palette)
    );
    assert!(chunks.section_bytes() < 8192);
    for (index, state) in expected.iter().copied().enumerate() {
        assert_eq!(
            chunks.resident_block(handle, position_for_index(index)),
            Ok(BlockQuery::Loaded(state))
        );
    }

    let dense: Vec<_> = (0..4096)
        .map(|index| BlockState::from_raw((index + 1) as u16))
        .collect();
    for (index, state) in dense.iter().copied().enumerate() {
        chunks.set_block(position_for_index(index), state).unwrap();
    }
    assert_eq!(
        chunks.section_storage_kind(handle, 0).unwrap(),
        Some(SectionStorageKind::Dense)
    );
    assert_eq!(chunks.section_bytes(), 8192);
    assert_eq!(chunks.compact_sections(handle).unwrap(), 0);
    for (index, state) in dense.iter().copied().enumerate() {
        assert_eq!(
            chunks.resident_block(handle, position_for_index(index)),
            Ok(BlockQuery::Loaded(state))
        );
    }
}

#[test]
fn generation_queue_is_bounded_and_jobs_pin_chunks_until_completion() {
    let mut chunks = store(2, 2, 16_384, 1);
    let first = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let second = chunks.request_chunk(ChunkPos::new(-1, 0)).unwrap();

    chunks.enqueue_generation(first).unwrap();
    assert_eq!(chunks.lifecycle(first), Ok(ChunkLifecycle::Generating));
    assert_eq!(chunks.pin_count(first), Ok(1));
    assert_eq!(chunks.generation_queue_len(), 1);
    assert_eq!(
        chunks.enqueue_generation(second),
        Err(ChunkError::GenerationQueueFull)
    );
    assert_eq!(chunks.lifecycle(second), Ok(ChunkLifecycle::Requested));
    assert_eq!(chunks.pin_count(second), Ok(0));

    let job = chunks.take_generation_job().unwrap();
    assert_eq!(job.chunk(), first);
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    assert_eq!(chunks.pin_count(first), Ok(0));
    assert_eq!(
        chunks.lifecycle(first),
        Ok(ChunkLifecycle::AwaitingPopulation)
    );

    chunks
        .advance_lifecycle(first, ChunkLifecycle::Lighting)
        .unwrap();
    chunks
        .advance_lifecycle(first, ChunkLifecycle::MeshPending)
        .unwrap();
    chunks
        .advance_lifecycle(first, ChunkLifecycle::Ready)
        .unwrap();
    chunks.pin(first).unwrap();
    assert_eq!(chunks.evict_clean(first), Err(ChunkError::ChunkPinned));
    chunks.unpin(first).unwrap();
    chunks.mark_dirty(first).unwrap();
    assert_eq!(chunks.evict_clean(first), Err(ChunkError::DirtyChunk));
    assert_eq!(chunks.lifecycle(first), Ok(ChunkLifecycle::Ready));
}

#[test]
fn injected_generation_failure_and_cancellation_preserve_chunk_data_and_release_pins() {
    let mut chunks = store(1, 1, 8192, 1);
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let block = BlockPos::new(4, 9, 5);
    let state = BlockState::from_raw(0x1234);
    chunks.set_block(block, state).unwrap();

    chunks.enqueue_generation(handle).unwrap();
    let failed = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(
            failed,
            GenerationOutcome::Failed(GenerationFailure::Injected),
        )
        .unwrap();
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Failed));
    assert_eq!(chunks.pin_count(handle), Ok(0));
    assert_eq!(chunks.block(block), BlockQuery::Unloaded);
    assert_eq!(
        chunks.resident_block(handle, block),
        Ok(BlockQuery::Loaded(state))
    );
    assert!(chunks.is_dirty(handle).unwrap());

    chunks.enqueue_generation(handle).unwrap();
    let cancelled = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(cancelled, GenerationOutcome::Cancelled)
        .unwrap();
    assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Requested));
    assert_eq!(chunks.pin_count(handle), Ok(0));
    assert_eq!(
        chunks.resident_block(handle, block),
        Ok(BlockQuery::Loaded(state))
    );
    assert_eq!(chunks.evict_clean(handle), Err(ChunkError::DirtyChunk));
}

#[test]
fn stale_handles_and_completed_jobs_cannot_target_reused_slots() {
    let mut chunks = store(1, 1, 8192, 1);
    let old = chunks.request_chunk(ChunkPos::new(1, 2)).unwrap();
    chunks.enqueue_generation(old).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    chunks
        .advance_lifecycle(old, ChunkLifecycle::Lighting)
        .unwrap();
    chunks
        .advance_lifecycle(old, ChunkLifecycle::MeshPending)
        .unwrap();
    chunks
        .advance_lifecycle(old, ChunkLifecycle::Ready)
        .unwrap();
    chunks.evict_clean(old).unwrap();

    let new = chunks.request_chunk(ChunkPos::new(-1, -2)).unwrap();
    assert_ne!(new, old);
    assert_eq!(chunks.lifecycle(old), Err(ChunkError::StaleChunkHandle));
    assert_eq!(
        chunks.finish_generation_job(job, GenerationOutcome::Succeeded),
        Err(ChunkError::StaleGenerationJob)
    );
    assert_eq!(chunks.lifecycle(new), Ok(ChunkLifecycle::Requested));
}
