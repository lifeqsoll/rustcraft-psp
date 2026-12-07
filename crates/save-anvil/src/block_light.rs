//! Bounded legacy 1.5.2 block-light rebuild over supplied chunk sections.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;

use crate::{
    LEGACY_152_BLOCK_ID_COUNT, Legacy152BlockLightProperties, LegacyChunkBlockArrays,
    LegacySectionBlockArrays, LegacySectionLightArrays, legacy_152_block_light_properties,
};

const SECTION_COUNT: usize = 16;
const COLUMN_SIZE: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;
const CELLS_PER_CHUNK: usize = SECTION_COUNT * SECTION_BLOCK_COUNT;
const MAX_LOADED_CHUNKS: usize = 9;

/// Invalid input while rebuilding 1.5.2 block light for provided sections.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyBlockLightError {
    InvalidBlockSectionY(u8),
    DuplicateBlockSection(u8),
    InvalidBlockArrayLength(u8),
    InvalidLightingSectionY(u8),
    DuplicateLightingSection(u8),
    UnexpectedLightingSection(u8),
    MissingLightingSection(u8),
    InvalidLightingArrayLength(u8),
    UnregisteredBlockId { section_y: u8, block_id: u16 },
    TooManyChunks,
    DuplicateChunkPosition(ChunkPos),
    InvalidSectionSet,
    AllocationFailed,
}

/// One loaded chunk's block states and writable light arrays.
pub struct LegacyBlockLightChunk<'a> {
    pub blocks: &'a LegacyChunkBlockArrays,
    pub lighting: &'a mut [LegacySectionLightArrays],
}

impl<'a> LegacyBlockLightChunk<'a> {
    pub const fn new(
        blocks: &'a LegacyChunkBlockArrays,
        lighting: &'a mut [LegacySectionLightArrays],
    ) -> Self {
        Self { blocks, lighting }
    }
}

struct ValidatedBlockLightChunk {
    position: ChunkPos,
    block_sections: [Option<usize>; SECTION_COUNT],
    lighting_indices: [Option<usize>; SECTION_COUNT],
    neighbors: CardinalChunkNeighbors,
}

#[derive(Clone, Copy)]
struct CardinalChunkNeighbors {
    west: Option<usize>,
    east: Option<usize>,
    north: Option<usize>,
    south: Option<usize>,
}

impl CardinalChunkNeighbors {
    const EMPTY: Self = Self {
        west: None,
        east: None,
        north: None,
        south: None,
    };
}

/// Read/write access to a stable set of block and light arrays during a rebuild.
///
/// Implementations must keep block contents, chunk positions, and section
/// layout unchanged until the rebuild completes. Runtime callers should check
/// their chunk revisions before publishing the result.
pub trait LegacyBlockLightChunkAccess {
    fn chunk_count(&self) -> usize;
    fn block_arrays(&self, chunk_index: usize) -> &LegacyChunkBlockArrays;
    fn lighting_arrays(&self, chunk_index: usize) -> &[LegacySectionLightArrays];
    fn lighting_arrays_mut(&mut self, chunk_index: usize) -> &mut [LegacySectionLightArrays];
}

/// Queue storage prepared while the resident adapter snapshots and validates
/// block cells. Reusing these buffers avoids allocating a second emitter list
/// and lets the runtime skip the later full-cell validation pass.
pub(crate) struct LegacyBlockLightSeedBuffer {
    chunk_count: usize,
    queue: VecDeque<u32>,
    queued: Vec<u8>,
}

impl LegacyBlockLightSeedBuffer {
    pub(crate) fn new(
        chunk_count: usize,
        block_section_count: usize,
    ) -> Result<Self, LegacyBlockLightError> {
        if chunk_count > MAX_LOADED_CHUNKS {
            return Err(LegacyBlockLightError::TooManyChunks);
        }
        let queue_capacity = block_section_count
            .checked_mul(SECTION_BLOCK_COUNT)
            .ok_or(LegacyBlockLightError::AllocationFailed)?;
        let max_positions = chunk_count
            .checked_mul(CELLS_PER_CHUNK)
            .ok_or(LegacyBlockLightError::AllocationFailed)?;
        let mut queue = VecDeque::<u32>::new();
        queue
            .try_reserve(queue_capacity)
            .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
        let queued_bytes = max_positions.div_ceil(8);
        let mut queued = Vec::new();
        queued
            .try_reserve_exact(queued_bytes)
            .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
        queued.resize(queued_bytes, 0);
        Ok(Self {
            chunk_count,
            queue,
            queued,
        })
    }

    pub(crate) fn validate_and_record(
        &mut self,
        chunk_index: usize,
        section_y: u8,
        block_index: usize,
        block_id: u16,
    ) -> Result<(), LegacyBlockLightError> {
        if chunk_index >= self.chunk_count
            || usize::from(section_y) >= SECTION_COUNT
            || block_index >= SECTION_BLOCK_COUNT
        {
            return Err(LegacyBlockLightError::InvalidSectionSet);
        }
        let properties = properties_for(block_id, section_y)?;
        if properties.light_emission != 0 {
            if self.queue.len() == self.queue.capacity() {
                return Err(LegacyBlockLightError::AllocationFailed);
            }
            let encoded = chunk_index * CELLS_PER_CHUNK
                + usize::from(section_y) * SECTION_BLOCK_COUNT
                + block_index;
            self.queue.push_back(encoded as u32);
            set_queued(&mut self.queued, encoded, true);
        }
        Ok(())
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        self.queue
            .capacity()
            .saturating_mul(core::mem::size_of::<u32>())
            .saturating_add(self.queued.capacity())
    }
}

impl LegacyBlockLightChunkAccess for [LegacyBlockLightChunk<'_>] {
    fn chunk_count(&self) -> usize {
        self.len()
    }

    fn block_arrays(&self, chunk_index: usize) -> &LegacyChunkBlockArrays {
        self[chunk_index].blocks
    }

    fn lighting_arrays(&self, chunk_index: usize) -> &[LegacySectionLightArrays] {
        self[chunk_index].lighting
    }

    fn lighting_arrays_mut(&mut self, chunk_index: usize) -> &mut [LegacySectionLightArrays] {
        self[chunk_index].lighting
    }
}

/// Current work phase of a cooperative block-light rebuild.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyBlockLightPhase {
    SnapshotBlocks,
    SnapshotLight,
    ValidateBlocks,
    ClearLight,
    SeedEmitters,
    Propagate,
    RebuildSkyColumns,
    SeedSkyLight,
    PropagateSkyLight,
    Complete,
}

/// Progress made by one bounded call to [`LegacyBlockLightRebuild::step`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyBlockLightProgress {
    pub phase: LegacyBlockLightPhase,
    pub processed_operations: usize,
    pub complete: bool,
}

/// Resumable exact 1.5.2 block-light rebuild state.
///
/// A work operation is one validated block cell, one cleared light byte, one
/// seeded emitter, or one propagated queue position. Queue allocation and
/// structural validation happen before the first call can mutate light data.
pub struct LegacyBlockLightRebuild {
    chunks: Vec<ValidatedBlockLightChunk>,
    queue: VecDeque<u32>,
    queued: Vec<u8>,
    phase: LegacyBlockLightPhase,
    scan_chunk: usize,
    scan_section_y: usize,
    scan_cell: usize,
    clear_chunk: usize,
    clear_section_y: usize,
    clear_byte: usize,
    seeds_remaining: usize,
}

impl LegacyBlockLightRebuild {
    /// Validates array shape and allocates all bounded scratch before mutation.
    /// Block IDs are validated incrementally by [`Self::step`].
    pub fn new<C: LegacyBlockLightChunkAccess + ?Sized>(
        chunks: &C,
    ) -> Result<Self, LegacyBlockLightError> {
        let (validated, queue_capacity) = validate_chunks(chunks)?;
        let buffers = empty_queue_buffers(chunks.chunk_count(), queue_capacity)?;
        Ok(Self::from_parts(
            validated,
            buffers.0,
            buffers.1,
            LegacyBlockLightPhase::ValidateBlocks,
            0,
        ))
    }

    /// Builds from emitter seeds validated while a resident snapshot was
    /// captured. The chunk layout is still structurally validated here.
    pub(crate) fn new_with_seeds<C: LegacyBlockLightChunkAccess + ?Sized>(
        chunks: &C,
        seeds: LegacyBlockLightSeedBuffer,
    ) -> Result<Self, LegacyBlockLightError> {
        let (validated, queue_capacity) = validate_chunks(chunks)?;
        let queued_bytes = chunks
            .chunk_count()
            .checked_mul(CELLS_PER_CHUNK)
            .ok_or(LegacyBlockLightError::AllocationFailed)?
            .div_ceil(8);
        if seeds.chunk_count != chunks.chunk_count()
            || seeds.queue.capacity() < queue_capacity
            || seeds.queued.len() < queued_bytes
        {
            return Err(LegacyBlockLightError::InvalidSectionSet);
        }
        let seeds_remaining = seeds.queue.len();
        let phase = if chunks.chunk_count() == 0 {
            LegacyBlockLightPhase::Complete
        } else {
            LegacyBlockLightPhase::ClearLight
        };
        Ok(Self::from_parts(
            validated,
            seeds.queue,
            seeds.queued,
            phase,
            seeds_remaining,
        ))
    }

    fn from_parts(
        chunks: Vec<ValidatedBlockLightChunk>,
        queue: VecDeque<u32>,
        queued: Vec<u8>,
        phase: LegacyBlockLightPhase,
        seeds_remaining: usize,
    ) -> Self {
        Self {
            chunks,
            queue,
            queued,
            phase,
            scan_chunk: 0,
            scan_section_y: 0,
            scan_cell: 0,
            clear_chunk: 0,
            clear_section_y: 0,
            clear_byte: 0,
            seeds_remaining,
        }
    }

    pub const fn phase(&self) -> LegacyBlockLightPhase {
        self.phase
    }

    pub const fn is_complete(&self) -> bool {
        matches!(self.phase, LegacyBlockLightPhase::Complete)
    }

    pub fn memory_bytes(&self) -> usize {
        self.chunks
            .capacity()
            .saturating_mul(core::mem::size_of::<ValidatedBlockLightChunk>())
            .saturating_add(
                self.queue
                    .capacity()
                    .saturating_mul(core::mem::size_of::<u32>()),
            )
            .saturating_add(self.queued.capacity())
    }

    /// Advances at most `operation_budget` deterministic work operations.
    pub fn step<C: LegacyBlockLightChunkAccess + ?Sized>(
        &mut self,
        chunks: &mut C,
        operation_budget: usize,
    ) -> Result<LegacyBlockLightProgress, LegacyBlockLightError> {
        self.ensure_layout(chunks)?;
        let mut processed_operations = 0;
        while processed_operations < operation_budget && !self.is_complete() {
            match self.phase {
                LegacyBlockLightPhase::SnapshotBlocks | LegacyBlockLightPhase::SnapshotLight => {
                    return Err(LegacyBlockLightError::InvalidSectionSet);
                }
                LegacyBlockLightPhase::ValidateBlocks => {
                    if self.scan_chunk == self.chunks.len() {
                        self.seeds_remaining = self.queue.len();
                        self.phase = LegacyBlockLightPhase::ClearLight;
                        continue;
                    }
                    while self.scan_section_y < SECTION_COUNT
                        && self.chunks[self.scan_chunk].block_sections[self.scan_section_y]
                            .is_none()
                    {
                        self.scan_section_y += 1;
                        self.scan_cell = 0;
                    }
                    if self.scan_section_y == SECTION_COUNT {
                        self.scan_chunk += 1;
                        self.scan_section_y = 0;
                        self.scan_cell = 0;
                        continue;
                    }
                    let section_y = self.scan_section_y;
                    let section_index = self.chunks[self.scan_chunk].block_sections[section_y]
                        .expect("present block section checked above");
                    let section = &chunks.block_arrays(self.scan_chunk).sections[section_index];
                    let block_id = block_id_at(section, self.scan_cell);
                    let properties = properties_for(block_id, section.y)?;
                    if properties.light_emission != 0 {
                        let encoded = self.scan_chunk * CELLS_PER_CHUNK
                            + section_y * SECTION_BLOCK_COUNT
                            + self.scan_cell;
                        self.queue.push_back(encoded as u32);
                        set_queued(&mut self.queued, encoded, true);
                    }
                    self.scan_cell += 1;
                    if self.scan_cell == SECTION_BLOCK_COUNT {
                        self.scan_cell = 0;
                        self.scan_section_y += 1;
                    }
                    processed_operations += 1;
                }
                LegacyBlockLightPhase::ClearLight => {
                    if self.clear_chunk == self.chunks.len() {
                        self.phase = LegacyBlockLightPhase::SeedEmitters;
                        continue;
                    }
                    while self.clear_section_y < SECTION_COUNT
                        && self.chunks[self.clear_chunk].lighting_indices[self.clear_section_y]
                            .is_none()
                    {
                        self.clear_section_y += 1;
                        self.clear_byte = 0;
                    }
                    if self.clear_section_y == SECTION_COUNT {
                        self.clear_chunk += 1;
                        self.clear_section_y = 0;
                        self.clear_byte = 0;
                        continue;
                    }
                    let light_index = self.chunks[self.clear_chunk].lighting_indices
                        [self.clear_section_y]
                        .expect("present light section checked above");
                    chunks.lighting_arrays_mut(self.clear_chunk)[light_index].block_light
                        [self.clear_byte] = 0;
                    self.clear_byte += 1;
                    if self.clear_byte == NIBBLE_BYTES {
                        self.clear_byte = 0;
                        self.clear_section_y += 1;
                    }
                    processed_operations += 1;
                }
                LegacyBlockLightPhase::SeedEmitters => {
                    if self.seeds_remaining == 0 {
                        self.phase = LegacyBlockLightPhase::Propagate;
                        continue;
                    }
                    let encoded =
                        self.queue.pop_front().expect("seed count matches queue") as usize;
                    let (chunk_index, section_y, local_index) = decode_position(encoded);
                    let block_section_index = self.chunks[chunk_index].block_sections[section_y]
                        .expect("queued emitter belongs to a loaded section");
                    let block_section =
                        &chunks.block_arrays(chunk_index).sections[block_section_index];
                    let emission =
                        properties_for(block_id_at(block_section, local_index), block_section.y)?
                            .light_emission;
                    let light_index = self.chunks[chunk_index].lighting_indices[section_y]
                        .expect("block/light section pair validated");
                    set_nibble(
                        &mut chunks.lighting_arrays_mut(chunk_index)[light_index].block_light,
                        local_index,
                        emission,
                    );
                    self.queue.push_back(encoded as u32);
                    self.seeds_remaining -= 1;
                    processed_operations += 1;
                }
                LegacyBlockLightPhase::Propagate => {
                    let Some(encoded_position) = self.queue.pop_front() else {
                        self.phase = LegacyBlockLightPhase::Complete;
                        continue;
                    };
                    let encoded_position = encoded_position as usize;
                    set_queued(&mut self.queued, encoded_position, false);
                    let (chunk_index, section_y, block_index) = decode_position(encoded_position);
                    let y = section_y * 16 + block_index / COLUMN_SIZE;
                    let local_column = block_index % COLUMN_SIZE;
                    let z = local_column / 16;
                    let x = local_column % 16;
                    let light_index = self.chunks[chunk_index].lighting_indices[section_y]
                        .expect("queued light position belongs to a supplied section");
                    let local_index = block_index;
                    let light = get_nibble(
                        &chunks.lighting_arrays(chunk_index)[light_index].block_light,
                        local_index,
                    );
                    if light > 1 {
                        for (next_x, next_y, next_z) in neighbors(x, y, z) {
                            let Some((target_chunk, target_x, target_y, target_z)) =
                                locate_neighbor(chunk_index, next_x, next_y, next_z, &self.chunks)
                            else {
                                continue;
                            };
                            let target_section_y = target_y / 16;
                            let Some(target_block_index) =
                                self.chunks[target_chunk].block_sections[target_section_y]
                            else {
                                continue;
                            };
                            let Some(target_light_index) =
                                self.chunks[target_chunk].lighting_indices[target_section_y]
                            else {
                                continue;
                            };
                            let target_section =
                                &chunks.block_arrays(target_chunk).sections[target_block_index];
                            let target_index =
                                (target_y % 16) * COLUMN_SIZE + target_z * 16 + target_x;
                            let properties = properties_for(
                                block_id_at(target_section, target_index),
                                target_section.y,
                            )?;
                            if properties.light_opacity >= 15 && properties.light_emission == 0 {
                                continue;
                            }
                            let attenuation = if properties.light_opacity >= 15 {
                                1
                            } else {
                                properties.light_opacity.max(1)
                            };
                            let candidate = light.saturating_sub(attenuation);
                            let target_light = get_nibble(
                                &chunks.lighting_arrays(target_chunk)[target_light_index]
                                    .block_light,
                                target_index,
                            );
                            if candidate > target_light {
                                set_nibble(
                                    &mut chunks.lighting_arrays_mut(target_chunk)
                                        [target_light_index]
                                        .block_light,
                                    target_index,
                                    candidate,
                                );
                                let target_position = target_chunk * CELLS_PER_CHUNK
                                    + target_y * COLUMN_SIZE
                                    + target_z * 16
                                    + target_x;
                                if !is_queued(&self.queued, target_position) {
                                    self.queue.push_back(target_position as u32);
                                    set_queued(&mut self.queued, target_position, true);
                                }
                            }
                        }
                    }
                    processed_operations += 1;
                }
                LegacyBlockLightPhase::Complete => {}
                LegacyBlockLightPhase::RebuildSkyColumns
                | LegacyBlockLightPhase::SeedSkyLight
                | LegacyBlockLightPhase::PropagateSkyLight => {
                    return Err(LegacyBlockLightError::InvalidSectionSet);
                }
            }
        }

        Ok(LegacyBlockLightProgress {
            phase: self.phase,
            processed_operations,
            complete: self.is_complete(),
        })
    }

    fn ensure_layout<C: LegacyBlockLightChunkAccess + ?Sized>(
        &self,
        chunks: &C,
    ) -> Result<(), LegacyBlockLightError> {
        if chunks.chunk_count() != self.chunks.len() {
            return Err(LegacyBlockLightError::InvalidSectionSet);
        }
        for (chunk_index, expected) in self.chunks.iter().enumerate() {
            let blocks = chunks.block_arrays(chunk_index);
            if blocks.position != expected.position
                || blocks.sections.len() != expected.block_sections.iter().flatten().count()
            {
                return Err(LegacyBlockLightError::InvalidSectionSet);
            }
            for (section_y, section_index) in expected.block_sections.iter().enumerate() {
                if let Some(section_index) = section_index
                    && blocks.sections.get(*section_index).is_none_or(|section| {
                        usize::from(section.y) != section_y
                            || section.blocks.len() != SECTION_BLOCK_COUNT
                            || section.data.len() != NIBBLE_BYTES
                            || section
                                .add
                                .as_ref()
                                .is_some_and(|array| array.len() != NIBBLE_BYTES)
                    })
                {
                    return Err(LegacyBlockLightError::InvalidSectionSet);
                }
            }
            let lighting = chunks.lighting_arrays(chunk_index);
            if lighting.len() != expected.lighting_indices.iter().flatten().count() {
                return Err(LegacyBlockLightError::InvalidSectionSet);
            }
            for (section_y, section_index) in expected.lighting_indices.iter().enumerate() {
                if let Some(section_index) = section_index
                    && lighting.get(*section_index).is_none_or(|section| {
                        usize::from(section.y) != section_y
                            || section.block_light.len() != NIBBLE_BYTES
                            || section.sky_light.len() != NIBBLE_BYTES
                    })
                {
                    return Err(LegacyBlockLightError::InvalidSectionSet);
                }
            }
        }
        Ok(())
    }
}

/// Rebuild BlockLight from the original 1.5.2 registry properties in one chunk.
///
/// This uses the original ID-indexed opacity and emission values and propagates
/// light through six face-neighbors inside the supplied sections. ID zero is
/// air. Every other block ID must be registered. Existing BlockLight nibbles
/// are replaced; SkyLight is preserved. This single-chunk form treats all
/// unloaded neighboring chunks as boundaries.
pub fn rebuild_legacy_block_light(
    blocks: &LegacyChunkBlockArrays,
    lighting: &mut [LegacySectionLightArrays],
) -> Result<(), LegacyBlockLightError> {
    let mut chunks = [LegacyBlockLightChunk::new(blocks, lighting)];
    rebuild_legacy_block_light_chunks(&mut chunks)
}

/// Rebuild BlockLight across a bounded loaded chunk window (up to 3×3).
///
/// All block IDs, section shapes, chunk positions, light arrays, and scratch
/// allocation are validated before any BlockLight nibble is changed. Light
/// travels through six face-neighbors across supplied loaded chunks and stops
/// at omitted chunks/sections. Existing SkyLight is preserved.
pub fn rebuild_legacy_block_light_chunks(
    chunks: &mut [LegacyBlockLightChunk<'_>],
) -> Result<(), LegacyBlockLightError> {
    let mut rebuild = LegacyBlockLightRebuild::new(chunks)?;
    while !rebuild.is_complete() {
        rebuild.step(chunks, usize::MAX)?;
    }
    Ok(())
}

fn validate_chunks<C: LegacyBlockLightChunkAccess + ?Sized>(
    chunks: &C,
) -> Result<(Vec<ValidatedBlockLightChunk>, usize), LegacyBlockLightError> {
    let chunk_count = chunks.chunk_count();
    if chunk_count > MAX_LOADED_CHUNKS {
        return Err(LegacyBlockLightError::TooManyChunks);
    }

    let mut validated = Vec::<ValidatedBlockLightChunk>::new();
    validated
        .try_reserve_exact(chunk_count)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    let mut queue_capacity = 0_usize;
    for chunk_index in 0..chunk_count {
        let blocks = chunks.block_arrays(chunk_index);
        let position = blocks.position;
        if validated.iter().any(|prior| prior.position == position) {
            return Err(LegacyBlockLightError::DuplicateChunkPosition(position));
        }
        let mut block_sections = [None; SECTION_COUNT];
        for (index, section) in blocks.sections.iter().enumerate() {
            let section_y = usize::from(section.y);
            if section_y >= SECTION_COUNT {
                return Err(LegacyBlockLightError::InvalidBlockSectionY(section.y));
            }
            if block_sections[section_y].is_some() {
                return Err(LegacyBlockLightError::DuplicateBlockSection(section.y));
            }
            if section.blocks.len() != SECTION_BLOCK_COUNT
                || section.data.len() != NIBBLE_BYTES
                || section
                    .add
                    .as_ref()
                    .is_some_and(|array| array.len() != NIBBLE_BYTES)
            {
                return Err(LegacyBlockLightError::InvalidBlockArrayLength(section.y));
            }
            block_sections[section_y] = Some(index);
        }

        let lighting = chunks.lighting_arrays(chunk_index);
        let mut lighting_indices = [None; SECTION_COUNT];
        for (index, section) in lighting.iter().enumerate() {
            let section_y = usize::from(section.y);
            if section_y >= SECTION_COUNT {
                return Err(LegacyBlockLightError::InvalidLightingSectionY(section.y));
            }
            if lighting_indices[section_y].is_some() {
                return Err(LegacyBlockLightError::DuplicateLightingSection(section.y));
            }
            if block_sections[section_y].is_none() {
                return Err(LegacyBlockLightError::UnexpectedLightingSection(section.y));
            }
            if section.block_light.len() != NIBBLE_BYTES || section.sky_light.len() != NIBBLE_BYTES
            {
                return Err(LegacyBlockLightError::InvalidLightingArrayLength(section.y));
            }
            lighting_indices[section_y] = Some(index);
        }
        for (section_y, section) in block_sections.iter().enumerate() {
            if section.is_some() && lighting_indices[section_y].is_none() {
                return Err(LegacyBlockLightError::MissingLightingSection(
                    section_y as u8,
                ));
            }
        }
        queue_capacity = queue_capacity
            .checked_add(
                blocks
                    .sections
                    .len()
                    .checked_mul(SECTION_BLOCK_COUNT)
                    .ok_or(LegacyBlockLightError::AllocationFailed)?,
            )
            .ok_or(LegacyBlockLightError::AllocationFailed)?;
        validated.push(ValidatedBlockLightChunk {
            position,
            block_sections,
            lighting_indices,
            neighbors: CardinalChunkNeighbors::EMPTY,
        });
    }
    populate_chunk_neighbors(&mut validated);
    Ok((validated, queue_capacity))
}

fn empty_queue_buffers(
    chunk_count: usize,
    queue_capacity: usize,
) -> Result<(VecDeque<u32>, Vec<u8>), LegacyBlockLightError> {
    let max_positions = chunk_count
        .checked_mul(CELLS_PER_CHUNK)
        .ok_or(LegacyBlockLightError::AllocationFailed)?;
    let mut queue = VecDeque::<u32>::new();
    queue
        .try_reserve(queue_capacity)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    let queued_bytes = max_positions.div_ceil(8);
    let mut queued = Vec::new();
    queued
        .try_reserve_exact(queued_bytes)
        .map_err(|_| LegacyBlockLightError::AllocationFailed)?;
    queued.resize(queued_bytes, 0_u8);
    Ok((queue, queued))
}

fn decode_position(encoded: usize) -> (usize, usize, usize) {
    let chunk_index = encoded / CELLS_PER_CHUNK;
    let local_position = encoded % CELLS_PER_CHUNK;
    let section_y = local_position / SECTION_BLOCK_COUNT;
    let block_index = local_position % SECTION_BLOCK_COUNT;
    (chunk_index, section_y, block_index)
}

fn locate_neighbor(
    source_index: usize,
    x: usize,
    y: usize,
    z: usize,
    loaded: &[ValidatedBlockLightChunk],
) -> Option<(usize, usize, usize, usize)> {
    if y >= SECTION_COUNT * 16 {
        return None;
    }
    let source = loaded.get(source_index)?;
    let crossed_x = x == usize::MAX || x >= 16;
    let crossed_z = z == usize::MAX || z >= 16;
    if crossed_x && crossed_z {
        return None;
    }
    let (chunk_index, local_x) = if x == usize::MAX {
        (source.neighbors.west?, 15)
    } else if x >= 16 {
        (source.neighbors.east?, 0)
    } else {
        (source_index, x)
    };
    let (z_chunk_index, local_z) = if z == usize::MAX {
        (source.neighbors.north?, 15)
    } else if z >= 16 {
        (source.neighbors.south?, 0)
    } else {
        (source_index, z)
    };
    let chunk_index = if crossed_z {
        z_chunk_index
    } else {
        chunk_index
    };
    Some((chunk_index, local_x, y, local_z))
}

fn populate_chunk_neighbors(chunks: &mut [ValidatedBlockLightChunk]) {
    for source_index in 0..chunks.len() {
        let position = chunks[source_index].position;
        let neighbors = CardinalChunkNeighbors {
            west: position.x.checked_sub(1).and_then(|x| {
                chunks
                    .iter()
                    .position(|chunk| chunk.position == ChunkPos::new(x, position.z))
            }),
            east: position.x.checked_add(1).and_then(|x| {
                chunks
                    .iter()
                    .position(|chunk| chunk.position == ChunkPos::new(x, position.z))
            }),
            north: position.z.checked_sub(1).and_then(|z| {
                chunks
                    .iter()
                    .position(|chunk| chunk.position == ChunkPos::new(position.x, z))
            }),
            south: position.z.checked_add(1).and_then(|z| {
                chunks
                    .iter()
                    .position(|chunk| chunk.position == ChunkPos::new(position.x, z))
            }),
        };
        chunks[source_index].neighbors = neighbors;
    }
}

fn properties_for(
    block_id: u16,
    section_y: u8,
) -> Result<Legacy152BlockLightProperties, LegacyBlockLightError> {
    if usize::from(block_id) >= LEGACY_152_BLOCK_ID_COUNT {
        return Err(LegacyBlockLightError::UnregisteredBlockId {
            section_y,
            block_id,
        });
    }
    if block_id == 0 {
        return Ok(Legacy152BlockLightProperties {
            light_opacity: 0,
            light_emission: 0,
            opaque_cube: false,
        });
    }
    legacy_152_block_light_properties(block_id).ok_or(LegacyBlockLightError::UnregisteredBlockId {
        section_y,
        block_id,
    })
}

fn block_id_at(section: &LegacySectionBlockArrays, index: usize) -> u16 {
    let high_id = section.add.as_ref().map_or(0, |add| get_nibble(add, index));
    u16::from(section.blocks[index]) | (u16::from(high_id) << 8)
}

fn neighbors(x: usize, y: usize, z: usize) -> [(usize, usize, usize); 6] {
    [
        (x.wrapping_sub(1), y, z),
        (x + 1, y, z),
        (x, y.wrapping_sub(1), z),
        (x, y + 1, z),
        (x, y, z.wrapping_sub(1)),
        (x, y, z + 1),
    ]
}

fn get_nibble(bytes: &[u8], index: usize) -> u8 {
    let value = bytes[index / 2];
    if index & 1 == 0 {
        value & 0x0f
    } else {
        value >> 4
    }
}

fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
    let slot = &mut bytes[index / 2];
    if index & 1 == 0 {
        *slot = (*slot & 0xf0) | (value & 0x0f);
    } else {
        *slot = (*slot & 0x0f) | ((value & 0x0f) << 4);
    }
}

fn is_queued(bits: &[u8], position: usize) -> bool {
    bits[position / 8] & (1 << (position % 8)) != 0
}

fn set_queued(bits: &mut [u8], position: usize, queued: bool) {
    let bit = 1 << (position % 8);
    let slot = &mut bits[position / 8];
    if queued {
        *slot |= bit;
    } else {
        *slot &= !bit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn validated(position: ChunkPos) -> ValidatedBlockLightChunk {
        ValidatedBlockLightChunk {
            position,
            block_sections: [None; SECTION_COUNT],
            lighting_indices: [None; SECTION_COUNT],
            neighbors: CardinalChunkNeighbors::EMPTY,
        }
    }

    #[test]
    fn validated_light_window_caches_signed_cardinal_neighbor_indices() {
        let mut chunks = vec![
            validated(ChunkPos::new(-1, 4)),
            validated(ChunkPos::new(0, 4)),
            validated(ChunkPos::new(-1, 3)),
            validated(ChunkPos::new(-2, 4)),
            validated(ChunkPos::new(-1, 5)),
            validated(ChunkPos::new(0, 3)),
        ];

        populate_chunk_neighbors(&mut chunks);

        assert_eq!(chunks[0].neighbors.west, Some(3));
        assert_eq!(chunks[0].neighbors.east, Some(1));
        assert_eq!(chunks[0].neighbors.north, Some(2));
        assert_eq!(chunks[0].neighbors.south, Some(4));
        assert_eq!(chunks[1].neighbors.west, Some(0));
        assert_eq!(
            locate_neighbor(0, usize::MAX, 9, 3, &chunks),
            Some((3, 15, 9, 3))
        );
        assert_eq!(
            locate_neighbor(0, 16, 9, 3, &chunks),
            Some((1, 0, 9, 3)),
            "east face crossing must use the cached adjacent chunk"
        );
        assert_eq!(
            locate_neighbor(0, 3, 9, usize::MAX, &chunks),
            Some((2, 3, 9, 15))
        );
        assert_eq!(locate_neighbor(0, 3, 9, 16, &chunks), Some((4, 3, 9, 0)));
        assert_eq!(locate_neighbor(0, 3, 9, 4, &chunks), Some((0, 3, 9, 4)));
        assert_eq!(
            locate_neighbor(0, 16, 9, usize::MAX, &chunks),
            None,
            "a diagonal is not one of the six face-neighbor queries"
        );
    }

    #[test]
    fn chunk_neighbor_precomputation_does_not_wrap_world_coordinate_edges() {
        let mut chunks = vec![
            validated(ChunkPos::new(i32::MIN, 0)),
            validated(ChunkPos::new(i32::MAX, 0)),
        ];

        populate_chunk_neighbors(&mut chunks);

        assert_eq!(chunks[0].neighbors.west, None);
        assert_eq!(chunks[0].neighbors.east, None);
        assert_eq!(chunks[1].neighbors.west, None);
        assert_eq!(chunks[1].neighbors.east, None);
    }
}
