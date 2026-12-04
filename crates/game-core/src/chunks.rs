//! Bounded resident chunk and section storage with cooperative generation jobs.
//!
//! This is an in-memory lifecycle layer, not a world generator or disk codec.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::packing::{PackedPalette, PaletteError};
use crate::world::{BlockPos, ChunkPos};

pub const CHUNK_WIDTH: i32 = 16;
pub const CHUNK_HEIGHT: i32 = 256;
pub const SECTION_EDGE: usize = 16;
pub const SECTION_BLOCK_COUNT: usize = SECTION_EDGE * SECTION_EDGE * SECTION_EDGE;
pub const SECTION_DENSE_BYTES: usize = SECTION_BLOCK_COUNT * core::mem::size_of::<BlockState>();
pub const SECTIONS_PER_CHUNK: usize = 16;

const AIR: BlockState = BlockState::from_raw(0);

/// Fixed limits for all resident pools owned by [`ChunkStore`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkStoreConfig {
    pub max_chunks: usize,
    pub max_sections: usize,
    /// Retained block-state payload bytes; temporary compaction scratch is separate.
    pub max_section_bytes: usize,
    pub max_generation_jobs: usize,
}

impl ChunkStoreConfig {
    pub const fn new(
        max_chunks: usize,
        max_sections: usize,
        max_section_bytes: usize,
        max_generation_jobs: usize,
    ) -> Self {
        Self {
            max_chunks,
            max_sections,
            max_section_bytes,
            max_generation_jobs,
        }
    }
}

/// A resident chunk's progress through loading, generation, and eviction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkLifecycle {
    Requested,
    Loading,
    Generating,
    AwaitingPopulation,
    Lighting,
    MeshPending,
    Ready,
    EvictPending,
    Saving,
    Failed,
}

/// A world query distinguishes resident air from data that is not loaded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockQuery {
    Unloaded,
    OutOfBounds,
    Loaded(BlockState),
    StorageError,
}

/// Resident section representation selected by the measured payload size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionStorageKind {
    Uniform,
    Palette,
    Dense,
}

/// A generation worker's terminal outcome. The queue itself is cooperative and bounded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GenerationOutcome {
    Succeeded,
    Cancelled,
    Failed(GenerationFailure),
}

/// A specific generation failure recorded on the resident chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GenerationFailure {
    Injected,
    ResourceExhausted,
    WorkerError,
}

/// A handle is valid only for the slot generation from which it was created.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ChunkHandle {
    slot: usize,
    generation: u32,
}

/// Opaque identity/lifecycle/block-revision token used to reject stale boundary meshes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkMeshToken {
    handle: ChunkHandle,
    lifecycle: ChunkLifecycle,
    revision: u64,
}

/// A generation job token. It is single-use and becomes stale after completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenerationJob {
    chunk: ChunkHandle,
    ticket: u64,
}

impl GenerationJob {
    pub const fn chunk(self) -> ChunkHandle {
        self.chunk
    }
}

/// Bounded chunk, section, memory, transition, and job errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkError {
    AllocationFailed,
    ChunkCapacityFull,
    ChunkCoordinateOutOfRange,
    ChunkNotResident,
    DuplicateChunkPosition,
    SectionCapacityFull,
    SectionBudgetExceeded,
    GenerationQueueFull,
    GenerationTicketExhausted,
    ChunkPinned,
    ChunkNotPinned,
    DirtyChunk,
    RevisionExhausted,
    InvalidTransition,
    InvalidSectionY,
    BlockOutOfBounds,
    SectionIndexOutOfBounds,
    StaleChunkHandle,
    StaleSectionHandle,
    StaleGenerationJob,
    HandleGenerationExhausted,
    Palette(PaletteError),
}

impl From<PaletteError> for ChunkError {
    fn from(error: PaletteError) -> Self {
        Self::Palette(error)
    }
}

/// A bounded collection of resident chunks and their shared section/job pools.
pub struct ChunkStore {
    config: ChunkStoreConfig,
    chunks: Vec<ChunkSlot>,
    sections: SectionPool,
    generation_jobs: Vec<Option<GenerationJob>>,
    generation_head: usize,
    generation_len: usize,
    next_job_ticket: u64,
    resident_chunks: usize,
}

impl ChunkStore {
    pub fn new(config: ChunkStoreConfig) -> Result<Self, ChunkError> {
        let mut chunks = Vec::new();
        chunks
            .try_reserve_exact(config.max_chunks)
            .map_err(|_| ChunkError::AllocationFailed)?;
        chunks.resize_with(config.max_chunks, || ChunkSlot {
            generation: 1,
            chunk: None,
        });

        let sections = SectionPool::new(config.max_sections, config.max_section_bytes)?;

        let mut generation_jobs = Vec::new();
        generation_jobs
            .try_reserve_exact(config.max_generation_jobs)
            .map_err(|_| ChunkError::AllocationFailed)?;
        generation_jobs.resize(config.max_generation_jobs, None);

        Ok(Self {
            config,
            chunks,
            sections,
            generation_jobs,
            generation_head: 0,
            generation_len: 0,
            next_job_ticket: 1,
            resident_chunks: 0,
        })
    }

    /// Creates a resident requested chunk or returns its existing handle.
    pub fn request_chunk(&mut self, position: ChunkPos) -> Result<ChunkHandle, ChunkError> {
        if position.block_origin().is_err() {
            return Err(ChunkError::ChunkCoordinateOutOfRange);
        }
        if let Some(index) = self.chunks.iter().position(|slot| {
            slot.chunk
                .as_ref()
                .is_some_and(|chunk| chunk.position == position)
        }) {
            return Ok(self.handle_for_slot(index));
        }

        let index = self
            .chunks
            .iter()
            .position(|slot| slot.chunk.is_none())
            .ok_or(ChunkError::ChunkCapacityFull)?;
        let slot = &mut self.chunks[index];
        slot.chunk = Some(Chunk::new(position));
        self.resident_chunks += 1;
        Ok(self.handle_for_slot(index))
    }

    /// Returns a world block while preserving the distinction between unloaded and air.
    pub fn block(&self, position: BlockPos) -> BlockQuery {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return BlockQuery::OutOfBounds;
        }
        let chunk_position = position.chunk();
        let Some(chunk_index) = self.find_chunk_slot(chunk_position) else {
            return BlockQuery::Unloaded;
        };
        let Some(chunk) = self.chunks[chunk_index].chunk.as_ref() else {
            return BlockQuery::StorageError;
        };
        if chunk.lifecycle != ChunkLifecycle::Ready {
            return BlockQuery::Unloaded;
        }
        match self.resident_block(self.handle_for_slot(chunk_index), position) {
            Ok(query) => query,
            Err(_) => BlockQuery::StorageError,
        }
    }

    /// Reads a chunk's stored block state without asserting that the chunk is world-ready.
    /// Load and generation workers use this to inspect partial resident data safely.
    pub fn resident_block(
        &self,
        handle: ChunkHandle,
        position: BlockPos,
    ) -> Result<BlockQuery, ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Err(ChunkError::BlockOutOfBounds);
        }
        let chunk = self.chunk(handle)?;
        if position.chunk() != chunk.position {
            return Err(ChunkError::ChunkNotResident);
        }
        let local = position.local();
        let section_y = (position.y / CHUNK_WIDTH) as usize;
        let Some(section_handle) = chunk.sections[section_y] else {
            return Ok(BlockQuery::Loaded(AIR));
        };
        let index = local.section_index();
        Ok(BlockQuery::Loaded(
            self.sections.block(section_handle, index)?,
        ))
    }

    /// Sets one resident block. A successful change marks its chunk dirty.
    pub fn set_block(&mut self, position: BlockPos, state: BlockState) -> Result<(), ChunkError> {
        self.write_block(position, state, None)
    }

    /// Begins a synchronous disk load for a requested or failed chunk.
    ///
    /// Any sections left by a previously failed load are released before the
    /// chunk enters `Loading`. The chunk remains invisible to world queries
    /// until its normal lighting/mesh/ready transitions complete.
    pub fn begin_chunk_load(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk(handle)?;
        if !matches!(
            chunk.lifecycle,
            ChunkLifecycle::Requested | ChunkLifecycle::Failed
        ) {
            return Err(ChunkError::InvalidTransition);
        }
        if chunk.pin_count != 0 {
            return Err(ChunkError::ChunkPinned);
        }
        let sections = chunk.sections;
        for section in sections.into_iter().flatten() {
            self.sections.can_free(section)?;
        }
        for section in sections.into_iter().flatten() {
            self.sections.free(section)?;
        }
        let chunk = self.chunk_mut(handle)?;
        chunk.sections = [None; SECTIONS_PER_CHUNK];
        chunk.lifecycle = ChunkLifecycle::Loading;
        chunk.active_job = None;
        chunk.last_failure = None;
        chunk.dirty = false;
        Ok(())
    }

    /// Stores a block decoded from disk without marking the chunk dirty.
    pub fn load_block(
        &mut self,
        handle: ChunkHandle,
        position: BlockPos,
        state: BlockState,
    ) -> Result<(), ChunkError> {
        self.write_block(position, state, Some(handle))
    }

    /// Aborts a failed load. Partial section bytes stay private and are cleared
    /// by the next `begin_chunk_load` call; they are never world-query visible.
    pub fn fail_chunk_load(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        if chunk.lifecycle != ChunkLifecycle::Loading {
            return Err(ChunkError::InvalidTransition);
        }
        chunk.lifecycle = ChunkLifecycle::Failed;
        chunk.dirty = false;
        Ok(())
    }

    fn write_block(
        &mut self,
        position: BlockPos,
        state: BlockState,
        loading_handle: Option<ChunkHandle>,
    ) -> Result<(), ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Err(ChunkError::BlockOutOfBounds);
        }
        let chunk_index = if let Some(handle) = loading_handle {
            let chunk = self.chunk(handle)?;
            if chunk.lifecycle != ChunkLifecycle::Loading || position.chunk() != chunk.position {
                return Err(ChunkError::InvalidTransition);
            }
            handle.slot
        } else {
            let chunk_position = position.chunk();
            let chunk_index = self
                .find_chunk_slot(chunk_position)
                .ok_or(ChunkError::ChunkNotResident)?;
            if self.chunks[chunk_index]
                .chunk
                .as_ref()
                .is_some_and(|chunk| chunk.lifecycle == ChunkLifecycle::Loading)
            {
                return Err(ChunkError::InvalidTransition);
            }
            chunk_index
        };
        let section_y = (position.y / CHUNK_WIDTH) as usize;
        let local = position.local();
        let index = local.section_index();
        let existing = self.chunks[chunk_index]
            .chunk
            .as_ref()
            .expect("slot lookup only returns resident chunks")
            .sections[section_y];
        let chunk = self.chunks[chunk_index]
            .chunk
            .as_ref()
            .expect("slot lookup only returns resident chunks");
        let lifecycle = chunk.lifecycle;
        if matches!(
            lifecycle,
            ChunkLifecycle::EvictPending | ChunkLifecycle::Saving
        ) {
            return Err(ChunkError::InvalidTransition);
        }
        let previous = match existing {
            Some(section_handle) => self.sections.block(section_handle, index)?,
            None => AIR,
        };
        if previous == state {
            return Ok(());
        }
        let next_revision = chunk
            .revision
            .checked_add(1)
            .ok_or(ChunkError::RevisionExhausted)?;

        let changed = if let Some(section_handle) = existing {
            if state == AIR && self.sections.is_only_non_air_at(section_handle, index)? {
                self.sections.free(section_handle)?;
                self.chunks[chunk_index]
                    .chunk
                    .as_mut()
                    .expect("resident chunk checked above")
                    .sections[section_y] = None;
                true
            } else {
                self.sections.set_block(section_handle, index, state)?
            }
        } else if state == AIR {
            false
        } else {
            self.sections.ensure_allocation(SECTION_DENSE_BYTES)?;
            let mut section = Section::new_dense()?;
            section.set_dense(index, state);
            let section_handle = self.sections.allocate(section)?;
            self.chunks[chunk_index]
                .chunk
                .as_mut()
                .expect("resident chunk checked above")
                .sections[section_y] = Some(section_handle);
            true
        };

        if changed {
            let chunk = self.chunks[chunk_index]
                .chunk
                .as_mut()
                .expect("resident chunk checked above");
            chunk.dirty = loading_handle.is_none();
            chunk.revision = next_revision;
        }
        Ok(())
    }

    /// Revision of block contents in a resident chunk; increments only on an actual write.
    pub fn revision(&self, handle: ChunkHandle) -> Result<u64, ChunkError> {
        Ok(self.chunk(handle)?.revision)
    }

    /// Signed world chunk coordinates associated with a current resident handle.
    pub fn position(&self, handle: ChunkHandle) -> Result<ChunkPos, ChunkError> {
        Ok(self.chunk(handle)?.position)
    }

    /// Current identity and visibility state for a neighbor-dependent mesh query.
    pub fn mesh_token(&self, position: ChunkPos) -> Option<ChunkMeshToken> {
        let index = self.find_chunk_slot(position)?;
        let chunk = self.chunks[index]
            .chunk
            .as_ref()
            .expect("slot lookup only returns resident chunks");
        Some(ChunkMeshToken {
            handle: self.handle_for_slot(index),
            lifecycle: chunk.lifecycle,
            revision: chunk.revision,
        })
    }

    /// Revision of a resident world-ready chunk, used to validate block interactions.
    pub fn ready_revision(&self, position: ChunkPos) -> Option<u64> {
        let index = self.find_chunk_slot(position)?;
        let chunk = self.chunks[index]
            .chunk
            .as_ref()
            .expect("slot lookup only returns resident chunks");
        (chunk.lifecycle == ChunkLifecycle::Ready).then_some(chunk.revision)
    }

    pub fn lifecycle(&self, handle: ChunkHandle) -> Result<ChunkLifecycle, ChunkError> {
        Ok(self.chunk(handle)?.lifecycle)
    }

    pub fn advance_lifecycle(
        &mut self,
        handle: ChunkHandle,
        next: ChunkLifecycle,
    ) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        let valid = matches!(
            (chunk.lifecycle, next),
            (ChunkLifecycle::AwaitingPopulation, ChunkLifecycle::Lighting)
                | (ChunkLifecycle::Loading, ChunkLifecycle::Lighting)
                | (ChunkLifecycle::Lighting, ChunkLifecycle::MeshPending)
                | (ChunkLifecycle::MeshPending, ChunkLifecycle::Ready)
                | (ChunkLifecycle::Ready, ChunkLifecycle::EvictPending)
                | (ChunkLifecycle::EvictPending, ChunkLifecycle::Saving)
        );
        if !valid {
            return Err(ChunkError::InvalidTransition);
        }
        if matches!(next, ChunkLifecycle::EvictPending | ChunkLifecycle::Saving)
            && chunk.pin_count != 0
        {
            return Err(ChunkError::ChunkPinned);
        }
        if next == ChunkLifecycle::Saving && !chunk.dirty {
            return Err(ChunkError::InvalidTransition);
        }
        chunk.lifecycle = next;
        Ok(())
    }

    /// A storage layer calls this only after the chunk's durable commit succeeds.
    pub fn mark_saved_after_commit(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        if chunk.lifecycle != ChunkLifecycle::Saving {
            return Err(ChunkError::InvalidTransition);
        }
        chunk.dirty = false;
        chunk.lifecycle = ChunkLifecycle::Ready;
        Ok(())
    }

    /// A failed save returns the chunk to Ready without clearing its dirty state.
    pub fn finish_save_failure(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        if chunk.lifecycle != ChunkLifecycle::Saving {
            return Err(ChunkError::InvalidTransition);
        }
        chunk.lifecycle = ChunkLifecycle::Ready;
        Ok(())
    }

    pub fn enqueue_generation(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let current = self.chunk(handle)?;
        if !matches!(
            current.lifecycle,
            ChunkLifecycle::Requested | ChunkLifecycle::Failed
        ) {
            return Err(ChunkError::InvalidTransition);
        }
        if self.generation_len == self.generation_jobs.len() {
            return Err(ChunkError::GenerationQueueFull);
        }
        let next_pin_count = current
            .pin_count
            .checked_add(1)
            .ok_or(ChunkError::ChunkPinned)?;
        let next_ticket = self
            .next_job_ticket
            .checked_add(1)
            .ok_or(ChunkError::GenerationTicketExhausted)?;
        let job = GenerationJob {
            chunk: handle,
            ticket: self.next_job_ticket,
        };
        let tail = (self.generation_head + self.generation_len) % self.generation_jobs.len();

        let chunk = self.chunk_mut(handle)?;
        chunk.pin_count = next_pin_count;
        chunk.lifecycle = ChunkLifecycle::Generating;
        chunk.active_job = Some(job.ticket);
        chunk.last_failure = None;
        self.generation_jobs[tail] = Some(job);
        self.generation_len += 1;
        self.next_job_ticket = next_ticket;
        Ok(())
    }

    /// Removes the oldest queued job. Its owning chunk remains pinned until completion.
    pub fn take_generation_job(&mut self) -> Option<GenerationJob> {
        if self.generation_len == 0 {
            return None;
        }
        let job = self.generation_jobs[self.generation_head].take();
        self.generation_head = (self.generation_head + 1) % self.generation_jobs.len();
        self.generation_len -= 1;
        job
    }

    /// Completes one job exactly once and releases its chunk pin on every outcome.
    pub fn finish_generation_job(
        &mut self,
        job: GenerationJob,
        outcome: GenerationOutcome,
    ) -> Result<(), ChunkError> {
        let Ok(chunk) = self.chunk(job.chunk) else {
            return Err(ChunkError::StaleGenerationJob);
        };
        if chunk.lifecycle != ChunkLifecycle::Generating
            || chunk.active_job != Some(job.ticket)
            || chunk.pin_count == 0
        {
            return Err(ChunkError::StaleGenerationJob);
        }

        let chunk = self.chunk_mut(job.chunk)?;
        chunk.pin_count -= 1;
        chunk.active_job = None;
        match outcome {
            GenerationOutcome::Succeeded => {
                chunk.lifecycle = ChunkLifecycle::AwaitingPopulation;
                chunk.last_failure = None;
            }
            GenerationOutcome::Cancelled => {
                chunk.lifecycle = ChunkLifecycle::Requested;
                chunk.last_failure = None;
            }
            GenerationOutcome::Failed(failure) => {
                chunk.lifecycle = ChunkLifecycle::Failed;
                chunk.last_failure = Some(failure);
            }
        }
        Ok(())
    }

    pub fn last_generation_failure(
        &self,
        handle: ChunkHandle,
    ) -> Result<Option<GenerationFailure>, ChunkError> {
        Ok(self.chunk(handle)?.last_failure)
    }

    pub fn generation_queue_len(&self) -> usize {
        self.generation_len
    }

    pub fn pin(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        if matches!(
            chunk.lifecycle,
            ChunkLifecycle::EvictPending | ChunkLifecycle::Saving
        ) {
            return Err(ChunkError::InvalidTransition);
        }
        chunk.pin_count = chunk
            .pin_count
            .checked_add(1)
            .ok_or(ChunkError::ChunkPinned)?;
        Ok(())
    }

    pub fn unpin(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        if chunk.pin_count == 0 {
            return Err(ChunkError::ChunkNotPinned);
        }
        chunk.pin_count -= 1;
        Ok(())
    }

    pub fn pin_count(&self, handle: ChunkHandle) -> Result<u32, ChunkError> {
        Ok(self.chunk(handle)?.pin_count)
    }

    pub fn mark_dirty(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        if matches!(
            chunk.lifecycle,
            ChunkLifecycle::EvictPending | ChunkLifecycle::Saving
        ) {
            return Err(ChunkError::InvalidTransition);
        }
        chunk.dirty = true;
        Ok(())
    }

    pub fn is_dirty(&self, handle: ChunkHandle) -> Result<bool, ChunkError> {
        Ok(self.chunk(handle)?.dirty)
    }

    fn handle_at_position(&self, position: ChunkPos) -> Result<ChunkHandle, ChunkError> {
        let slot = self
            .chunks
            .iter()
            .position(|slot| {
                slot.chunk
                    .as_ref()
                    .is_some_and(|chunk| chunk.position == position)
            })
            .ok_or(ChunkError::ChunkNotResident)?;
        Ok(ChunkHandle {
            slot,
            generation: self.chunks[slot].generation,
        })
    }

    fn validate_clean_eviction(&self, handle: ChunkHandle) -> Result<(), ChunkError> {
        let chunk = self.chunk(handle)?;
        if chunk.pin_count != 0 {
            return Err(ChunkError::ChunkPinned);
        }
        if chunk.dirty {
            return Err(ChunkError::DirtyChunk);
        }
        if chunk.active_job.is_some()
            || matches!(
                chunk.lifecycle,
                ChunkLifecycle::Generating | ChunkLifecycle::Saving
            )
        {
            return Err(ChunkError::InvalidTransition);
        }
        self.chunks[handle.slot]
            .generation
            .checked_add(1)
            .ok_or(ChunkError::HandleGenerationExhausted)?;
        for section_handle in chunk.sections.into_iter().flatten() {
            self.sections.can_free(section_handle)?;
        }
        Ok(())
    }

    /// Evicts a clean, unpinned chunk and returns its storage quotas.
    pub fn evict_clean(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        self.validate_clean_eviction(handle)?;
        let chunk = self.chunk(handle)?;

        let section_handles = chunk.sections;
        let next_generation = self.chunks[handle.slot]
            .generation
            .checked_add(1)
            .ok_or(ChunkError::HandleGenerationExhausted)?;
        for section_handle in section_handles.into_iter().flatten() {
            self.sections.free(section_handle)?;
        }
        let slot = &mut self.chunks[handle.slot];
        slot.chunk = None;
        slot.generation = next_generation;
        self.resident_chunks -= 1;
        Ok(())
    }

    /// Evicts all chunks at `positions`, validating the complete batch first.
    ///
    /// Positions must be unique, and every chunk must be clean, unpinned,
    /// outside active generation/save work, and backed by releasable sections.
    /// This lets the stream renderer retain its old window if a replacement
    /// upload or the eviction preflight fails.
    pub fn evict_clean_many(&mut self, positions: &[ChunkPos]) -> Result<(), ChunkError> {
        for (index, &position) in positions.iter().enumerate() {
            if positions[..index].contains(&position) {
                return Err(ChunkError::DuplicateChunkPosition);
            }
            let handle = self.handle_at_position(position)?;
            self.validate_clean_eviction(handle)?;
        }
        for &position in positions {
            let handle = self.handle_at_position(position)?;
            self.evict_clean(handle)?;
        }
        Ok(())
    }

    /// Attempts to compact dense sections; all block values survive representation changes.
    pub fn compact_sections(&mut self, handle: ChunkHandle) -> Result<usize, ChunkError> {
        let chunk = self.chunk(handle)?;
        let section_handles = chunk.sections;
        let mut compacted = 0;
        for section_handle in section_handles.into_iter().flatten() {
            compacted += usize::from(self.sections.compact(section_handle)?);
        }
        Ok(compacted)
    }

    pub fn section_storage_kind(
        &self,
        handle: ChunkHandle,
        section_y: u8,
    ) -> Result<Option<SectionStorageKind>, ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        let chunk = self.chunk(handle)?;
        let Some(section_handle) = chunk.sections[usize::from(section_y)] else {
            return Ok(None);
        };
        Ok(Some(self.sections.storage_kind(section_handle)?))
    }

    pub fn resident_chunk_count(&self) -> usize {
        self.resident_chunks
    }

    pub fn section_count(&self) -> usize {
        self.sections.allocated
    }

    pub fn section_bytes(&self) -> usize {
        self.sections.used_bytes
    }

    pub fn section_byte_quota(&self) -> usize {
        self.config.max_section_bytes
    }

    fn find_chunk_slot(&self, position: ChunkPos) -> Option<usize> {
        self.chunks.iter().position(|slot| {
            slot.chunk
                .as_ref()
                .is_some_and(|chunk| chunk.position == position)
        })
    }

    fn handle_for_slot(&self, index: usize) -> ChunkHandle {
        ChunkHandle {
            slot: index,
            generation: self.chunks[index].generation,
        }
    }

    fn chunk(&self, handle: ChunkHandle) -> Result<&Chunk, ChunkError> {
        let Some(slot) = self.chunks.get(handle.slot) else {
            return Err(ChunkError::StaleChunkHandle);
        };
        if slot.generation != handle.generation {
            return Err(ChunkError::StaleChunkHandle);
        }
        slot.chunk.as_ref().ok_or(ChunkError::StaleChunkHandle)
    }

    fn chunk_mut(&mut self, handle: ChunkHandle) -> Result<&mut Chunk, ChunkError> {
        let Some(slot) = self.chunks.get_mut(handle.slot) else {
            return Err(ChunkError::StaleChunkHandle);
        };
        if slot.generation != handle.generation {
            return Err(ChunkError::StaleChunkHandle);
        }
        slot.chunk.as_mut().ok_or(ChunkError::StaleChunkHandle)
    }
}

struct ChunkSlot {
    generation: u32,
    chunk: Option<Chunk>,
}

struct Chunk {
    position: ChunkPos,
    lifecycle: ChunkLifecycle,
    sections: [Option<SectionHandle>; SECTIONS_PER_CHUNK],
    pin_count: u32,
    active_job: Option<u64>,
    last_failure: Option<GenerationFailure>,
    dirty: bool,
    revision: u64,
}

impl Chunk {
    fn new(position: ChunkPos) -> Self {
        Self {
            position,
            lifecycle: ChunkLifecycle::Requested,
            sections: [None; SECTIONS_PER_CHUNK],
            pin_count: 0,
            active_job: None,
            last_failure: None,
            dirty: false,
            revision: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SectionHandle {
    slot: usize,
    generation: u32,
}

struct SectionPool {
    slots: Vec<SectionSlot>,
    max_bytes: usize,
    used_bytes: usize,
    allocated: usize,
}

impl SectionPool {
    fn new(capacity: usize, max_bytes: usize) -> Result<Self, ChunkError> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(capacity)
            .map_err(|_| ChunkError::AllocationFailed)?;
        slots.resize_with(capacity, || SectionSlot {
            generation: 1,
            section: None,
        });
        Ok(Self {
            slots,
            max_bytes,
            used_bytes: 0,
            allocated: 0,
        })
    }

    fn allocate(&mut self, section: Section) -> Result<SectionHandle, ChunkError> {
        let slot_index = self
            .slots
            .iter()
            .position(|slot| slot.section.is_none())
            .ok_or(ChunkError::SectionCapacityFull)?;
        self.ensure_growth(section.storage_bytes())?;
        let slot = &mut self.slots[slot_index];
        let handle = SectionHandle {
            slot: slot_index,
            generation: slot.generation,
        };
        self.used_bytes += section.storage_bytes();
        self.allocated += 1;
        slot.section = Some(section);
        Ok(handle)
    }

    fn block(&self, handle: SectionHandle, index: usize) -> Result<BlockState, ChunkError> {
        self.section(handle)?.block(index)
    }

    fn set_block(
        &mut self,
        handle: SectionHandle,
        index: usize,
        state: BlockState,
    ) -> Result<bool, ChunkError> {
        let current_bytes = self.section(handle)?.storage_bytes();
        let previous = self.section(handle)?.block(index)?;
        if previous == state {
            return Ok(false);
        }
        if self.section(handle)?.is_dense() {
            self.section_mut(handle)?.set_dense(index, state);
            return Ok(true);
        }

        self.ensure_replacement(current_bytes, SECTION_DENSE_BYTES)?;
        let replacement = self.section(handle)?.expanded_with_block(index, state)?;
        let new_bytes = replacement.storage_bytes();
        let retained_without_current = self.ensure_replacement(current_bytes, new_bytes)?;
        *self.section_mut(handle)? = replacement;
        self.used_bytes = retained_without_current + new_bytes;
        Ok(true)
    }

    fn compact(&mut self, handle: SectionHandle) -> Result<bool, ChunkError> {
        let current_bytes = self.section(handle)?.storage_bytes();
        let (changed, new_bytes) = {
            let section = self.section_mut(handle)?;
            let changed = section.compact()?;
            (changed, section.storage_bytes())
        };
        if changed {
            self.used_bytes = self.used_bytes - current_bytes + new_bytes;
        }
        Ok(changed)
    }

    fn storage_kind(&self, handle: SectionHandle) -> Result<SectionStorageKind, ChunkError> {
        Ok(self.section(handle)?.storage_kind())
    }

    fn is_only_non_air_at(&self, handle: SectionHandle, index: usize) -> Result<bool, ChunkError> {
        let section = self.section(handle)?;
        Ok(section.non_air_count == 1 && section.block(index)? != AIR)
    }

    fn free(&mut self, handle: SectionHandle) -> Result<(), ChunkError> {
        self.can_free(handle)?;
        let section = {
            let slot = self
                .slots
                .get_mut(handle.slot)
                .ok_or(ChunkError::StaleSectionHandle)?;
            let next_generation = slot
                .generation
                .checked_add(1)
                .ok_or(ChunkError::HandleGenerationExhausted)?;
            let section = slot.section.take().ok_or(ChunkError::StaleSectionHandle)?;
            slot.generation = next_generation;
            section
        };
        self.used_bytes -= section.storage_bytes();
        self.allocated -= 1;
        Ok(())
    }

    fn can_free(&self, handle: SectionHandle) -> Result<(), ChunkError> {
        let Some(slot) = self.slots.get(handle.slot) else {
            return Err(ChunkError::StaleSectionHandle);
        };
        if slot.generation != handle.generation || slot.section.is_none() {
            return Err(ChunkError::StaleSectionHandle);
        }
        if slot.generation.checked_add(1).is_none() {
            return Err(ChunkError::HandleGenerationExhausted);
        }
        Ok(())
    }

    fn ensure_growth(&self, growth: usize) -> Result<(), ChunkError> {
        if self
            .used_bytes
            .checked_add(growth)
            .is_none_or(|required| required > self.max_bytes)
        {
            return Err(ChunkError::SectionBudgetExceeded);
        }
        Ok(())
    }

    fn ensure_allocation(&self, payload_bytes: usize) -> Result<(), ChunkError> {
        if !self.slots.iter().any(|slot| slot.section.is_none()) {
            return Err(ChunkError::SectionCapacityFull);
        }
        self.ensure_growth(payload_bytes)
    }

    fn ensure_replacement(
        &self,
        current_bytes: usize,
        replacement_bytes: usize,
    ) -> Result<usize, ChunkError> {
        let retained_without_current = self
            .used_bytes
            .checked_sub(current_bytes)
            .ok_or(ChunkError::SectionBudgetExceeded)?;
        if retained_without_current
            .checked_add(replacement_bytes)
            .is_none_or(|required| required > self.max_bytes)
        {
            return Err(ChunkError::SectionBudgetExceeded);
        }
        Ok(retained_without_current)
    }

    fn section(&self, handle: SectionHandle) -> Result<&Section, ChunkError> {
        let Some(slot) = self.slots.get(handle.slot) else {
            return Err(ChunkError::StaleSectionHandle);
        };
        if slot.generation != handle.generation {
            return Err(ChunkError::StaleSectionHandle);
        }
        slot.section.as_ref().ok_or(ChunkError::StaleSectionHandle)
    }

    fn section_mut(&mut self, handle: SectionHandle) -> Result<&mut Section, ChunkError> {
        let Some(slot) = self.slots.get_mut(handle.slot) else {
            return Err(ChunkError::StaleSectionHandle);
        };
        if slot.generation != handle.generation {
            return Err(ChunkError::StaleSectionHandle);
        }
        slot.section.as_mut().ok_or(ChunkError::StaleSectionHandle)
    }
}

struct SectionSlot {
    generation: u32,
    section: Option<Section>,
}

struct Section {
    storage: SectionStorage,
    non_air_count: usize,
}

enum SectionStorage {
    Uniform(BlockState),
    Palette(PackedPalette),
    Dense(Vec<BlockState>),
}

impl Section {
    fn new_dense() -> Result<Self, ChunkError> {
        let mut states = Vec::new();
        states
            .try_reserve_exact(SECTION_BLOCK_COUNT)
            .map_err(|_| ChunkError::AllocationFailed)?;
        states.resize(SECTION_BLOCK_COUNT, AIR);
        Ok(Self {
            storage: SectionStorage::Dense(states),
            non_air_count: 0,
        })
    }

    fn block(&self, index: usize) -> Result<BlockState, ChunkError> {
        if index >= SECTION_BLOCK_COUNT {
            return Err(ChunkError::SectionIndexOutOfBounds);
        }
        match &self.storage {
            SectionStorage::Uniform(state) => Ok(*state),
            SectionStorage::Palette(palette) => palette.get(index).map_err(Into::into),
            SectionStorage::Dense(states) => Ok(states[index]),
        }
    }

    fn set_dense(&mut self, index: usize, state: BlockState) {
        let SectionStorage::Dense(states) = &mut self.storage else {
            unreachable!("set_dense requires dense section storage")
        };
        let previous = states[index];
        if previous == state {
            return;
        }
        if previous == AIR {
            self.non_air_count += 1;
        }
        if state == AIR {
            self.non_air_count -= 1;
        }
        states[index] = state;
    }

    fn is_dense(&self) -> bool {
        matches!(self.storage, SectionStorage::Dense(_))
    }

    fn expanded_with_block(&self, index: usize, state: BlockState) -> Result<Self, ChunkError> {
        let previous = self.block(index)?;
        if previous == state {
            return Err(ChunkError::SectionIndexOutOfBounds);
        }
        let mut dense = Vec::new();
        dense
            .try_reserve_exact(SECTION_BLOCK_COUNT)
            .map_err(|_| ChunkError::AllocationFailed)?;
        match &self.storage {
            SectionStorage::Uniform(uniform) => dense.resize(SECTION_BLOCK_COUNT, *uniform),
            SectionStorage::Palette(palette) => {
                for entry in 0..SECTION_BLOCK_COUNT {
                    dense.push(palette.get(entry)?);
                }
            }
            SectionStorage::Dense(states) => dense.extend_from_slice(states),
        }
        dense[index] = state;
        let mut non_air_count = self.non_air_count;
        if previous == AIR {
            non_air_count += 1;
        }
        if state == AIR {
            non_air_count -= 1;
        }
        Ok(Self {
            storage: SectionStorage::Dense(dense),
            non_air_count,
        })
    }

    fn compact(&mut self) -> Result<bool, ChunkError> {
        let SectionStorage::Dense(states) = &self.storage else {
            return Ok(false);
        };
        let first = states[0];
        if states.iter().all(|state| *state == first) {
            self.storage = SectionStorage::Uniform(first);
            self.non_air_count = if first == AIR { 0 } else { SECTION_BLOCK_COUNT };
            return Ok(true);
        }
        let palette = PackedPalette::from_states(states)?;
        let packed_bytes = palette.memory_bytes();
        if packed_bytes < SECTION_DENSE_BYTES {
            self.storage = SectionStorage::Palette(palette);
            return Ok(true);
        }
        Ok(false)
    }

    fn storage_kind(&self) -> SectionStorageKind {
        match self.storage {
            SectionStorage::Uniform(_) => SectionStorageKind::Uniform,
            SectionStorage::Palette(_) => SectionStorageKind::Palette,
            SectionStorage::Dense(_) => SectionStorageKind::Dense,
        }
    }

    fn storage_bytes(&self) -> usize {
        match &self.storage {
            SectionStorage::Uniform(_) => 0,
            SectionStorage::Palette(palette) => palette.memory_bytes(),
            SectionStorage::Dense(states) => states.capacity() * core::mem::size_of::<BlockState>(),
        }
    }
}
