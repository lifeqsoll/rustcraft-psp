//! Bounded resident chunk and section storage with cooperative generation jobs.
//!
//! This is an in-memory lifecycle layer, not a world generator or disk codec.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::packing::{PackedPalette, PaletteError};
use crate::world::{BlockPos, ChunkPos, LocalBlockPos};

pub const CHUNK_WIDTH: i32 = 16;
pub const CHUNK_HEIGHT: i32 = 256;
pub const SECTION_EDGE: usize = 16;
pub const SECTION_BLOCK_COUNT: usize = SECTION_EDGE * SECTION_EDGE * SECTION_EDGE;
pub const SECTION_DENSE_BYTES: usize = SECTION_BLOCK_COUNT * core::mem::size_of::<BlockState>();
pub const SECTIONS_PER_CHUNK: usize = 16;
pub const LIGHT_NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

const AIR: BlockState = BlockState::from_raw(0);
const MAX_BLOCK_LIGHT_PROPAGATION_DISTANCE: usize = 14;

/// Fixed limits for all resident pools owned by [`ChunkStore`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkStoreConfig {
    pub max_chunks: usize,
    pub max_sections: usize,
    /// Retained block-state payload bytes; temporary compaction scratch is separate.
    pub max_section_bytes: usize,
    pub max_generation_jobs: usize,
    /// Maximum number of resident light sections, including uniform sections.
    pub max_light_sections: usize,
    /// Retained packed BlockLight and SkyLight payload bytes.
    pub max_light_bytes: usize,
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
            max_light_sections: 0,
            max_light_bytes: 0,
        }
    }

    /// Enables bounded runtime light storage without changing existing callers.
    pub const fn with_light_budget(
        mut self,
        max_light_sections: usize,
        max_light_bytes: usize,
    ) -> Self {
        self.max_light_sections = max_light_sections;
        self.max_light_bytes = max_light_bytes;
        self
    }
}

/// The two packed legacy light channels stored for a section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LightChannel {
    Block,
    Sky,
}

/// Whether a block edit can change BlockLight based on the adjacent old light
/// and the base emission of the replaced and replacement blocks.
///
/// Opacity changes matter only when existing light reaches the edited cell;
/// emitters always require propagation, even before their first light update.
pub const fn block_edit_may_change_block_light(
    old_emission: u8,
    new_emission: u8,
    adjacent_block_light: bool,
) -> bool {
    old_emission != 0 || new_emission != 0 || adjacent_block_light
}

/// Permits the runtime fast path only for a successful unlit edit.
///
/// A whole-chunk dirty mask represents initial chunk lighting and must still
/// be processed. Failed light jobs also remain pending until their cause is
/// resolved, so neither case may be cleared by an edit optimization.
pub const fn can_skip_block_light_rebuild_for_edit(
    has_unlit_edit: bool,
    edit_may_change_light: bool,
    full_rebuild_pending: bool,
    failed_light_work_pending: bool,
) -> bool {
    has_unlit_edit && !edit_may_change_light && !full_rebuild_pending && !failed_light_work_pending
}

/// Caller-owned packed light arrays for one resident section replacement.
#[derive(Clone, Copy, Debug)]
pub struct LightSectionUpdate<'a> {
    pub chunk: ChunkHandle,
    pub section_y: u8,
    pub block_light: &'a [u8],
    pub sky_light: &'a [u8],
}

/// Identifies the light sections that actually changed in one resident chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChangedLightSections {
    pub chunk: ChunkHandle,
    pub section_mask: u16,
}

impl<'a> LightSectionUpdate<'a> {
    pub const fn new(
        chunk: ChunkHandle,
        section_y: u8,
        block_light: &'a [u8],
        sky_light: &'a [u8],
    ) -> Self {
        Self {
            chunk,
            section_y,
            block_light,
            sky_light,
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

/// One world-space block update used by a population feature transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkBlockWrite {
    pub position: BlockPos,
    pub state: BlockState,
}

impl ChunkBlockWrite {
    pub const fn new(position: BlockPos, state: BlockState) -> Self {
        Self { position, state }
    }
}

/// Resident section representation selected by the measured payload size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SectionStorageKind {
    Uniform,
    Palette,
    Dense,
}

/// Immutable block-state access to one resident section after its generational
/// handles have been resolved. The reader is valid only while its store borrow
/// remains alive.
#[derive(Clone, Copy)]
pub struct ResidentSectionBlockReader<'a> {
    section: &'a Section,
}

impl ResidentSectionBlockReader<'_> {
    /// Reads one local `(y * 16 + z) * 16 + x` state from the section.
    pub fn block_at(&self, index: usize) -> Result<BlockState, ChunkError> {
        self.section.block(index)
    }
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

/// Opaque identity and whole-chunk block/light revision token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkMeshToken {
    handle: ChunkHandle,
    lifecycle: ChunkLifecycle,
    revision: u64,
    light_revision: u64,
}

/// Directional dependency token for one neighboring chunk face/corner and section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChunkMeshBoundaryToken {
    handle: ChunkHandle,
    lifecycle: ChunkLifecycle,
    boundary_revision: u64,
    light_revision: u64,
}

/// Neighbor identity and light revision used by face-brightness sampling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ChunkLightToken {
    handle: ChunkHandle,
    lifecycle: ChunkLifecycle,
    light_revision: u64,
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
    DuplicateBlockWrite,
    SectionCapacityFull,
    SectionBudgetExceeded,
    LightSectionCapacityFull,
    LightBudgetExceeded,
    InvalidLightArrayLength,
    GenerationQueueFull,
    GenerationTicketExhausted,
    ChunkPinned,
    ChunkNotPinned,
    DirtyChunk,
    RevisionExhausted,
    LightRevisionExhausted,
    ChangedLightOutputTooSmall,
    InvalidTransition,
    InvalidSectionY,
    DuplicateLightUpdate,
    BlockOutOfBounds,
    SectionIndexOutOfBounds,
    StaleChunkHandle,
    StaleSectionHandle,
    StaleLightSectionHandle,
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
    lights: LightSectionPool,
    generation_jobs: Vec<Option<GenerationJob>>,
    generation_head: usize,
    generation_len: usize,
    next_job_ticket: u64,
    resident_chunks: usize,
}

/// Fair, allocation-free selection of ready chunks that need block-light work.
///
/// The caller controls the resident handle order and performs the actual
/// lighting operation. The scheduler groups dirty work by its 3×3 rebuild
/// neighborhood; round-robin scan order breaks equal-coverage ties.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DirtyLightScheduler {
    cursor: usize,
}

impl DirtyLightScheduler {
    pub const fn new() -> Self {
        Self { cursor: 0 }
    }

    /// Reports whether a pending ready light rebuild could write the target
    /// chunk. Runtime rebuilds publish all ready chunks in a 3×3 neighborhood.
    pub fn has_ready_dirty_rebuild_covering(
        chunks: &ChunkStore,
        handles: &[ChunkHandle],
        target: ChunkHandle,
    ) -> bool {
        if chunks.lifecycle(target) != Ok(ChunkLifecycle::Ready) {
            return false;
        }
        let Ok(target_position) = chunks.position(target) else {
            return false;
        };
        handles.iter().copied().any(|candidate| {
            if chunks.lifecycle(candidate) != Ok(ChunkLifecycle::Ready)
                || chunks.dirty_light_sections(candidate) == Ok(0)
            {
                return false;
            }
            let Ok(position) = chunks.position(candidate) else {
                return false;
            };
            position.x.abs_diff(target_position.x) <= 1
                && position.z.abs_diff(target_position.z) <= 1
        })
    }

    /// Returns a ready dirty chunk whose 3×3 neighborhood contains the most
    /// dirty light sections. A rebuild at this center can publish and clear
    /// all those resident neighbors together. Equal scores preserve
    /// round-robin order so ties continue to make progress fairly.
    pub fn next_ready_dirty_chunk(
        &mut self,
        chunks: &ChunkStore,
        handles: &[ChunkHandle],
    ) -> Option<(ChunkHandle, u16)> {
        let count = handles.len();
        if count == 0 {
            return None;
        }
        self.cursor %= count;
        let mut selected: Option<(usize, ChunkHandle, u16, u32)> = None;
        for offset in 0..count {
            let index = (self.cursor + offset) % count;
            let handle = handles[index];
            if chunks.lifecycle(handle) != Ok(ChunkLifecycle::Ready) {
                continue;
            }
            let Ok(dirty_sections) = chunks.dirty_light_sections(handle) else {
                continue;
            };
            if dirty_sections == 0 {
                continue;
            }
            let Ok(candidate) = chunks.position(handle) else {
                continue;
            };
            let mut neighborhood_dirty_sections = 0_u32;
            for &neighbor in handles {
                if chunks.lifecycle(neighbor) != Ok(ChunkLifecycle::Ready) {
                    continue;
                }
                let Ok(neighbor_position) = chunks.position(neighbor) else {
                    continue;
                };
                if neighbor_position.x.abs_diff(candidate.x) <= 1
                    && neighbor_position.z.abs_diff(candidate.z) <= 1
                    && let Ok(dirty) = chunks.dirty_light_sections(neighbor)
                {
                    neighborhood_dirty_sections =
                        neighborhood_dirty_sections.saturating_add(dirty.count_ones());
                }
            }
            if selected.is_none_or(|(_, _, _, score)| neighborhood_dirty_sections > score) {
                selected = Some((index, handle, dirty_sections, neighborhood_dirty_sections));
            }
        }
        let (index, handle, dirty_sections, _) = selected?;
        self.cursor = (index + 1) % count;
        Some((handle, dirty_sections))
    }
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
        let lights = LightSectionPool::new(config.max_light_sections, config.max_light_bytes)?;

        let mut generation_jobs = Vec::new();
        generation_jobs
            .try_reserve_exact(config.max_generation_jobs)
            .map_err(|_| ChunkError::AllocationFailed)?;
        generation_jobs.resize(config.max_generation_jobs, None);

        Ok(Self {
            config,
            chunks,
            sections,
            lights,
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

    /// Resolves a resident chunk once so mesh readers can reuse its generational handle.
    pub(crate) fn resident_chunk_handle(&self, position: ChunkPos) -> Option<ChunkHandle> {
        self.find_chunk_slot(position)
            .map(|index| self.handle_for_slot(index))
    }

    /// Reads a ready block through a previously resolved handle, avoiding a chunk-array scan.
    pub(crate) fn block_from_handle(
        &self,
        handle: ChunkHandle,
        position: BlockPos,
    ) -> Result<BlockQuery, ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Ok(BlockQuery::OutOfBounds);
        }
        let chunk = self.chunk(handle)?;
        if position.chunk() != chunk.position {
            return Err(ChunkError::ChunkNotResident);
        }
        if chunk.lifecycle != ChunkLifecycle::Ready {
            return Ok(BlockQuery::Unloaded);
        }
        let local = position.local();
        let section_y = (position.y / CHUNK_WIDTH) as usize;
        let Some(section_handle) = chunk.sections[section_y] else {
            return Ok(BlockQuery::Loaded(AIR));
        };
        Ok(BlockQuery::Loaded(
            self.sections.block(section_handle, local.section_index())?,
        ))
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

    /// Atomically applies a batch of world block changes across resident chunks.
    ///
    /// Every destination, revision, section-pool budget, and required allocation
    /// is validated before the first live block is changed. Duplicate positions
    /// are rejected. A successful batch increments each changed chunk revision
    /// once and updates mesh/light invalidation for all changed positions.
    /// Missing chunks are errors, never implicit air.
    pub fn set_blocks_atomic(&mut self, writes: &[ChunkBlockWrite]) -> Result<usize, ChunkError> {
        if writes.is_empty() {
            return Ok(0);
        }

        let mut resolved = Vec::new();
        resolved
            .try_reserve_exact(writes.len())
            .map_err(|_| ChunkError::AllocationFailed)?;
        for write in writes {
            if !(0..CHUNK_HEIGHT).contains(&write.position.y) {
                return Err(ChunkError::BlockOutOfBounds);
            }
            let chunk_position = write.position.chunk();
            let chunk_index = self
                .find_chunk_slot(chunk_position)
                .ok_or(ChunkError::ChunkNotResident)?;
            let chunk = self.chunks[chunk_index]
                .chunk
                .as_ref()
                .expect("resident chunk lookup returned an empty slot");
            if matches!(
                chunk.lifecycle,
                ChunkLifecycle::Loading | ChunkLifecycle::EvictPending | ChunkLifecycle::Saving
            ) {
                return Err(ChunkError::InvalidTransition);
            }
            let local = write.position.local();
            resolved.push(ResolvedBlockWrite {
                chunk_index,
                section_index: (write.position.y / CHUNK_WIDTH) as usize,
                block_index: local.section_index(),
                position: write.position,
                state: write.state,
            });
        }
        resolved.sort_unstable_by_key(|write| {
            (write.chunk_index, write.section_index, write.block_index)
        });
        if resolved.windows(2).any(|pair| {
            (
                pair[0].chunk_index,
                pair[0].section_index,
                pair[0].block_index,
            ) == (
                pair[1].chunk_index,
                pair[1].section_index,
                pair[1].block_index,
            )
        }) {
            return Err(ChunkError::DuplicateBlockWrite);
        }

        let mut changed = Vec::new();
        changed
            .try_reserve_exact(resolved.len())
            .map_err(|_| ChunkError::AllocationFailed)?;
        for write in resolved {
            let chunk = self.chunks[write.chunk_index]
                .chunk
                .as_ref()
                .expect("preflighted chunk remains resident");
            let previous = match chunk.sections[write.section_index] {
                Some(section) => self.sections.block(section, write.block_index)?,
                None => AIR,
            };
            if previous != write.state {
                changed.push(write);
            }
        }
        if changed.is_empty() {
            return Ok(0);
        }

        let mut chunk_plans = Vec::new();
        chunk_plans
            .try_reserve_exact(changed.len())
            .map_err(|_| ChunkError::AllocationFailed)?;
        let mut start = 0;
        while start < changed.len() {
            let chunk_index = changed[start].chunk_index;
            let mut end = start + 1;
            while end < changed.len() && changed[end].chunk_index == chunk_index {
                end += 1;
            }
            let chunk = self.chunks[chunk_index]
                .chunk
                .as_ref()
                .expect("preflighted chunk remains resident");
            chunk
                .revision
                .checked_add(1)
                .ok_or(ChunkError::RevisionExhausted)?;
            let mut affected_sections = 0_u16;
            let mut boundary_masks = [0_u16; 8];
            for write in &changed[start..end] {
                let section_mask =
                    mesh_section_edit_mask(write.section_index, write.position.local().y());
                affected_sections |= section_mask;
                let boundaries = mesh_boundary_edit_flags(write.position.local());
                for affected_y in 0..SECTIONS_PER_CHUNK {
                    if section_mask & (1 << affected_y) == 0 {
                        continue;
                    }
                    for (zone, affected) in boundaries.iter().copied().enumerate() {
                        if affected {
                            boundary_masks[zone] |= 1 << affected_y;
                        }
                    }
                }
            }
            for affected_y in 0..SECTIONS_PER_CHUNK {
                if affected_sections & (1 << affected_y) != 0
                    && chunk.section_revisions[affected_y] == u64::MAX
                {
                    return Err(ChunkError::RevisionExhausted);
                }
                for (zone, mask) in boundary_masks.iter().copied().enumerate() {
                    if mask & (1 << affected_y) != 0
                        && chunk.mesh_boundary_revisions[zone][affected_y] == u64::MAX
                    {
                        return Err(ChunkError::RevisionExhausted);
                    }
                }
            }
            chunk_plans.push(PreparedBlockChunk {
                chunk_index,
                affected_sections,
                boundary_masks,
            });
            start = end;
        }

        let mut section_plans = Vec::new();
        section_plans
            .try_reserve_exact(changed.len())
            .map_err(|_| ChunkError::AllocationFailed)?;
        let mut start = 0;
        while start < changed.len() {
            let chunk_index = changed[start].chunk_index;
            let section_index = changed[start].section_index;
            let mut end = start + 1;
            while end < changed.len()
                && changed[end].chunk_index == chunk_index
                && changed[end].section_index == section_index
            {
                end += 1;
            }

            let chunk = self.chunks[chunk_index]
                .chunk
                .as_ref()
                .expect("preflighted chunk remains resident");
            let previous = chunk.sections[section_index];
            let previous_section = previous
                .map(|handle| self.sections.section(handle))
                .transpose()?;
            let mut non_air_count = previous_section.map_or(0, |section| section.non_air_count);
            for write in &changed[start..end] {
                let prior = match previous {
                    Some(handle) => self.sections.block(handle, write.block_index)?,
                    None => AIR,
                };
                if prior == AIR && write.state != AIR {
                    non_air_count += 1;
                } else if prior != AIR && write.state == AIR {
                    non_air_count -= 1;
                }
            }
            let remove_previous = previous.is_some() && non_air_count == 0;
            let needs_replacement =
                !remove_previous && !previous_section.is_some_and(Section::is_dense);
            let old_bytes = previous
                .map(|handle| self.sections.section(handle).map(Section::storage_bytes))
                .transpose()?
                .unwrap_or(0);
            let new_bytes = if needs_replacement {
                SECTION_DENSE_BYTES
            } else {
                0
            };
            if remove_previous {
                self.sections
                    .can_free(previous.expect("remove requires existing section"))?;
            }
            section_plans.push(PreparedBlockSection {
                chunk_index,
                section_index,
                write_start: start,
                write_end: end,
                previous,
                replacement: None,
                needs_replacement,
                remove_previous,
                old_bytes,
                new_bytes,
            });
            start = end;
        }

        let mut final_used_bytes = self.sections.used_bytes;
        let mut sections_to_free = 0_usize;
        let mut sections_to_allocate = 0_usize;
        for plan in &section_plans {
            if plan.remove_previous {
                final_used_bytes = final_used_bytes
                    .checked_sub(plan.old_bytes)
                    .ok_or(ChunkError::SectionBudgetExceeded)?;
                sections_to_free += 1;
            } else if plan.needs_replacement {
                if plan.previous.is_some() {
                    final_used_bytes = final_used_bytes
                        .checked_sub(plan.old_bytes)
                        .and_then(|bytes| bytes.checked_add(plan.new_bytes))
                        .ok_or(ChunkError::SectionBudgetExceeded)?;
                } else {
                    final_used_bytes = final_used_bytes
                        .checked_add(plan.new_bytes)
                        .ok_or(ChunkError::SectionBudgetExceeded)?;
                    sections_to_allocate += 1;
                }
            }
        }
        if final_used_bytes > self.sections.max_bytes {
            return Err(ChunkError::SectionBudgetExceeded);
        }
        let free_slots = self
            .sections
            .slots
            .iter()
            .filter(|slot| slot.section.is_none())
            .count();
        if free_slots.saturating_add(sections_to_free) < sections_to_allocate {
            return Err(ChunkError::SectionCapacityFull);
        }

        // Build replacement payloads only after persistent section budgets
        // have passed, so a rejected batch does not create a large scratch peak.
        for plan in section_plans
            .iter_mut()
            .filter(|plan| plan.needs_replacement)
        {
            let mut section = Section::new_dense()?;
            if let Some(handle) = plan.previous {
                for block_index in 0..SECTION_BLOCK_COUNT {
                    let state = self.sections.block(handle, block_index)?;
                    if state != AIR {
                        section.set_dense(block_index, state);
                    }
                }
            }
            for write in &changed[plan.write_start..plan.write_end] {
                section.set_dense(write.block_index, write.state);
            }
            plan.replacement = Some(section);
        }

        // All fallible checks and allocations are complete; commit the prepared
        // section replacements before mutating existing dense sections.
        for plan in section_plans.iter().filter(|plan| plan.remove_previous) {
            let handle = plan.previous.expect("remove plan has an existing section");
            self.sections
                .free(handle)
                .expect("section freeing was prevalidated");
            self.chunks[plan.chunk_index]
                .chunk
                .as_mut()
                .expect("preflighted chunk remains resident")
                .sections[plan.section_index] = None;
        }
        for plan in section_plans
            .iter_mut()
            .filter(|plan| plan.previous.is_some() && plan.replacement.is_some())
        {
            let handle = plan.previous.expect("replacement has an existing section");
            *self
                .sections
                .section_mut(handle)
                .expect("section handle was prevalidated") =
                plan.replacement.take().expect("replacement was prepared");
            self.sections.used_bytes = self.sections.used_bytes - plan.old_bytes + plan.new_bytes;
        }
        for plan in section_plans
            .iter_mut()
            .filter(|plan| plan.previous.is_none() && plan.replacement.is_some())
        {
            let handle = self
                .sections
                .allocate(plan.replacement.take().expect("new section was prepared"))
                .expect("section capacity and memory were prevalidated");
            self.chunks[plan.chunk_index]
                .chunk
                .as_mut()
                .expect("preflighted chunk remains resident")
                .sections[plan.section_index] = Some(handle);
        }
        for plan in section_plans.iter().filter(|plan| {
            !plan.remove_previous && plan.replacement.is_none() && plan.previous.is_some()
        }) {
            let handle = plan.previous.expect("dense section has a handle");
            for write in &changed[plan.write_start..plan.write_end] {
                self.sections
                    .set_block(handle, write.block_index, write.state)
                    .expect("dense section write was prevalidated");
            }
        }
        for plan in &chunk_plans {
            let chunk = self.chunks[plan.chunk_index]
                .chunk
                .as_mut()
                .expect("preflighted chunk remains resident");
            chunk.dirty = true;
            chunk.revision += 1;
            for affected_y in 0..SECTIONS_PER_CHUNK {
                if plan.affected_sections & (1 << affected_y) != 0 {
                    chunk.section_revisions[affected_y] += 1;
                }
                for (zone, mask) in plan.boundary_masks.iter().copied().enumerate() {
                    if mask & (1 << affected_y) != 0 {
                        chunk.mesh_boundary_revisions[zone][affected_y] += 1;
                    }
                }
            }
        }
        for write in &changed {
            self.mark_light_dirty_around(
                write.position.chunk(),
                write.section_index,
                write.position.local(),
            );
        }
        Ok(changed.len())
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
        let light_sections = chunk.light_sections;
        for section in sections.into_iter().flatten() {
            self.sections.can_free(section)?;
        }
        for section in light_sections.into_iter().flatten() {
            self.lights.can_free(section)?;
        }
        for section in sections.into_iter().flatten() {
            self.sections.free(section)?;
        }
        for section in light_sections.into_iter().flatten() {
            self.lights.free(section)?;
        }
        let chunk = self.chunk_mut(handle)?;
        chunk.sections = [None; SECTIONS_PER_CHUNK];
        chunk.light_sections = [None; SECTIONS_PER_CHUNK];
        chunk.dirty_light_sections = 0;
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
        let affected_mesh_sections = mesh_section_edit_mask(section_y, local.y());
        let boundary_edit_flags = mesh_boundary_edit_flags(local);
        for affected_y in 0..SECTIONS_PER_CHUNK {
            if affected_mesh_sections & (1 << affected_y) == 0 {
                continue;
            }
            if chunk.section_revisions[affected_y] == u64::MAX {
                return Err(ChunkError::RevisionExhausted);
            }
            for (zone, &affected) in boundary_edit_flags.iter().enumerate() {
                if affected && chunk.mesh_boundary_revisions[zone][affected_y] == u64::MAX {
                    return Err(ChunkError::RevisionExhausted);
                }
            }
        }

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
            for affected_y in 0..SECTIONS_PER_CHUNK {
                if affected_mesh_sections & (1 << affected_y) == 0 {
                    continue;
                }
                chunk.section_revisions[affected_y] += 1;
                for (zone, &affected) in boundary_edit_flags.iter().enumerate() {
                    if affected {
                        chunk.mesh_boundary_revisions[zone][affected_y] += 1;
                    }
                }
            }
            if loading_handle.is_none() {
                self.mark_light_dirty_around(position.chunk(), section_y, local);
            }
        }
        Ok(())
    }

    /// Revision of block contents in a resident chunk; increments only on an actual write.
    pub fn revision(&self, handle: ChunkHandle) -> Result<u64, ChunkError> {
        Ok(self.chunk(handle)?.revision)
    }

    /// Revision of block data that can contribute vertices to one section mesh.
    pub fn section_revision(&self, handle: ChunkHandle, section_y: u8) -> Result<u64, ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        Ok(self.chunk(handle)?.section_revisions[usize::from(section_y)])
    }

    /// Signed world chunk coordinates associated with a current resident handle.
    pub fn position(&self, handle: ChunkHandle) -> Result<ChunkPos, ChunkError> {
        Ok(self.chunk(handle)?.position)
    }

    /// Current identity and whole-chunk revision token for callers that need to observe any
    /// block or light change in a resident chunk.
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
            light_revision: chunk.light_revision,
        })
    }

    /// Current directional block dependency for one neighboring chunk mesh.
    /// `target_dx` and `target_dz` point from this chunk toward the mesh's owner.
    pub(crate) fn mesh_boundary_token(
        &self,
        position: ChunkPos,
        target_dx: i32,
        target_dz: i32,
        section_y: u8,
    ) -> Option<ChunkMeshBoundaryToken> {
        let boundary = mesh_boundary_zone_index(target_dx, target_dz)?;
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return None;
        }
        let index = self.find_chunk_slot(position)?;
        let chunk = self.chunks[index]
            .chunk
            .as_ref()
            .expect("slot lookup only returns resident chunks");
        let section_y = usize::from(section_y);
        Some(ChunkMeshBoundaryToken {
            handle: self.handle_for_slot(index),
            lifecycle: chunk.lifecycle,
            boundary_revision: chunk.mesh_boundary_revisions[boundary][section_y],
            light_revision: chunk.light_revision,
        })
    }

    /// Current resident chunk token for light samples across a horizontal edge.
    pub(crate) fn light_mesh_token(&self, position: ChunkPos) -> Option<ChunkLightToken> {
        let index = self.find_chunk_slot(position)?;
        let chunk = self.chunks[index]
            .chunk
            .as_ref()
            .expect("slot lookup only returns resident chunks");
        Some(ChunkLightToken {
            handle: self.handle_for_slot(index),
            lifecycle: chunk.lifecycle,
            light_revision: chunk.light_revision,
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

    /// Resolves the 2×2 chunk area required by the 1.5.2 population callback.
    ///
    /// The returned order is target, east, south, southeast. A chunk is
    /// eligible once generation has published its block data; already-lit or
    /// ready neighbors also qualify because their contents are resident. The
    /// caller must still stage the complete ordered feature transaction before
    /// marking the target populated.
    pub fn population_chunk_square(
        &self,
        target: ChunkPos,
    ) -> Result<Option<[ChunkHandle; 4]>, ChunkError> {
        let east_x = target
            .x
            .checked_add(1)
            .ok_or(ChunkError::ChunkCoordinateOutOfRange)?;
        let south_z = target
            .z
            .checked_add(1)
            .ok_or(ChunkError::ChunkCoordinateOutOfRange)?;
        let positions = [
            target,
            ChunkPos::new(east_x, target.z),
            ChunkPos::new(target.x, south_z),
            ChunkPos::new(east_x, south_z),
        ];

        let mut handles = [None; 4];
        for (index, position) in positions.into_iter().enumerate() {
            position
                .block_origin()
                .map_err(|_| ChunkError::ChunkCoordinateOutOfRange)?;
            let Some(slot_index) = self.find_chunk_slot(position) else {
                return Ok(None);
            };
            let chunk = self.chunks[slot_index]
                .chunk
                .as_ref()
                .ok_or(ChunkError::ChunkNotResident)?;
            if !matches!(
                chunk.lifecycle,
                ChunkLifecycle::AwaitingPopulation
                    | ChunkLifecycle::Lighting
                    | ChunkLifecycle::MeshPending
                    | ChunkLifecycle::Ready
            ) {
                return Ok(None);
            }
            handles[index] = Some(self.handle_for_slot(slot_index));
        }

        let [Some(target), Some(east), Some(south), Some(southeast)] = handles else {
            return Err(ChunkError::ChunkNotResident);
        };
        Ok(Some([target, east, south, southeast]))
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
        if next == ChunkLifecycle::Lighting {
            chunk.dirty_light_sections = u16::MAX;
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
        for section_handle in chunk.light_sections.into_iter().flatten() {
            self.lights.can_free(section_handle)?;
        }
        Ok(())
    }

    /// Evicts a clean, unpinned chunk and returns its storage quotas.
    pub fn evict_clean(&mut self, handle: ChunkHandle) -> Result<(), ChunkError> {
        self.validate_clean_eviction(handle)?;
        let chunk = self.chunk(handle)?;

        let section_handles = chunk.sections;
        let light_section_handles = chunk.light_sections;
        let next_generation = self.chunks[handle.slot]
            .generation
            .checked_add(1)
            .ok_or(ChunkError::HandleGenerationExhausted)?;
        for section_handle in section_handles.into_iter().flatten() {
            self.sections.free(section_handle)?;
        }
        for section_handle in light_section_handles.into_iter().flatten() {
            self.lights.free(section_handle)?;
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

    /// Resolves a section once for a bounded sequence of resident block reads.
    /// Returns `None` for an absent section, which is equivalent to all air.
    /// Unlike repeated world-position queries, using the reader avoids
    /// recalculating chunk/local coordinates and rechecking chunk handles for
    /// every cell in the same section.
    pub fn resident_section_block_reader(
        &self,
        handle: ChunkHandle,
        section_y: u8,
    ) -> Result<Option<ResidentSectionBlockReader<'_>>, ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        let chunk = self.chunk(handle)?;
        let Some(section_handle) = chunk.sections[usize::from(section_y)] else {
            return Ok(None);
        };
        let section = self.sections.section(section_handle)?;
        Ok(Some(ResidentSectionBlockReader { section }))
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

    /// Reads one 4-bit light value. A section without stored light is zero-filled.
    pub fn section_light(
        &self,
        handle: ChunkHandle,
        section_y: u8,
        channel: LightChannel,
        index: usize,
    ) -> Result<u8, ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        if index >= SECTION_BLOCK_COUNT {
            return Err(ChunkError::SectionIndexOutOfBounds);
        }
        let chunk = self.chunk(handle)?;
        let Some(light_handle) = chunk.light_sections[usize::from(section_y)] else {
            return Ok(0);
        };
        self.lights.get(light_handle, channel, index)
    }

    /// Reads one stored light value at a signed world block position.
    ///
    /// Missing resident chunks are reported so callers can keep unloaded
    /// boundaries distinct from a loaded section whose light value is zero.
    pub fn light_at(&self, position: BlockPos, channel: LightChannel) -> Result<u8, ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Err(ChunkError::BlockOutOfBounds);
        }
        let chunk_index = self
            .find_chunk_slot(position.chunk())
            .ok_or(ChunkError::ChunkNotResident)?;
        let chunk = self.chunks[chunk_index]
            .chunk
            .as_ref()
            .ok_or(ChunkError::ChunkNotResident)?;
        let section_y =
            usize::try_from(position.y / CHUNK_WIDTH).map_err(|_| ChunkError::InvalidSectionY)?;
        let Some(light_handle) = chunk.light_sections[section_y] else {
            return Ok(0);
        };
        self.lights
            .get(light_handle, channel, position.local().section_index())
    }

    /// Reads both channels in the legacy packed-light representation used by
    /// Minecraft 1.5.2 (`SkyLight << 20 | BlockLight << 4`).
    ///
    /// Resolves the resident chunk and light section once, which is useful for
    /// mesh corner sampling where both channels are needed at each position.
    pub fn packed_light_at(&self, position: BlockPos) -> Result<u32, ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Err(ChunkError::BlockOutOfBounds);
        }
        let chunk_index = self
            .find_chunk_slot(position.chunk())
            .ok_or(ChunkError::ChunkNotResident)?;
        let chunk = self.chunks[chunk_index]
            .chunk
            .as_ref()
            .ok_or(ChunkError::ChunkNotResident)?;
        let section_y =
            usize::try_from(position.y / CHUNK_WIDTH).map_err(|_| ChunkError::InvalidSectionY)?;
        let Some(light_handle) = chunk.light_sections[section_y] else {
            return Ok(0);
        };
        let section = self.lights.section(light_handle)?;
        let index = position.local().section_index();
        Ok((u32::from(section.sky.get(index)) << 20) | (u32::from(section.block.get(index)) << 4))
    }

    /// Reads packed light through a previously resolved handle, avoiding a chunk-array scan.
    pub(crate) fn packed_light_from_handle(
        &self,
        handle: ChunkHandle,
        position: BlockPos,
    ) -> Result<u32, ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Err(ChunkError::BlockOutOfBounds);
        }
        let chunk = self.chunk(handle)?;
        if position.chunk() != chunk.position {
            return Err(ChunkError::ChunkNotResident);
        }
        let section_y =
            usize::try_from(position.y / CHUNK_WIDTH).map_err(|_| ChunkError::InvalidSectionY)?;
        let Some(light_handle) = chunk.light_sections[section_y] else {
            return Ok(0);
        };
        let section = self.lights.section(light_handle)?;
        let index = position.local().section_index();
        Ok((u32::from(section.sky.get(index)) << 20) | (u32::from(section.block.get(index)) << 4))
    }

    /// Loads or replaces a section's packed BlockLight and SkyLight arrays.
    /// Uniform channels are retained as one nibble; nonuniform channels use
    /// the vanilla 2048-byte nibble representation and count against the quota.
    /// This single-section path does not mark the chunk dirty, so it can hydrate
    /// arrays from Anvil before the chunk enters normal runtime relighting. Use
    /// `replace_section_lights_many` for runtime propagation commits.
    pub fn replace_section_lights(
        &mut self,
        handle: ChunkHandle,
        section_y: u8,
        block_light: &[u8],
        sky_light: &[u8],
    ) -> Result<(), ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        if block_light.len() != LIGHT_NIBBLE_BYTES || sky_light.len() != LIGHT_NIBBLE_BYTES {
            return Err(ChunkError::InvalidLightArrayLength);
        }
        let chunk = self.chunk(handle)?;
        if matches!(
            chunk.lifecycle,
            ChunkLifecycle::Saving | ChunkLifecycle::EvictPending
        ) {
            return Err(ChunkError::InvalidTransition);
        }
        let section_index = usize::from(section_y);
        let previous = chunk.light_sections[section_index];
        if let Some(light_handle) = previous {
            if self.lights.matches(light_handle, block_light, sky_light)? {
                return Ok(());
            }
        } else if LightSection::arrays_are_clear(block_light, sky_light) {
            return Ok(());
        }
        let next_revision = chunk
            .light_revision
            .checked_add(1)
            .ok_or(ChunkError::LightRevisionExhausted)?;
        let replacement = self.lights.replace(previous, block_light, sky_light)?;
        let chunk = self.chunk_mut(handle)?;
        chunk.light_sections[section_index] = replacement;
        chunk.light_revision = next_revision;
        Ok(())
    }

    /// Atomically replaces several packed light sections across resident chunks.
    ///
    /// Validation, quota checks, and all dense-channel allocations finish
    /// before any section is changed. Each changed chunk's light revision is
    /// advanced once and its persistent dirty flag is set after the batch commits.
    pub fn replace_section_lights_many(
        &mut self,
        updates: &[LightSectionUpdate<'_>],
    ) -> Result<(), ChunkError> {
        self.replace_section_lights_many_inner(updates, None)
            .map(|_| ())
    }

    /// Atomically replaces packed light sections and reports the exact changed sections.
    ///
    /// `changed` is caller-owned and must have one entry per chunk that changes.
    /// A too-small output slice fails before any light data is modified.
    pub fn replace_section_lights_many_with_changes(
        &mut self,
        updates: &[LightSectionUpdate<'_>],
        changed: &mut [Option<ChangedLightSections>],
    ) -> Result<usize, ChunkError> {
        self.replace_section_lights_many_inner(updates, Some(changed))
    }

    fn replace_section_lights_many_inner(
        &mut self,
        updates: &[LightSectionUpdate<'_>],
        mut changed_output: Option<&mut [Option<ChangedLightSections>]>,
    ) -> Result<usize, ChunkError> {
        if let Some(output) = changed_output.as_deref_mut() {
            output.fill(None);
        }
        let mut prepared_count = 0_usize;
        let mut changed_chunk_count = 0_usize;
        let mut added_slots = 0_usize;
        let mut freed_slots = 0_usize;
        let mut next_used_bytes = self.lights.used_bytes;

        for (index, update) in updates.iter().enumerate() {
            if usize::from(update.section_y) >= SECTIONS_PER_CHUNK {
                return Err(ChunkError::InvalidSectionY);
            }
            if update.block_light.len() != LIGHT_NIBBLE_BYTES
                || update.sky_light.len() != LIGHT_NIBBLE_BYTES
            {
                return Err(ChunkError::InvalidLightArrayLength);
            }
            if updates[..index].iter().any(|previous| {
                previous.chunk == update.chunk && previous.section_y == update.section_y
            }) {
                return Err(ChunkError::DuplicateLightUpdate);
            }
            let chunk = self.chunk(update.chunk)?;
            if matches!(
                chunk.lifecycle,
                ChunkLifecycle::Saving | ChunkLifecycle::EvictPending
            ) {
                return Err(ChunkError::InvalidTransition);
            }
            let previous = chunk.light_sections[usize::from(update.section_y)];
            let old_bytes = if let Some(handle) = previous {
                let section = self.lights.section(handle)?;
                if section.block.matches(update.block_light)
                    && section.sky.matches(update.sky_light)
                {
                    continue;
                }
                section.payload_bytes()
            } else if LightSection::arrays_are_clear(update.block_light, update.sky_light) {
                continue;
            } else {
                0
            };
            let new_bytes = LightSection::payload_bytes_for(update.block_light, update.sky_light);
            next_used_bytes = next_used_bytes
                .checked_sub(old_bytes)
                .and_then(|bytes| bytes.checked_add(new_bytes))
                .ok_or(ChunkError::LightBudgetExceeded)?;
            if let Some(previous_handle) = previous {
                if LightSection::arrays_are_clear(update.block_light, update.sky_light) {
                    freed_slots = freed_slots
                        .checked_add(1)
                        .ok_or(ChunkError::LightSectionCapacityFull)?;
                    self.lights.can_free(previous_handle)?;
                }
            } else {
                added_slots = added_slots
                    .checked_add(1)
                    .ok_or(ChunkError::LightSectionCapacityFull)?;
            }
            prepared_count = prepared_count
                .checked_add(1)
                .ok_or(ChunkError::LightSectionCapacityFull)?;
        }

        if prepared_count == 0 {
            return Ok(0);
        }
        if next_used_bytes > self.lights.max_bytes {
            return Err(ChunkError::LightBudgetExceeded);
        }
        let free_slots = self
            .lights
            .slots
            .iter()
            .filter(|slot| slot.section.is_none())
            .count();
        if free_slots.saturating_add(freed_slots) < added_slots {
            return Err(ChunkError::LightSectionCapacityFull);
        }
        for (index, update) in updates.iter().enumerate() {
            if updates[..index]
                .iter()
                .any(|previous| previous.chunk == update.chunk)
            {
                continue;
            }
            let mut has_change = false;
            for candidate in updates
                .iter()
                .filter(|candidate| candidate.chunk == update.chunk)
            {
                let previous =
                    self.chunk(candidate.chunk)?.light_sections[usize::from(candidate.section_y)];
                let matches = if let Some(handle) = previous {
                    let section = self.lights.section(handle)?;
                    section.block.matches(candidate.block_light)
                        && section.sky.matches(candidate.sky_light)
                } else {
                    LightSection::arrays_are_clear(candidate.block_light, candidate.sky_light)
                };
                has_change |= !matches;
            }
            if has_change {
                changed_chunk_count = changed_chunk_count
                    .checked_add(1)
                    .ok_or(ChunkError::LightSectionCapacityFull)?;
                self.chunk(update.chunk)?
                    .light_revision
                    .checked_add(1)
                    .ok_or(ChunkError::LightRevisionExhausted)?;
            }
        }

        if let Some(output) = changed_output.as_deref()
            && changed_chunk_count > output.len()
        {
            return Err(ChunkError::ChangedLightOutputTooSmall);
        }
        let mut prepared = Vec::new();
        prepared
            .try_reserve_exact(prepared_count)
            .map_err(|_| ChunkError::AllocationFailed)?;
        for update in updates {
            let chunk = self.chunk(update.chunk)?;
            let previous = chunk.light_sections[usize::from(update.section_y)];
            let unchanged = if let Some(handle) = previous {
                let section = self.lights.section(handle)?;
                section.block.matches(update.block_light) && section.sky.matches(update.sky_light)
            } else {
                LightSection::arrays_are_clear(update.block_light, update.sky_light)
            };
            if unchanged {
                continue;
            }
            let replacement =
                if LightSection::arrays_are_clear(update.block_light, update.sky_light) {
                    None
                } else {
                    Some(LightSection::from_packed(
                        update.block_light,
                        update.sky_light,
                    )?)
                };
            let old_bytes = if let Some(handle) = previous {
                self.lights.section(handle)?.payload_bytes()
            } else {
                0
            };
            let new_bytes = replacement.as_ref().map_or(0, LightSection::payload_bytes);
            prepared.push(PreparedLightUpdate {
                chunk: update.chunk,
                section_index: usize::from(update.section_y),
                previous,
                replacement,
                old_bytes,
                new_bytes,
            });
        }

        if let Some(output) = changed_output {
            let mut output_count = 0;
            for update in &prepared {
                let entry_index = output[..output_count]
                    .iter()
                    .position(|entry| entry.is_some_and(|entry| entry.chunk == update.chunk));
                let index = if let Some(index) = entry_index {
                    index
                } else {
                    if output_count >= output.len() {
                        return Err(ChunkError::ChangedLightOutputTooSmall);
                    }
                    let index = output_count;
                    output[index] = Some(ChangedLightSections {
                        chunk: update.chunk,
                        section_mask: 0,
                    });
                    output_count += 1;
                    index
                };
                let entry = output[index].as_mut().expect("changed entry was inserted");
                entry.section_mask |= 1_u16 << update.section_index;
            }
            if output_count != changed_chunk_count {
                output.fill(None);
                return Err(ChunkError::ChangedLightOutputTooSmall);
            }
        }

        for update in prepared
            .iter()
            .filter(|update| update.previous.is_some() && update.replacement.is_none())
        {
            let previous = update.previous.expect("filtered previous handle");
            self.lights
                .free(previous)
                .expect("light batch freeing was prevalidated");
            self.chunk_mut(update.chunk)
                .expect("light batch chunk was prevalidated")
                .light_sections[update.section_index] = None;
        }
        for update in prepared
            .iter_mut()
            .filter(|update| update.previous.is_some() && update.replacement.is_some())
        {
            let previous = update.previous.expect("filtered previous handle");
            *self
                .lights
                .section_mut(previous)
                .expect("light batch handle was prevalidated") =
                update.replacement.take().expect("replacement was selected");
            self.lights.used_bytes = self.lights.used_bytes - update.old_bytes + update.new_bytes;
        }
        for update in prepared
            .iter_mut()
            .filter(|update| update.previous.is_none())
        {
            let slot_index = self
                .lights
                .slots
                .iter()
                .position(|slot| slot.section.is_none())
                .expect("light batch slot capacity was prevalidated");
            let slot = &mut self.lights.slots[slot_index];
            let handle = LightSectionHandle {
                slot: slot_index,
                generation: slot.generation,
            };
            slot.section = Some(
                update
                    .replacement
                    .take()
                    .expect("new light section has a replacement"),
            );
            self.lights.used_bytes += update.new_bytes;
            self.lights.allocated += 1;
            self.chunk_mut(update.chunk)
                .expect("light batch chunk was prevalidated")
                .light_sections[update.section_index] = Some(handle);
        }
        for (index, update) in prepared.iter().enumerate() {
            if prepared[..index]
                .iter()
                .any(|previous| previous.chunk == update.chunk)
            {
                continue;
            }
            let chunk = self
                .chunk_mut(update.chunk)
                .expect("light batch chunk was prevalidated");
            chunk.light_revision += 1;
            chunk.dirty = true;
        }
        Ok(changed_chunk_count)
    }

    /// Copies packed channels into caller-owned buffers; absent channels read as zero.
    pub fn copy_section_lights(
        &self,
        handle: ChunkHandle,
        section_y: u8,
        block_light: &mut [u8],
        sky_light: &mut [u8],
    ) -> Result<(), ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        if block_light.len() != LIGHT_NIBBLE_BYTES || sky_light.len() != LIGHT_NIBBLE_BYTES {
            return Err(ChunkError::InvalidLightArrayLength);
        }
        let chunk = self.chunk(handle)?;
        let Some(light_handle) = chunk.light_sections[usize::from(section_y)] else {
            block_light.fill(0);
            sky_light.fill(0);
            return Ok(());
        };
        self.lights.copy(light_handle, block_light, sky_light)
    }

    /// Whether a section has any retained nonzero BlockLight or SkyLight.
    pub fn section_has_light_storage(
        &self,
        handle: ChunkHandle,
        section_y: u8,
    ) -> Result<bool, ChunkError> {
        if usize::from(section_y) >= SECTIONS_PER_CHUNK {
            return Err(ChunkError::InvalidSectionY);
        }
        Ok(self.chunk(handle)?.light_sections[usize::from(section_y)].is_some())
    }

    /// Number of sections carrying runtime light data, including uniform sections.
    pub fn light_section_count(&self) -> usize {
        self.lights.allocated
    }

    /// Retained packed light payload bytes; uniform channels use no payload bytes.
    pub fn light_bytes(&self) -> usize {
        self.lights.used_bytes
    }

    pub fn light_byte_quota(&self) -> usize {
        self.config.max_light_bytes
    }

    pub fn light_revision(&self, handle: ChunkHandle) -> Result<u64, ChunkError> {
        Ok(self.chunk(handle)?.light_revision)
    }

    pub fn dirty_light_sections(&self, handle: ChunkHandle) -> Result<u16, ChunkError> {
        Ok(self.chunk(handle)?.dirty_light_sections)
    }

    /// Clears only the sections successfully processed by a lighting update.
    pub fn clear_dirty_light_sections(
        &mut self,
        handle: ChunkHandle,
        completed: u16,
    ) -> Result<(), ChunkError> {
        let chunk = self.chunk_mut(handle)?;
        chunk.dirty_light_sections &= !completed;
        Ok(())
    }

    fn find_chunk_slot(&self, position: ChunkPos) -> Option<usize> {
        self.chunks.iter().position(|slot| {
            slot.chunk
                .as_ref()
                .is_some_and(|chunk| chunk.position == position)
        })
    }

    fn mark_light_dirty_around(
        &mut self,
        position: ChunkPos,
        section_y: usize,
        local: LocalBlockPos,
    ) {
        let local_x = usize::from(local.x());
        let local_y = usize::from(local.y());
        let local_z = usize::from(local.z());
        let mask = light_sections_within_vertical_radius(
            section_y,
            local_y,
            MAX_BLOCK_LIGHT_PROPAGATION_DISTANCE,
        );
        if let Some(slot) = self.find_chunk_slot(position)
            && let Some(chunk) = self.chunks[slot].chunk.as_mut()
        {
            chunk.dirty_light_sections |= mask;
        }

        for dx in -1_i32..=1 {
            for dz in -1_i32..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                let horizontal_distance = match dx {
                    -1 => local_x + 1,
                    1 => SECTION_EDGE - local_x,
                    _ => 0,
                } + match dz {
                    -1 => local_z + 1,
                    1 => SECTION_EDGE - local_z,
                    _ => 0,
                };
                if horizontal_distance > MAX_BLOCK_LIGHT_PROPAGATION_DISTANCE {
                    continue;
                }
                let Some(neighbor_x) = position.x.checked_add(dx) else {
                    continue;
                };
                let Some(neighbor_z) = position.z.checked_add(dz) else {
                    continue;
                };
                let neighbor = ChunkPos::new(neighbor_x, neighbor_z);
                let mask = light_sections_within_vertical_radius(
                    section_y,
                    local_y,
                    MAX_BLOCK_LIGHT_PROPAGATION_DISTANCE - horizontal_distance,
                );
                if let Some(slot) = self.find_chunk_slot(neighbor)
                    && let Some(chunk) = self.chunks[slot].chunk.as_mut()
                {
                    chunk.dirty_light_sections |= mask;
                }
            }
        }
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
    light_sections: [Option<LightSectionHandle>; SECTIONS_PER_CHUNK],
    dirty_light_sections: u16,
    pin_count: u32,
    active_job: Option<u64>,
    last_failure: Option<GenerationFailure>,
    dirty: bool,
    revision: u64,
    light_revision: u64,
    section_revisions: [u64; SECTIONS_PER_CHUNK],
    mesh_boundary_revisions: [[u64; SECTIONS_PER_CHUNK]; 8],
}

impl Chunk {
    fn new(position: ChunkPos) -> Self {
        Self {
            position,
            lifecycle: ChunkLifecycle::Requested,
            sections: [None; SECTIONS_PER_CHUNK],
            light_sections: [None; SECTIONS_PER_CHUNK],
            dirty_light_sections: 0,
            pin_count: 0,
            active_job: None,
            last_failure: None,
            dirty: false,
            revision: 0,
            light_revision: 0,
            section_revisions: [0; SECTIONS_PER_CHUNK],
            mesh_boundary_revisions: [[0; SECTIONS_PER_CHUNK]; 8],
        }
    }
}

const fn mesh_boundary_zone_index(target_dx: i32, target_dz: i32) -> Option<usize> {
    match (target_dx, target_dz) {
        (-1, 0) => Some(0), // west edge
        (1, 0) => Some(1),  // east edge
        (0, -1) => Some(2), // north edge
        (0, 1) => Some(3),  // south edge
        (-1, -1) => Some(4),
        (1, -1) => Some(5),
        (-1, 1) => Some(6),
        (1, 1) => Some(7),
        _ => None,
    }
}

fn mesh_boundary_edit_flags(local: crate::world::LocalBlockPos) -> [bool; 8] {
    let west = local.x() <= 1;
    let east = local.x() >= 14;
    let north = local.z() <= 1;
    let south = local.z() >= 14;
    [
        west,
        east,
        north,
        south,
        west && north,
        east && north,
        west && south,
        east && south,
    ]
}

fn mesh_section_edit_mask(section_y: usize, local_y: u8) -> u16 {
    let mut mask = 1_u16 << section_y;
    if local_y <= 1 && section_y > 0 {
        mask |= 1_u16 << (section_y - 1);
    }
    if local_y >= 14 && section_y + 1 < SECTIONS_PER_CHUNK {
        mask |= 1_u16 << (section_y + 1);
    }
    mask
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SectionHandle {
    slot: usize,
    generation: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LightSectionHandle {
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

struct LightSectionPool {
    slots: Vec<LightSectionSlot>,
    max_bytes: usize,
    used_bytes: usize,
    allocated: usize,
}

impl LightSectionPool {
    fn new(capacity: usize, max_bytes: usize) -> Result<Self, ChunkError> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(capacity)
            .map_err(|_| ChunkError::AllocationFailed)?;
        slots.resize_with(capacity, || LightSectionSlot {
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

    fn get(
        &self,
        handle: LightSectionHandle,
        channel: LightChannel,
        index: usize,
    ) -> Result<u8, ChunkError> {
        Ok(self.section(handle)?.channel(channel).get(index))
    }

    fn matches(
        &self,
        handle: LightSectionHandle,
        block_light: &[u8],
        sky_light: &[u8],
    ) -> Result<bool, ChunkError> {
        let section = self.section(handle)?;
        Ok(section.block.matches(block_light) && section.sky.matches(sky_light))
    }

    fn copy(
        &self,
        handle: LightSectionHandle,
        block_light: &mut [u8],
        sky_light: &mut [u8],
    ) -> Result<(), ChunkError> {
        let section = self.section(handle)?;
        section.block.copy_to(block_light);
        section.sky.copy_to(sky_light);
        Ok(())
    }

    fn replace(
        &mut self,
        handle: Option<LightSectionHandle>,
        block_light: &[u8],
        sky_light: &[u8],
    ) -> Result<Option<LightSectionHandle>, ChunkError> {
        if let Some(handle) = handle {
            let old_bytes = self.section(handle)?.payload_bytes();
            self.ensure_replacement(
                old_bytes,
                LightSection::payload_bytes_for(block_light, sky_light),
            )?;
        } else {
            if LightSection::arrays_are_clear(block_light, sky_light) {
                return Ok(None);
            }
            if !self.slots.iter().any(|slot| slot.section.is_none()) {
                return Err(ChunkError::LightSectionCapacityFull);
            }
            self.ensure_growth(LightSection::payload_bytes_for(block_light, sky_light))?;
        }
        let replacement = LightSection::from_packed(block_light, sky_light)?;
        let next_bytes = replacement.payload_bytes();
        if let Some(handle) = handle {
            let old_bytes = self.section(handle)?.payload_bytes();
            let retained = self.ensure_replacement(old_bytes, next_bytes)?;
            if replacement.is_clear() {
                self.free(handle)?;
                return Ok(None);
            }
            let section = self.section_mut(handle)?;
            *section = replacement;
            self.used_bytes = retained + next_bytes;
            return Ok(Some(handle));
        }

        if replacement.is_clear() {
            return Ok(None);
        }
        let slot_index = self
            .slots
            .iter()
            .position(|slot| slot.section.is_none())
            .ok_or(ChunkError::LightSectionCapacityFull)?;
        self.ensure_growth(next_bytes)?;
        let slot = &mut self.slots[slot_index];
        let handle = LightSectionHandle {
            slot: slot_index,
            generation: slot.generation,
        };
        slot.section = Some(replacement);
        self.used_bytes += next_bytes;
        self.allocated += 1;
        Ok(Some(handle))
    }

    fn free(&mut self, handle: LightSectionHandle) -> Result<(), ChunkError> {
        self.can_free(handle)?;
        let slot = self
            .slots
            .get_mut(handle.slot)
            .ok_or(ChunkError::StaleLightSectionHandle)?;
        let next_generation = slot
            .generation
            .checked_add(1)
            .ok_or(ChunkError::HandleGenerationExhausted)?;
        let section = slot
            .section
            .take()
            .ok_or(ChunkError::StaleLightSectionHandle)?;
        slot.generation = next_generation;
        self.used_bytes -= section.payload_bytes();
        self.allocated -= 1;
        Ok(())
    }

    fn can_free(&self, handle: LightSectionHandle) -> Result<(), ChunkError> {
        let Some(slot) = self.slots.get(handle.slot) else {
            return Err(ChunkError::StaleLightSectionHandle);
        };
        if slot.generation != handle.generation || slot.section.is_none() {
            return Err(ChunkError::StaleLightSectionHandle);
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
            return Err(ChunkError::LightBudgetExceeded);
        }
        Ok(())
    }

    fn ensure_replacement(
        &self,
        current_bytes: usize,
        replacement_bytes: usize,
    ) -> Result<usize, ChunkError> {
        let retained = self
            .used_bytes
            .checked_sub(current_bytes)
            .ok_or(ChunkError::LightBudgetExceeded)?;
        if retained
            .checked_add(replacement_bytes)
            .is_none_or(|required| required > self.max_bytes)
        {
            return Err(ChunkError::LightBudgetExceeded);
        }
        Ok(retained)
    }

    fn section(&self, handle: LightSectionHandle) -> Result<&LightSection, ChunkError> {
        let Some(slot) = self.slots.get(handle.slot) else {
            return Err(ChunkError::StaleLightSectionHandle);
        };
        if slot.generation != handle.generation {
            return Err(ChunkError::StaleLightSectionHandle);
        }
        slot.section
            .as_ref()
            .ok_or(ChunkError::StaleLightSectionHandle)
    }

    fn section_mut(&mut self, handle: LightSectionHandle) -> Result<&mut LightSection, ChunkError> {
        let Some(slot) = self.slots.get_mut(handle.slot) else {
            return Err(ChunkError::StaleLightSectionHandle);
        };
        if slot.generation != handle.generation {
            return Err(ChunkError::StaleLightSectionHandle);
        }
        slot.section
            .as_mut()
            .ok_or(ChunkError::StaleLightSectionHandle)
    }
}

struct LightSectionSlot {
    generation: u32,
    section: Option<LightSection>,
}

struct PreparedLightUpdate {
    chunk: ChunkHandle,
    section_index: usize,
    previous: Option<LightSectionHandle>,
    replacement: Option<LightSection>,
    old_bytes: usize,
    new_bytes: usize,
}

struct ResolvedBlockWrite {
    chunk_index: usize,
    section_index: usize,
    block_index: usize,
    position: BlockPos,
    state: BlockState,
}

struct PreparedBlockChunk {
    chunk_index: usize,
    affected_sections: u16,
    boundary_masks: [u16; 8],
}

struct PreparedBlockSection {
    chunk_index: usize,
    section_index: usize,
    write_start: usize,
    write_end: usize,
    previous: Option<SectionHandle>,
    replacement: Option<Section>,
    needs_replacement: bool,
    remove_previous: bool,
    old_bytes: usize,
    new_bytes: usize,
}

struct LightSection {
    block: PackedLight,
    sky: PackedLight,
}

impl LightSection {
    fn from_packed(block_light: &[u8], sky_light: &[u8]) -> Result<Self, ChunkError> {
        Ok(Self {
            block: PackedLight::from_bytes(block_light)?,
            sky: PackedLight::from_bytes(sky_light)?,
        })
    }

    fn arrays_are_clear(block_light: &[u8], sky_light: &[u8]) -> bool {
        block_light.iter().all(|byte| *byte == 0) && sky_light.iter().all(|byte| *byte == 0)
    }

    fn payload_bytes_for(block_light: &[u8], sky_light: &[u8]) -> usize {
        PackedLight::payload_bytes_for(block_light) + PackedLight::payload_bytes_for(sky_light)
    }

    fn is_clear(&self) -> bool {
        self.block.is_uniform(0) && self.sky.is_uniform(0)
    }

    fn payload_bytes(&self) -> usize {
        self.block.payload_bytes() + self.sky.payload_bytes()
    }

    fn channel(&self, channel: LightChannel) -> &PackedLight {
        match channel {
            LightChannel::Block => &self.block,
            LightChannel::Sky => &self.sky,
        }
    }
}

enum PackedLight {
    Uniform(u8),
    Dense(Vec<u8>),
}

impl PackedLight {
    fn from_bytes(bytes: &[u8]) -> Result<Self, ChunkError> {
        let Some(&first) = bytes.first() else {
            return Err(ChunkError::InvalidLightArrayLength);
        };
        if bytes.iter().all(|byte| *byte == first) && first & 0x0f == first >> 4 {
            return Ok(Self::Uniform(first & 0x0f));
        }
        let mut dense = Vec::new();
        dense
            .try_reserve_exact(LIGHT_NIBBLE_BYTES)
            .map_err(|_| ChunkError::AllocationFailed)?;
        dense.extend_from_slice(bytes);
        Ok(Self::Dense(dense))
    }

    fn get(&self, index: usize) -> u8 {
        match self {
            Self::Uniform(value) => *value,
            Self::Dense(bytes) => nibble_get(bytes, index),
        }
    }

    fn matches(&self, bytes: &[u8]) -> bool {
        match self {
            Self::Uniform(value) => bytes.iter().all(|byte| *byte == ((*value << 4) | *value)),
            Self::Dense(current) => current == bytes,
        }
    }

    fn copy_to(&self, output: &mut [u8]) {
        match self {
            Self::Uniform(value) => output.fill((*value << 4) | *value),
            Self::Dense(bytes) => output.copy_from_slice(bytes),
        }
    }

    fn is_uniform(&self, target: u8) -> bool {
        match self {
            Self::Uniform(value) => *value == target,
            Self::Dense(bytes) => bytes.iter().all(|byte| *byte == ((target << 4) | target)),
        }
    }

    fn payload_bytes(&self) -> usize {
        match self {
            Self::Uniform(_) => 0,
            Self::Dense(bytes) => bytes.len(),
        }
    }

    fn payload_bytes_for(bytes: &[u8]) -> usize {
        let Some(&first) = bytes.first() else {
            return 0;
        };
        if bytes.iter().all(|byte| *byte == first) && first & 0x0f == first >> 4 {
            0
        } else {
            LIGHT_NIBBLE_BYTES
        }
    }
}

fn light_sections_within_vertical_radius(section_y: usize, local_y: usize, radius: usize) -> u16 {
    let mut mask = 1_u16 << section_y;
    if section_y > 0 && local_y < radius {
        mask |= 1_u16 << (section_y - 1);
    }
    if section_y + 1 < SECTIONS_PER_CHUNK && SECTION_EDGE - local_y <= radius {
        mask |= 1_u16 << (section_y + 1);
    }
    mask
}

fn nibble_get(bytes: &[u8], index: usize) -> u8 {
    let byte = bytes[index / 2];
    if index & 1 == 0 {
        byte & 0x0f
    } else {
        byte >> 4
    }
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

#[cfg(test)]
mod mesh_read_tests {
    use super::{
        BlockQuery, ChunkLifecycle, ChunkPos, ChunkStore, ChunkStoreConfig, LIGHT_NIBBLE_BYTES,
        LightChannel, SECTION_DENSE_BYTES,
    };
    use crate::blocks::BlockState;
    use crate::world::BlockPos;
    use alloc::vec;

    fn ready(chunks: &mut ChunkStore, position: ChunkPos) -> super::ChunkHandle {
        let handle = chunks.request_chunk(position).unwrap();
        chunks.begin_chunk_load(handle).unwrap();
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
        handle
    }

    fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
        let byte = &mut bytes[index / 2];
        if index & 1 == 0 {
            *byte = (*byte & 0xf0) | value;
        } else {
            *byte = (*byte & 0x0f) | (value << 4);
        }
    }

    fn store() -> ChunkStore {
        ChunkStore::new(
            ChunkStoreConfig::new(10, 32, 32 * SECTION_DENSE_BYTES, 10)
                .with_light_budget(10, 10 * LIGHT_NIBBLE_BYTES * 2),
        )
        .unwrap()
    }

    #[test]
    fn cached_chunk_handle_block_reads_match_world_queries_across_signed_edges() {
        let mut chunks = store();
        for z in -1..=1 {
            for x in -1..=1 {
                ready(&mut chunks, ChunkPos::new(x, z));
            }
        }
        let positions = [
            BlockPos::new(-16, 0, -16),
            BlockPos::new(-1, 17, -1),
            BlockPos::new(0, 255, 0),
            BlockPos::new(15, 17, 15),
            BlockPos::new(16, 17, 16),
        ];
        for (index, position) in positions.into_iter().enumerate() {
            chunks
                .set_block(position, BlockState::from_raw((index + 1) as u16))
                .unwrap();
        }

        for position in positions {
            let handle = chunks.resident_chunk_handle(position.chunk()).unwrap();
            assert_eq!(
                chunks.block_from_handle(handle, position),
                Ok(chunks.block(position)),
                "position {position:?}"
            );
        }

        let loading = chunks.request_chunk(ChunkPos::new(2, 0)).unwrap();
        assert_eq!(
            chunks.block_from_handle(loading, BlockPos::new(32, 1, 0)),
            Ok(BlockQuery::Unloaded)
        );
        assert!(chunks.resident_chunk_handle(ChunkPos::new(3, 0)).is_none());
    }

    #[test]
    fn cached_chunk_handle_packed_light_matches_world_queries() {
        let mut chunks = store();
        let handle = ready(&mut chunks, ChunkPos::new(-1, 0));
        let position = BlockPos::new(-7, 69, 9);
        let index = position.local().section_index();
        let mut block = vec![0; LIGHT_NIBBLE_BYTES];
        let mut sky = vec![0; LIGHT_NIBBLE_BYTES];
        set_nibble(&mut block, index, 11);
        set_nibble(&mut sky, index, 13);
        chunks
            .replace_section_lights(handle, 4, &block, &sky)
            .unwrap();

        assert_eq!(
            chunks.packed_light_from_handle(handle, position),
            chunks.packed_light_at(position)
        );
        assert_eq!(
            chunks.packed_light_from_handle(handle, position).unwrap(),
            (13 << 20) | (11 << 4)
        );
        assert_eq!(chunks.light_at(position, LightChannel::Sky), Ok(13));
    }
}
