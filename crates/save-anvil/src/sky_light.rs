//! Bounded, resumable legacy 1.5.2 SkyLight rebuild for supplied chunks.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;

use crate::{
    LegacyChunkBlockArrays, LegacyColumnSkylightError, LegacyHeightMapError,
    LegacySectionBlockArrays, LegacySectionLightArrays,
};

const SECTION_COUNT: usize = 16;
const COLUMN_SIZE: usize = 16 * 16;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;
const CELLS_PER_CHUNK: usize = SECTION_COUNT * SECTION_BLOCK_COUNT;
const MAX_LOADED_CHUNKS: usize = 9;

/// Invalid input or bounded-allocation failure while rebuilding SkyLight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacySkylightError {
    HeightMap(LegacyHeightMapError),
    Column(LegacyColumnSkylightError),
    InvalidLightingSectionY(u8),
    DuplicateLightingSection(u8),
    UnexpectedLightingSection(u8),
    MissingLightingSection(u8),
    InvalidLightingArrayLength(u8),
    TooManyChunks,
    DuplicateChunkPosition(ChunkPos),
    AllocationFailed,
}

/// Current phase of a cooperative SkyLight rebuild.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacySkylightPhase {
    RebuildColumns,
    Seed,
    Propagate,
    Complete,
}

/// Bounded work completed by one call to [`LegacySkylightRebuild::step`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacySkylightProgress {
    pub phase: LegacySkylightPhase,
    pub processed_operations: usize,
    pub complete: bool,
}

/// Read/write access to stable block and lighting snapshots during a rebuild.
/// Callers must keep block arrays, chunk positions, and section layout fixed
/// until the rebuild completes. SkyLight is the only array this job mutates.
pub trait LegacySkylightChunkAccess {
    fn chunk_count(&self) -> usize;
    fn block_arrays(&self, chunk_index: usize) -> &LegacyChunkBlockArrays;
    fn lighting_arrays(&self, chunk_index: usize) -> &[LegacySectionLightArrays];
    fn lighting_arrays_mut(&mut self, chunk_index: usize) -> &mut [LegacySectionLightArrays];
}

/// One loaded chunk's block and writable lighting arrays.
pub struct LegacySkylightChunk<'a> {
    pub blocks: &'a LegacyChunkBlockArrays,
    pub lighting: &'a mut [LegacySectionLightArrays],
}

impl<'a> LegacySkylightChunk<'a> {
    pub const fn new(
        blocks: &'a LegacyChunkBlockArrays,
        lighting: &'a mut [LegacySectionLightArrays],
    ) -> Self {
        Self { blocks, lighting }
    }
}

impl LegacySkylightChunkAccess for [LegacySkylightChunk<'_>] {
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

#[derive(Clone, Copy)]
struct ValidatedSkylightChunk {
    position: ChunkPos,
    block_sections: [Option<usize>; SECTION_COUNT],
    lighting_indices: [Option<usize>; SECTION_COUNT],
}

/// Resumable legacy 1.5.2 direct-sky and six-neighbor propagation pass.
///
/// Each visited block cell, skipped empty section, or popped propagation
/// position counts as one operation. The queue and de-duplication bitmap are
/// reserved before any lighting array changes, so stepping never grows them.
pub struct LegacySkylightRebuild {
    chunks: Vec<ValidatedSkylightChunk>,
    opacity_by_block_id: [u8; 4096],
    queue: VecDeque<u32>,
    queued: Vec<u8>,
    phase: LegacySkylightPhase,
    direct_chunk: usize,
    direct_column: usize,
    direct_y: i16,
    direct_sky: u8,
    direct_has_opaque: bool,
    scan_chunk: usize,
    scan_section_y: usize,
    scan_cell: usize,
}

impl LegacySkylightRebuild {
    /// Validate all arrays and reserve bounded scratch before the first write.
    pub fn new<C: LegacySkylightChunkAccess + ?Sized>(
        chunks: &C,
        opacity_by_block_id: &[u8; 4096],
    ) -> Result<Self, LegacySkylightError> {
        if chunks.chunk_count() > MAX_LOADED_CHUNKS {
            return Err(LegacySkylightError::TooManyChunks);
        }

        let mut validated = Vec::<ValidatedSkylightChunk>::new();
        validated
            .try_reserve_exact(chunks.chunk_count())
            .map_err(|_| LegacySkylightError::AllocationFailed)?;
        let mut queue_capacity = 0_usize;
        for chunk_index in 0..chunks.chunk_count() {
            let blocks = chunks.block_arrays(chunk_index);
            if validated
                .iter()
                .any(|prior| prior.position == blocks.position)
            {
                return Err(LegacySkylightError::DuplicateChunkPosition(blocks.position));
            }

            let mut block_sections = [None; SECTION_COUNT];
            for (index, section) in blocks.sections.iter().enumerate() {
                let section_y = usize::from(section.y);
                if section_y >= SECTION_COUNT {
                    return Err(LegacySkylightError::HeightMap(
                        LegacyHeightMapError::InvalidSectionY(section.y),
                    ));
                }
                if block_sections[section_y].is_some() {
                    return Err(LegacySkylightError::HeightMap(
                        LegacyHeightMapError::DuplicateSection(section.y),
                    ));
                }
                if section.blocks.len() != SECTION_BLOCK_COUNT
                    || section.data.len() != NIBBLE_BYTES
                    || section
                        .add
                        .as_ref()
                        .is_some_and(|array| array.len() != NIBBLE_BYTES)
                {
                    return Err(LegacySkylightError::HeightMap(
                        LegacyHeightMapError::InvalidBlockArrayLength(section.y),
                    ));
                }
                block_sections[section_y] = Some(index);
            }

            let mut lighting_indices = [None; SECTION_COUNT];
            for (index, section) in chunks.lighting_arrays(chunk_index).iter().enumerate() {
                let section_y = usize::from(section.y);
                if section_y >= SECTION_COUNT {
                    return Err(LegacySkylightError::InvalidLightingSectionY(section.y));
                }
                if lighting_indices[section_y].is_some() {
                    return Err(LegacySkylightError::DuplicateLightingSection(section.y));
                }
                if block_sections[section_y].is_none() {
                    return Err(LegacySkylightError::UnexpectedLightingSection(section.y));
                }
                if section.block_light.len() != NIBBLE_BYTES
                    || section.sky_light.len() != NIBBLE_BYTES
                {
                    return Err(LegacySkylightError::InvalidLightingArrayLength(section.y));
                }
                lighting_indices[section_y] = Some(index);
            }
            for (section_y, block_section) in block_sections.iter().enumerate() {
                if block_section.is_some() && lighting_indices[section_y].is_none() {
                    return Err(LegacySkylightError::MissingLightingSection(section_y as u8));
                }
            }
            let chunk_cells = blocks
                .sections
                .len()
                .checked_mul(SECTION_BLOCK_COUNT)
                .ok_or(LegacySkylightError::AllocationFailed)?;
            queue_capacity = queue_capacity
                .checked_add(chunk_cells)
                .ok_or(LegacySkylightError::AllocationFailed)?;
            validated.push(ValidatedSkylightChunk {
                position: blocks.position,
                block_sections,
                lighting_indices,
            });
        }

        let max_positions = chunks
            .chunk_count()
            .checked_mul(CELLS_PER_CHUNK)
            .ok_or(LegacySkylightError::AllocationFailed)?;
        let mut queue = VecDeque::<u32>::new();
        queue
            .try_reserve_exact(queue_capacity)
            .map_err(|_| LegacySkylightError::AllocationFailed)?;
        let queued_bytes = max_positions.div_ceil(8);
        let mut queued = Vec::new();
        queued
            .try_reserve_exact(queued_bytes)
            .map_err(|_| LegacySkylightError::AllocationFailed)?;
        queued.resize(queued_bytes, 0_u8);

        Ok(Self {
            chunks: validated,
            opacity_by_block_id: *opacity_by_block_id,
            queue,
            queued,
            phase: if chunks.chunk_count() == 0 {
                LegacySkylightPhase::Complete
            } else {
                LegacySkylightPhase::RebuildColumns
            },
            direct_chunk: 0,
            direct_column: 0,
            direct_y: 255,
            direct_sky: 15,
            direct_has_opaque: false,
            scan_chunk: 0,
            scan_section_y: 0,
            scan_cell: 0,
        })
    }

    pub const fn is_complete(&self) -> bool {
        matches!(self.phase, LegacySkylightPhase::Complete)
    }

    /// Advance at most `operation_budget` block/queue operations.
    pub fn step<C: LegacySkylightChunkAccess + ?Sized>(
        &mut self,
        chunks: &mut C,
        operation_budget: usize,
    ) -> Result<LegacySkylightProgress, LegacySkylightError> {
        self.ensure_layout(chunks)?;
        let mut processed_operations = 0_usize;
        while processed_operations < operation_budget && !self.is_complete() {
            match self.phase {
                LegacySkylightPhase::RebuildColumns => {
                    if self.step_direct_cell(chunks)? {
                        processed_operations += 1;
                    }
                }
                LegacySkylightPhase::Seed => {
                    if self.step_seed_cell(chunks)? {
                        processed_operations += 1;
                    }
                }
                LegacySkylightPhase::Propagate => {
                    if self.step_propagation_position(chunks) {
                        processed_operations += 1;
                    }
                }
                LegacySkylightPhase::Complete => break,
            }
        }
        Ok(LegacySkylightProgress {
            phase: self.phase,
            processed_operations,
            complete: self.is_complete(),
        })
    }

    /// Scratch capacity retained by this job, excluding caller-owned arrays.
    pub fn memory_bytes(&self) -> usize {
        self.chunks
            .capacity()
            .saturating_mul(core::mem::size_of::<ValidatedSkylightChunk>())
            .saturating_add(
                self.queue
                    .capacity()
                    .saturating_mul(core::mem::size_of::<u32>()),
            )
            .saturating_add(self.queued.capacity())
            .saturating_add(self.opacity_by_block_id.len())
    }

    fn ensure_layout<C: LegacySkylightChunkAccess + ?Sized>(
        &self,
        chunks: &C,
    ) -> Result<(), LegacySkylightError> {
        if chunks.chunk_count() != self.chunks.len() {
            return Err(LegacySkylightError::TooManyChunks);
        }
        for (chunk_index, validated) in self.chunks.iter().enumerate() {
            let blocks = chunks.block_arrays(chunk_index);
            if blocks.position != validated.position
                || blocks.sections.len() != validated.block_sections.iter().flatten().count()
            {
                return Err(LegacySkylightError::DuplicateChunkPosition(blocks.position));
            }
            for (index, section) in blocks.sections.iter().enumerate() {
                let section_y = usize::from(section.y);
                if section_y >= SECTION_COUNT || validated.block_sections[section_y] != Some(index)
                {
                    return Err(LegacySkylightError::HeightMap(
                        LegacyHeightMapError::InvalidSectionY(section.y),
                    ));
                }
            }
            let lighting = chunks.lighting_arrays(chunk_index);
            if lighting.len() != validated.lighting_indices.iter().flatten().count() {
                return Err(LegacySkylightError::InvalidLightingSectionY(
                    SECTION_COUNT as u8,
                ));
            }
            for (index, section) in lighting.iter().enumerate() {
                let section_y = usize::from(section.y);
                if section_y >= SECTION_COUNT
                    || validated.lighting_indices[section_y] != Some(index)
                {
                    return Err(LegacySkylightError::InvalidLightingSectionY(section.y));
                }
            }
        }
        Ok(())
    }

    fn step_direct_cell<C: LegacySkylightChunkAccess + ?Sized>(
        &mut self,
        chunks: &mut C,
    ) -> Result<bool, LegacySkylightError> {
        if self.direct_chunk == self.chunks.len() {
            self.phase = LegacySkylightPhase::Seed;
            return Ok(false);
        }
        if self.direct_column == COLUMN_SIZE {
            self.direct_chunk += 1;
            self.direct_column = 0;
            self.direct_y = 255;
            self.direct_sky = 15;
            self.direct_has_opaque = false;
            return Ok(false);
        }
        if self.direct_y < 0 {
            self.direct_column += 1;
            self.direct_y = 255;
            self.direct_sky = 15;
            self.direct_has_opaque = false;
            return Ok(false);
        }

        let section_y = self.direct_y as usize / 16;
        let Some(block_section_index) = self.chunks[self.direct_chunk].block_sections[section_y]
        else {
            self.direct_y = section_y as i16 * 16 - 1;
            return Ok(true);
        };
        let light_index = self.chunks[self.direct_chunk].lighting_indices[section_y]
            .expect("validated block/light section pairing");
        let local_y = self.direct_y as usize % 16;
        let block_index = local_y * COLUMN_SIZE + self.direct_column;
        let block_id = block_id_at(
            chunks
                .block_arrays(self.direct_chunk)
                .sections
                .get(block_section_index),
            block_index,
        );
        let opacity = self.opacity_by_block_id[usize::from(block_id)];
        let attenuation = if self.direct_has_opaque {
            opacity.max(1)
        } else {
            opacity
        };
        self.direct_has_opaque |= opacity != 0;
        self.direct_sky = self.direct_sky.saturating_sub(attenuation);
        set_nibble(
            &mut chunks.lighting_arrays_mut(self.direct_chunk)[light_index].sky_light,
            block_index,
            self.direct_sky,
        );
        self.direct_y -= 1;
        Ok(true)
    }

    fn step_seed_cell<C: LegacySkylightChunkAccess + ?Sized>(
        &mut self,
        chunks: &C,
    ) -> Result<bool, LegacySkylightError> {
        if self.scan_chunk == self.chunks.len() {
            self.phase = LegacySkylightPhase::Propagate;
            return Ok(false);
        }
        if self.scan_section_y < SECTION_COUNT
            && self.chunks[self.scan_chunk].block_sections[self.scan_section_y].is_none()
        {
            self.scan_section_y += 1;
            self.scan_cell = 0;
            return Ok(true);
        }
        if self.scan_section_y == SECTION_COUNT {
            self.scan_section_y = 0;
            self.scan_cell = 0;
            self.scan_chunk += 1;
            return Ok(false);
        }

        let chunk_index = self.scan_chunk;
        let section_y = self.scan_section_y;
        let cell = self.scan_cell;
        let light_index = self.chunks[chunk_index].lighting_indices[section_y]
            .expect("validated block/light section pairing");
        let light = get_nibble(
            &chunks.lighting_arrays(chunk_index)[light_index].sky_light,
            cell,
        );
        if light != 0 {
            let local_y = cell / COLUMN_SIZE;
            let column = cell % COLUMN_SIZE;
            let x = column % 16;
            let z = column / 16;
            let y = section_y * 16 + local_y;
            let local_position = y * COLUMN_SIZE + column;
            let source_position = chunk_index * CELLS_PER_CHUNK + local_position;
            let source_chunk = self.chunks[chunk_index];
            for (next_x, next_y, next_z) in neighbors(x, y, z) {
                let Some((target_chunk, target_x, target_y, target_z)) =
                    locate_neighbor(source_chunk.position, next_x, next_y, next_z, &self.chunks)
                else {
                    continue;
                };
                let Some((target_light_index, target_index, target_section_index)) =
                    loaded_target_cell(target_x, target_y, target_z, &self.chunks[target_chunk])
                else {
                    continue;
                };
                let block_id = block_id_at(
                    chunks
                        .block_arrays(target_chunk)
                        .sections
                        .get(target_section_index),
                    target_index,
                );
                let candidate =
                    light.saturating_sub(self.opacity_by_block_id[usize::from(block_id)].max(1));
                if candidate
                    > get_nibble(
                        &chunks.lighting_arrays(target_chunk)[target_light_index].sky_light,
                        target_index,
                    )
                    && !is_queued(&self.queued, source_position)
                {
                    self.queue.push_back(source_position as u32);
                    set_queued(&mut self.queued, source_position, true);
                }
            }
        }

        self.scan_cell += 1;
        if self.scan_cell == SECTION_BLOCK_COUNT {
            self.scan_cell = 0;
            self.scan_section_y += 1;
        }
        Ok(true)
    }

    fn step_propagation_position<C: LegacySkylightChunkAccess + ?Sized>(
        &mut self,
        chunks: &mut C,
    ) -> bool {
        let Some(encoded) = self.queue.pop_front() else {
            self.phase = LegacySkylightPhase::Complete;
            return false;
        };
        let encoded = encoded as usize;
        set_queued(&mut self.queued, encoded, false);
        let chunk_index = encoded / CELLS_PER_CHUNK;
        let local_position = encoded % CELLS_PER_CHUNK;
        let y = local_position / COLUMN_SIZE;
        let column = local_position % COLUMN_SIZE;
        let x = column % 16;
        let z = column / 16;
        let section_y = y / 16;
        let light_index = self.chunks[chunk_index].lighting_indices[section_y]
            .expect("queued source belongs to a supplied light section");
        let source_index = (y % 16) * COLUMN_SIZE + column;
        let light = get_nibble(
            &chunks.lighting_arrays(chunk_index)[light_index].sky_light,
            source_index,
        );
        if light > 1 {
            let source_chunk = self.chunks[chunk_index];
            for (next_x, next_y, next_z) in neighbors(x, y, z) {
                let Some((target_chunk, target_x, target_y, target_z)) =
                    locate_neighbor(source_chunk.position, next_x, next_y, next_z, &self.chunks)
                else {
                    continue;
                };
                let Some((target_light_index, target_index, target_section_index)) =
                    loaded_target_cell(target_x, target_y, target_z, &self.chunks[target_chunk])
                else {
                    continue;
                };
                let block_id = block_id_at(
                    chunks
                        .block_arrays(target_chunk)
                        .sections
                        .get(target_section_index),
                    target_index,
                );
                let candidate =
                    light.saturating_sub(self.opacity_by_block_id[usize::from(block_id)].max(1));
                if candidate
                    > get_nibble(
                        &chunks.lighting_arrays(target_chunk)[target_light_index].sky_light,
                        target_index,
                    )
                {
                    set_nibble(
                        &mut chunks.lighting_arrays_mut(target_chunk)[target_light_index].sky_light,
                        target_index,
                        candidate,
                    );
                    let target_local_position = target_y * COLUMN_SIZE + target_z * 16 + target_x;
                    let target_position = target_chunk * CELLS_PER_CHUNK + target_local_position;
                    if !is_queued(&self.queued, target_position) {
                        self.queue.push_back(target_position as u32);
                        set_queued(&mut self.queued, target_position, true);
                    }
                }
            }
        }
        true
    }
}

/// One loaded chunk's block states and writable light arrays for a bounded rebuild.
pub fn rebuild_legacy_skylight(
    blocks: &LegacyChunkBlockArrays,
    lighting: &mut [LegacySectionLightArrays],
    opacity_by_block_id: &[u8; 4096],
) -> Result<(), LegacySkylightError> {
    let mut loaded = [LegacySkylightChunk::new(blocks, lighting)];
    rebuild_legacy_skylight_chunks(&mut loaded, opacity_by_block_id)
}

/// Rebuild SkyLight vertically and across shared edges for at most nine chunks.
///
/// This synchronous convenience function uses the same bounded state machine
/// as the runtime API and runs it to completion. Direct vertical values are
/// rebuilt first, which removes stale propagated values after opaque edits;
/// the propagation phase then restores the exact reachable field. BlockLight
/// is preserved.
pub fn rebuild_legacy_skylight_chunks(
    chunks: &mut [LegacySkylightChunk<'_>],
    opacity_by_block_id: &[u8; 4096],
) -> Result<(), LegacySkylightError> {
    let mut rebuild = LegacySkylightRebuild::new(chunks, opacity_by_block_id)?;
    while !rebuild.is_complete() {
        rebuild.step(chunks, usize::MAX)?;
    }
    Ok(())
}

fn loaded_target_cell(
    x: usize,
    y: usize,
    z: usize,
    chunk: &ValidatedSkylightChunk,
) -> Option<(usize, usize, usize)> {
    if x >= 16 || y >= SECTION_COUNT * 16 || z >= 16 {
        return None;
    }
    let section_y = y / 16;
    let block_index = chunk.block_sections[section_y]?;
    let light_index = chunk.lighting_indices[section_y]?;
    let local_index = (y % 16) * COLUMN_SIZE + z * 16 + x;
    Some((light_index, local_index, block_index))
}

fn locate_neighbor(
    source: ChunkPos,
    x: usize,
    y: usize,
    z: usize,
    loaded: &[ValidatedSkylightChunk],
) -> Option<(usize, usize, usize, usize)> {
    if y >= SECTION_COUNT * 16 {
        return None;
    }
    let (chunk_x, local_x) = if x == usize::MAX {
        (source.x.checked_sub(1)?, 15)
    } else if x >= 16 {
        (source.x.checked_add(1)?, 0)
    } else {
        (source.x, x)
    };
    let (chunk_z, local_z) = if z == usize::MAX {
        (source.z.checked_sub(1)?, 15)
    } else if z >= 16 {
        (source.z.checked_add(1)?, 0)
    } else {
        (source.z, z)
    };
    let position = ChunkPos::new(chunk_x, chunk_z);
    let chunk_index = loaded.iter().position(|chunk| chunk.position == position)?;
    Some((chunk_index, local_x, y, local_z))
}

fn block_id_at(section: Option<&LegacySectionBlockArrays>, index: usize) -> u16 {
    let section = section.expect("validated block section index");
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
    let packed = bytes[index / 2];
    if index & 1 == 0 {
        packed & 0x0f
    } else {
        packed >> 4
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
    let mask = 1 << (position % 8);
    let slot = &mut bits[position / 8];
    if queued {
        *slot |= mask;
    } else {
        *slot &= !mask;
    }
}
