//! Runtime bridge from `ChunkStore` arrays to the verified 1.5.2 block-light pass.

use crate::block_light::LegacyBlockLightSeedBuffer;
use crate::{
    ChunkExportError, LegacyBlockLightChunkAccess, LegacyBlockLightError, LegacyBlockLightPhase,
    LegacyBlockLightProgress, LegacyBlockLightRebuild, LegacyChunkBlockArrays,
    LegacySectionBlockArrays, LegacySectionLightArrays, LegacySkylightChunkAccess,
    LegacySkylightError, LegacySkylightPhase, LegacySkylightRebuild,
};
use alloc::vec::Vec;
use rustcraft_core::chunks::{
    BlockQuery, ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore, LIGHT_NIBBLE_BYTES,
    SECTION_BLOCK_COUNT, SECTIONS_PER_CHUNK,
};
use rustcraft_core::world::BlockPos;

/// Failure while rebuilding light for one ready resident chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResidentBlockLightError {
    Export(ChunkExportError),
    Propagation(LegacyBlockLightError),
    Skylight(LegacySkylightError),
    AllocationFailed,
    InvalidSectionSet,
    RebuildIncomplete,
    SourceChanged,
}

/// Rebuilt packed light arrays associated with one resident chunk handle.
pub struct ResidentChunkBlockLight {
    pub handle: ChunkHandle,
    pub sections: Vec<LegacySectionLightArrays>,
}

impl From<ChunkExportError> for ResidentBlockLightError {
    fn from(error: ChunkExportError) -> Self {
        Self::Export(error)
    }
}

impl From<ChunkError> for ResidentBlockLightError {
    fn from(error: ChunkError) -> Self {
        Self::Export(ChunkExportError::Chunk(error))
    }
}

/// Owned, stable work arrays used by a cooperative resident-light rebuild.
pub struct ResidentBlockLightWorkspace {
    handles: Vec<ChunkHandle>,
    origins: Vec<BlockPos>,
    revisions: Vec<u64>,
    light_revisions: Vec<u64>,
    block_storage: Vec<[bool; SECTIONS_PER_CHUNK]>,
    light_storage: Vec<[bool; SECTIONS_PER_CHUNK]>,
    block_arrays: Vec<LegacyChunkBlockArrays>,
    lighting_arrays: Vec<Vec<LegacySectionLightArrays>>,
}

impl LegacyBlockLightChunkAccess for ResidentBlockLightWorkspace {
    fn chunk_count(&self) -> usize {
        self.handles.len()
    }

    fn block_arrays(&self, chunk_index: usize) -> &LegacyChunkBlockArrays {
        &self.block_arrays[chunk_index]
    }

    fn lighting_arrays(&self, chunk_index: usize) -> &[LegacySectionLightArrays] {
        &self.lighting_arrays[chunk_index]
    }

    fn lighting_arrays_mut(&mut self, chunk_index: usize) -> &mut [LegacySectionLightArrays] {
        &mut self.lighting_arrays[chunk_index]
    }
}

impl LegacySkylightChunkAccess for ResidentBlockLightWorkspace {
    fn chunk_count(&self) -> usize {
        self.handles.len()
    }

    fn block_arrays(&self, chunk_index: usize) -> &LegacyChunkBlockArrays {
        &self.block_arrays[chunk_index]
    }

    fn lighting_arrays(&self, chunk_index: usize) -> &[LegacySectionLightArrays] {
        &self.lighting_arrays[chunk_index]
    }

    fn lighting_arrays_mut(&mut self, chunk_index: usize) -> &mut [LegacySectionLightArrays] {
        &mut self.lighting_arrays[chunk_index]
    }
}

/// Cooperative rebuild that owns its snapshots until the caller commits them.
pub struct ResidentBlockLightRebuild {
    workspace: ResidentBlockLightWorkspace,
    seeds: Option<LegacyBlockLightSeedBuffer>,
    rebuild: Option<LegacyBlockLightRebuild>,
    skylight: Option<LegacySkylightRebuild>,
    skylight_opacity: Option<[u8; 4096]>,
    block_rebuild_complete: bool,
    snapshot_phase: ResidentSnapshotPhase,
    snapshot_chunk: usize,
    snapshot_section_y: usize,
    snapshot_cell: usize,
    light_chunk: usize,
    light_section_y: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResidentSnapshotPhase {
    Blocks,
    Light,
    Complete,
}

impl ResidentBlockLightRebuild {
    pub fn new(
        chunks: &ChunkStore,
        handles: &[ChunkHandle],
    ) -> Result<Self, ResidentBlockLightError> {
        Self::new_inner(chunks, handles, None)
    }

    /// Rebuild BlockLight and then SkyLight from the same revision-checked
    /// resident snapshot under one per-step operation budget.
    pub fn new_with_skylight(
        chunks: &ChunkStore,
        handles: &[ChunkHandle],
        opacity_by_block_id: &[u8; 4096],
    ) -> Result<Self, ResidentBlockLightError> {
        Self::new_inner(chunks, handles, Some(*opacity_by_block_id))
    }

    fn new_inner(
        chunks: &ChunkStore,
        handles: &[ChunkHandle],
        skylight_opacity: Option<[u8; 4096]>,
    ) -> Result<Self, ResidentBlockLightError> {
        let workspace = resident_block_light_workspace(chunks, handles)?;
        let block_section_count = workspace
            .block_arrays
            .iter()
            .map(|chunk| chunk.sections.len())
            .sum();
        let seeds = LegacyBlockLightSeedBuffer::new(handles.len(), block_section_count)
            .map_err(ResidentBlockLightError::Propagation)?;
        let snapshot_phase = if handles.is_empty() {
            ResidentSnapshotPhase::Complete
        } else {
            ResidentSnapshotPhase::Blocks
        };
        Ok(Self {
            workspace,
            seeds: Some(seeds),
            rebuild: None,
            skylight: None,
            skylight_opacity,
            block_rebuild_complete: false,
            snapshot_phase,
            snapshot_chunk: 0,
            snapshot_section_y: 0,
            snapshot_cell: 0,
            light_chunk: 0,
            light_section_y: 0,
        })
    }

    pub const fn is_complete(&self) -> bool {
        if !self.block_rebuild_complete
            && !matches!(self.rebuild.as_ref(), Some(rebuild) if rebuild.is_complete())
        {
            return false;
        }
        if self.skylight_opacity.is_some() {
            return false;
        }
        match self.skylight.as_ref() {
            Some(rebuild) => rebuild.is_complete(),
            None => true,
        }
    }

    pub fn step(
        &mut self,
        chunks: &ChunkStore,
        operation_budget: usize,
    ) -> Result<LegacyBlockLightProgress, ResidentBlockLightError> {
        self.workspace.ensure_source_current(chunks)?;
        let mut processed_operations = 0;
        while processed_operations < operation_budget
            && self.rebuild.is_none()
            && !self.block_rebuild_complete
        {
            match self.snapshot_phase {
                ResidentSnapshotPhase::Blocks => {
                    if self.snapshot_chunk == self.workspace.handles.len() {
                        self.snapshot_phase = ResidentSnapshotPhase::Light;
                        continue;
                    }
                    while self.snapshot_section_y < SECTIONS_PER_CHUNK
                        && !self.workspace.block_storage[self.snapshot_chunk]
                            [self.snapshot_section_y]
                    {
                        self.snapshot_section_y += 1;
                        self.snapshot_cell = 0;
                    }
                    if self.snapshot_section_y == SECTIONS_PER_CHUNK {
                        self.snapshot_section_y = 0;
                        self.snapshot_chunk += 1;
                        continue;
                    }
                    let handle = self.workspace.handles[self.snapshot_chunk];
                    let section_y = self.snapshot_section_y;
                    let index = self.snapshot_cell;
                    let origin = self.workspace.origins[self.snapshot_chunk];
                    let position = BlockPos::new(
                        origin.x + (index % 16) as i32,
                        (section_y * 16 + index / 256) as i32,
                        origin.z + ((index / 16) % 16) as i32,
                    );
                    let query = chunks.resident_block(handle, position).map_err(|error| {
                        ResidentBlockLightError::Export(ChunkExportError::Chunk(error))
                    })?;
                    let BlockQuery::Loaded(state) = query else {
                        return Err(ResidentBlockLightError::Export(
                            ChunkExportError::UnexpectedBlockQuery(query),
                        ));
                    };
                    let raw = state.raw();
                    self.seeds
                        .as_mut()
                        .ok_or(ResidentBlockLightError::InvalidSectionSet)?
                        .validate_and_record(
                            self.snapshot_chunk,
                            section_y as u8,
                            index,
                            raw & 0x0fff,
                        )
                        .map_err(ResidentBlockLightError::Propagation)?;
                    if raw != 0 {
                        let legacy_id = raw & 0x0fff;
                        let section = &mut self.workspace.block_arrays[self.snapshot_chunk]
                            .sections[section_y];
                        section.blocks[index] = legacy_id as u8;
                        set_nibble(&mut section.data, index, (raw >> 12) as u8);
                        let high_id = (legacy_id >> 8) as u8;
                        if high_id != 0 {
                            if section.add.is_none() {
                                section.add = Some(zeroed(LIGHT_NIBBLE_BYTES)?);
                            }
                            set_nibble(section.add.as_mut().unwrap(), index, high_id);
                        }
                    }

                    self.snapshot_cell += 1;
                    if self.snapshot_cell == SECTION_BLOCK_COUNT {
                        self.snapshot_cell = 0;
                        self.snapshot_section_y += 1;
                        if self.snapshot_section_y == SECTIONS_PER_CHUNK {
                            self.snapshot_section_y = 0;
                            self.snapshot_chunk += 1;
                        }
                    }
                    processed_operations += 1;
                }
                ResidentSnapshotPhase::Light => {
                    if self.light_chunk == self.workspace.handles.len() {
                        self.snapshot_phase = ResidentSnapshotPhase::Complete;
                        continue;
                    }
                    while self.light_section_y < SECTIONS_PER_CHUNK
                        && !self.workspace.light_storage[self.light_chunk][self.light_section_y]
                    {
                        self.light_section_y += 1;
                    }
                    if self.light_section_y == SECTIONS_PER_CHUNK {
                        self.light_section_y = 0;
                        self.light_chunk += 1;
                        continue;
                    }
                    let handle = self.workspace.handles[self.light_chunk];
                    let section_y = self.light_section_y;
                    let section = &mut self.workspace.lighting_arrays[self.light_chunk][section_y];
                    chunks
                        .copy_section_lights(
                            handle,
                            section_y as u8,
                            &mut section.block_light,
                            &mut section.sky_light,
                        )
                        .map_err(|error| {
                            ResidentBlockLightError::Export(ChunkExportError::Chunk(error))
                        })?;
                    self.light_section_y += 1;
                    if self.light_section_y == SECTIONS_PER_CHUNK {
                        self.light_section_y = 0;
                        self.light_chunk += 1;
                    }
                    processed_operations += 1;
                }
                ResidentSnapshotPhase::Complete => {
                    let seeds = self
                        .seeds
                        .take()
                        .ok_or(ResidentBlockLightError::InvalidSectionSet)?;
                    self.rebuild = Some(
                        LegacyBlockLightRebuild::new_with_seeds(&self.workspace, seeds)
                            .map_err(ResidentBlockLightError::Propagation)?,
                    );
                }
            }
        }

        if !self.block_rebuild_complete
            && let Some(rebuild) = self.rebuild.as_mut()
        {
            let progress = rebuild
                .step(
                    &mut self.workspace,
                    operation_budget.saturating_sub(processed_operations),
                )
                .map_err(ResidentBlockLightError::Propagation)?;
            processed_operations =
                processed_operations.saturating_add(progress.processed_operations);
            if progress.complete {
                // The two rebuilders use similarly sized bounded queues. Drop
                // BlockLight scratch before reserving SkyLight scratch.
                self.block_rebuild_complete = true;
                self.rebuild = None;
            } else {
                return Ok(LegacyBlockLightProgress {
                    phase: progress.phase,
                    processed_operations,
                    complete: false,
                });
            }
        }

        if self.block_rebuild_complete {
            if self.skylight.is_none()
                && let Some(opacity_by_block_id) = self.skylight_opacity.take()
            {
                self.skylight = Some(
                    LegacySkylightRebuild::new(&self.workspace, &opacity_by_block_id)
                        .map_err(ResidentBlockLightError::Skylight)?,
                );
            }
            if let Some(rebuild) = self.skylight.as_mut() {
                let progress = rebuild
                    .step(
                        &mut self.workspace,
                        operation_budget.saturating_sub(processed_operations),
                    )
                    .map_err(ResidentBlockLightError::Skylight)?;
                processed_operations =
                    processed_operations.saturating_add(progress.processed_operations);
                let phase = match progress.phase {
                    LegacySkylightPhase::RebuildColumns => LegacyBlockLightPhase::RebuildSkyColumns,
                    LegacySkylightPhase::Seed => LegacyBlockLightPhase::SeedSkyLight,
                    LegacySkylightPhase::Propagate => LegacyBlockLightPhase::PropagateSkyLight,
                    LegacySkylightPhase::Complete => LegacyBlockLightPhase::Complete,
                };
                if progress.complete {
                    self.skylight = None;
                }
                return Ok(LegacyBlockLightProgress {
                    phase,
                    processed_operations,
                    complete: progress.complete && self.skylight_opacity.is_none(),
                });
            }
            return Ok(LegacyBlockLightProgress {
                phase: LegacyBlockLightPhase::Complete,
                processed_operations,
                complete: true,
            });
        }

        Ok(LegacyBlockLightProgress {
            phase: match self.snapshot_phase {
                ResidentSnapshotPhase::Blocks => LegacyBlockLightPhase::SnapshotBlocks,
                ResidentSnapshotPhase::Light => LegacyBlockLightPhase::SnapshotLight,
                ResidentSnapshotPhase::Complete => LegacyBlockLightPhase::ClearLight,
            },
            processed_operations,
            complete: false,
        })
    }

    /// Approximate owned heap capacity for the PSP runtime quota tracker.
    pub fn memory_bytes(&self) -> usize {
        self.workspace
            .memory_bytes()
            .saturating_add(
                self.rebuild
                    .as_ref()
                    .map_or(0, LegacyBlockLightRebuild::memory_bytes),
            )
            .saturating_add(self.seeds.as_ref().map_or(0, |seeds| seeds.memory_bytes()))
            .saturating_add(
                self.skylight
                    .as_ref()
                    .map_or(0, LegacySkylightRebuild::memory_bytes),
            )
            .saturating_add(self.skylight_opacity.as_ref().map_or(0, |_| 4096))
    }

    pub fn finish(self) -> Result<Vec<ResidentChunkBlockLight>, ResidentBlockLightError> {
        if !self.is_complete() {
            return Err(ResidentBlockLightError::RebuildIncomplete);
        }
        let ResidentBlockLightWorkspace {
            handles,
            origins: _,
            revisions: _,
            light_revisions: _,
            block_storage: _,
            light_storage: _,
            block_arrays: _,
            mut lighting_arrays,
        } = self.workspace;
        let mut rebuilt = Vec::new();
        rebuilt
            .try_reserve_exact(handles.len())
            .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
        for (index, handle) in handles.into_iter().enumerate() {
            rebuilt.push(ResidentChunkBlockLight {
                handle,
                sections: core::mem::take(&mut lighting_arrays[index]),
            });
        }
        Ok(rebuilt)
    }
}

impl ResidentBlockLightWorkspace {
    fn memory_bytes(&self) -> usize {
        let blocks = self
            .block_arrays
            .capacity()
            .saturating_mul(core::mem::size_of::<LegacyChunkBlockArrays>())
            .saturating_add(self.block_arrays.iter().fold(0_usize, |total, chunk| {
                total
                    .saturating_add(
                        chunk
                            .sections
                            .capacity()
                            .saturating_mul(core::mem::size_of::<LegacySectionBlockArrays>()),
                    )
                    .saturating_add(chunk.sections.iter().fold(
                        0_usize,
                        |section_total, section| {
                            section_total
                                .saturating_add(section.blocks.capacity())
                                .saturating_add(section.data.capacity())
                                .saturating_add(section.add.as_ref().map_or(0, Vec::capacity))
                        },
                    ))
            }));
        let lighting =
            self.lighting_arrays
                .capacity()
                .saturating_mul(core::mem::size_of::<Vec<LegacySectionLightArrays>>())
                .saturating_add(
                    self.lighting_arrays
                        .iter()
                        .fold(0_usize, |total, sections| {
                            total
                                .saturating_add(sections.capacity().saturating_mul(
                                    core::mem::size_of::<LegacySectionLightArrays>(),
                                ))
                                .saturating_add(sections.iter().fold(
                                    0_usize,
                                    |section_total, section| {
                                        section_total
                                            .saturating_add(section.block_light.capacity())
                                            .saturating_add(section.sky_light.capacity())
                                    },
                                ))
                        }),
                );
        self.handles
            .capacity()
            .saturating_mul(core::mem::size_of::<ChunkHandle>())
            .saturating_add(
                self.origins
                    .capacity()
                    .saturating_mul(core::mem::size_of::<BlockPos>()),
            )
            .saturating_add(
                self.revisions
                    .capacity()
                    .saturating_mul(core::mem::size_of::<u64>()),
            )
            .saturating_add(
                self.light_revisions
                    .capacity()
                    .saturating_mul(core::mem::size_of::<u64>()),
            )
            .saturating_add(
                self.block_storage
                    .capacity()
                    .saturating_mul(core::mem::size_of::<[bool; SECTIONS_PER_CHUNK]>()),
            )
            .saturating_add(
                self.light_storage
                    .capacity()
                    .saturating_mul(core::mem::size_of::<[bool; SECTIONS_PER_CHUNK]>()),
            )
            .saturating_add(blocks)
            .saturating_add(lighting)
    }

    fn ensure_source_current(&self, chunks: &ChunkStore) -> Result<(), ResidentBlockLightError> {
        for index in 0..self.handles.len() {
            let handle = self.handles[index];
            if chunks.lifecycle(handle) != Ok(ChunkLifecycle::Ready)
                || chunks.position(handle) != Ok(self.block_arrays[index].position)
                || chunks.revision(handle) != Ok(self.revisions[index])
                || chunks.light_revision(handle) != Ok(self.light_revisions[index])
            {
                return Err(ResidentBlockLightError::SourceChanged);
            }
        }
        Ok(())
    }
}

/// Rebuilds BlockLight for a ready resident chunk without mutating its store.
///
/// The helper materializes all 16 legacy sections, including all-air sections,
/// so light can propagate vertically through sections with no stored blocks.
/// Existing SkyLight arrays are copied into the work data and remain unchanged.
/// Callers commit the returned arrays to `ChunkStore` only after this function
/// succeeds, then clear the corresponding dirty-light mask.
pub fn rebuild_resident_chunk_block_light(
    chunks: &ChunkStore,
    handle: ChunkHandle,
) -> Result<Vec<LegacySectionLightArrays>, ResidentBlockLightError> {
    let mut rebuilt = rebuild_resident_chunks_block_light(chunks, &[handle])?;
    rebuilt
        .pop()
        .map(|chunk| chunk.sections)
        .ok_or(ResidentBlockLightError::InvalidSectionSet)
}

/// Rebuilds BlockLight across up to a 3×3 window of ready resident chunks.
///
/// The caller supplies the complete loaded neighborhood it wants lighting to
/// cross. Missing/unready chunks are treated as boundaries. All results are
/// returned together and no `ChunkStore` light state is changed here.
pub fn rebuild_resident_chunks_block_light(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
) -> Result<Vec<ResidentChunkBlockLight>, ResidentBlockLightError> {
    let mut rebuild = ResidentBlockLightRebuild::new(chunks, handles)?;
    while !rebuild.is_complete() {
        rebuild.step(chunks, usize::MAX)?;
    }
    rebuild.finish()
}

fn resident_block_light_workspace(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
) -> Result<ResidentBlockLightWorkspace, ResidentBlockLightError> {
    if handles.len() > 9 {
        return Err(ResidentBlockLightError::Propagation(
            LegacyBlockLightError::TooManyChunks,
        ));
    }

    let mut saved_handles = Vec::new();
    saved_handles
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    saved_handles.extend_from_slice(handles);
    let mut origins = Vec::new();
    origins
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut revisions = Vec::new();
    revisions
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut light_revisions = Vec::new();
    light_revisions
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut block_storage = Vec::<[bool; SECTIONS_PER_CHUNK]>::new();
    block_storage
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut light_storage = Vec::<[bool; SECTIONS_PER_CHUNK]>::new();
    light_storage
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut block_arrays = Vec::<LegacyChunkBlockArrays>::new();
    block_arrays
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    let mut lighting_arrays = Vec::<Vec<LegacySectionLightArrays>>::new();
    lighting_arrays
        .try_reserve_exact(handles.len())
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;

    for &handle in handles {
        if chunks.lifecycle(handle)? != ChunkLifecycle::Ready {
            return Err(ResidentBlockLightError::Export(
                ChunkExportError::ChunkNotReady,
            ));
        }
        let position = chunks.position(handle)?;
        let origin = position.block_origin().map_err(|_| {
            ResidentBlockLightError::Export(ChunkExportError::Chunk(
                ChunkError::ChunkCoordinateOutOfRange,
            ))
        })?;
        origins.push(origin);
        revisions.push(chunks.revision(handle)?);
        light_revisions.push(chunks.light_revision(handle)?);

        let mut block_sections_present = [false; SECTIONS_PER_CHUNK];
        let mut light_sections_present = [false; SECTIONS_PER_CHUNK];
        for section_y in 0..SECTIONS_PER_CHUNK {
            block_sections_present[section_y] = chunks
                .section_storage_kind(handle, section_y as u8)?
                .is_some();
            light_sections_present[section_y] =
                chunks.section_has_light_storage(handle, section_y as u8)?;
        }
        block_storage.push(block_sections_present);
        light_storage.push(light_sections_present);

        let mut sections = Vec::new();
        sections
            .try_reserve_exact(SECTIONS_PER_CHUNK)
            .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
        let mut lighting = Vec::new();
        lighting
            .try_reserve_exact(SECTIONS_PER_CHUNK)
            .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
        for section_y in 0..SECTIONS_PER_CHUNK {
            sections.push(LegacySectionBlockArrays {
                y: section_y as u8,
                blocks: zeroed(SECTION_BLOCK_COUNT)?,
                data: zeroed(LIGHT_NIBBLE_BYTES)?,
                add: None,
            });
            lighting.push(LegacySectionLightArrays {
                y: section_y as u8,
                block_light: zeroed(LIGHT_NIBBLE_BYTES)?,
                sky_light: zeroed(LIGHT_NIBBLE_BYTES)?,
            });
        }
        block_arrays.push(LegacyChunkBlockArrays { position, sections });
        lighting_arrays.push(lighting);
    }
    Ok(ResidentBlockLightWorkspace {
        handles: saved_handles,
        origins,
        revisions,
        light_revisions,
        block_storage,
        light_storage,
        block_arrays,
        lighting_arrays,
    })
}

fn zeroed(length: usize) -> Result<Vec<u8>, ResidentBlockLightError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| ResidentBlockLightError::AllocationFailed)?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn set_nibble(bytes: &mut [u8], index: usize, value: u8) {
    let slot = &mut bytes[index / 2];
    if index & 1 == 0 {
        *slot = (*slot & 0xf0) | (value & 0x0f);
    } else {
        *slot = (*slot & 0x0f) | ((value & 0x0f) << 4);
    }
}
