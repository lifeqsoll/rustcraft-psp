//! Dirty chunk write coordination over the validated Anvil primitives.

use alloc::vec::Vec;
use rustcraft_core::chunks::{ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore};
use rustcraft_core::world::RegionPos;
use rustcraft_platform_api::Storage;

use crate::read_region_snapshot_recovering;
use crate::{
    ChunkEditWriteError, ChunkExportError, LegacySectionLightArrays, RegionWriteLimits,
    TransactionError, commit_region_write_owned, export_chunk_block_arrays,
    prepare_legacy_chunk_edit_write,
};

/// Failure while exporting, planning, or committing one resident dirty chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkSaveError {
    NotDirty,
    Chunk(ChunkError),
    Export(ChunkExportError),
    Plan(ChunkEditWriteError),
    Transaction(TransactionError),
    TransactionAndLifecycle {
        transaction: TransactionError,
        lifecycle: ChunkError,
    },
    CommittedButLifecycle(ChunkError),
}

impl From<ChunkError> for ChunkSaveError {
    fn from(error: ChunkError) -> Self {
        Self::Chunk(error)
    }
}

impl From<ChunkExportError> for ChunkSaveError {
    fn from(error: ChunkExportError) -> Self {
        Self::Export(error)
    }
}

impl From<ChunkEditWriteError> for ChunkSaveError {
    fn from(error: ChunkEditWriteError) -> Self {
        Self::Plan(error)
    }
}

/// Export, prepare, and journal-commit one dirty imported chunk.
///
/// The chunk's original record is decoded from `region_snapshot`; its other
/// NBT fields are retained by the rewrite. On transaction failure the chunk
/// returns to `Ready` and remains dirty. It is marked clean only after the
/// storage transaction succeeds. The caller supplies the region snapshot,
/// timestamp, and light arrays for any newly introduced sections.
///
/// This operation does not recalculate `HeightMap`, block/sky light, world
/// time, entities, or player/level metadata. Callers must provide compatible
/// world state before using it as a gameplay save path.
#[allow(clippy::too_many_arguments)]
pub fn commit_chunk_block_edit<S: Storage>(
    chunks: &mut ChunkStore,
    handle: ChunkHandle,
    storage: &mut S,
    region_path: &str,
    journal_path: &str,
    journal_temp_path: &str,
    region_snapshot: &[u8],
    region_position: RegionPos,
    new_section_lighting: Vec<LegacySectionLightArrays>,
    timestamp: u32,
    limits: RegionWriteLimits,
) -> Result<(), ChunkSaveError> {
    if !chunks.is_dirty(handle)? {
        return Err(ChunkSaveError::NotDirty);
    }
    let position = chunks.position(handle)?;
    let block_arrays = export_chunk_block_arrays(chunks, handle)?;
    let plan = prepare_legacy_chunk_edit_write(
        region_snapshot,
        region_position,
        position,
        block_arrays,
        new_section_lighting,
        timestamp,
        limits,
    )?;

    chunks.advance_lifecycle(handle, ChunkLifecycle::EvictPending)?;
    chunks.advance_lifecycle(handle, ChunkLifecycle::Saving)?;
    match commit_region_write_owned(
        storage,
        region_path,
        journal_path,
        journal_temp_path,
        region_snapshot,
        plan,
        limits.region,
    ) {
        Ok(()) => chunks
            .mark_saved_after_commit(handle)
            .map_err(ChunkSaveError::CommittedButLifecycle),
        Err(transaction) => match chunks.finish_save_failure(handle) {
            Ok(()) => Err(ChunkSaveError::Transaction(transaction)),
            Err(lifecycle) => Err(ChunkSaveError::TransactionAndLifecycle {
                transaction,
                lifecycle,
            }),
        },
    }
}

/// Recover a pending region journal, read a validated snapshot into a caller
/// buffer, then save one dirty imported chunk through the journaled writer.
///
/// The caller owns the snapshot memory so PSP builds can use a configured
/// scratch allocation instead of allocating another full region copy. This
/// helper orders recovery before snapshot reading, but still requires explicit
/// vanilla-compatible timestamp and lighting inputs. It does not recompute
/// height maps, block/sky light, world time, or other world metadata.
#[allow(clippy::too_many_arguments)]
pub fn commit_chunk_block_edit_from_storage<S: Storage>(
    chunks: &mut ChunkStore,
    handle: ChunkHandle,
    storage: &mut S,
    region_path: &str,
    journal_path: &str,
    journal_temp_path: &str,
    snapshot_buffer: &mut [u8],
    region_position: RegionPos,
    new_section_lighting: Vec<LegacySectionLightArrays>,
    timestamp: u32,
    limits: RegionWriteLimits,
) -> Result<(), ChunkSaveError> {
    let snapshot_len = read_region_snapshot_recovering(
        storage,
        region_path,
        journal_path,
        snapshot_buffer,
        limits.region,
    )
    .map_err(ChunkSaveError::Transaction)?;
    commit_chunk_block_edit(
        chunks,
        handle,
        storage,
        region_path,
        journal_path,
        journal_temp_path,
        &snapshot_buffer[..snapshot_len],
        region_position,
        new_section_lighting,
        timestamp,
        limits,
    )
}
