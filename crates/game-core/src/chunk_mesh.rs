//! Bounded section meshes for verified opaque blocks and 1.5.2 cutout plants.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::chunks::{
    BlockQuery, CHUNK_HEIGHT, ChunkError, ChunkHandle, ChunkLifecycle, ChunkLightToken,
    ChunkMeshBoundaryToken, ChunkStore, ResidentSectionBlockReader,
};
use crate::mesh::{DrawMeshCommand, MeshVertex, MeshView};
use crate::streaming::ChunkWindow;
use crate::texture_atlas::{BlockTextureFace, TextureTile};
use crate::world::{BlockPos, ChunkPos};

/// Safe upper bound for 24 exposed half-cell faces per block in a 2×2×2 shape.
pub const MAX_SECTION_MESH_VERTICES: usize = 16 * 16 * 16 * 24 * 6;

/// Conservative radius for block edits that can change neighboring mesh shape.
/// The extra cells cover stair-corner queries as well as face visibility.
pub const MESH_EDIT_DEPENDENCY_RADIUS: i64 = 2;

/// Expands changed light sections to the mesh sections that can sample them.
///
/// Face-light and ambient-occlusion samples reach one block across a vertical
/// section boundary, so a changed section can affect itself and its immediate
/// vertical neighbors.
pub const fn mesh_sections_affected_by_light_changes(changed_sections: u16) -> u16 {
    changed_sections | (changed_sections << 1) | (changed_sections >> 1)
}

/// Returns whether an edited block can affect this chunk section's mesh.
///
/// Meshes may query blocks across chunk and section boundaries for face
/// visibility and multi-block shapes, so the test expands each section by a
/// small dependency radius. `i64` arithmetic keeps edge world coordinates
/// from overflowing during the bounds check.
pub fn section_may_depend_on_block_edit(edited: BlockPos, chunk: ChunkPos, section_y: u8) -> bool {
    if section_y >= 16 {
        return false;
    }

    let min_x = i64::from(chunk.x) * 16 - MESH_EDIT_DEPENDENCY_RADIUS;
    let max_x = i64::from(chunk.x) * 16 + 15 + MESH_EDIT_DEPENDENCY_RADIUS;
    let min_y = i64::from(section_y) * 16 - MESH_EDIT_DEPENDENCY_RADIUS;
    let max_y = i64::from(section_y) * 16 + 15 + MESH_EDIT_DEPENDENCY_RADIUS;
    let min_z = i64::from(chunk.z) * 16 - MESH_EDIT_DEPENDENCY_RADIUS;
    let max_z = i64::from(chunk.z) * 16 + 15 + MESH_EDIT_DEPENDENCY_RADIUS;

    (min_x..=max_x).contains(&i64::from(edited.x))
        && (min_y..=max_y).contains(&i64::from(edited.y))
        && (min_z..=max_z).contains(&i64::from(edited.z))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkMeshError {
    ChunkNotReady,
    Chunk(ChunkError),
    UnsupportedBlockState(BlockState),
    UnsupportedBlockTexture(BlockState),
    VertexBudgetTooLarge,
    VertexBudgetExceeded,
    AllocationFailed,
    ArithmeticOverflow,
    StorageError,
    InvalidLayerRange,
    SourceChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkMeshYRange {
    start: u8,
    end: u8,
}

impl ChunkMeshYRange {
    pub const fn new(start: u8, end: u8) -> Self {
        Self { start, end }
    }

    pub const fn start(self) -> u8 {
        self.start
    }

    pub const fn end(self) -> u8 {
        self.end
    }
}

/// Sampled work and elapsed time for the expensive stages of a section build.
/// Enabled only by the `mesh-profile` feature used by diagnostic builds.
#[cfg(feature = "mesh-profile")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MeshBuildProfile {
    pub timer_call_overhead_us: Option<u64>,
    pub block_lookup_calls: u64,
    pub block_lookup_samples: u64,
    pub block_lookup_sampled_us: u64,
    pub block_lookup_raw_sampled_us: u64,
    pub shape_classification_calls: u64,
    pub shape_classification_samples: u64,
    pub shape_classification_sampled_us: u64,
    pub shape_classification_raw_sampled_us: u64,
    pub ao_sample_calls: u64,
    pub ao_sample_samples: u64,
    pub ao_sampled_us: u64,
    pub ao_raw_sampled_us: u64,
    pub vertex_emission_calls: u64,
    pub vertex_emission_samples: u64,
    pub vertex_emission_sampled_us: u64,
    pub vertex_emission_raw_sampled_us: u64,
    pub emitted_vertices: u64,
}

#[cfg(feature = "mesh-profile")]
impl MeshBuildProfile {
    /// Merges the sampled totals from another bounded mesh slice.
    pub fn merge(&mut self, other: Self) {
        if self.timer_call_overhead_us.is_none() {
            self.timer_call_overhead_us = other.timer_call_overhead_us;
        }
        self.block_lookup_calls = self
            .block_lookup_calls
            .saturating_add(other.block_lookup_calls);
        self.block_lookup_samples = self
            .block_lookup_samples
            .saturating_add(other.block_lookup_samples);
        self.block_lookup_sampled_us = self
            .block_lookup_sampled_us
            .saturating_add(other.block_lookup_sampled_us);
        self.block_lookup_raw_sampled_us = self
            .block_lookup_raw_sampled_us
            .saturating_add(other.block_lookup_raw_sampled_us);
        self.shape_classification_calls = self
            .shape_classification_calls
            .saturating_add(other.shape_classification_calls);
        self.shape_classification_samples = self
            .shape_classification_samples
            .saturating_add(other.shape_classification_samples);
        self.shape_classification_sampled_us = self
            .shape_classification_sampled_us
            .saturating_add(other.shape_classification_sampled_us);
        self.shape_classification_raw_sampled_us = self
            .shape_classification_raw_sampled_us
            .saturating_add(other.shape_classification_raw_sampled_us);
        self.ao_sample_calls = self.ao_sample_calls.saturating_add(other.ao_sample_calls);
        self.ao_sample_samples = self
            .ao_sample_samples
            .saturating_add(other.ao_sample_samples);
        self.ao_sampled_us = self.ao_sampled_us.saturating_add(other.ao_sampled_us);
        self.ao_raw_sampled_us = self
            .ao_raw_sampled_us
            .saturating_add(other.ao_raw_sampled_us);
        self.vertex_emission_calls = self
            .vertex_emission_calls
            .saturating_add(other.vertex_emission_calls);
        self.vertex_emission_samples = self
            .vertex_emission_samples
            .saturating_add(other.vertex_emission_samples);
        self.vertex_emission_sampled_us = self
            .vertex_emission_sampled_us
            .saturating_add(other.vertex_emission_sampled_us);
        self.vertex_emission_raw_sampled_us = self
            .vertex_emission_raw_sampled_us
            .saturating_add(other.vertex_emission_raw_sampled_us);
        self.emitted_vertices = self.emitted_vertices.saturating_add(other.emitted_vertices);
    }

    pub fn sampled_stage_totals(&self) -> [(u64, u64, u64); 4] {
        [
            (
                self.block_lookup_calls,
                self.block_lookup_samples,
                self.block_lookup_sampled_us,
            ),
            (
                self.shape_classification_calls,
                self.shape_classification_samples,
                self.shape_classification_sampled_us,
            ),
            (
                self.ao_sample_calls,
                self.ao_sample_samples,
                self.ao_sampled_us,
            ),
            (
                self.vertex_emission_calls,
                self.vertex_emission_samples,
                self.vertex_emission_sampled_us,
            ),
        ]
    }
}

#[cfg(feature = "mesh-profile")]
const MESH_PROFILE_SAMPLE_INTERVAL: u64 = 32;

#[cfg(feature = "mesh-profile")]
#[derive(Clone, Copy)]
enum MeshProfileStage {
    BlockLookup,
    ShapeClassification,
    AmbientOcclusion,
    VertexEmission,
}

#[cfg(feature = "mesh-profile")]
struct MeshBuildProfileContext<'a> {
    clock: &'a mut dyn FnMut() -> u64,
    profile: &'a mut MeshBuildProfile,
}

/// Bundles the bounded slice coordinates for diagnostic mesh profiling.
#[cfg(feature = "mesh-profile")]
#[derive(Clone, Copy)]
pub struct MeshBuildProfileScope {
    pub local_y_range: ChunkMeshYRange,
    pub visible_window: (ChunkWindow, ChunkPos),
}

/// Timer and destination counters for a diagnostic mesh build.
#[cfg(feature = "mesh-profile")]
pub struct MeshBuildProfiler<'a> {
    context: MeshBuildProfileContext<'a>,
}

#[cfg(feature = "mesh-profile")]
impl MeshBuildProfileContext<'_> {
    fn begin(&mut self, stage: MeshProfileStage) -> Option<(MeshProfileStage, u64)> {
        let calls = match stage {
            MeshProfileStage::BlockLookup => &mut self.profile.block_lookup_calls,
            MeshProfileStage::ShapeClassification => &mut self.profile.shape_classification_calls,
            MeshProfileStage::AmbientOcclusion => &mut self.profile.ao_sample_calls,
            MeshProfileStage::VertexEmission => &mut self.profile.vertex_emission_calls,
        };
        *calls = calls.saturating_add(1);
        let should_sample = *calls % MESH_PROFILE_SAMPLE_INTERVAL == 0;
        should_sample.then(|| (stage, (self.clock)()))
    }

    fn finish(&mut self, sample: Option<(MeshProfileStage, u64)>) {
        let Some((stage, started)) = sample else {
            return;
        };
        let raw_elapsed = (self.clock)().saturating_sub(started);
        let timer_pair_overhead = self
            .profile
            .timer_call_overhead_us
            .unwrap_or(0)
            .saturating_mul(2);
        let adjusted_elapsed = raw_elapsed.saturating_sub(timer_pair_overhead);
        let (samples, total, raw_total) = match stage {
            MeshProfileStage::BlockLookup => (
                &mut self.profile.block_lookup_samples,
                &mut self.profile.block_lookup_sampled_us,
                &mut self.profile.block_lookup_raw_sampled_us,
            ),
            MeshProfileStage::ShapeClassification => (
                &mut self.profile.shape_classification_samples,
                &mut self.profile.shape_classification_sampled_us,
                &mut self.profile.shape_classification_raw_sampled_us,
            ),
            MeshProfileStage::AmbientOcclusion => (
                &mut self.profile.ao_sample_samples,
                &mut self.profile.ao_sampled_us,
                &mut self.profile.ao_raw_sampled_us,
            ),
            MeshProfileStage::VertexEmission => (
                &mut self.profile.vertex_emission_samples,
                &mut self.profile.vertex_emission_sampled_us,
                &mut self.profile.vertex_emission_raw_sampled_us,
            ),
        };
        *samples = samples.saturating_add(1);
        *total = total.saturating_add(adjusted_elapsed);
        *raw_total = raw_total.saturating_add(raw_elapsed);
    }
}

#[cfg(feature = "mesh-profile")]
impl<'a> MeshBuildProfiler<'a> {
    pub fn new(clock: &'a mut dyn FnMut() -> u64, profile: &'a mut MeshBuildProfile) -> Self {
        if profile.timer_call_overhead_us.is_none() {
            const CALIBRATION_CALLS: u64 = 128;
            let started = clock();
            let mut sink = 0_u64;
            for _ in 0..CALIBRATION_CALLS {
                sink = sink.wrapping_add(clock());
            }
            let finished = clock();
            core::hint::black_box(sink);
            profile.timer_call_overhead_us =
                Some(finished.saturating_sub(started) / (CALIBRATION_CALLS + 1));
        }
        Self {
            context: MeshBuildProfileContext { clock, profile },
        }
    }
}

#[derive(Clone, Copy)]
struct ChunkMeshBuildScope<'a> {
    visible_window: Option<(ChunkWindow, ChunkPos)>,
    local_y_range: ChunkMeshYRange,
    lightmap: Option<&'a [u32; 256]>,
    #[cfg(test)]
    eager_block_light_sampling: bool,
    #[cfg(test)]
    disable_center_section_reader: bool,
}

impl From<ChunkError> for ChunkMeshError {
    fn from(error: ChunkError) -> Self {
        Self::Chunk(error)
    }
}

/// One bounded section mesh across render passes and its source block revision.
#[derive(Debug, PartialEq)]
pub struct ChunkMesh {
    handle: ChunkHandle,
    section_y: u8,
    local_y_start: u8,
    local_y_end: u8,
    origin: BlockPos,
    vertices: Vec<MeshVertex>,
    cutout_vertices: Vec<MeshVertex>,
    translucent_vertices: Vec<MeshVertex>,
    source_revision: u64,
    source_light_revision: u64,
    lightmap_fingerprint: u64,
    uses_lightmap: bool,
    neighbor_tokens: [(ChunkPos, Option<ChunkMeshBoundaryToken>); 8],
    light_neighbor_tokens: [(ChunkPos, Option<ChunkLightToken>); 8],
    visible_neighbors: [bool; 8],
    #[cfg(test)]
    base_block_light_samples: usize,
}

impl ChunkMesh {
    pub fn build(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: None,
                local_y_range: ChunkMeshYRange::new(0, 16),
                lightmap: None,
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
        )
    }

    /// Builds a full section mesh using packed ChunkStore light coordinates.
    pub fn build_with_lightmap(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        lightmap: &[u32; 256],
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: None,
                local_y_range: ChunkMeshYRange::new(0, 16),
                lightmap: Some(lightmap),
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
        )
    }

    /// Builds a section mesh as it will be drawn in `window` after transition.
    /// Resident guard chunks outside that window must not occlude its boundary
    /// faces or affect stair-corner shape queries.
    pub fn build_in_window(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        window: ChunkWindow,
        center: ChunkPos,
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: Some((window, center)),
                local_y_range: ChunkMeshYRange::new(0, 16),
                lightmap: None,
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
        )
    }

    /// Builds a section mesh in a visible window using packed ChunkStore light.
    pub fn build_in_window_with_lightmap(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        window: ChunkWindow,
        center: ChunkPos,
        lightmap: &[u32; 256],
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: Some((window, center)),
                local_y_range: ChunkMeshYRange::new(0, 16),
                lightmap: Some(lightmap),
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
        )
    }

    /// Builds only a consecutive range of local Y layers in one section.
    /// Adjacent ranges can be concatenated with [`Self::append_slice`] while
    /// validating that the source chunk and visible neighbors stayed unchanged.
    pub fn build_in_window_y_range(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        local_y_range: ChunkMeshYRange,
        window: ChunkWindow,
        center: ChunkPos,
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: Some((window, center)),
                local_y_range,
                lightmap: None,
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
        )
    }

    /// Builds a bounded Y slice using packed ChunkStore light coordinates.
    pub fn build_in_window_y_range_with_lightmap(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        local_y_range: ChunkMeshYRange,
        visible_window: (ChunkWindow, ChunkPos),
        lightmap: &[u32; 256],
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: Some(visible_window),
                local_y_range,
                lightmap: Some(lightmap),
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
        )
    }

    /// Profiled variant of the bounded builder for diagnostic EBOOTs.
    #[cfg(feature = "mesh-profile")]
    pub fn build_in_window_y_range_with_lightmap_profiled(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        scope: MeshBuildProfileScope,
        lightmap: &[u32; 256],
        profiler: &mut MeshBuildProfiler<'_>,
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner_with_profile(
            chunks,
            handle,
            section_y,
            vertex_budget,
            ChunkMeshBuildScope {
                visible_window: Some(scope.visible_window),
                local_y_range: scope.local_y_range,
                lightmap: Some(lightmap),
                #[cfg(test)]
                eager_block_light_sampling: false,
                #[cfg(test)]
                disable_center_section_reader: false,
            },
            Some(&mut profiler.context),
        )
    }

    /// Appends the next consecutive Y slice to this partial mesh.
    pub fn append_slice(&mut self, part: Self, vertex_budget: usize) -> Result<(), ChunkMeshError> {
        if vertex_budget > MAX_SECTION_MESH_VERTICES {
            return Err(ChunkMeshError::VertexBudgetTooLarge);
        }
        if self.local_y_end != part.local_y_start {
            return Err(ChunkMeshError::InvalidLayerRange);
        }
        if self.handle != part.handle
            || self.section_y != part.section_y
            || self.origin != part.origin
            || self.source_revision != part.source_revision
            || self.source_light_revision != part.source_light_revision
            || self.lightmap_fingerprint != part.lightmap_fingerprint
            || self.uses_lightmap != part.uses_lightmap
            || self.neighbor_tokens != part.neighbor_tokens
            || self.light_neighbor_tokens != part.light_neighbor_tokens
            || self.visible_neighbors != part.visible_neighbors
        {
            return Err(ChunkMeshError::SourceChanged);
        }

        let current_vertices = self
            .vertices
            .len()
            .checked_add(self.cutout_vertices.len())
            .and_then(|count| count.checked_add(self.translucent_vertices.len()))
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        let part_vertices = part
            .vertices
            .len()
            .checked_add(part.cutout_vertices.len())
            .and_then(|count| count.checked_add(part.translucent_vertices.len()))
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        if current_vertices
            .checked_add(part_vertices)
            .ok_or(ChunkMeshError::ArithmeticOverflow)?
            > vertex_budget
        {
            return Err(ChunkMeshError::VertexBudgetExceeded);
        }

        self.vertices
            .try_reserve(part.vertices.len())
            .map_err(|_| ChunkMeshError::AllocationFailed)?;
        self.cutout_vertices
            .try_reserve(part.cutout_vertices.len())
            .map_err(|_| ChunkMeshError::AllocationFailed)?;
        self.translucent_vertices
            .try_reserve(part.translucent_vertices.len())
            .map_err(|_| ChunkMeshError::AllocationFailed)?;

        self.vertices.extend_from_slice(&part.vertices);
        self.cutout_vertices
            .extend_from_slice(&part.cutout_vertices);
        self.translucent_vertices
            .extend_from_slice(&part.translucent_vertices);
        self.local_y_end = part.local_y_end;
        #[cfg(test)]
        {
            self.base_block_light_samples = self
                .base_block_light_samples
                .saturating_add(part.base_block_light_samples);
        }
        Ok(())
    }

    pub const fn is_complete(&self) -> bool {
        self.local_y_start == 0 && self.local_y_end == 16
    }

    pub const fn next_local_y(&self) -> u8 {
        self.local_y_end
    }

    /// Heap bytes reserved by the three render-pass vertex vectors.
    pub fn memory_bytes(&self) -> usize {
        self.vertices
            .capacity()
            .saturating_add(self.cutout_vertices.capacity())
            .saturating_add(self.translucent_vertices.capacity())
            .saturating_mul(core::mem::size_of::<MeshVertex>())
    }

    fn build_inner(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        scope: ChunkMeshBuildScope<'_>,
    ) -> Result<Self, ChunkMeshError> {
        Self::build_inner_with_profile(
            chunks,
            handle,
            section_y,
            vertex_budget,
            scope,
            #[cfg(feature = "mesh-profile")]
            None,
        )
    }

    fn build_inner_with_profile(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
        scope: ChunkMeshBuildScope<'_>,
        #[cfg(feature = "mesh-profile")] mut profile: Option<&mut MeshBuildProfileContext<'_>>,
    ) -> Result<Self, ChunkMeshError> {
        let ChunkMeshBuildScope {
            visible_window,
            local_y_range,
            lightmap,
            #[cfg(test)]
            eager_block_light_sampling,
            #[cfg(test)]
            disable_center_section_reader,
        } = scope;
        let local_y_start = local_y_range.start;
        let local_y_end = local_y_range.end;
        if usize::from(section_y) >= 16 {
            return Err(ChunkMeshError::Chunk(ChunkError::InvalidSectionY));
        }
        if vertex_budget > MAX_SECTION_MESH_VERTICES {
            return Err(ChunkMeshError::VertexBudgetTooLarge);
        }
        if local_y_start >= local_y_end || local_y_end > 16 {
            return Err(ChunkMeshError::InvalidLayerRange);
        }
        if chunks.lifecycle(handle)? != ChunkLifecycle::Ready {
            return Err(ChunkMeshError::ChunkNotReady);
        }

        let chunk_position = chunks.position(handle)?;
        if visible_window.is_some_and(|(window, center)| !window.contains(center, chunk_position)) {
            return Err(ChunkMeshError::ChunkNotReady);
        }
        let chunk_origin = chunk_position
            .block_origin()
            .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
        let origin = BlockPos::new(chunk_origin.x, i32::from(section_y) * 16, chunk_origin.z);
        let mesh_world = MeshWorld::new(chunks, chunk_position, visible_window);
        #[cfg(test)]
        let mesh_world = if disable_center_section_reader {
            mesh_world
        } else {
            mesh_world.with_center_section_reader(handle, section_y)?
        };
        #[cfg(not(test))]
        let mesh_world = mesh_world.with_center_section_reader(handle, section_y)?;
        let lightmap_fingerprint = fingerprint_lightmap(lightmap);
        let neighbor_offsets = [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (-1, 1),
            (1, -1),
            (1, 1),
        ];
        let mut neighbor_tokens = [(ChunkPos::new(0, 0), None); 8];
        let mut visible_neighbors = [true; 8];
        for (index, (dx, dz)) in neighbor_offsets.into_iter().enumerate() {
            let position = ChunkPos::new(
                chunk_position
                    .x
                    .checked_add(dx)
                    .ok_or(ChunkMeshError::ArithmeticOverflow)?,
                chunk_position
                    .z
                    .checked_add(dz)
                    .ok_or(ChunkMeshError::ArithmeticOverflow)?,
            );
            let visible =
                visible_window.is_none_or(|(window, center)| window.contains(center, position));
            visible_neighbors[index] = visible;
            neighbor_tokens[index] = (
                position,
                visible
                    .then(|| chunks.mesh_boundary_token(position, -dx, -dz, section_y))
                    .flatten(),
            );
        }
        let mut light_neighbor_tokens = [(ChunkPos::new(0, 0), None); 8];
        if lightmap.is_some() {
            for (index, (dx, dz)) in neighbor_offsets.into_iter().enumerate() {
                let position = ChunkPos::new(
                    chunk_position
                        .x
                        .checked_add(dx)
                        .ok_or(ChunkMeshError::ArithmeticOverflow)?,
                    chunk_position
                        .z
                        .checked_add(dz)
                        .ok_or(ChunkMeshError::ArithmeticOverflow)?,
                );
                light_neighbor_tokens[index] = (position, chunks.light_mesh_token(position));
            }
        }
        let mut vertices = Vec::new();
        let reserve_vertices = if local_y_start == 0 && local_y_end == 16 {
            vertex_budget
        } else {
            vertex_budget.min(2048)
        };
        vertices
            .try_reserve_exact(reserve_vertices)
            .map_err(|_| ChunkMeshError::AllocationFailed)?;
        let mut cutout_vertices = Vec::new();
        cutout_vertices
            .try_reserve_exact(vertex_budget.min(24))
            .map_err(|_| ChunkMeshError::AllocationFailed)?;
        let mut translucent_vertices = Vec::new();
        translucent_vertices
            .try_reserve_exact(vertex_budget.min(36))
            .map_err(|_| ChunkMeshError::AllocationFailed)?;
        #[cfg(test)]
        let mut base_block_light_samples = 0_usize;
        macro_rules! sample_base_block_light {
            ($cache:expr, $position:expr) => {{
                sample_base_block_lightmap(
                    &mesh_world,
                    $position,
                    lightmap,
                    $cache,
                    #[cfg(test)]
                    &mut base_block_light_samples,
                )?
            }};
        }
        macro_rules! profile_block_query {
            ($position:expr) => {{
                #[cfg(feature = "mesh-profile")]
                {
                    profile_block_query(&mut profile, &mesh_world, $position)
                }
                #[cfg(not(feature = "mesh-profile"))]
                {
                    mesh_world.block($position)
                }
            }};
        }
        macro_rules! profile_shape_query {
            ($position:expr, $state:expr) => {{
                #[cfg(feature = "mesh-profile")]
                {
                    profile_shape_query(&mut profile, &mesh_world, $position, $state)
                }
                #[cfg(not(feature = "mesh-profile"))]
                {
                    shape_for_mesh_world(&mesh_world, $position, $state)
                }
            }};
        }
        macro_rules! profile_ao_sample {
            ($block:expr, $face:expr, $plane:expr, $cache:expr) => {{
                #[cfg(feature = "mesh-profile")]
                let sample = profile
                    .as_deref_mut()
                    .and_then(|profile| profile.begin(MeshProfileStage::AmbientOcclusion));
                let result = sample_ambient_occlusion_face(
                    &mesh_world,
                    $block,
                    $face,
                    $plane,
                    lightmap.is_some(),
                    $cache,
                );
                #[cfg(feature = "mesh-profile")]
                if let Some(profile) = profile.as_deref_mut() {
                    profile.finish(sample);
                }
                result?
            }};
        }
        macro_rules! profile_vertex_emission {
            ($vertices:expr, $budget:expr, $context:expr, $face:expr, $plane:expr, $visible:expr, $lighting:expr $(,)?) => {{
                #[cfg(feature = "mesh-profile")]
                let sample = profile
                    .as_deref_mut()
                    .and_then(|profile| profile.begin(MeshProfileStage::VertexEmission));
                #[cfg(feature = "mesh-profile")]
                let previous_len = $vertices.len();
                let result = append_visible_rectangles(
                    $vertices, $budget, $context, $face, $plane, $visible, $lighting,
                );
                #[cfg(feature = "mesh-profile")]
                if let Some(profile) = profile.as_deref_mut() {
                    profile.profile.emitted_vertices = profile
                        .profile
                        .emitted_vertices
                        .saturating_add(($vertices.len() - previous_len) as u64);
                    profile.finish(sample);
                }
                result?
            }};
        }

        for local_y in local_y_start..local_y_end {
            let mut ao_read_cache = None;
            for local_z in 0..16 {
                for local_x in 0..16 {
                    let block = BlockPos::new(
                        origin.x + local_x,
                        origin.y + i32::from(local_y),
                        origin.z + local_z,
                    );
                    let state = match profile_block_query!(block) {
                        BlockQuery::Loaded(state) => state,
                        BlockQuery::Unloaded => return Err(ChunkMeshError::ChunkNotReady),
                        BlockQuery::OutOfBounds => continue,
                        BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
                    };
                    let legacy_id = state.legacy_id().raw();
                    if legacy_id == 0 {
                        continue;
                    }
                    let mut cached_block_light_color = None;
                    #[cfg(test)]
                    if eager_block_light_sampling {
                        let _ = sample_base_block_light!(&mut cached_block_light_color, block);
                    }
                    if matches!(legacy_id, 85 | 113) {
                        let light_color =
                            sample_base_block_light!(&mut cached_block_light_color, block);
                        let pass_budget = vertex_budget.saturating_sub(
                            vertices.len() + cutout_vertices.len() + translucent_vertices.len(),
                        );
                        append_fence(
                            &mut cutout_vertices,
                            pass_budget,
                            &mesh_world,
                            block,
                            origin,
                            state,
                            light_color,
                        )?;
                        continue;
                    }
                    if legacy_id == 101 || legacy_id == 102 {
                        let light_color =
                            sample_base_block_light!(&mut cached_block_light_color, block);
                        let pass_budget = vertex_budget.saturating_sub(
                            vertices.len() + cutout_vertices.len() + translucent_vertices.len(),
                        );
                        append_pane(
                            &mut cutout_vertices,
                            pass_budget,
                            &mesh_world,
                            block,
                            origin,
                            state,
                            light_color,
                        )?;
                        continue;
                    }
                    if legacy_id == 78 {
                        let light_color =
                            sample_base_block_light!(&mut cached_block_light_color, block);
                        let pass_budget = vertex_budget
                            .saturating_sub(cutout_vertices.len() + translucent_vertices.len());
                        append_snow_layer(
                            &mut vertices,
                            pass_budget,
                            &mesh_world,
                            block,
                            origin,
                            state,
                            light_color,
                        )?;
                        continue;
                    }
                    if state.legacy_id().raw() == 50 {
                        let light_color =
                            sample_base_block_light!(&mut cached_block_light_color, block);
                        let pass_budget = vertex_budget
                            .saturating_sub(vertices.len() + translucent_vertices.len());
                        append_torch(
                            &mut cutout_vertices,
                            pass_budget,
                            block,
                            origin,
                            state.metadata(),
                            light_color,
                        )?;
                        continue;
                    }
                    if let Some((texture, color)) = crossed_plant_material(state) {
                        let light_color =
                            sample_base_block_light!(&mut cached_block_light_color, block);
                        let pass_budget = vertex_budget
                            .saturating_sub(vertices.len() + translucent_vertices.len());
                        append_crossed_plant(
                            &mut cutout_vertices,
                            pass_budget,
                            block,
                            origin,
                            texture,
                            multiply_vertex_color(color, light_color),
                            state.legacy_id().raw() == 31,
                        )?;
                        continue;
                    }
                    if let Some(kind) = FluidKind::from_block_state(state) {
                        let light_color =
                            sample_base_block_light!(&mut cached_block_light_color, block);
                        let pass_budget =
                            vertex_budget.saturating_sub(vertices.len() + cutout_vertices.len());
                        append_fluid_mesh(
                            &mut translucent_vertices,
                            pass_budget,
                            &mesh_world,
                            block,
                            FluidMeshContext {
                                origin,
                                state,
                                kind,
                                light_color,
                            },
                        )?;
                        continue;
                    }
                    let shape = profile_shape_query!(block, state)?;
                    if shape.is_empty() {
                        continue;
                    }
                    let block_id = state.legacy_id().raw();
                    let is_translucent_glass = block_id == 20;
                    let is_translucent_ice = block_id == 79;
                    let ao_enabled = legacy_ambient_occlusion_applies_to_shape(block_id, shape);

                    for face in BlockFace::ALL {
                        for plane in face.planes_for_shape(shape) {
                            let neighbor_shape = if face.is_boundary_plane(plane) {
                                let (dx, dy, dz) = face.offset();
                                let neighbor = block
                                    .offset_checked(dx, dy, dz)
                                    .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
                                match profile_block_query!(neighbor) {
                                    BlockQuery::Loaded(neighbor_state)
                                        if matches!(neighbor_state.legacy_id().raw(), 20 | 79) =>
                                    {
                                        if neighbor_state.legacy_id().raw() == block_id {
                                            BlockShape::FULL
                                        } else {
                                            BlockShape::EMPTY
                                        }
                                    }
                                    BlockQuery::Loaded(neighbor_state) if is_translucent_ice => {
                                        let shape = profile_shape_query!(neighbor, neighbor_state)?;
                                        if shape.0 == u8::MAX {
                                            BlockShape::FULL
                                        } else {
                                            BlockShape::EMPTY
                                        }
                                    }
                                    BlockQuery::Loaded(_) if is_translucent_glass => {
                                        BlockShape::EMPTY
                                    }
                                    BlockQuery::Loaded(neighbor_state) => {
                                        profile_shape_query!(neighbor, neighbor_state)?
                                    }
                                    // Preserve the established section-boundary behavior:
                                    // an unloaded edge is exposed, world height is occluded.
                                    BlockQuery::Unloaded => BlockShape::EMPTY,
                                    BlockQuery::OutOfBounds => BlockShape::FULL,
                                    BlockQuery::StorageError => {
                                        return Err(ChunkMeshError::StorageError);
                                    }
                                }
                            } else {
                                BlockShape::EMPTY
                            };

                            let uniform_visibility = if shape.is_full() {
                                full_cube_boundary_visibility(neighbor_shape)
                            } else {
                                None
                            };
                            if uniform_visibility == Some(false) {
                                continue;
                            }
                            let mut visible = [[uniform_visibility == Some(true); 2]; 2];
                            if uniform_visibility.is_none() {
                                for v in 0..2 {
                                    for u in 0..2 {
                                        let (negative, positive) = face.occupancy_across_plane(
                                            shape,
                                            neighbor_shape,
                                            plane,
                                            u,
                                            v,
                                        );
                                        visible[v as usize][u as usize] = if face.is_positive() {
                                            negative && !positive
                                        } else {
                                            !negative && positive
                                        };
                                    }
                                }
                            }

                            if !visible.iter().flatten().any(|is_visible| *is_visible) {
                                continue;
                            }

                            let light_color =
                                sample_base_block_light!(&mut cached_block_light_color, block);
                            let face_light = if shape.is_full() {
                                sample_face_lightmap(
                                    &mesh_world,
                                    block,
                                    face,
                                    lightmap,
                                    light_color,
                                )?
                            } else {
                                light_color
                            };
                            let (ambient_occlusion, corner_brightness) = if ao_enabled {
                                if ao_read_cache.is_none() {
                                    ao_read_cache =
                                        Some(MeshReadCache::new_y_layer(origin, local_y)?);
                                }
                                let sample = profile_ao_sample!(
                                    block,
                                    face,
                                    plane,
                                    ao_read_cache.as_mut().expect("AO read cache initialized")
                                );
                                (Some(sample.shades), sample.corner_brightness)
                            } else {
                                (None, None)
                            };

                            let context = BlockMeshContext {
                                block,
                                state,
                                origin,
                                light_color: face_light,
                            };
                            let lighting = FaceLightingContext {
                                ambient_occlusion,
                                corner_brightness,
                                lightmap,
                            };
                            if is_translucent_glass || is_translucent_ice {
                                let pass_budget = vertex_budget
                                    .saturating_sub(vertices.len() + cutout_vertices.len());
                                profile_vertex_emission!(
                                    &mut translucent_vertices,
                                    pass_budget,
                                    context,
                                    face,
                                    plane,
                                    visible,
                                    lighting,
                                );
                            } else {
                                let pass_budget = vertex_budget.saturating_sub(
                                    cutout_vertices.len() + translucent_vertices.len(),
                                );
                                profile_vertex_emission!(
                                    &mut vertices,
                                    pass_budget,
                                    context,
                                    face,
                                    plane,
                                    visible,
                                    lighting,
                                );
                            }
                        }
                    }
                }
            }
        }

        Ok(Self {
            handle,
            section_y,
            local_y_start,
            local_y_end,
            origin,
            vertices,
            cutout_vertices,
            translucent_vertices,
            source_revision: chunks.section_revision(handle, section_y)?,
            source_light_revision: chunks.light_revision(handle)?,
            lightmap_fingerprint,
            uses_lightmap: lightmap.is_some(),
            neighbor_tokens,
            light_neighbor_tokens,
            visible_neighbors,
            #[cfg(test)]
            base_block_light_samples,
        })
    }

    pub fn vertices(&self) -> &[MeshVertex] {
        &self.vertices
    }

    /// Returns crossed plant geometry for the alpha-tested cutout pass.
    pub fn cutout_vertices(&self) -> &[MeshVertex] {
        &self.cutout_vertices
    }

    /// Returns atlas-textured blocks drawn after opaque and alpha-tested geometry.
    pub fn translucent_vertices(&self) -> &[MeshVertex] {
        &self.translucent_vertices
    }

    pub const fn section_y(&self) -> u8 {
        self.section_y
    }

    pub const fn origin(&self) -> BlockPos {
        self.origin
    }

    /// Section-local block revision captured when this mesh was built.
    pub const fn source_revision(&self) -> u64 {
        self.source_revision
    }

    /// Returns true when a block/light dependency changed or this chunk handle was evicted/reused.
    pub fn is_stale(&self, chunks: &ChunkStore) -> bool {
        if chunks.lifecycle(self.handle) != Ok(ChunkLifecycle::Ready)
            || chunks.section_revision(self.handle, self.section_y) != Ok(self.source_revision)
            || chunks.light_revision(self.handle) != Ok(self.source_light_revision)
        {
            return true;
        }
        let mesh_chunk = ChunkPos::new(self.origin.x.div_euclid(16), self.origin.z.div_euclid(16));
        let boundary_stale = self.neighbor_tokens.iter().zip(self.visible_neighbors).any(
            |((position, token), visible)| {
                visible
                    && chunks.mesh_boundary_token(
                        *position,
                        mesh_chunk.x - position.x,
                        mesh_chunk.z - position.z,
                        self.section_y,
                    ) != *token
            },
        );
        boundary_stale
            || (self.uses_lightmap
                && self
                    .light_neighbor_tokens
                    .iter()
                    .any(|(position, token)| chunks.light_mesh_token(*position) != *token))
    }

    pub fn view(&self) -> MeshView<'_> {
        MeshView {
            vertices: &self.vertices,
            origin: self.origin,
        }
    }

    pub fn draw_command(&self) -> DrawMeshCommand<'_> {
        DrawMeshCommand { mesh: self.view() }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FluidKind {
    Water,
    Lava,
}

#[derive(Clone, Copy)]
struct FluidMeshContext {
    origin: BlockPos,
    state: BlockState,
    kind: FluidKind,
    light_color: u32,
}

const FLUID_FACE_EPSILON: f32 = 0.001;

impl FluidKind {
    const fn from_block_state(state: BlockState) -> Option<Self> {
        match state.legacy_id().raw() {
            8 | 9 => Some(Self::Water),
            10 | 11 => Some(Self::Lava),
            _ => None,
        }
    }

    const fn still_texture(self) -> TextureTile {
        match self {
            Self::Water => TextureTile::WaterStill,
            Self::Lava => TextureTile::LavaStill,
        }
    }

    const fn flowing_texture(self) -> TextureTile {
        match self {
            Self::Water => TextureTile::WaterFlow,
            Self::Lava => TextureTile::LavaFlow,
        }
    }
}

fn append_fluid_mesh(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    world: &MeshWorld<'_>,
    block: BlockPos,
    context: FluidMeshContext,
) -> Result<(), ChunkMeshError> {
    let FluidMeshContext {
        origin,
        state,
        kind,
        light_color,
    } = context;
    let mut visible = [false; 6];
    for face in BlockFace::ALL {
        let (dx, dy, dz) = face.offset();
        let neighbor = block
            .offset_checked(dx, dy, dz)
            .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
        visible[fluid_face_index(face)] = !fluid_face_occluded(world, neighbor, kind)?;
    }
    if !visible.iter().any(|face| *face) {
        return Ok(());
    }

    let y = block.y;
    let mut heights = [0.0_f32; 4];
    // Match 1.5.2: lower the shared corner heights only when drawing the top.
    let top_face_epsilon = if visible[fluid_face_index(BlockFace::Up)] {
        FLUID_FACE_EPSILON
    } else {
        0.0
    };
    for (index, (dx, dz)) in [(0, 0), (0, 1), (1, 1), (1, 0)].into_iter().enumerate() {
        let corner_x = block
            .x
            .checked_add(dx)
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        let corner_z = block
            .z
            .checked_add(dz)
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        heights[index] =
            fluid_corner_height(world, corner_x, y, corner_z, kind)? - top_face_epsilon;
    }

    let base = [
        (block.x - origin.x) as f32,
        (block.y - origin.y) as f32,
        (block.z - origin.z) as f32,
    ];
    // Java 1.5.2 emits white fluid vertex colors; the original atlas supplies
    // the water blue and lava orange. Keep face shading and sampled light as
    // separate multipliers so fluid textures are not tinted a second time.
    let color = 0xffff_ffff;

    if visible[fluid_face_index(BlockFace::Up)] {
        let flow = fluid_flow_angle(world, block, state, kind)?;
        let texture = if flow.is_some() {
            kind.flowing_texture()
        } else {
            kind.still_texture()
        };
        let uv = flow.map_or([[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]], |angle| {
            flowing_top_uv(angle)
        });
        let corners = [
            [0.0, heights[0], 0.0],
            [0.0, heights[1], 1.0],
            [1.0, heights[2], 1.0],
            [1.0, heights[3], 0.0],
        ];
        append_fluid_quad(
            vertices,
            vertex_budget,
            corners.map(|point| [base[0] + point[0], base[1] + point[1], base[2] + point[2]]),
            uv,
            texture,
            multiply_vertex_color(color, light_color),
        )?;
    }

    if visible[fluid_face_index(BlockFace::Down)] {
        append_fluid_quad(
            vertices,
            vertex_budget,
            [
                [base[0], base[1] + FLUID_FACE_EPSILON, base[2] + 1.0],
                [base[0], base[1] + FLUID_FACE_EPSILON, base[2]],
                [base[0] + 1.0, base[1] + FLUID_FACE_EPSILON, base[2]],
                [base[0] + 1.0, base[1] + FLUID_FACE_EPSILON, base[2] + 1.0],
            ],
            [[0.0, 1.0], [0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            kind.still_texture(),
            multiply_vertex_color(shade_color(color, 0.5), light_color),
        )?;
    }

    for (side_index, face) in [
        BlockFace::North,
        BlockFace::South,
        BlockFace::West,
        BlockFace::East,
    ]
    .into_iter()
    .enumerate()
    {
        if !visible[fluid_face_index(face)] {
            continue;
        }
        let shade = if side_index < 2 { 0.8 } else { 0.6 };
        let epsilon = FLUID_FACE_EPSILON;
        let corners = match face {
            BlockFace::North => [
                [1.0, 0.0, epsilon],
                [0.0, 0.0, epsilon],
                [0.0, heights[0], epsilon],
                [1.0, heights[3], epsilon],
            ],
            BlockFace::South => [
                [0.0, 0.0, 1.0 - epsilon],
                [1.0, 0.0, 1.0 - epsilon],
                [1.0, heights[2], 1.0 - epsilon],
                [0.0, heights[1], 1.0 - epsilon],
            ],
            BlockFace::West => [
                [epsilon, 0.0, 1.0],
                [epsilon, 0.0, 0.0],
                [epsilon, heights[0], 0.0],
                [epsilon, heights[1], 1.0],
            ],
            BlockFace::East => [
                [1.0 - epsilon, 0.0, 0.0],
                [1.0 - epsilon, 0.0, 1.0],
                [1.0 - epsilon, heights[2], 1.0],
                [1.0 - epsilon, heights[3], 0.0],
            ],
            BlockFace::Down | BlockFace::Up => unreachable!(),
        };
        let top_left = match face {
            BlockFace::North => heights[3],
            BlockFace::South => heights[1],
            // West face vertices run from z=1 to z=0, so their left/right UV
            // endpoints are opposite the corner array's z=0/z=1 order.
            BlockFace::West => heights[1],
            BlockFace::East => heights[3],
            BlockFace::Down | BlockFace::Up => unreachable!(),
        };
        let top_right = match face {
            BlockFace::North => heights[0],
            BlockFace::South => heights[2],
            BlockFace::West => heights[0],
            BlockFace::East => heights[2],
            BlockFace::Down | BlockFace::Up => unreachable!(),
        };
        let (u_left, u_right) = if matches!(face, BlockFace::North | BlockFace::South) {
            (0.5, 0.0)
        } else {
            (0.0, 0.5)
        };
        let uv = [
            [u_left, 0.5],
            [u_right, 0.5],
            [u_right, (1.0 - top_right) * 0.5],
            [u_left, (1.0 - top_left) * 0.5],
        ];
        append_fluid_quad(
            vertices,
            vertex_budget,
            corners.map(|point| [base[0] + point[0], base[1] + point[1], base[2] + point[2]]),
            uv,
            kind.flowing_texture(),
            multiply_vertex_color(shade_color(color, shade), light_color),
        )?;
    }

    Ok(())
}

fn fluid_face_index(face: BlockFace) -> usize {
    match face {
        BlockFace::West => 0,
        BlockFace::East => 1,
        BlockFace::Down => 2,
        BlockFace::Up => 3,
        BlockFace::North => 4,
        BlockFace::South => 5,
    }
}

fn fluid_face_occluded(
    world: &MeshWorld<'_>,
    neighbor: BlockPos,
    kind: FluidKind,
) -> Result<bool, ChunkMeshError> {
    match world.block(neighbor) {
        BlockQuery::Loaded(state) => {
            if FluidKind::from_block_state(state) == Some(kind) {
                return Ok(true);
            }
            if matches!(state.legacy_id().raw(), 20 | 79 | 95 | 160) {
                return Ok(false);
            }
            match shape_for_mesh_world(world, neighbor, state) {
                Ok(shape) => Ok(shape.0 == u8::MAX),
                Err(ChunkMeshError::UnsupportedBlockState(_)) => Ok(false),
                Err(error) => Err(error),
            }
        }
        BlockQuery::OutOfBounds => Ok(true),
        BlockQuery::Unloaded => Ok(false),
        BlockQuery::StorageError => Err(ChunkMeshError::StorageError),
    }
}

fn fluid_corner_height(
    world: &MeshWorld<'_>,
    corner_x: i32,
    y: i32,
    corner_z: i32,
    kind: FluidKind,
) -> Result<f32, ChunkMeshError> {
    let mut total = 0.0_f32;
    let mut weights = 0.0_f32;
    for sample in 0..4 {
        let x = corner_x
            .checked_sub(sample & 1)
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        let z = corner_z
            .checked_sub((sample >> 1) & 1)
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        let position = BlockPos::new(x, y, z);
        match world.block(
            position
                .offset_checked(0, 1, 0)
                .map_err(|_| ChunkMeshError::ArithmeticOverflow)?,
        ) {
            BlockQuery::Loaded(above) if FluidKind::from_block_state(above) == Some(kind) => {
                return Ok(1.0);
            }
            BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
            _ => {}
        }

        match world.block(position) {
            BlockQuery::Loaded(state) if FluidKind::from_block_state(state) == Some(kind) => {
                let metadata = state.metadata();
                let depth = f32::from(if metadata >= 8 { 0 } else { metadata });
                let contribution = (depth + 1.0) / 9.0;
                if metadata == 0 || metadata >= 8 {
                    total += contribution * 10.0;
                    weights += 10.0;
                }
                total += contribution;
                weights += 1.0;
            }
            BlockQuery::Loaded(state) if liquid_height_material_is_non_solid(state) => {
                total += 1.0;
                weights += 1.0;
            }
            BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
            BlockQuery::Unloaded => {
                total += 1.0;
                weights += 1.0;
            }
            _ => {}
        }
    }
    if weights == 0.0 {
        Ok(0.0)
    } else {
        Ok(1.0 - total / weights)
    }
}

fn liquid_height_material_is_non_solid(state: BlockState) -> bool {
    matches!(
        state.legacy_id().raw(),
        0 | 6 | 8..=11 | 27 | 28 | 31 | 32 | 37..=40 | 50 | 51 | 55 | 59 | 65 | 66 | 69
            | 75..=78 | 83 | 90 | 93 | 94 | 104..=106 | 111 | 115 | 119 | 127 | 131 | 132
            | 140..=144 | 149 | 150 | 157
    )
}

fn fluid_flow_angle(
    world: &MeshWorld<'_>,
    block: BlockPos,
    state: BlockState,
    kind: FluidKind,
) -> Result<Option<f32>, ChunkMeshError> {
    let current_level = i32::from(if state.metadata() >= 8 {
        0
    } else {
        state.metadata()
    });
    let mut x_flow = 0.0_f32;
    let mut z_flow = 0.0_f32;
    for (dx, dz) in [(-1, 0), (0, -1), (1, 0), (0, 1)] {
        let neighbor = block
            .offset_checked(dx, 0, dz)
            .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
        let neighbor_query = world.block(neighbor);
        let neighbor_level = match neighbor_query {
            BlockQuery::Loaded(neighbor_state)
                if FluidKind::from_block_state(neighbor_state) == Some(kind) =>
            {
                Some(i32::from(if neighbor_state.metadata() >= 8 {
                    0
                } else {
                    neighbor_state.metadata()
                }))
            }
            BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
            _ => None,
        };
        let difference = if let Some(level) = neighbor_level {
            Some(level - current_level)
        } else if matches!(neighbor_query, BlockQuery::Loaded(other) if liquid_height_material_is_non_solid(other))
        {
            let below = neighbor
                .offset_checked(0, -1, 0)
                .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
            match world.block(below) {
                BlockQuery::Loaded(below_state)
                    if FluidKind::from_block_state(below_state) == Some(kind) =>
                {
                    let below_level = if below_state.metadata() >= 8 {
                        0
                    } else {
                        i32::from(below_state.metadata())
                    };
                    Some(below_level - (current_level - 8))
                }
                BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
                _ => None,
            }
        } else {
            None
        };
        if let Some(difference) = difference {
            x_flow += dx as f32 * difference as f32;
            z_flow += dz as f32 * difference as f32;
        }
    }
    if x_flow == 0.0 && z_flow == 0.0 {
        Ok(None)
    } else {
        Ok(Some(
            libm::atan2f(z_flow, x_flow) - core::f32::consts::FRAC_PI_2,
        ))
    }
}

fn flowing_top_uv(angle: f32) -> [[f32; 2]; 4] {
    let sine = libm::sinf(angle) * 0.25;
    let cosine = libm::cosf(angle) * 0.25;
    [
        [0.5 + (-cosine - sine), 0.5 + (-cosine + sine)],
        [0.5 + (-cosine + sine), 0.5 + (cosine + sine)],
        [0.5 + (cosine + sine), 0.5 + (cosine - sine)],
        [0.5 + (cosine - sine), 0.5 + (-cosine - sine)],
    ]
}

fn shade_color(color: u32, shade: f32) -> u32 {
    let alpha = color & 0xff00_0000;
    let red = (((color >> 16) & 0xff) as f32 * shade + 0.5) as u32;
    let green = (((color >> 8) & 0xff) as f32 * shade + 0.5) as u32;
    let blue = ((color & 0xff) as f32 * shade + 0.5) as u32;
    alpha | (red << 16) | (green << 8) | blue
}

fn multiply_vertex_color(material: u32, light: u32) -> u32 {
    let channel = |shift| {
        let material = (material >> shift) & 0xff_u32;
        let light = (light >> shift) & 0xff_u32;
        (material * light + 127_u32) / 255_u32
    };
    (channel(24) << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn sample_block_lightmap(
    world: &MeshWorld<'_>,
    block: BlockPos,
    lightmap: Option<&[u32; 256]>,
) -> Result<u32, ChunkMeshError> {
    let Some(lightmap) = lightmap else {
        return Ok(0xffff_ffff);
    };
    let packed = world.packed_light_at(block)?;
    let sky = ((packed >> 20) & 0x0f) as usize;
    let block = ((packed >> 4) & 0x0f) as usize;
    Ok(lightmap[sky * 16 + block])
}

fn sample_base_block_lightmap(
    world: &MeshWorld<'_>,
    block: BlockPos,
    lightmap: Option<&[u32; 256]>,
    cached_color: &mut Option<u32>,
    #[cfg(test)] sample_count: &mut usize,
) -> Result<u32, ChunkMeshError> {
    if let Some(color) = *cached_color {
        return Ok(color);
    }
    #[cfg(test)]
    if lightmap.is_some() {
        *sample_count = sample_count.saturating_add(1);
    }
    let color = sample_block_lightmap(world, block, lightmap)?;
    *cached_color = Some(color);
    Ok(color)
}

fn sample_face_lightmap(
    world: &MeshWorld<'_>,
    block: BlockPos,
    face: BlockFace,
    lightmap: Option<&[u32; 256]>,
    fallback: u32,
) -> Result<u32, ChunkMeshError> {
    if lightmap.is_none() {
        return Ok(fallback);
    }
    let (dx, dy, dz) = face.offset();
    let neighbor = block
        .offset_checked(dx, dy, dz)
        .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
    match sample_block_lightmap(world, neighbor, lightmap) {
        Ok(color) => Ok(color),
        Err(ChunkMeshError::Chunk(ChunkError::ChunkNotResident | ChunkError::BlockOutOfBounds)) => {
            Ok(fallback)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
struct AmbientOcclusionNeighborhood {
    solid_bits: u32,
    light_bits: u32,
    packed_light: [u32; 27],
}

#[cfg(test)]
impl AmbientOcclusionNeighborhood {
    fn is_solid(&self, (dx, dy, dz): (i32, i32, i32)) -> bool {
        debug_assert!((-1..=1).contains(&dx));
        debug_assert!((-1..=1).contains(&dy));
        debug_assert!((-1..=1).contains(&dz));
        let index = ((dy + 1) * 9 + (dz + 1) * 3 + dx + 1) as u32;
        self.solid_bits & (1 << index) != 0
    }

    fn packed_light(&self, (dx, dy, dz): (i32, i32, i32)) -> Option<u32> {
        debug_assert!((-1..=1).contains(&dx));
        debug_assert!((-1..=1).contains(&dy));
        debug_assert!((-1..=1).contains(&dz));
        let index = ((dy + 1) * 9 + (dz + 1) * 3 + dx + 1) as u32;
        (self.light_bits & (1 << index) != 0).then(|| self.packed_light[index as usize])
    }
}

const MESH_READ_CACHE_EDGE: usize = 18;
const MESH_READ_CACHE_LAYERS: usize = 3;
const MESH_READ_CACHE_SAMPLE_COUNT: usize =
    MESH_READ_CACHE_EDGE * MESH_READ_CACHE_EDGE * MESH_READ_CACHE_LAYERS;

#[derive(Clone, Copy)]
#[repr(u8)]
enum CachedBlockQueryKind {
    Uncached,
    Unloaded,
    OutOfBounds,
    Loaded,
    StorageError,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum CachedLightQueryKind {
    Uncached,
    Value,
    ChunkNotResident,
    BlockOutOfBounds,
}

#[derive(Clone, Copy)]
struct CachedMeshRead {
    state: BlockState,
    block_query: CachedBlockQueryKind,
    packed_light: u8,
    light_query: CachedLightQueryKind,
}

impl CachedMeshRead {
    const EMPTY: Self = Self {
        state: BlockState::from_raw(0),
        block_query: CachedBlockQueryKind::Uncached,
        packed_light: 0,
        light_query: CachedLightQueryKind::Uncached,
    };

    fn block_query(self, world: &MeshWorld<'_>, position: BlockPos) -> BlockQuery {
        match self.block_query {
            CachedBlockQueryKind::Uncached => world.block(position),
            CachedBlockQueryKind::Unloaded => BlockQuery::Unloaded,
            CachedBlockQueryKind::OutOfBounds => BlockQuery::OutOfBounds,
            CachedBlockQueryKind::Loaded => BlockQuery::Loaded(self.state),
            CachedBlockQueryKind::StorageError => BlockQuery::StorageError,
        }
    }
}

struct MeshReadCache {
    min_x: i32,
    min_y: i32,
    min_z: i32,
    samples: [CachedMeshRead; MESH_READ_CACHE_SAMPLE_COUNT],
    #[cfg(test)]
    block_reads: usize,
    #[cfg(test)]
    light_reads: usize,
}

impl MeshReadCache {
    fn new_y_layer(section_origin: BlockPos, local_y: u8) -> Result<Self, ChunkMeshError> {
        let min_x = section_origin.x.saturating_sub(1);
        let layer_y = section_origin
            .y
            .checked_add(i32::from(local_y))
            .ok_or(ChunkMeshError::ArithmeticOverflow)?;
        let min_y = layer_y.saturating_sub(1);
        let min_z = section_origin.z.saturating_sub(1);
        let cache = Self {
            min_x,
            min_y,
            min_z,
            samples: [CachedMeshRead::EMPTY; MESH_READ_CACHE_SAMPLE_COUNT],
            #[cfg(test)]
            block_reads: 0,
            #[cfg(test)]
            light_reads: 0,
        };
        Ok(cache)
    }

    #[cfg(test)]
    fn query_counts(&self) -> (usize, usize) {
        (self.block_reads, self.light_reads)
    }

    fn sample_index(&self, position: BlockPos) -> Option<usize> {
        let x = usize::try_from(position.x.checked_sub(self.min_x)?).ok()?;
        let y = usize::try_from(position.y.checked_sub(self.min_y)?).ok()?;
        let z = usize::try_from(position.z.checked_sub(self.min_z)?).ok()?;
        if x >= MESH_READ_CACHE_EDGE || y >= MESH_READ_CACHE_LAYERS || z >= MESH_READ_CACHE_EDGE {
            return None;
        }
        Some((y * MESH_READ_CACHE_EDGE + z) * MESH_READ_CACHE_EDGE + x)
    }

    fn block(&mut self, world: &MeshWorld<'_>, position: BlockPos) -> BlockQuery {
        let Some(index) = self.sample_index(position) else {
            return world.block(position);
        };
        if matches!(
            self.samples[index].block_query,
            CachedBlockQueryKind::Uncached
        ) {
            #[cfg(test)]
            {
                self.block_reads = self.block_reads.saturating_add(1);
            }
            let (state, block_query) = match world.block(position) {
                BlockQuery::Unloaded => (BlockState::from_raw(0), CachedBlockQueryKind::Unloaded),
                BlockQuery::OutOfBounds => {
                    (BlockState::from_raw(0), CachedBlockQueryKind::OutOfBounds)
                }
                BlockQuery::Loaded(state) => (state, CachedBlockQueryKind::Loaded),
                BlockQuery::StorageError => {
                    (BlockState::from_raw(0), CachedBlockQueryKind::StorageError)
                }
            };
            self.samples[index].state = state;
            self.samples[index].block_query = block_query;
        }
        self.samples[index].block_query(world, position)
    }

    fn packed_light_at(
        &mut self,
        world: &MeshWorld<'_>,
        position: BlockPos,
    ) -> Result<u32, ChunkError> {
        let Some(index) = self.sample_index(position) else {
            return world.packed_light_at(position);
        };
        if matches!(
            self.samples[index].light_query,
            CachedLightQueryKind::Uncached
        ) {
            #[cfg(test)]
            {
                self.light_reads = self.light_reads.saturating_add(1);
            }
            let (packed_light, light_query) = match world.packed_light_at(position) {
                Ok(value) => {
                    let sky = ((value >> 20) & 0x0f) as u8;
                    let block = ((value >> 4) & 0x0f) as u8;
                    ((sky << 4) | block, CachedLightQueryKind::Value)
                }
                Err(ChunkError::ChunkNotResident) => (0, CachedLightQueryKind::ChunkNotResident),
                Err(ChunkError::BlockOutOfBounds) => (0, CachedLightQueryKind::BlockOutOfBounds),
                Err(_) => (0, CachedLightQueryKind::Uncached),
            };
            self.samples[index].packed_light = packed_light;
            self.samples[index].light_query = light_query;
        }
        let sample = self.samples[index];
        match sample.light_query {
            CachedLightQueryKind::Uncached => world.packed_light_at(position),
            CachedLightQueryKind::Value => {
                let sky = u32::from(sample.packed_light >> 4);
                let block = u32::from(sample.packed_light & 0x0f);
                Ok((sky << 20) | (block << 4))
            }
            CachedLightQueryKind::ChunkNotResident => Err(ChunkError::ChunkNotResident),
            CachedLightQueryKind::BlockOutOfBounds => Err(ChunkError::BlockOutOfBounds),
        }
    }
}

#[cfg(test)]
fn sample_ambient_occlusion_neighborhood(
    world: &MeshWorld<'_>,
    block: BlockPos,
    sample_light: bool,
    mut read_cache: Option<&mut MeshReadCache>,
) -> Result<AmbientOcclusionNeighborhood, ChunkMeshError> {
    let mut samples = AmbientOcclusionNeighborhood {
        solid_bits: 0,
        light_bits: 0,
        packed_light: [0; 27],
    };
    for dy in -1..=1 {
        for dz in -1..=1 {
            for dx in -1..=1 {
                let position = block
                    .offset_checked(dx, dy, dz)
                    .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
                let index = ((dy + 1) * 9 + (dz + 1) * 3 + dx + 1) as u32;
                if dx != 0 || dy != 0 || dz != 0 {
                    let block_query = match read_cache.as_deref_mut() {
                        Some(cache) => cache.block(world, position),
                        None => world.block(position),
                    };
                    let is_solid = match block_query {
                        BlockQuery::Loaded(state) => {
                            legacy_block_is_solid_for_ambient_occlusion(state.legacy_id().raw())
                        }
                        BlockQuery::Unloaded | BlockQuery::OutOfBounds => false,
                        BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
                    };
                    if is_solid {
                        samples.solid_bits |= 1 << index;
                    }
                }
                if sample_light {
                    let packed_light_query = match read_cache.as_deref_mut() {
                        Some(cache) => cache.packed_light_at(world, position),
                        None => world.packed_light_at(position),
                    };
                    let packed_light = match packed_light_query {
                        Ok(value) => value,
                        Err(ChunkError::ChunkNotResident | ChunkError::BlockOutOfBounds) => {
                            continue;
                        }
                        Err(error) => return Err(error.into()),
                    };
                    samples.packed_light[index as usize] = packed_light;
                    samples.light_bits |= 1 << index;
                }
            }
        }
    }
    Ok(samples)
}

#[cfg(test)]
fn sample_face_ambient_occlusion(
    samples: &AmbientOcclusionNeighborhood,
    face: BlockFace,
    plane: u8,
) -> [f32; 4] {
    let normal = if face.is_boundary_plane(plane) {
        face.offset()
    } else {
        (0, 0, 0)
    };
    let (u_axis, v_axis) = face.tile_axes();
    let mut shades = [1.0; 4];
    for (index, (u, v)) in [(0_u8, 0_u8), (1, 0), (1, 1), (0, 1)]
        .into_iter()
        .enumerate()
    {
        let mut u_offset = [0; 3];
        let mut v_offset = [0; 3];
        u_offset[u_axis] = if u == 0 { -1 } else { 1 };
        v_offset[v_axis] = if v == 0 { -1 } else { 1 };
        let side_u = add_offsets(normal, u_offset);
        let side_v = add_offsets(normal, v_offset);
        let diagonal = add_offsets(side_u, v_offset);
        let solid_samples = u8::from(samples.is_solid(normal))
            + u8::from(samples.is_solid(side_u))
            + u8::from(samples.is_solid(side_v))
            + u8::from(samples.is_solid(diagonal));
        shades[index] = 1.0 - f32::from(solid_samples) * 0.2;
    }
    shades
}

#[cfg(test)]
fn sample_face_corner_brightness(
    samples: &AmbientOcclusionNeighborhood,
    face: BlockFace,
    plane: u8,
) -> [u32; 4] {
    let normal = if face.is_boundary_plane(plane) {
        face.offset()
    } else {
        (0, 0, 0)
    };
    let (u_axis, v_axis) = face.tile_axes();
    let fallback = samples
        .packed_light(normal)
        .or_else(|| samples.packed_light((0, 0, 0)))
        .unwrap_or(0);
    let mut brightness = [0; 4];
    for (index, (u, v)) in [(0_u8, 0_u8), (1, 0), (1, 1), (0, 1)]
        .into_iter()
        .enumerate()
    {
        let mut u_offset = [0; 3];
        let mut v_offset = [0; 3];
        u_offset[u_axis] = if u == 0 { -1 } else { 1 };
        v_offset[v_axis] = if v == 0 { -1 } else { 1 };
        let side_u = add_offsets(normal, u_offset);
        let side_v = add_offsets(normal, v_offset);
        let diagonal = add_offsets(side_u, v_offset);
        brightness[index] = interpolate_packed_light_color(
            samples.packed_light(side_u).unwrap_or(0),
            samples.packed_light(side_v).unwrap_or(0),
            samples.packed_light(diagonal).unwrap_or(0),
            fallback,
        );
    }
    brightness
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct AmbientOcclusionFace {
    shades: [f32; 4],
    corner_brightness: Option<[u32; 4]>,
}

fn sample_ambient_occlusion_face(
    world: &MeshWorld<'_>,
    block: BlockPos,
    face: BlockFace,
    plane: u8,
    sample_light: bool,
    read_cache: &mut MeshReadCache,
) -> Result<AmbientOcclusionFace, ChunkMeshError> {
    let normal = if face.is_boundary_plane(plane) {
        face.offset()
    } else {
        (0, 0, 0)
    };
    let (u_axis, v_axis) = face.tile_axes();
    let mut solid = [[false; 3]; 3];
    let mut packed_light = [[None; 3]; 3];

    for grid_v in 0..3 {
        for grid_u in 0..3 {
            let u_offset = grid_u as i32 - 1;
            let v_offset = grid_v as i32 - 1;
            let mut axes = [0_i32; 3];
            axes[u_axis] = u_offset;
            axes[v_axis] = v_offset;
            let offset = add_offsets(normal, axes);
            let position = block
                .offset_checked(offset.0, offset.1, offset.2)
                .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;

            if offset != (0, 0, 0) {
                solid[grid_v][grid_u] = match read_cache.block(world, position) {
                    BlockQuery::Loaded(state) => {
                        legacy_block_is_solid_for_ambient_occlusion(state.legacy_id().raw())
                    }
                    BlockQuery::Unloaded | BlockQuery::OutOfBounds => false,
                    BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
                };
            }

            if sample_light {
                packed_light[grid_v][grid_u] = match read_cache.packed_light_at(world, position) {
                    Ok(value) => Some(value),
                    Err(ChunkError::ChunkNotResident | ChunkError::BlockOutOfBounds) => None,
                    Err(error) => return Err(error.into()),
                };
            }
        }
    }

    let mut shades = [1.0; 4];
    let mut brightness = sample_light.then_some([0; 4]);
    let fallback_light = if sample_light {
        match packed_light[1][1] {
            Some(value) => Some(value),
            None if normal != (0, 0, 0) => match read_cache.packed_light_at(world, block) {
                Ok(value) => Some(value),
                Err(ChunkError::ChunkNotResident | ChunkError::BlockOutOfBounds) => None,
                Err(error) => return Err(error.into()),
            },
            None => None,
        }
    } else {
        None
    }
    .unwrap_or(0);
    let corners = [(0_usize, 0_usize), (1, 0), (1, 1), (0, 1)];
    for (corner_index, (u, v)) in corners.into_iter().enumerate() {
        let u_step = if u == 0 { 0 } else { 2 };
        let v_step = if v == 0 { 0 } else { 2 };
        let solid_count = u8::from(solid[1][1])
            + u8::from(solid[1][u_step])
            + u8::from(solid[v_step][1])
            + u8::from(solid[v_step][u_step]);
        shades[corner_index] = 1.0 - f32::from(solid_count) * 0.2;

        if let Some(brightness) = brightness.as_mut() {
            brightness[corner_index] = interpolate_packed_light_color(
                packed_light[1][u_step].unwrap_or(0),
                packed_light[v_step][1].unwrap_or(0),
                packed_light[v_step][u_step].unwrap_or(0),
                fallback_light,
            );
        }
    }

    Ok(AmbientOcclusionFace {
        shades,
        corner_brightness: brightness,
    })
}

fn interpolate_packed_light_color(first: u32, second: u32, third: u32, fallback: u32) -> u32 {
    let first = if first == 0 { fallback } else { first };
    let second = if second == 0 { fallback } else { second };
    let third = if third == 0 { fallback } else { third };
    ((first + second + third + fallback) >> 2) & 0x00ff_00ff
}

fn blend_packed_light_color(corners: [u32; 4], u: f32, v: f32) -> u32 {
    let u = f64::from(u);
    let v = f64::from(v);
    let weights = [(1.0 - u) * (1.0 - v), u * (1.0 - v), u * v, (1.0 - u) * v];
    let sky = corners
        .iter()
        .zip(weights)
        .map(|(color, weight)| f64::from((color >> 16) & 0xff) * weight)
        .sum::<f64>() as u32;
    let block = corners
        .iter()
        .zip(weights)
        .map(|(color, weight)| f64::from(color & 0xff) * weight)
        .sum::<f64>() as u32;
    ((sky & 0xff) << 16) | (block & 0xff)
}

fn sample_fractional_lightmap(lightmap: &[u32; 256], brightness: u32) -> u32 {
    let sky_byte = (brightness >> 16) & 0xff;
    let block_byte = brightness & 0xff;
    let sky_low = ((sky_byte >> 4) as usize).min(15);
    let block_low = ((block_byte >> 4) as usize).min(15);
    let sky_high = (sky_low + 1).min(15);
    let block_high = (block_low + 1).min(15);
    let sky_fraction = if sky_low == 15 {
        0.0
    } else {
        (sky_byte & 0x0f) as f32 / 16.0
    };
    let block_fraction = if block_low == 15 {
        0.0
    } else {
        (block_byte & 0x0f) as f32 / 16.0
    };
    let colors = [
        lightmap[sky_low * 16 + block_low],
        lightmap[sky_low * 16 + block_high],
        lightmap[sky_high * 16 + block_low],
        lightmap[sky_high * 16 + block_high],
    ];
    let channels = |shift| {
        let low = f32::from(((colors[0] >> shift) & 0xff_u32) as u8) * (1.0 - block_fraction)
            + f32::from(((colors[1] >> shift) & 0xff_u32) as u8) * block_fraction;
        let high = f32::from(((colors[2] >> shift) & 0xff_u32) as u8) * (1.0 - block_fraction)
            + f32::from(((colors[3] >> shift) & 0xff_u32) as u8) * block_fraction;
        (low * (1.0 - sky_fraction) + high * sky_fraction + 0.5) as u32
    };
    (channels(24) << 24) | (channels(16) << 16) | (channels(8) << 8) | channels(0)
}

const fn add_offsets(left: (i32, i32, i32), right: [i32; 3]) -> (i32, i32, i32) {
    (left.0 + right[0], left.1 + right[1], left.2 + right[2])
}

fn interpolate_face_ambient_occlusion(shades: [f32; 4], u: f32, v: f32) -> f32 {
    shades[0] * (1.0 - u) * (1.0 - v)
        + shades[1] * u * (1.0 - v)
        + shades[2] * u * v
        + shades[3] * (1.0 - u) * v
}

fn fingerprint_lightmap(lightmap: Option<&[u32; 256]>) -> u64 {
    let Some(lightmap) = lightmap else {
        return 0;
    };
    lightmap.iter().fold(0xcbf2_9ce4_8422_2325, |hash, pixel| {
        (hash ^ u64::from(*pixel)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn append_fluid_quad(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    corners: [[f32; 3]; 4],
    uv: [[f32; 2]; 4],
    texture: TextureTile,
    color: u32,
) -> Result<(), ChunkMeshError> {
    let new_len = vertices
        .len()
        .checked_add(6)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    vertices
        .try_reserve(6)
        .map_err(|_| ChunkMeshError::AllocationFailed)?;
    for index in [0, 1, 2, 0, 2, 3] {
        vertices.push(MeshVertex {
            position: corners[index],
            uv: uv[index],
            texture,
            color,
        });
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct MeshWorld<'a> {
    chunks: &'a ChunkStore,
    visible_window: Option<(ChunkWindow, ChunkPos)>,
    center_chunk: ChunkPos,
    neighbor_handles: [Option<ChunkHandle>; 9],
    center_section_y: Option<u8>,
    center_section_reader: Option<ResidentSectionBlockReader<'a>>,
}

impl<'a> MeshWorld<'a> {
    fn new(
        chunks: &'a ChunkStore,
        center_chunk: ChunkPos,
        visible_window: Option<(ChunkWindow, ChunkPos)>,
    ) -> Self {
        let mut neighbor_handles = [None; 9];
        for dz in -1_i32..=1 {
            for dx in -1_i32..=1 {
                let index = ((dz + 1) * 3 + dx + 1) as usize;
                let Some(x) = center_chunk.x.checked_add(dx) else {
                    continue;
                };
                let Some(z) = center_chunk.z.checked_add(dz) else {
                    continue;
                };
                neighbor_handles[index] = chunks.resident_chunk_handle(ChunkPos::new(x, z));
            }
        }
        Self {
            chunks,
            visible_window,
            center_chunk,
            neighbor_handles,
            center_section_y: None,
            center_section_reader: None,
        }
    }

    fn with_center_section_reader(
        mut self,
        handle: ChunkHandle,
        section_y: u8,
    ) -> Result<Self, ChunkMeshError> {
        self.center_section_y = Some(section_y);
        self.center_section_reader = self
            .chunks
            .resident_section_block_reader(handle, section_y)?;
        Ok(self)
    }

    fn cached_chunk_index(&self, position: ChunkPos) -> Option<usize> {
        let dx = position.x.checked_sub(self.center_chunk.x)?;
        let dz = position.z.checked_sub(self.center_chunk.z)?;
        if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dz) {
            return None;
        }
        Some(((dz + 1) * 3 + dx + 1) as usize)
    }

    fn block(&self, position: BlockPos) -> BlockQuery {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return BlockQuery::OutOfBounds;
        }
        let chunk_position = position.chunk();
        if self
            .visible_window
            .is_some_and(|(window, center)| !window.contains(center, chunk_position))
        {
            return BlockQuery::Unloaded;
        }
        if chunk_position == self.center_chunk
            && self.center_section_y == Some((position.y / 16) as u8)
        {
            return match self.center_section_reader {
                Some(reader) => reader
                    .block_at(position.local().section_index())
                    .map(BlockQuery::Loaded)
                    .unwrap_or(BlockQuery::StorageError),
                None => BlockQuery::Loaded(BlockState::from_raw(0)),
            };
        }
        let Some(index) = self.cached_chunk_index(chunk_position) else {
            return self.chunks.block(position);
        };
        let Some(handle) = self.neighbor_handles[index] else {
            return BlockQuery::Unloaded;
        };
        self.chunks
            .block_from_handle(handle, position)
            .unwrap_or(BlockQuery::StorageError)
    }

    fn packed_light_at(&self, position: BlockPos) -> Result<u32, ChunkError> {
        if !(0..CHUNK_HEIGHT).contains(&position.y) {
            return Err(ChunkError::BlockOutOfBounds);
        }
        let Some(index) = self.cached_chunk_index(position.chunk()) else {
            return self.chunks.packed_light_at(position);
        };
        let handle = self.neighbor_handles[index].ok_or(ChunkError::ChunkNotResident)?;
        self.chunks.packed_light_from_handle(handle, position)
    }
}

#[cfg(feature = "mesh-profile")]
fn profile_block_query(
    profile: &mut Option<&mut MeshBuildProfileContext<'_>>,
    world: &MeshWorld<'_>,
    position: BlockPos,
) -> BlockQuery {
    let sample = profile
        .as_deref_mut()
        .and_then(|profile| profile.begin(MeshProfileStage::BlockLookup));
    let result = world.block(position);
    if let Some(profile) = profile.as_deref_mut() {
        profile.finish(sample);
    }
    result
}

#[cfg(feature = "mesh-profile")]
fn profile_shape_query(
    profile: &mut Option<&mut MeshBuildProfileContext<'_>>,
    world: &MeshWorld<'_>,
    position: BlockPos,
    state: BlockState,
) -> Result<BlockShape, ChunkMeshError> {
    let sample = profile
        .as_deref_mut()
        .and_then(|profile| profile.begin(MeshProfileStage::ShapeClassification));
    let result = shape_for_mesh_world(world, position, state);
    if let Some(profile) = profile.as_deref_mut() {
        profile.finish(sample);
    }
    result
}

#[derive(Clone, Copy)]
pub(crate) struct BlockShape(u8);

/// A block's targeting shape, kept separate from its collision shape.
#[derive(Clone, Copy)]
pub(crate) enum SelectionShape {
    HalfCells(BlockShape),
    LocalAabb { min: [f64; 3], max: [f64; 3] },
}

impl SelectionShape {
    pub(crate) const fn is_empty(self) -> bool {
        match self {
            Self::HalfCells(shape) => shape.is_empty(),
            Self::LocalAabb { .. } => false,
        }
    }
}

/// Integer half-cell bounds relative to one source block.
#[derive(Clone, Copy)]
pub(crate) struct ShapeBox {
    pub(crate) min: [u8; 3],
    pub(crate) max: [u8; 3],
}

impl BlockShape {
    const EMPTY: Self = Self(0);
    const FULL: Self = Self(u8::MAX);
    const LOWER_SLAB: Self = Self(0x0f);
    const UPPER_SLAB: Self = Self(0xf0);

    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    const fn is_full(self) -> bool {
        self.0 == u8::MAX
    }

    pub(crate) fn occupied(self, x: u8, y: u8, z: u8) -> bool {
        let bit = y * 4 + z * 2 + x;
        self.0 & (1 << bit) != 0
    }

    /// Decomposes the shape into at most four non-overlapping rectangles.
    /// The 2×2×2 cells are coalesced horizontally and identical rectangles
    /// from adjacent half-heights are joined into one box.
    pub(crate) fn collision_boxes(self) -> ([ShapeBox; 4], usize) {
        let empty = ShapeBox {
            min: [0; 3],
            max: [0; 3],
        };
        let mut boxes = [empty; 4];
        let mut count = 0;

        for y in 0..2 {
            let mut visited = 0_u8;
            for z0 in 0..2 {
                for x0 in 0..2 {
                    let cell_bit = 1 << (z0 * 2 + x0);
                    if visited & cell_bit != 0 || !self.occupied(x0, y, z0) {
                        continue;
                    }

                    let mut width = 1;
                    while x0 + width < 2
                        && visited & (1 << (z0 * 2 + x0 + width)) == 0
                        && self.occupied(x0 + width, y, z0)
                    {
                        width += 1;
                    }
                    let mut depth = 1;
                    while z0 + depth < 2
                        && (0..width).all(|dx| {
                            let bit = 1 << ((z0 + depth) * 2 + x0 + dx);
                            visited & bit == 0 && self.occupied(x0 + dx, y, z0 + depth)
                        })
                    {
                        depth += 1;
                    }

                    for dz in 0..depth {
                        for dx in 0..width {
                            visited |= 1 << ((z0 + dz) * 2 + x0 + dx);
                        }
                    }

                    let min = [x0, y, z0];
                    let max = [x0 + width, y + 1, z0 + depth];
                    if let Some(existing) = boxes[..count].iter_mut().find(|shape_box| {
                        shape_box.min[0] == min[0]
                            && shape_box.max[0] == max[0]
                            && shape_box.min[2] == min[2]
                            && shape_box.max[2] == max[2]
                            && shape_box.max[1] == y
                    }) {
                        existing.max[1] = y + 1;
                    } else {
                        boxes[count] = ShapeBox { min, max };
                        count += 1;
                    }
                }
            }
        }

        // Vanilla adds the stair's full base before the step and any corner
        // fill. Largest component first preserves that order for all 16 states.
        for left in 0..count {
            for right in (left + 1)..count {
                let volume = |shape_box: ShapeBox| {
                    (shape_box.max[0] - shape_box.min[0])
                        * (shape_box.max[1] - shape_box.min[1])
                        * (shape_box.max[2] - shape_box.min[2])
                };
                if volume(boxes[right]) > volume(boxes[left]) {
                    boxes.swap(left, right);
                }
            }
        }
        (boxes, count)
    }
}

pub(crate) fn shape_for_state(
    chunks: &ChunkStore,
    position: BlockPos,
    state: BlockState,
) -> Result<BlockShape, ChunkMeshError> {
    shape_for_mesh_world(
        &MeshWorld::new(chunks, position.chunk(), None),
        position,
        state,
    )
}

/// Returns the original PaneBlock's state-dependent local collision/selection
/// bounds. In 1.5.2 an isolated pane expands to the whole block; each attached
/// cardinal edge extends only along that axis.
pub(crate) fn pane_bounds_for_state(
    chunks: &ChunkStore,
    position: BlockPos,
    state: BlockState,
) -> Result<([f64; 3], [f64; 3]), ChunkMeshError> {
    let world = MeshWorld::new(chunks, position.chunk(), None);
    pane_bounds_for_world(&world, position, state)
}

fn shape_for_mesh_world(
    world: &MeshWorld<'_>,
    position: BlockPos,
    state: BlockState,
) -> Result<BlockShape, ChunkMeshError> {
    let shape = match state.legacy_id().raw() {
        0 | 6 | 8..=11 | 31 | 37 | 38 | 50 | 83 | 85 | 101 | 102 | 113 => BlockShape::EMPTY,
        78 if state.metadata() <= 7 => BlockShape::EMPTY,
        1
        | 2
        | 3
        | 4
        | 5
        | 7
        | 12..=17
        | 19
        | 20
        | 21
        | 22
        | 24
        | 35
        | 39
        | 40
        | 41
        | 42
        | 43
        | 45
        | 46
        | 47
        | 48
        | 49
        | 56
        | 57
        | 58
        | 73
        | 74
        | 79
        | 80
        | 82
        | 87..=89
        | 98
        | 112
        | 133
        | 152
        | 155 => BlockShape::FULL,
        125 if state.metadata() <= 3 => BlockShape::FULL,
        126 if state.metadata() & 0x07 <= 3 && state.metadata() & 0x08 == 0 => {
            BlockShape::LOWER_SLAB
        }
        126 if state.metadata() & 0x07 <= 3 => BlockShape::UPPER_SLAB,
        44 if state.metadata() & 0x08 == 0 => BlockShape::LOWER_SLAB,
        44 => BlockShape::UPPER_SLAB,
        id if is_stair_id(id) => stair_shape(world, position, state)?,
        _ => return Err(ChunkMeshError::UnsupportedBlockState(state)),
    };
    Ok(shape)
}

fn crossed_plant_material(state: BlockState) -> Option<(TextureTile, u32)> {
    match state.legacy_id().raw() {
        6 | 37 | 38 => Some((
            TextureTile::for_block_state_face(state, BlockTextureFace::Side)?,
            0xffff_ffff,
        )),
        31 => {
            // TallPlantBlock stores dead bush, tall grass, then fern. Metadata
            // above the icon list clamps to the first sprite in 1.5.2.
            let texture = match state.metadata() {
                1 => TextureTile::TallGrass,
                2 => TextureTile::Fern,
                _ => TextureTile::DeadBush,
            };
            let color = if state.metadata() == 0 {
                0xffff_ffff
            } else {
                0xff7cbd6b
            };
            Some((texture, color))
        }
        83 => Some((TextureTile::Reeds, 0xffff_ffff)),
        _ => None,
    }
}

fn append_torch(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    block: BlockPos,
    origin: BlockPos,
    metadata: u8,
    light_color: u32,
) -> Result<(), ChunkMeshError> {
    const HALF_WIDTH: f64 = 0.0625;
    const SHAFT_HEIGHT: f64 = 0.625;
    const TRIANGLE_ORDER: [usize; 6] = [0, 1, 2, 0, 2, 3];

    let new_len = vertices
        .len()
        .checked_add(24)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    vertices
        .try_reserve(24)
        .map_err(|_| ChunkMeshError::AllocationFailed)?;

    let (x_offset, y_offset, z_offset, lean_x, lean_z) = match metadata {
        1 => (-0.1, 0.2, 0.0, -0.4, 0.0),
        2 => (0.1, 0.2, 0.0, 0.4, 0.0),
        3 => (0.0, 0.2, -0.1, 0.0, -0.4),
        4 => (0.0, 0.2, 0.1, 0.0, 0.4),
        _ => (0.0, 0.0, 0.0, 0.0, 0.0),
    };
    let x_center = f64::from(block.x - origin.x) + x_offset + 0.5;
    let y_base = f64::from(block.y - origin.y) + y_offset;
    let z_center = f64::from(block.z - origin.z) + z_offset + 0.5;
    let top_x = x_center + lean_x * (1.0 - SHAFT_HEIGHT);
    let top_z = z_center + lean_z * (1.0 - SHAFT_HEIGHT);
    let u7 = 7.0 / 16.0;
    let u9 = 9.0 / 16.0;
    let v6 = 6.0 / 16.0;
    let v8 = 8.0 / 16.0;
    let v13 = 13.0 / 16.0;
    let v15 = 15.0 / 16.0;

    // These four quads follow BlockRenderer's type-2 torch routine: top and
    // bottom end faces, then the two opposed textured side faces.
    let quads = [
        [
            (
                [
                    top_x - HALF_WIDTH,
                    y_base + SHAFT_HEIGHT,
                    top_z - HALF_WIDTH,
                ],
                [u7, v6],
            ),
            (
                [
                    top_x - HALF_WIDTH,
                    y_base + SHAFT_HEIGHT,
                    top_z + HALF_WIDTH,
                ],
                [u7, v8],
            ),
            (
                [
                    top_x + HALF_WIDTH,
                    y_base + SHAFT_HEIGHT,
                    top_z + HALF_WIDTH,
                ],
                [u9, v8],
            ),
            (
                [
                    top_x + HALF_WIDTH,
                    y_base + SHAFT_HEIGHT,
                    top_z - HALF_WIDTH,
                ],
                [u9, v6],
            ),
        ],
        [
            (
                [
                    x_center + lean_x + HALF_WIDTH,
                    y_base,
                    z_center + lean_z - HALF_WIDTH,
                ],
                [u9, v13],
            ),
            (
                [
                    x_center + lean_x + HALF_WIDTH,
                    y_base,
                    z_center + lean_z + HALF_WIDTH,
                ],
                [u9, v15],
            ),
            (
                [
                    x_center + lean_x - HALF_WIDTH,
                    y_base,
                    z_center + lean_z + HALF_WIDTH,
                ],
                [u7, v15],
            ),
            (
                [
                    x_center + lean_x - HALF_WIDTH,
                    y_base,
                    z_center + lean_z - HALF_WIDTH,
                ],
                [u7, v13],
            ),
        ],
        [
            (
                [x_center - HALF_WIDTH, y_base + 1.0, z_center - HALF_WIDTH],
                [0.0, 0.0],
            ),
            (
                [
                    x_center - HALF_WIDTH + lean_x,
                    y_base,
                    z_center - HALF_WIDTH + lean_z,
                ],
                [0.0, 1.0],
            ),
            (
                [
                    x_center - HALF_WIDTH + lean_x,
                    y_base,
                    z_center + HALF_WIDTH + lean_z,
                ],
                [1.0, 1.0],
            ),
            (
                [x_center - HALF_WIDTH, y_base + 1.0, z_center + HALF_WIDTH],
                [1.0, 0.0],
            ),
        ],
        [
            (
                [x_center + HALF_WIDTH, y_base + 1.0, z_center + HALF_WIDTH],
                [1.0, 0.0],
            ),
            (
                [
                    x_center + HALF_WIDTH + lean_x,
                    y_base,
                    z_center + HALF_WIDTH + lean_z,
                ],
                [1.0, 1.0],
            ),
            (
                [
                    x_center + HALF_WIDTH + lean_x,
                    y_base,
                    z_center - HALF_WIDTH + lean_z,
                ],
                [0.0, 1.0],
            ),
            (
                [x_center + HALF_WIDTH, y_base + 1.0, z_center - HALF_WIDTH],
                [0.0, 0.0],
            ),
        ],
    ];

    for quad in quads {
        for corner in TRIANGLE_ORDER {
            let (position, uv) = quad[corner];
            vertices.push(MeshVertex {
                position: [position[0] as f32, position[1] as f32, position[2] as f32],
                uv,
                texture: TextureTile::Torch,
                color: light_color,
            });
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct LocalBlockAabb {
    pub(crate) min: [f64; 3],
    pub(crate) max: [f64; 3],
}

impl LocalBlockAabb {
    const EMPTY: Self = Self {
        min: [0.0; 3],
        max: [0.0; 3],
    };

    const fn new(min: [f64; 3], max: [f64; 3]) -> Self {
        Self { min, max }
    }
}

#[derive(Clone, Copy)]
struct FenceConnections {
    west: bool,
    east: bool,
    north: bool,
    south: bool,
}

fn fence_connections(
    world: &MeshWorld<'_>,
    block: BlockPos,
    fence_id: u16,
) -> Result<FenceConnections, ChunkMeshError> {
    Ok(FenceConnections {
        west: fence_connects_to(world, block, fence_id, (-1, 0, 0))?,
        east: fence_connects_to(world, block, fence_id, (1, 0, 0))?,
        north: fence_connects_to(world, block, fence_id, (0, 0, -1))?,
        south: fence_connects_to(world, block, fence_id, (0, 0, 1))?,
    })
}

fn fence_connects_to(
    world: &MeshWorld<'_>,
    block: BlockPos,
    fence_id: u16,
    offset: (i32, i32, i32),
) -> Result<bool, ChunkMeshError> {
    let neighbor = block
        .offset_checked(offset.0, offset.1, offset.2)
        .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
    match world.block(neighbor) {
        BlockQuery::Loaded(state) => {
            let id = state.legacy_id().raw();
            Ok(legacy_fence_connects_to_neighbor(fence_id, id))
        }
        BlockQuery::Unloaded | BlockQuery::OutOfBounds => Ok(false),
        BlockQuery::StorageError => Err(ChunkMeshError::StorageError),
    }
}

fn fence_bounds(connections: FenceConnections) -> LocalBlockAabb {
    LocalBlockAabb::new(
        [
            if connections.west { 0.0 } else { 0.375 },
            0.0,
            if connections.north { 0.0 } else { 0.375 },
        ],
        [
            if connections.east { 1.0 } else { 0.625 },
            1.0,
            if connections.south { 1.0 } else { 0.625 },
        ],
    )
}

fn fence_collision_boxes(connections: FenceConnections) -> ([LocalBlockAabb; 5], usize) {
    let mut boxes = [LocalBlockAabb::EMPTY; 5];
    boxes[0] = LocalBlockAabb::new([0.375, 0.0, 0.375], [0.625, 1.0, 0.625]);
    let mut count = 1;
    let x_rail = connections.west || connections.east;
    let z_rail = connections.north || connections.south;
    let x_rail = x_rail || !z_rail;

    if x_rail {
        let min_x = if connections.west { 0.0 } else { 0.4375 };
        let max_x = if connections.east { 1.0 } else { 0.5625 };
        boxes[count] = LocalBlockAabb::new([min_x, 0.75, 0.4375], [max_x, 0.9375, 0.5625]);
        count += 1;
    }
    if z_rail {
        let min_z = if connections.north { 0.0 } else { 0.4375 };
        let max_z = if connections.south { 1.0 } else { 0.5625 };
        boxes[count] = LocalBlockAabb::new([0.4375, 0.75, min_z], [0.5625, 0.9375, max_z]);
        count += 1;
    }
    if x_rail {
        let min_x = if connections.west { 0.0 } else { 0.4375 };
        let max_x = if connections.east { 1.0 } else { 0.5625 };
        boxes[count] = LocalBlockAabb::new([min_x, 0.375, 0.4375], [max_x, 0.5625, 0.5625]);
        count += 1;
    }
    if z_rail {
        let min_z = if connections.north { 0.0 } else { 0.4375 };
        let max_z = if connections.south { 1.0 } else { 0.5625 };
        boxes[count] = LocalBlockAabb::new([0.4375, 0.375, min_z], [0.5625, 0.5625, max_z]);
        count += 1;
    }
    (boxes, count)
}

/// Returns the original FenceBlock bounds used for block selection.
pub(crate) fn fence_bounds_for_state(
    chunks: &ChunkStore,
    position: BlockPos,
    state: BlockState,
) -> Result<LocalBlockAabb, ChunkMeshError> {
    let world = MeshWorld::new(chunks, position.chunk(), None);
    Ok(fence_bounds(fence_connections(
        &world,
        position,
        state.legacy_id().raw(),
    )?))
}

/// Returns the original post and rail collision boxes in block-local coordinates.
pub(crate) fn fence_collision_boxes_for_state(
    chunks: &ChunkStore,
    position: BlockPos,
    state: BlockState,
) -> Result<([LocalBlockAabb; 5], usize), ChunkMeshError> {
    let world = MeshWorld::new(chunks, position.chunk(), None);
    Ok(fence_collision_boxes(fence_connections(
        &world,
        position,
        state.legacy_id().raw(),
    )?))
}

fn append_fence(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    world: &MeshWorld<'_>,
    block: BlockPos,
    origin: BlockPos,
    state: BlockState,
    light_color: u32,
) -> Result<(), ChunkMeshError> {
    let texture = match state.legacy_id().raw() {
        85 => TextureTile::Fence,
        113 => TextureTile::NetherFence,
        _ => return Err(ChunkMeshError::UnsupportedBlockTexture(state)),
    };
    let connections = fence_connections(world, block, state.legacy_id().raw())?;
    let (boxes, count) = fence_collision_boxes(connections);
    for bounds in boxes.into_iter().take(count) {
        append_fence_box(
            vertices,
            vertex_budget,
            block,
            origin,
            bounds,
            texture,
            light_color,
        )?;
    }
    Ok(())
}

fn append_fence_box(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    block: BlockPos,
    origin: BlockPos,
    bounds: LocalBlockAabb,
    texture: TextureTile,
    light_color: u32,
) -> Result<(), ChunkMeshError> {
    append_local_aabb_mesh(
        vertices,
        vertex_budget,
        block,
        origin,
        LocalAabbMeshStyle {
            bounds,
            texture,
            skip_faces: [false; 6],
            light_color,
        },
    )
}

fn append_snow_layer(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    world: &MeshWorld<'_>,
    block: BlockPos,
    origin: BlockPos,
    state: BlockState,
    light_color: u32,
) -> Result<(), ChunkMeshError> {
    let metadata = state.metadata();
    if metadata > 7 {
        return Err(ChunkMeshError::UnsupportedBlockState(state));
    }
    let height = f64::from(metadata + 1) / 8.0;
    let mut skip_faces = [false; 6];
    for (face_index, face) in BlockFace::ALL.into_iter().enumerate() {
        // SnowLayerBlock.shouldRenderFace always returns true for its upper
        // face in Java 1.5.2, including metadata 7.
        if matches!(face, BlockFace::Up) {
            continue;
        }
        let (dx, dy, dz) = face.offset();
        let neighbor = block
            .offset_checked(dx, dy, dz)
            .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
        skip_faces[face_index] = match world.block(neighbor) {
            BlockQuery::Loaded(neighbor_state) => snow_neighbor_is_normal_cube(neighbor_state),
            BlockQuery::Unloaded | BlockQuery::OutOfBounds => false,
            BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
        };
    }
    append_local_aabb_mesh(
        vertices,
        vertex_budget,
        block,
        origin,
        LocalAabbMeshStyle {
            bounds: LocalBlockAabb {
                min: [0.0; 3],
                max: [1.0, height, 1.0],
            },
            texture: TextureTile::Snow,
            skip_faces,
            light_color,
        },
    )
}

fn snow_neighbor_is_normal_cube(state: BlockState) -> bool {
    legacy_block_is_solid_render(state.legacy_id().raw())
}

fn legacy_block_is_solid_render(id: u16) -> bool {
    matches!(
        id,
        1..=5
            | 7
            | 12..=19
            | 21..=25
            | 35
            | 41..=43
            | 45..=49
            | 56..=58
            | 61..=62
            | 73..=74
            | 80
            | 82
            | 84
            | 86..=89
            | 91
            | 95
            | 97..=100
            | 103
            | 110
            | 112
            | 121
            | 123..=125
            | 129
            | 133
            | 137
            | 152..=153
            | 155
            | 158
    )
}

#[cfg(test)]
mod snow_solid_render_tests {
    use super::{
        BlockState, legacy_fence_connects_to_neighbor, legacy_fence_solid_cube_neighbor,
        liquid_height_material_is_non_solid, pane_neighbor_connects, snow_neighbor_is_normal_cube,
    };

    const JAVA_1_5_2_SOLID_RENDER_IDS: &[u16] = &[
        1, 2, 3, 4, 5, 7, 12, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 24, 25, 35, 41, 42, 43, 45,
        46, 47, 48, 49, 56, 57, 58, 61, 62, 73, 74, 80, 82, 84, 86, 87, 88, 89, 91, 95, 97, 98, 99,
        100, 103, 110, 112, 121, 123, 124, 125, 129, 133, 137, 152, 153, 155, 158,
    ];

    const JAVA_1_5_2_FENCE_SOLID_CUBE_IDS: &[u16] = &[
        1, 2, 3, 4, 5, 7, 12, 13, 14, 15, 16, 17, 19, 21, 22, 23, 24, 25, 35, 41, 42, 43, 45, 47,
        48, 49, 52, 56, 57, 58, 61, 62, 73, 74, 80, 82, 84, 87, 88, 95, 97, 98, 99, 100, 110, 112,
        120, 121, 123, 124, 125, 129, 133, 137, 152, 153, 155, 158,
    ];

    #[test]
    fn fence_solid_cube_predicate_matches_the_java_152_block_registry() {
        for id in 0_u16..=255 {
            let expected = JAVA_1_5_2_FENCE_SOLID_CUBE_IDS.contains(&id);
            assert_eq!(
                legacy_fence_solid_cube_neighbor(id),
                expected,
                "legacy block ID {id}"
            );
        }
    }

    #[test]
    fn fence_connectivity_matches_the_java_152_registry_for_both_families() {
        for fence_id in [85_u16, 113] {
            for neighbor_id in 0_u16..=255 {
                let expected = neighbor_id == fence_id
                    || neighbor_id == 107
                    || JAVA_1_5_2_FENCE_SOLID_CUBE_IDS.contains(&neighbor_id);
                assert_eq!(
                    legacy_fence_connects_to_neighbor(fence_id, neighbor_id),
                    expected,
                    "fence ID {fence_id}, neighbor ID {neighbor_id}"
                );
            }
        }
    }

    #[test]
    fn snow_neighbor_predicate_matches_the_java_152_block_registry() {
        for id in 0_u16..=255 {
            let expected = JAVA_1_5_2_SOLID_RENDER_IDS.contains(&id);
            for metadata in [0_u16, 1, 7, 15] {
                let state = BlockState::from_raw(id | (metadata << 12));
                assert_eq!(
                    snow_neighbor_is_normal_cube(state),
                    expected,
                    "legacy block ID {id}, metadata {metadata}"
                );
            }
        }
    }

    #[test]
    fn pane_neighbor_connectivity_matches_the_java_152_registry() {
        for pane_id in [101_u16, 102] {
            for id in 0_u16..=255 {
                let expected =
                    id == pane_id || id == 20 || JAVA_1_5_2_SOLID_RENDER_IDS.contains(&id);
                let actual = pane_neighbor_connects(pane_id, id);
                assert_eq!(actual, expected, "pane ID {pane_id}, neighbor ID {id}");
            }
        }
    }

    #[test]
    fn liquid_corner_material_predicate_matches_the_java_152_registry() {
        let mut checked = 0;
        for line in include_str!("../tests/fixtures/mc152_fluid_material_solid_v1.tsv").lines() {
            let mut fields = line.split('\t');
            assert_eq!(fields.next(), Some("BLOCK"));
            let id = fields.next().unwrap().parse::<u16>().unwrap();
            let registered = fields.next().unwrap() == "1";
            let solid = fields.next().unwrap() == "1";
            if !registered {
                continue;
            }
            assert_eq!(
                liquid_height_material_is_non_solid(BlockState::from_raw(id)),
                !solid,
                "legacy block ID {id}"
            );
            checked += 1;
        }
        assert!(
            checked >= 150,
            "fixture covered only {checked} vanilla blocks"
        );
    }
}

#[derive(Clone, Copy)]
struct LocalAabbMeshStyle {
    bounds: LocalBlockAabb,
    texture: TextureTile,
    skip_faces: [bool; 6],
    light_color: u32,
}

fn append_local_aabb_mesh(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    block: BlockPos,
    origin: BlockPos,
    style: LocalAabbMeshStyle,
) -> Result<(), ChunkMeshError> {
    let LocalAabbMeshStyle {
        bounds,
        texture,
        skip_faces,
        light_color,
    } = style;
    let needed_vertices = skip_faces
        .iter()
        .filter(|skip| !**skip)
        .count()
        .checked_mul(6)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    let new_len = vertices
        .len()
        .checked_add(needed_vertices)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    vertices
        .try_reserve(needed_vertices)
        .map_err(|_| ChunkMeshError::AllocationFailed)?;

    let min = bounds.min.map(|value| value as f32);
    let max = bounds.max.map(|value| value as f32);
    let corners = |face: BlockFace| match face {
        BlockFace::West => [
            [min[0], min[1], min[2]],
            [min[0], min[1], max[2]],
            [min[0], max[1], max[2]],
            [min[0], max[1], min[2]],
        ],
        BlockFace::East => [
            [max[0], min[1], max[2]],
            [max[0], min[1], min[2]],
            [max[0], max[1], min[2]],
            [max[0], max[1], max[2]],
        ],
        BlockFace::Down => [
            [min[0], min[1], max[2]],
            [min[0], min[1], min[2]],
            [max[0], min[1], min[2]],
            [max[0], min[1], max[2]],
        ],
        BlockFace::Up => [
            [min[0], max[1], min[2]],
            [min[0], max[1], max[2]],
            [max[0], max[1], max[2]],
            [max[0], max[1], min[2]],
        ],
        BlockFace::North => [
            [max[0], min[1], min[2]],
            [min[0], min[1], min[2]],
            [min[0], max[1], min[2]],
            [max[0], max[1], min[2]],
        ],
        BlockFace::South => [
            [min[0], min[1], max[2]],
            [max[0], min[1], max[2]],
            [max[0], max[1], max[2]],
            [min[0], max[1], max[2]],
        ],
    };
    let base = [
        (block.x - origin.x) as f32,
        (block.y - origin.y) as f32,
        (block.z - origin.z) as f32,
    ];
    for (face_index, face) in BlockFace::ALL.into_iter().enumerate() {
        if skip_faces[face_index] {
            continue;
        }
        let points = corners(face);
        let (u_axis, v_axis) = face.tile_axes();
        let u_scale = max[u_axis] - min[u_axis];
        let v_scale = max[v_axis] - min[v_axis];
        for corner_index in [0, 1, 2, 0, 2, 3] {
            let point = points[corner_index];
            let uv = if texture == TextureTile::Snow {
                match face {
                    BlockFace::West => [point[2], 1.0 - point[1]],
                    BlockFace::East => [1.0 - point[2], point[1]],
                    BlockFace::Down | BlockFace::Up => [point[0], point[2]],
                    BlockFace::North => [1.0 - point[0], 1.0 - point[1]],
                    BlockFace::South => [point[0], 1.0 - point[1]],
                }
            } else {
                [
                    (point[u_axis] - min[u_axis]) / u_scale,
                    1.0 - (point[v_axis] - min[v_axis]) / v_scale,
                ]
            };
            vertices.push(MeshVertex {
                position: [base[0] + point[0], base[1] + point[1], base[2] + point[2]],
                uv,
                texture,
                color: light_color,
            });
        }
    }
    Ok(())
}

fn pane_connects_to(
    world: &MeshWorld<'_>,
    block: BlockPos,
    pane_id: u16,
    offset: (i32, i32, i32),
) -> Result<bool, ChunkMeshError> {
    let neighbor = block
        .offset_checked(offset.0, offset.1, offset.2)
        .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
    match world.block(neighbor) {
        BlockQuery::Loaded(state) => {
            let id = state.legacy_id().raw();
            Ok(pane_neighbor_connects(pane_id, id))
        }
        BlockQuery::Unloaded | BlockQuery::OutOfBounds => Ok(false),
        BlockQuery::StorageError => Err(ChunkMeshError::StorageError),
    }
}

fn pane_bounds_for_world(
    world: &MeshWorld<'_>,
    block: BlockPos,
    state: BlockState,
) -> Result<([f64; 3], [f64; 3]), ChunkMeshError> {
    let pane_id = state.legacy_id().raw();
    let north = pane_connects_to(world, block, pane_id, (0, 0, -1))?;
    let south = pane_connects_to(world, block, pane_id, (0, 0, 1))?;
    let west = pane_connects_to(world, block, pane_id, (-1, 0, 0))?;
    let east = pane_connects_to(world, block, pane_id, (1, 0, 0))?;
    let has_neighbor = north || south || west || east;

    let min = [
        if !has_neighbor || west { 0.0 } else { 0.4375 },
        0.0,
        if !has_neighbor || north { 0.0 } else { 0.4375 },
    ];
    let max = [
        if !has_neighbor || east { 1.0 } else { 0.5625 },
        1.0,
        if !has_neighbor || south { 1.0 } else { 0.5625 },
    ];
    Ok((min, max))
}

fn pane_neighbor_connects(pane_id: u16, neighbor_id: u16) -> bool {
    neighbor_id == pane_id || neighbor_id == 20 || legacy_block_is_solid_render(neighbor_id)
}

fn legacy_fence_connects_to_neighbor(fence_id: u16, neighbor_id: u16) -> bool {
    neighbor_id == fence_id || neighbor_id == 107 || legacy_fence_solid_cube_neighbor(neighbor_id)
}

fn legacy_fence_solid_cube_neighbor(id: u16) -> bool {
    matches!(
        id,
        1..=5
            | 7
            | 12..=17
            | 19
            | 21..=25
            | 35
            | 41..=43
            | 45
            | 47..=49
            | 52
            | 56..=58
            | 61..=62
            | 73..=74
            | 80
            | 82
            | 84
            | 87..=88
            | 95
            | 97..=100
            | 110
            | 112
            | 120..=121
            | 123..=125
            | 129
            | 133
            | 137
            | 152..=153
            | 155
            | 158
    )
}

fn pane_face_occluded(
    world: &MeshWorld<'_>,
    block: BlockPos,
    pane_id: u16,
    offset: (i32, i32, i32),
) -> Result<bool, ChunkMeshError> {
    let neighbor = block
        .offset_checked(offset.0, offset.1, offset.2)
        .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
    match world.block(neighbor) {
        BlockQuery::Loaded(state) => {
            let id = state.legacy_id().raw();
            Ok(id == pane_id || legacy_block_is_solid_render(id))
        }
        BlockQuery::Unloaded => Ok(false),
        BlockQuery::OutOfBounds => Ok(true),
        BlockQuery::StorageError => Err(ChunkMeshError::StorageError),
    }
}

fn fill_pane_cells(
    occupied: &mut [[bool; 16]; 16],
    z_start: usize,
    z_end: usize,
    x_start: usize,
    x_end: usize,
) {
    for row in occupied.iter_mut().skip(z_start).take(z_end - z_start) {
        row[x_start..x_end].fill(true);
    }
}

fn append_pane(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    world: &MeshWorld<'_>,
    block: BlockPos,
    origin: BlockPos,
    state: BlockState,
    light_color: u32,
) -> Result<(), ChunkMeshError> {
    let pane_id = state.legacy_id().raw();
    let west = pane_connects_to(world, block, pane_id, (-1, 0, 0))?;
    let east = pane_connects_to(world, block, pane_id, (1, 0, 0))?;
    let north = pane_connects_to(world, block, pane_id, (0, 0, -1))?;
    let south = pane_connects_to(world, block, pane_id, (0, 0, 1))?;

    // The 1.5.2 pane bounds use a two-pixel-wide strip centered in the block.
    // Cardinal connections extend only that strip to the connected edge.
    let mut occupied = [[false; 16]; 16];
    fill_pane_cells(&mut occupied, 7, 9, 7, 9);
    if west {
        fill_pane_cells(&mut occupied, 7, 9, 0, 9);
    }
    if east {
        fill_pane_cells(&mut occupied, 7, 9, 7, 16);
    }
    if north {
        fill_pane_cells(&mut occupied, 0, 9, 7, 9);
    }
    if south {
        fill_pane_cells(&mut occupied, 7, 16, 7, 9);
    }

    let top_occluded = pane_face_occluded(world, block, pane_id, (0, 1, 0))?;
    let bottom_occluded = pane_face_occluded(world, block, pane_id, (0, -1, 0))?;
    if !bottom_occluded {
        append_pane_cap(
            vertices,
            vertex_budget,
            BlockMeshContext {
                block,
                state,
                origin,
                light_color,
            },
            &occupied,
            BlockFace::Down,
            0,
        )?;
    }
    if !top_occluded {
        append_pane_cap(
            vertices,
            vertex_budget,
            BlockMeshContext {
                block,
                state,
                origin,
                light_color,
            },
            &occupied,
            BlockFace::Up,
            16,
        )?;
    }

    let context = BlockMeshContext {
        block,
        state,
        origin,
        light_color,
    };
    for x in 0..=16 {
        if (x == 0 && west) || (x == 16 && east) {
            continue;
        }
        append_pane_side_runs(
            vertices,
            vertex_budget,
            context,
            &occupied,
            BlockFace::West,
            x,
        )?;
        append_pane_side_runs(
            vertices,
            vertex_budget,
            context,
            &occupied,
            BlockFace::East,
            x,
        )?;
    }
    for z in 0..=16 {
        if (z == 0 && north) || (z == 16 && south) {
            continue;
        }
        append_pane_side_runs(
            vertices,
            vertex_budget,
            context,
            &occupied,
            BlockFace::North,
            z,
        )?;
        append_pane_side_runs(
            vertices,
            vertex_budget,
            context,
            &occupied,
            BlockFace::South,
            z,
        )?;
    }
    Ok(())
}

fn append_pane_cap(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    context: BlockMeshContext,
    occupied: &[[bool; 16]; 16],
    face: BlockFace,
    plane: u8,
) -> Result<(), ChunkMeshError> {
    let mut visited = [[false; 16]; 16];
    for z0 in 0..16 {
        for x0 in 0..16 {
            if !occupied[z0][x0] || visited[z0][x0] {
                continue;
            }
            let mut width = 1;
            while x0 + width < 16 && occupied[z0][x0 + width] && !visited[z0][x0 + width] {
                width += 1;
            }
            let mut depth = 1;
            while z0 + depth < 16
                && (0..width)
                    .all(|dx| occupied[z0 + depth][x0 + dx] && !visited[z0 + depth][x0 + dx])
            {
                depth += 1;
            }
            for row in visited.iter_mut().skip(z0).take(depth) {
                for cell in row.iter_mut().skip(x0).take(width) {
                    *cell = true;
                }
            }
            append_pane_face_rect(
                vertices,
                vertex_budget,
                context,
                face,
                plane,
                (x0 as u8, (x0 + width) as u8, z0 as u8, (z0 + depth) as u8),
            )?;
        }
    }
    Ok(())
}

fn append_pane_side_runs(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    context: BlockMeshContext,
    occupied: &[[bool; 16]; 16],
    face: BlockFace,
    plane: u8,
) -> Result<(), ChunkMeshError> {
    let mut visible_cells = [false; 16];
    match face {
        BlockFace::West | BlockFace::East => {
            for (visible_cell, row) in visible_cells.iter_mut().zip(occupied.iter()) {
                let negative = plane > 0 && row[usize::from(plane - 1)];
                let positive = plane < 16 && row[usize::from(plane)];
                *visible_cell = match face {
                    BlockFace::West => positive && !negative,
                    BlockFace::East => negative && !positive,
                    _ => unreachable!(),
                };
            }
        }
        BlockFace::North | BlockFace::South => {
            let empty_row = [false; 16];
            let negative_row = if plane > 0 {
                &occupied[usize::from(plane - 1)]
            } else {
                &empty_row
            };
            let positive_row = if plane < 16 {
                &occupied[usize::from(plane)]
            } else {
                &empty_row
            };
            for (visible_cell, (negative, positive)) in visible_cells
                .iter_mut()
                .zip(negative_row.iter().zip(positive_row))
            {
                *visible_cell = match face {
                    BlockFace::North => *positive && !*negative,
                    BlockFace::South => *negative && !*positive,
                    _ => unreachable!(),
                };
            }
        }
        _ => unreachable!(),
    }

    let mut run_start = None;
    for (along, visible) in visible_cells.iter().copied().enumerate() {
        if visible {
            run_start.get_or_insert(along);
        } else if let Some(start) = run_start.take() {
            let range = (start as u8, along as u8, 0, 16);
            append_pane_face_rect(vertices, vertex_budget, context, face, plane, range)?;
        }
    }
    if let Some(start) = run_start {
        let range = (start as u8, 16, 0, 16);
        append_pane_face_rect(vertices, vertex_budget, context, face, plane, range)?;
    }
    Ok(())
}

fn append_pane_face_rect(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    context: BlockMeshContext,
    face: BlockFace,
    plane: u8,
    (u0, u1, v0, v1): (u8, u8, u8, u8),
) -> Result<(), ChunkMeshError> {
    let new_len = vertices
        .len()
        .checked_add(6)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    vertices
        .try_reserve(6)
        .map_err(|_| ChunkMeshError::AllocationFailed)?;
    let texture = texture_for_block_face(context.state, face)
        .ok_or(ChunkMeshError::UnsupportedBlockTexture(context.state))?;

    let u0 = f32::from(u0) / 16.0;
    let u1 = f32::from(u1) / 16.0;
    let v0 = f32::from(v0) / 16.0;
    let v1 = f32::from(v1) / 16.0;
    let plane = f32::from(plane) / 16.0;
    let corners = match face {
        BlockFace::West => [
            [plane, v0, u0],
            [plane, v0, u1],
            [plane, v1, u1],
            [plane, v1, u0],
        ],
        BlockFace::East => [
            [plane, v0, u1],
            [plane, v0, u0],
            [plane, v1, u0],
            [plane, v1, u1],
        ],
        BlockFace::Down => [
            [u0, plane, v1],
            [u0, plane, v0],
            [u1, plane, v0],
            [u1, plane, v1],
        ],
        BlockFace::Up => [
            [u0, plane, v0],
            [u0, plane, v1],
            [u1, plane, v1],
            [u1, plane, v0],
        ],
        BlockFace::North => [
            [u1, v0, plane],
            [u0, v0, plane],
            [u0, v1, plane],
            [u1, v1, plane],
        ],
        BlockFace::South => [
            [u0, v0, plane],
            [u1, v0, plane],
            [u1, v1, plane],
            [u0, v1, plane],
        ],
    };
    let base = [
        (context.block.x - context.origin.x) as f32,
        (context.block.y - context.origin.y) as f32,
        (context.block.z - context.origin.z) as f32,
    ];
    let u_extent = u1 - u0;
    let v_extent = v1 - v0;
    let uvs = [
        [0.0, v_extent],
        [u_extent, v_extent],
        [u_extent, 0.0],
        [0.0, 0.0],
    ];
    for corner_index in [0, 1, 2, 0, 2, 3] {
        let corner = corners[corner_index];
        vertices.push(MeshVertex {
            position: [
                base[0] + corner[0],
                base[1] + corner[1],
                base[2] + corner[2],
            ],
            uv: uvs[corner_index],
            texture,
            color: context.light_color,
        });
    }
    Ok(())
}

fn append_crossed_plant(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    block: BlockPos,
    origin: BlockPos,
    texture: TextureTile,
    color: u32,
    random_offset: bool,
) -> Result<(), ChunkMeshError> {
    const WIDTH: f64 = 0.45;
    const TRIANGLE_ORDER: [usize; 6] = [0, 1, 2, 0, 2, 3];
    const REVERSED_TRIANGLE_ORDER: [usize; 6] = [0, 3, 2, 0, 2, 1];
    const UVS: [[f32; 2]; 4] = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];

    let new_len = vertices
        .len()
        .checked_add(24)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    vertices
        .try_reserve(24)
        .map_err(|_| ChunkMeshError::AllocationFailed)?;

    // BlockRenderer.tesselateCross offsets only the registered tallgrass block.
    // Keep Java's i32 multiplication, i64 wrapping and f32 division order.
    let (x_jitter, y_jitter, z_jitter) = if random_offset {
        let mut hash = (block.x.wrapping_mul(3_129_871) as i64)
            ^ i64::from(block.z).wrapping_mul(116_129_781)
            ^ i64::from(block.y);
        hash = hash
            .wrapping_mul(hash)
            .wrapping_mul(42_317_861)
            .wrapping_add(hash.wrapping_mul(11));
        let component = |shift| ((hash >> shift) & 15_i64) as f32 / 15.0;
        (
            (f64::from(component(16)) - 0.5) * 0.5,
            (f64::from(component(20)) - 1.0) * 0.2,
            (f64::from(component(24)) - 0.5) * 0.5,
        )
    } else {
        (0.0, 0.0, 0.0)
    };
    let x = f64::from(block.x - origin.x) + x_jitter;
    let y = f64::from(block.y - origin.y) + y_jitter;
    let z = f64::from(block.z - origin.z) + z_jitter;
    let x_low = x + 0.5 - WIDTH;
    let x_high = x + 0.5 + WIDTH;
    let z_low = z + 0.5 - WIDTH;
    let z_high = z + 0.5 + WIDTH;
    let y_high = y + 1.0;
    let planes = [
        [
            [x_low, y_high, z_low],
            [x_low, y, z_low],
            [x_high, y, z_high],
            [x_high, y_high, z_high],
        ],
        [
            [x_high, y_high, z_low],
            [x_high, y, z_low],
            [x_low, y, z_high],
            [x_low, y_high, z_high],
        ],
    ];
    for corners in planes {
        for order in [TRIANGLE_ORDER, REVERSED_TRIANGLE_ORDER] {
            for index in order {
                vertices.push(MeshVertex {
                    position: [
                        corners[index][0] as f32,
                        corners[index][1] as f32,
                        corners[index][2] as f32,
                    ],
                    uv: UVS[index],
                    texture,
                    color,
                });
            }
        }
    }
    Ok(())
}

/// Resolves the legacy block selection shape separately from visual/collision
/// corner geometry. 1.5.2 stair ray tracing uses the straight orientation mask.
pub(crate) fn selection_shape_for_state(
    chunks: &ChunkStore,
    position: BlockPos,
    state: BlockState,
) -> Result<SelectionShape, ChunkMeshError> {
    let shape = if is_stair_id(state.legacy_id().raw()) {
        stair_selection_shape(state)
    } else if state.legacy_id().raw() == 50 {
        let (min, max) = torch_selection_bounds(state.metadata());
        return Ok(SelectionShape::LocalAabb { min, max });
    } else if state.legacy_id().raw() == 78 {
        if state.metadata() > 7 {
            return Err(ChunkMeshError::UnsupportedBlockState(state));
        }
        let height = f64::from(state.metadata() + 1) / 8.0;
        return Ok(SelectionShape::LocalAabb {
            min: [0.0; 3],
            max: [1.0, height, 1.0],
        });
    } else if matches!(state.legacy_id().raw(), 85 | 113) {
        let bounds = fence_bounds_for_state(chunks, position, state)?;
        return Ok(SelectionShape::LocalAabb {
            min: bounds.min,
            max: bounds.max,
        });
    } else if matches!(state.legacy_id().raw(), 101 | 102) {
        let (min, max) = pane_bounds_for_state(chunks, position, state)?;
        return Ok(SelectionShape::LocalAabb { min, max });
    } else {
        shape_for_state(chunks, position, state)?
    };
    Ok(SelectionShape::HalfCells(shape))
}

fn torch_selection_bounds(metadata: u8) -> ([f64; 3], [f64; 3]) {
    let (min, max) = match metadata & 7 {
        1 => ([0.0, 0.2_f32, 0.35_f32], [0.3_f32, 0.8_f32, 0.65_f32]),
        2 => ([0.7_f32, 0.2_f32, 0.35_f32], [1.0, 0.8_f32, 0.65_f32]),
        3 => ([0.35_f32, 0.2_f32, 0.0], [0.65_f32, 0.8_f32, 0.3_f32]),
        4 => ([0.35_f32, 0.2_f32, 0.7_f32], [0.65_f32, 0.8_f32, 1.0]),
        _ => ([0.4_f32, 0.0, 0.4_f32], [0.6_f32, 0.8_f32, 0.6_f32]),
    };
    (min.map(f64::from), max.map(f64::from))
}

fn stair_selection_shape(state: BlockState) -> BlockShape {
    let metadata = state.metadata();
    let upside_down = metadata & 4 != 0;
    let base = if upside_down { 0xf0 } else { 0x0f };
    let mut step = match metadata & 3 {
        0 => 0xa0,
        1 => 0x50,
        2 => 0xc0,
        _ => 0x30,
    };
    if upside_down {
        step >>= 4;
    }
    BlockShape(base | step)
}

// 1.5.2 registrations: oak, cobblestone, brick, stone brick, nether brick,
// sandstone, spruce, birch, jungle, and quartz stairs.
const fn is_stair_id(id: u16) -> bool {
    matches!(id, 53 | 67 | 108 | 109 | 114 | 128 | 134 | 135 | 136 | 156)
}

const fn stair_facing(orientation: u8) -> (i32, i32) {
    // Verified from the original 1.5.2 stair bounds: 0=+X, 1=-X, 2=+Z, 3=-Z.
    match orientation & 3 {
        0 => (1, 0),
        1 => (-1, 0),
        2 => (0, 1),
        _ => (0, -1),
    }
}

fn stair_shape(
    world: &MeshWorld<'_>,
    position: BlockPos,
    state: BlockState,
) -> Result<BlockShape, ChunkMeshError> {
    // Mirrors the original renderer's base, outer-corner, and inner-corner
    // bounds in the 2×2×2 half-cell representation.
    let metadata = state.metadata();
    let orientation = metadata & 3;
    let upside_down = metadata & 4 != 0;
    let base = if upside_down {
        BlockShape::UPPER_SLAB.0
    } else {
        BlockShape::LOWER_SLAB.0
    };
    let mut step = match orientation {
        0 => 0xa0,
        1 => 0x50,
        2 => 0xc0,
        _ => 0x30,
    };
    let step_y = if upside_down { 0 } else { 1 };
    if upside_down {
        step >>= 4;
    }

    let facing = stair_facing(orientation);
    let front = offset_horizontal(position, facing)?;
    if let Some(neighbor_orientation) = matching_stair_neighbor(world, front, metadata)?
        .filter(|neighbor_orientation| (orientation < 2) != (*neighbor_orientation < 2))
    {
        let neighbor_facing = stair_facing(neighbor_orientation);
        let blocker = offset_horizontal(position, (-neighbor_facing.0, -neighbor_facing.1))?;
        if !has_exact_stair_metadata(world, blocker, metadata)? {
            return Ok(BlockShape(
                base | stair_corner_bit(facing, neighbor_facing, step_y),
            ));
        }
    }

    let back = offset_horizontal(position, (-facing.0, -facing.1))?;
    let mut result = base | step;
    if let Some(neighbor_orientation) = matching_stair_neighbor(world, back, metadata)?
        .filter(|neighbor_orientation| (orientation < 2) != (*neighbor_orientation < 2))
    {
        let neighbor_facing = stair_facing(neighbor_orientation);
        let blocker = offset_horizontal(position, neighbor_facing)?;
        if !has_exact_stair_metadata(world, blocker, metadata)? {
            result |= stair_corner_bit((-facing.0, -facing.1), neighbor_facing, step_y);
        }
    }
    Ok(BlockShape(result))
}

fn offset_horizontal(
    position: BlockPos,
    direction: (i32, i32),
) -> Result<BlockPos, ChunkMeshError> {
    position
        .offset_checked(direction.0, 0, direction.1)
        .map_err(|_| ChunkMeshError::ArithmeticOverflow)
}

fn queried_state(
    world: &MeshWorld<'_>,
    position: BlockPos,
) -> Result<Option<BlockState>, ChunkMeshError> {
    match world.block(position) {
        BlockQuery::Loaded(state) => Ok(Some(state)),
        BlockQuery::Unloaded | BlockQuery::OutOfBounds => Ok(None),
        BlockQuery::StorageError => Err(ChunkMeshError::StorageError),
    }
}

fn matching_stair_neighbor(
    world: &MeshWorld<'_>,
    position: BlockPos,
    metadata: u8,
) -> Result<Option<u8>, ChunkMeshError> {
    let Some(state) = queried_state(world, position)? else {
        return Ok(None);
    };
    if is_stair_id(state.legacy_id().raw()) && state.metadata() & 4 == metadata & 4 {
        Ok(Some(state.metadata() & 3))
    } else {
        Ok(None)
    }
}

fn has_exact_stair_metadata(
    world: &MeshWorld<'_>,
    position: BlockPos,
    metadata: u8,
) -> Result<bool, ChunkMeshError> {
    Ok(queried_state(world, position)?
        .is_some_and(|state| is_stair_id(state.legacy_id().raw()) && state.metadata() == metadata))
}

const fn stair_corner_bit(facing: (i32, i32), side: (i32, i32), y: u8) -> u8 {
    let x = if facing.0 != 0 {
        (facing.0 > 0) as u8
    } else {
        (side.0 > 0) as u8
    };
    let z = if facing.1 != 0 {
        (facing.1 > 0) as u8
    } else {
        (side.1 > 0) as u8
    };
    1 << (y * 4 + z * 2 + x)
}

#[derive(Clone, Copy)]
enum BlockFace {
    West,
    East,
    Down,
    Up,
    North,
    South,
}

#[derive(Clone, Copy)]
struct BlockMeshContext {
    block: BlockPos,
    state: BlockState,
    origin: BlockPos,
    light_color: u32,
}

#[derive(Clone, Copy)]
struct FaceLightingContext<'a> {
    ambient_occlusion: Option<[f32; 4]>,
    corner_brightness: Option<[u32; 4]>,
    lightmap: Option<&'a [u32; 256]>,
}

impl BlockFace {
    const ALL: [Self; 6] = [
        Self::West,
        Self::East,
        Self::Down,
        Self::Up,
        Self::North,
        Self::South,
    ];

    const fn offset(self) -> (i32, i32, i32) {
        match self {
            Self::West => (-1, 0, 0),
            Self::East => (1, 0, 0),
            Self::Down => (0, -1, 0),
            Self::Up => (0, 1, 0),
            Self::North => (0, 0, -1),
            Self::South => (0, 0, 1),
        }
    }

    const fn normal_axis(self) -> usize {
        match self {
            Self::West | Self::East => 0,
            Self::Down | Self::Up => 1,
            Self::North | Self::South => 2,
        }
    }

    const fn tile_axes(self) -> (usize, usize) {
        match self {
            Self::West | Self::East => (2, 1),   // z, y
            Self::Down | Self::Up => (0, 2),     // x, z
            Self::North | Self::South => (0, 1), // x, y
        }
    }

    const fn is_positive(self) -> bool {
        matches!(self, Self::East | Self::Up | Self::South)
    }

    const fn planes(self) -> core::ops::RangeInclusive<u8> {
        if self.is_positive() { 1..=2 } else { 0..=1 }
    }

    const fn planes_for_shape(self, shape: BlockShape) -> core::ops::RangeInclusive<u8> {
        if shape.is_full() {
            let boundary = if self.is_positive() { 2 } else { 0 };
            boundary..=boundary
        } else {
            self.planes()
        }
    }

    const fn is_boundary_plane(self, plane: u8) -> bool {
        if self.is_positive() {
            plane == 2
        } else {
            plane == 0
        }
    }

    fn occupancy_across_plane(
        self,
        shape: BlockShape,
        neighbor: BlockShape,
        plane: u8,
        u: u8,
        v: u8,
    ) -> (bool, bool) {
        let normal = self.normal_axis();
        let (u_axis, v_axis) = self.tile_axes();
        let mut cell = [0; 3];
        cell[u_axis] = u;
        cell[v_axis] = v;

        let negative = if plane == 0 {
            cell[normal] = 1;
            neighbor
        } else {
            cell[normal] = plane - 1;
            shape
        }
        .occupied(cell[0], cell[1], cell[2]);

        let positive = if plane == 2 {
            cell[normal] = 0;
            neighbor
        } else {
            cell[normal] = plane;
            shape
        }
        .occupied(cell[0], cell[1], cell[2]);

        (negative, positive)
    }
}

fn append_visible_rectangles(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    context: BlockMeshContext,
    face: BlockFace,
    plane: u8,
    mut visible: [[bool; 2]; 2],
    lighting: FaceLightingContext<'_>,
) -> Result<(), ChunkMeshError> {
    for v0 in 0..2 {
        for u0 in 0..2 {
            if !visible[v0][u0] {
                continue;
            }

            let mut width = 1;
            while u0 + width < 2 && visible[v0][u0 + width] {
                width += 1;
            }
            let mut height = 1;
            while v0 + height < 2 && (0..width).all(|u| visible[v0 + height][u0 + u]) {
                height += 1;
            }
            for row in visible.iter_mut().skip(v0).take(height) {
                for tile in row.iter_mut().skip(u0).take(width) {
                    *tile = false;
                }
            }

            append_face_rect(
                vertices,
                vertex_budget,
                context,
                face,
                plane,
                (u0, u0 + width, v0, v0 + height),
                lighting,
            )?;
        }
    }
    Ok(())
}

fn append_face_rect(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    context: BlockMeshContext,
    face: BlockFace,
    plane: u8,
    (u0, u1, v0, v1): (usize, usize, usize, usize),
    lighting: FaceLightingContext<'_>,
) -> Result<(), ChunkMeshError> {
    let new_len = vertices
        .len()
        .checked_add(6)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    let texture = texture_for_block_face(context.state, face)
        .ok_or(ChunkMeshError::UnsupportedBlockTexture(context.state))?;

    let u0 = u0 as f32 * 0.5;
    let u1 = u1 as f32 * 0.5;
    let v0 = v0 as f32 * 0.5;
    let v1 = v1 as f32 * 0.5;
    let plane = f32::from(plane) * 0.5;
    let corners = match face {
        BlockFace::West => [
            [plane, v0, u0],
            [plane, v0, u1],
            [plane, v1, u1],
            [plane, v1, u0],
        ],
        BlockFace::East => [
            [plane, v0, u1],
            [plane, v0, u0],
            [plane, v1, u0],
            [plane, v1, u1],
        ],
        BlockFace::Down => [
            [u0, plane, v1],
            [u0, plane, v0],
            [u1, plane, v0],
            [u1, plane, v1],
        ],
        BlockFace::Up => [
            [u0, plane, v0],
            [u0, plane, v1],
            [u1, plane, v1],
            [u1, plane, v0],
        ],
        BlockFace::North => [
            [u1, v0, plane],
            [u0, v0, plane],
            [u0, v1, plane],
            [u1, v1, plane],
        ],
        BlockFace::South => [
            [u0, v0, plane],
            [u1, v0, plane],
            [u1, v1, plane],
            [u0, v1, plane],
        ],
    };
    let base = [
        (context.block.x - context.origin.x) as f32,
        (context.block.y - context.origin.y) as f32,
        (context.block.z - context.origin.z) as f32,
    ];
    let u_extent = u1 - u0;
    let v_extent = v1 - v0;
    let face_color = legacy_face_shade(face);
    let (u_axis, v_axis) = face.tile_axes();
    // Chunk-face positions use v=0 at the block's lower edge, while the
    // atlas is uploaded in top-to-bottom image row order (GU v=0 samples its
    // first row). Reverse V here so a block's upper edge samples the texture's
    // top row. Cutout meshes define their own top-down UV order separately.
    let uvs = [
        [0.0, v_extent],
        [u_extent, v_extent],
        [u_extent, 0.0],
        [0.0, 0.0],
    ];
    for corner_index in [0, 1, 2, 0, 2, 3] {
        let corner = corners[corner_index];
        let uv = horizontal_log_uv(context.state, face, corner).unwrap_or(uvs[corner_index]);
        let light_color = match (lighting.corner_brightness, lighting.lightmap) {
            (Some(brightness), Some(lightmap)) => sample_fractional_lightmap(
                lightmap,
                blend_packed_light_color(brightness, corner[u_axis], corner[v_axis]),
            ),
            _ => context.light_color,
        };
        vertices.push(MeshVertex {
            position: [
                base[0] + corner[0],
                base[1] + corner[1],
                base[2] + corner[2],
            ],
            uv,
            texture,
            color: multiply_vertex_color(
                lighting.ambient_occlusion.map_or(face_color, |shades| {
                    shade_color(
                        face_color,
                        interpolate_face_ambient_occlusion(shades, corner[u_axis], corner[v_axis]),
                    )
                }),
                light_color,
            ),
        });
    }
    Ok(())
}

/// Minecraft 1.5.2's standard block renderer applies fixed diffuse factors
/// per face before the world light value is applied by its light map.
const fn legacy_face_shade(face: BlockFace) -> u32 {
    match face {
        BlockFace::Down => 0xff7f_7f7f,
        BlockFace::Up => 0xffff_ffff,
        BlockFace::West | BlockFace::East => 0xff99_9999,
        BlockFace::North | BlockFace::South => 0xffcc_cccc,
    }
}

/// Matches the original 1.5.2 `Block.IS_TRANSLUCENT` dispatch flag for blocks
/// whose mesh path has been covered. Full cubes use the minimum-AO renderer;
/// the stone slab uses the maximum-AO renderer with its half-height bounds.
/// Other partial/custom render shapes remain on the prior path until their
/// renderer-specific AO behavior has a Java oracle.
const fn legacy_ambient_occlusion_enabled(id: u16) -> bool {
    !matches!(
        id,
        0 | 6 | 27..=28 | 31..=32 | 37..=40 | 50..=51 | 55 | 59 | 65..=66 | 69 | 75..=78 | 83
            | 90 | 93..=94 | 104..=106 | 111 | 115 | 119 | 127 | 131..=132 | 140..=144
            | 149..=150 | 157
    )
}

const fn legacy_ambient_occlusion_applies_to_shape(id: u16, shape: BlockShape) -> bool {
    legacy_ambient_occlusion_enabled(id) && (shape.is_full() || id == 44)
}

/// Legacy `Block.isSolid(id)` registry behavior used by WorldView's solid-block
/// query and consequently by Block.getAmbientOcclusionLight.
const fn legacy_block_is_solid_for_ambient_occlusion(id: u16) -> bool {
    matches!(
        id,
        1..=5
            | 7
            | 12..=17
            | 19
            | 21..=25
            | 35
            | 41..=43
            | 45
            | 47..=49
            | 52
            | 56..=58
            | 61..=62
            | 73..=74
            | 80
            | 82
            | 84
            | 86..=88
            | 91
            | 95
            | 97..=100
            | 103
            | 110
            | 112
            | 120..=121
            | 123..=125
            | 129
            | 133
            | 137
            | 153
            | 155
            | 158
    )
}

#[inline]
fn full_cube_boundary_visibility(neighbor_shape: BlockShape) -> Option<bool> {
    if neighbor_shape.is_empty() {
        Some(true)
    } else if neighbor_shape.is_full() {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod mesh_face_plane_tests {
    use super::{BlockFace, BlockShape, full_cube_boundary_visibility};

    #[test]
    fn full_shapes_visit_only_the_outer_half_cell_plane() {
        for face in BlockFace::ALL {
            let planes = face.planes_for_shape(BlockShape::FULL);
            let boundary = if face.is_positive() { 2 } else { 0 };
            assert_eq!((*planes.start(), *planes.end()), (boundary, boundary));
        }
    }

    #[test]
    fn partial_shapes_keep_the_original_plane_range() {
        for face in BlockFace::ALL {
            let actual = face.planes_for_shape(BlockShape::LOWER_SLAB);
            let expected = face.planes();
            assert_eq!(
                (*actual.start(), *actual.end()),
                (*expected.start(), *expected.end())
            );
        }
    }

    #[test]
    fn full_cube_boundary_shortcuts_match_occupancy_for_all_neighbor_masks() {
        for (face_index, face) in BlockFace::ALL.into_iter().enumerate() {
            let plane = if face.is_positive() { 2 } else { 0 };
            for mask in 0_u8..=u8::MAX {
                let neighbor = BlockShape(mask);
                let mut expected = [[false; 2]; 2];
                for v in 0..2_u8 {
                    for u in 0..2_u8 {
                        let (negative, positive) =
                            face.occupancy_across_plane(BlockShape::FULL, neighbor, plane, u, v);
                        expected[usize::from(v)][usize::from(u)] = if face.is_positive() {
                            negative && !positive
                        } else {
                            !negative && positive
                        };
                    }
                }

                let expected_shortcut = match mask {
                    0 => Some(true),
                    u8::MAX => Some(false),
                    _ => None,
                };
                let actual = full_cube_boundary_visibility(neighbor);
                assert_eq!(
                    actual, expected_shortcut,
                    "face={face_index} neighbor_mask={mask:#04x}"
                );
                if let Some(visible) = actual {
                    assert_eq!(expected, [[visible; 2]; 2]);
                }
            }
        }
    }
}

#[cfg(test)]
mod packed_light_tests {
    use super::{blend_packed_light_color, interpolate_packed_light_color};

    #[test]
    fn packed_light_zero_fallback_matches_original_renderer() {
        assert_eq!(
            interpolate_packed_light_color(0, 0x00c0_00c0, 0x0090_0090, 0x00f0_00f0),
            0x00cc_00cc
        );
        assert_eq!(interpolate_packed_light_color(0, 0, 0, 0), 0);
    }

    #[test]
    fn packed_vertex_light_weights_match_original_renderer() {
        let corners = [0x00f0_0010, 0x00a0_0040, 0x0050_0080, 0x0000_00b0];
        assert_eq!(blend_packed_light_color(corners, 0.25, 0.75), 0x0046_0082);
        assert_eq!(blend_packed_light_color(corners, 0.0, 0.0), corners[0]);
        assert_eq!(blend_packed_light_color(corners, 1.0, 1.0), corners[2]);
    }
}

#[cfg(test)]
mod ambient_occlusion_registry_tests {
    use super::{
        BlockShape, legacy_ambient_occlusion_applies_to_shape, legacy_ambient_occlusion_enabled,
        legacy_block_is_solid_for_ambient_occlusion,
    };

    const JAVA_152_SOLID_BLOCK_MASK: [u64; 4] = [
        0x6713_ae08_03eb_f0be,
        0x3b01_409e_89d5_0600,
        0x0000_0000_4a00_0222,
        0x0000_0000_0000_0000,
    ];
    const JAVA_152_AO_ENABLED_MASK: [u64; 4] = [
        0xf773_fe1e_67ff_ffbe,
        0x7f77_78ff_9bf7_87d9,
        0xffff_ffff_df9e_0fe7,
        0xffff_ffff_ffff_ffff,
    ];

    #[test]
    fn ambient_occlusion_block_flags_match_java_152_ids_zero_through_255() {
        for id in 0_u16..=255 {
            let word = usize::from(id / 64);
            let bit = 1_u64 << (id % 64);
            assert_eq!(
                legacy_block_is_solid_for_ambient_occlusion(id),
                JAVA_152_SOLID_BLOCK_MASK[word] & bit != 0,
                "Block.isSolid for legacy ID {id}"
            );
            assert_eq!(
                legacy_ambient_occlusion_enabled(id),
                JAVA_152_AO_ENABLED_MASK[word] & bit != 0,
                "AO source eligibility for legacy ID {id}"
            );
        }
    }

    #[test]
    fn partial_ambient_occlusion_is_limited_to_the_verified_stone_slab_path() {
        assert!(legacy_ambient_occlusion_applies_to_shape(
            44,
            BlockShape::LOWER_SLAB
        ));
        assert!(legacy_ambient_occlusion_applies_to_shape(
            44,
            BlockShape::UPPER_SLAB
        ));
        assert!(!legacy_ambient_occlusion_applies_to_shape(
            53,
            BlockShape::LOWER_SLAB
        ));
        assert!(legacy_ambient_occlusion_applies_to_shape(
            1,
            BlockShape::FULL
        ));
    }
}

/// Returns the original 1.5.2 bark UVs for the faces of horizontal logs.
/// The values are evaluated from the block-local vertex, matching the
/// per-face coordinate swaps in BlockRenderer.tesselateAxisBlock.
fn horizontal_log_uv(state: BlockState, face: BlockFace, corner: [f32; 3]) -> Option<[f32; 2]> {
    if state.legacy_id().raw() != 17 {
        return None;
    }

    let [x, y, z] = corner;
    match state.metadata() & 12 {
        4 => match face {
            BlockFace::Down => Some([1.0 - z, x]),
            BlockFace::Up => Some([z, 1.0 - x]),
            BlockFace::North => Some([y, x]),
            BlockFace::South => Some([1.0 - y, 1.0 - x]),
            BlockFace::West | BlockFace::East => None,
        },
        8 => match face {
            BlockFace::West => Some([1.0 - y, 1.0 - z]),
            BlockFace::East => Some([y, z]),
            BlockFace::Down | BlockFace::Up | BlockFace::North | BlockFace::South => None,
        },
        _ => None,
    }
}

fn texture_for_block_face(state: BlockState, face: BlockFace) -> Option<TextureTile> {
    let id = state.legacy_id().raw();
    let sandstone = || match face {
        BlockFace::Up => TextureTile::SandstoneTop,
        BlockFace::Down => TextureTile::SandstoneBottom,
        _ => TextureTile::SandstoneSide,
    };
    let quartz = || match face {
        BlockFace::Up => TextureTile::QuartzTop,
        BlockFace::Down => TextureTile::QuartzBottom,
        _ => TextureTile::QuartzSide,
    };
    match id {
        1 => Some(TextureTile::Stone),
        2 => Some(match face {
            BlockFace::Up => TextureTile::GrassTop,
            BlockFace::Down => TextureTile::Dirt,
            _ => TextureTile::GrassSide,
        }),
        3 => Some(TextureTile::Dirt),
        4 => Some(TextureTile::Cobblestone),
        5 => TextureTile::for_block_state_face(state, block_texture_face(face)),
        7 => Some(TextureTile::Bedrock),
        12 => Some(TextureTile::Sand),
        13 => Some(TextureTile::Gravel),
        14 => Some(TextureTile::GoldOre),
        15 => Some(TextureTile::IronOre),
        16 => Some(TextureTile::CoalOre),
        21 => Some(TextureTile::LapisOre),
        24 => TextureTile::for_block_state_face(state, block_texture_face(face)),
        128 => Some(sandstone()),
        43 | 44 | 125 | 126 => slab_texture(state, face),
        56 => Some(TextureTile::DiamondOre),
        73 | 74 => Some(TextureTile::RedstoneOre),
        82 => Some(TextureTile::Clay),
        53 => Some(TextureTile::OakPlanks),
        67 => Some(TextureTile::Cobblestone),
        108 => Some(TextureTile::Brick),
        109 => Some(TextureTile::StoneBrick),
        114 => Some(TextureTile::NetherBrick),
        134 => Some(TextureTile::SprucePlanks),
        135 => Some(TextureTile::BirchPlanks),
        136 => Some(TextureTile::JunglePlanks),
        156 => Some(quartz()),
        _ => TextureTile::for_block_state_face(state, block_texture_face(face)),
    }
}

fn block_texture_face(face: BlockFace) -> crate::texture_atlas::BlockTextureFace {
    match face {
        BlockFace::Up => crate::texture_atlas::BlockTextureFace::Top,
        BlockFace::Down => crate::texture_atlas::BlockTextureFace::Bottom,
        BlockFace::West => crate::texture_atlas::BlockTextureFace::West,
        BlockFace::East => crate::texture_atlas::BlockTextureFace::East,
        BlockFace::North => crate::texture_atlas::BlockTextureFace::North,
        BlockFace::South => crate::texture_atlas::BlockTextureFace::South,
    }
}

fn slab_texture(state: BlockState, face: BlockFace) -> Option<TextureTile> {
    let id = state.legacy_id().raw();
    let metadata = state.metadata();
    if id == 43 && metadata > 7 {
        return None;
    }
    if id == 125 {
        return (metadata <= 3)
            .then(|| TextureTile::for_block_state_face(state, block_texture_face(face)))
            .flatten();
    }
    if id == 126 {
        let wood_type = metadata & 0x07;
        if wood_type > 3 {
            return None;
        }
        let planks = BlockState::from_raw(5 | (u16::from(wood_type) << 12));
        return TextureTile::for_block_state_face(planks, block_texture_face(face));
    }
    match metadata & 7 {
        0 if id == 44 && !matches!(face, BlockFace::Up | BlockFace::Down) => {
            Some(TextureTile::StoneSlabSide)
        }
        0 if id == 44 && matches!(face, BlockFace::Up | BlockFace::Down) => {
            Some(TextureTile::StoneSlabTop)
        }
        0 => Some(TextureTile::Stone),
        1 => Some(match face {
            BlockFace::Up => TextureTile::SandstoneTop,
            BlockFace::Down => TextureTile::SandstoneBottom,
            _ => TextureTile::SandstoneSide,
        }),
        2 => Some(TextureTile::OakPlanks),
        3 => Some(TextureTile::Cobblestone),
        4 => Some(TextureTile::Brick),
        5 => Some(TextureTile::StoneBrick),
        6 => Some(TextureTile::NetherBrick),
        7 => Some(match face {
            BlockFace::Up => TextureTile::QuartzTop,
            BlockFace::Down => TextureTile::QuartzBottom,
            _ => TextureTile::QuartzSide,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod mesh_read_cache_tests {
    use super::{
        AmbientOcclusionFace, BlockFace, ChunkMesh, ChunkMeshBuildScope, ChunkMeshYRange,
        MeshReadCache, MeshWorld, sample_ambient_occlusion_face,
        sample_ambient_occlusion_neighborhood, sample_face_ambient_occlusion,
        sample_face_corner_brightness,
    };
    use crate::blocks::BlockState;
    use crate::chunks::{
        BlockQuery, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome,
        LIGHT_NIBBLE_BYTES,
    };
    #[cfg(feature = "mesh-profile")]
    use crate::streaming::ChunkWindow;
    use crate::world::{BlockPos, ChunkPos};

    #[cfg(feature = "mesh-profile")]
    #[test]
    fn sampled_mesh_profile_counts_work_and_preserves_geometry() {
        use super::{MeshBuildProfile, MeshBuildProfileScope, MeshBuildProfiler};

        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(1, 1, 16 * 1024, 1).with_light_budget(1, 2 * LIGHT_NIBBLE_BYTES),
        )
        .unwrap();
        let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        for z in 0..16 {
            for x in 0..16 {
                chunks
                    .set_block(BlockPos::new(x, 10, z), BlockState::from_raw(1))
                    .unwrap();
            }
        }
        make_ready(&mut chunks, center);
        let lightmap = [0xffff_ffff; 256];
        let expected = ChunkMesh::build_in_window_y_range_with_lightmap(
            &chunks,
            center,
            0,
            24_576,
            ChunkMeshYRange::new(10, 11),
            (ChunkWindow::new(1).unwrap(), ChunkPos::new(0, 0)),
            &lightmap,
        )
        .unwrap();

        let mut ticks = 0_u64;
        let mut clock = || {
            ticks += 1;
            ticks
        };
        let mut profile = MeshBuildProfile::default();
        let mut profiler = MeshBuildProfiler::new(&mut clock, &mut profile);
        let profiled = ChunkMesh::build_in_window_y_range_with_lightmap_profiled(
            &chunks,
            center,
            0,
            24_576,
            MeshBuildProfileScope {
                local_y_range: ChunkMeshYRange::new(10, 11),
                visible_window: (ChunkWindow::new(1).unwrap(), ChunkPos::new(0, 0)),
            },
            &lightmap,
            &mut profiler,
        )
        .unwrap();

        assert_eq!(profiled, expected);
        assert!(profile.block_lookup_calls > 0);
        assert!(profile.shape_classification_calls > 0);
        assert!(profile.ao_sample_calls > 0);
        assert!(profile.vertex_emission_calls > 0);
        assert_eq!(profile.timer_call_overhead_us, Some(1));
        assert_eq!(
            profile.emitted_vertices,
            (profiled.vertices().len()
                + profiled.cutout_vertices().len()
                + profiled.translucent_vertices().len()) as u64
        );
        for (calls, samples, elapsed) in profile.sampled_stage_totals() {
            assert!(calls >= samples);
            assert!(
                samples > 0,
                "stage totals: {:?}",
                profile.sampled_stage_totals()
            );
            assert_eq!(elapsed, 0);
        }
        assert_eq!(
            profile.block_lookup_raw_sampled_us,
            profile.block_lookup_samples
        );
        let mut merged = MeshBuildProfile::default();
        merged.merge(profile);
        merged.merge(profile);
        assert_eq!(merged.block_lookup_calls, profile.block_lookup_calls * 2);
        assert_eq!(merged.emitted_vertices, profile.emitted_vertices * 2);
    }

    fn make_ready(chunks: &mut ChunkStore, handle: ChunkHandle) {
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
    }

    #[test]
    fn resident_center_section_reader_matches_world_queries_across_signed_edges() {
        let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 2, 16 * 1024, 2)).unwrap();
        let center_position = ChunkPos::new(-2, 1);
        let center = chunks.request_chunk(center_position).unwrap();
        for (position, state) in [
            (BlockPos::new(-32, 17, 16), 1),
            (BlockPos::new(-17, 31, 31), 3),
            (BlockPos::new(-25, 25, 20), 20),
        ] {
            chunks
                .set_block(position, BlockState::from_raw(state))
                .unwrap();
        }
        make_ready(&mut chunks, center);

        let slow = MeshWorld::new(&chunks, center_position, None);
        let fast = MeshWorld::new(&chunks, center_position, None)
            .with_center_section_reader(center, 1)
            .unwrap();
        for y in 15..=32 {
            for z in 15..=32 {
                for x in -33..=-16 {
                    let position = BlockPos::new(x, y, z);
                    assert_eq!(fast.block(position), slow.block(position), "{position:?}");
                }
            }
        }

        let absent_section = MeshWorld::new(&chunks, center_position, None)
            .with_center_section_reader(center, 2)
            .unwrap();
        for y in 32..48 {
            for z in 16..32 {
                for x in -32..-16 {
                    let position = BlockPos::new(x, y, z);
                    assert_eq!(absent_section.block(position), slow.block(position));
                }
            }
        }
    }

    #[test]
    fn resident_center_section_reader_preserves_complete_mesh_output() {
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(9, 9, 9 * 16 * 1024, 9)
                .with_light_budget(9, 9 * LIGHT_NIBBLE_BYTES * 2),
        )
        .unwrap();
        let center_position = ChunkPos::new(-1, 1);
        let mut handles = alloc::vec::Vec::new();
        let mut center = None;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let position = ChunkPos::new(center_position.x + dx, center_position.z + dz);
                let handle = chunks.request_chunk(position).unwrap();
                if position == center_position {
                    center = Some(handle);
                }
                handles.push(handle);
            }
        }
        let center = center.unwrap();

        // Include full cubes, a transparent cube and blocks on horizontal and
        // diagonal chunk edges so face culling and packed-light reads use the
        // same resident neighbor set in both paths.
        for (position, state) in [
            (BlockPos::new(-16, 64, 16), 1),
            (BlockPos::new(-17, 64, 16), 3),
            (BlockPos::new(-1, 67, 31), 20),
            (BlockPos::new(-16, 68, 15), 1),
            (BlockPos::new(-17, 69, 32), 18),
            (BlockPos::new(-8, 75, 23), 2),
        ] {
            chunks
                .set_block(position, BlockState::from_raw(state))
                .unwrap();
        }
        for handle in handles {
            make_ready(&mut chunks, handle);
        }
        chunks
            .replace_section_lights(
                center,
                4,
                &[0x55; LIGHT_NIBBLE_BYTES],
                &[0xaa; LIGHT_NIBBLE_BYTES],
            )
            .unwrap();

        let lightmap = [0xffcc_aa88; 256];
        let build = |disable_center_section_reader| {
            ChunkMesh::build_inner(
                &chunks,
                center,
                4,
                24_576,
                ChunkMeshBuildScope {
                    visible_window: None,
                    local_y_range: ChunkMeshYRange::new(0, 16),
                    lightmap: Some(&lightmap),
                    eager_block_light_sampling: false,
                    disable_center_section_reader,
                },
            )
            .unwrap()
        };

        let optimized = build(false);
        let original_query_path = build(true);
        assert_eq!(optimized, original_query_path);
    }

    #[test]
    fn cached_y_layer_reads_preserve_block_light_and_ao_results() {
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(2, 2, 16 * 1024, 2)
                .with_light_budget(2, 2 * LIGHT_NIBBLE_BYTES * 2),
        )
        .unwrap();
        let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        let east = chunks.request_chunk(ChunkPos::new(1, 0)).unwrap();
        chunks
            .set_block(BlockPos::new(1, 10, 1), BlockState::from_raw(1))
            .unwrap();
        chunks
            .set_block(BlockPos::new(16, 10, 1), BlockState::from_raw(3))
            .unwrap();
        make_ready(&mut chunks, center);
        make_ready(&mut chunks, east);

        let block_light = [0x55; LIGHT_NIBBLE_BYTES];
        let sky_light = [0xaa; LIGHT_NIBBLE_BYTES];
        chunks
            .replace_section_lights(center, 0, &block_light, &sky_light)
            .unwrap();

        let world = MeshWorld::new(&chunks, ChunkPos::new(0, 0), None);
        let origin = BlockPos::new(0, 0, 0);
        let mut cache = MeshReadCache::new_y_layer(origin, 10).unwrap();

        assert!(core::mem::size_of::<MeshReadCache>() <= 8 * 1024);
        assert_eq!(cache.query_counts(), (0, 0));
        let probe = BlockPos::new(1, 10, 1);
        assert_eq!(cache.block(&world, probe), world.block(probe));
        assert_eq!(cache.block(&world, probe), world.block(probe));
        assert_eq!(cache.query_counts(), (1, 0));
        assert_eq!(
            cache.packed_light_at(&world, probe),
            world.packed_light_at(probe)
        );
        assert_eq!(
            cache.packed_light_at(&world, probe),
            world.packed_light_at(probe)
        );
        assert_eq!(cache.query_counts(), (1, 1));

        for y in 9..=11 {
            for z in -1..=16 {
                for x in -1..=16 {
                    let position = BlockPos::new(x, y, z);
                    assert_eq!(cache.block(&world, position), world.block(position));
                    assert_eq!(
                        cache.packed_light_at(&world, position),
                        world.packed_light_at(position)
                    );
                }
            }
        }
        let outside_cache = BlockPos::new(17, 10, 1);
        assert_eq!(
            cache.block(&world, outside_cache),
            world.block(outside_cache)
        );
        assert_eq!(
            cache.packed_light_at(&world, outside_cache),
            world.packed_light_at(outside_cache)
        );

        let target = BlockPos::new(1, 10, 1);
        let direct = sample_ambient_occlusion_neighborhood(&world, target, true, None).unwrap();
        let mut overlap_cache = MeshReadCache::new_y_layer(origin, 10).unwrap();
        let cached =
            sample_ambient_occlusion_neighborhood(&world, target, true, Some(&mut overlap_cache))
                .unwrap();
        assert_eq!(cached.solid_bits, direct.solid_bits);
        assert_eq!(cached.light_bits, direct.light_bits);
        assert_eq!(cached.packed_light, direct.packed_light);
        let adjacent = sample_ambient_occlusion_neighborhood(
            &world,
            BlockPos::new(2, 10, 1),
            true,
            Some(&mut overlap_cache),
        )
        .unwrap();
        let adjacent_direct =
            sample_ambient_occlusion_neighborhood(&world, BlockPos::new(2, 10, 1), true, None)
                .unwrap();
        assert_eq!(adjacent.solid_bits, adjacent_direct.solid_bits);
        assert_eq!(adjacent.light_bits, adjacent_direct.light_bits);
        assert_eq!(adjacent.packed_light, adjacent_direct.packed_light);
        let (block_reads, light_reads) = overlap_cache.query_counts();
        assert!(
            block_reads < 52,
            "expected overlap, got {block_reads} block reads"
        );
        assert!(
            light_reads < 54,
            "expected overlap, got {light_reads} light reads"
        );

        let mut bottom_cache = MeshReadCache::new_y_layer(origin, 0).unwrap();
        for y in -1..=1 {
            let position = BlockPos::new(0, y, 0);
            assert_eq!(bottom_cache.block(&world, position), world.block(position));
            assert_eq!(
                bottom_cache.packed_light_at(&world, position),
                world.packed_light_at(position)
            );
        }
        assert_eq!(
            bottom_cache.block(&world, BlockPos::new(-1, 10, -1)),
            BlockQuery::Unloaded
        );
    }

    #[test]
    fn dense_occluded_section_samples_base_light_only_for_visible_blocks() {
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(2, 2, 16 * 1024, 2)
                .with_light_budget(2, 2 * LIGHT_NIBBLE_BYTES * 2),
        )
        .unwrap();
        let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    chunks
                        .set_block(BlockPos::new(x, y, z), BlockState::from_raw(1))
                        .unwrap();
                }
            }
        }
        make_ready(&mut chunks, center);
        chunks
            .replace_section_lights(
                center,
                0,
                &[0x55; LIGHT_NIBBLE_BYTES],
                &[0xaa; LIGHT_NIBBLE_BYTES],
            )
            .unwrap();

        let lightmap = [0xffff_ffff; 256];
        let mesh = ChunkMesh::build_with_lightmap(&chunks, center, 0, 24_576, &lightmap).unwrap();
        let eager_reference = ChunkMesh::build_inner(
            &chunks,
            center,
            0,
            24_576,
            ChunkMeshBuildScope {
                visible_window: None,
                local_y_range: ChunkMeshYRange::new(0, 16),
                lightmap: Some(&lightmap),
                eager_block_light_sampling: true,
                disable_center_section_reader: false,
            },
        )
        .unwrap();

        // The bottom face at world Y=0 stays occluded by the established
        // out-of-bounds rule, so only the remaining exposed shell is sampled.
        let expected_visible_blocks = 16_usize.pow(3) - 14_usize.pow(3) - 14_usize.pow(2);
        assert_eq!(expected_visible_blocks, 1_156);
        assert_eq!(mesh.base_block_light_samples, expected_visible_blocks);
        assert_eq!(eager_reference.base_block_light_samples, 4_096);
        assert_eq!(mesh.vertices(), eager_reference.vertices());
        assert_eq!(mesh.cutout_vertices(), eager_reference.cutout_vertices());
        assert_eq!(
            mesh.translucent_vertices(),
            eager_reference.translucent_vertices()
        );
    }

    #[test]
    fn face_ao_matches_full_neighborhood_and_reads_only_its_plane() {
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(2, 2, 16 * 1024, 2)
                .with_light_budget(2, 2 * LIGHT_NIBBLE_BYTES * 2),
        )
        .unwrap();
        let center = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
        let block = BlockPos::new(8, 8, 8);
        for dy in -1_i32..=1 {
            for dz in -1_i32..=1 {
                for dx in -1_i32..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let solid = (dx * 3 + dy * 5 + dz * 7).rem_euclid(3) != 0;
                    chunks
                        .set_block(
                            block.offset_checked(dx, dy, dz).unwrap(),
                            BlockState::from_raw(if solid { 1 } else { 0 }),
                        )
                        .unwrap();
                }
            }
        }
        make_ready(&mut chunks, center);

        let block_light: [u8; LIGHT_NIBBLE_BYTES] =
            core::array::from_fn(|index| (index as u8).wrapping_mul(37).wrapping_add(13));
        let sky_light: [u8; LIGHT_NIBBLE_BYTES] =
            core::array::from_fn(|index| (index as u8).wrapping_mul(53).wrapping_add(91));
        chunks
            .replace_section_lights(center, 0, &block_light, &sky_light)
            .unwrap();

        let world = MeshWorld::new(&chunks, ChunkPos::new(0, 0), None);
        let mut full_neighborhood_cache =
            MeshReadCache::new_y_layer(BlockPos::new(0, 0, 0), 8).unwrap();
        let reference = sample_ambient_occlusion_neighborhood(
            &world,
            block,
            true,
            Some(&mut full_neighborhood_cache),
        )
        .unwrap();
        assert_eq!(full_neighborhood_cache.query_counts(), (26, 27));

        for (face_index, face) in BlockFace::ALL.into_iter().enumerate() {
            for plane in face.planes() {
                let expected = AmbientOcclusionFace {
                    shades: sample_face_ambient_occlusion(&reference, face, plane),
                    corner_brightness: Some(sample_face_corner_brightness(&reference, face, plane)),
                };
                let mut face_cache = MeshReadCache::new_y_layer(BlockPos::new(0, 0, 0), 8).unwrap();
                let actual = sample_ambient_occlusion_face(
                    &world,
                    block,
                    face,
                    plane,
                    true,
                    &mut face_cache,
                )
                .unwrap();

                assert_eq!(actual, expected, "face_index={face_index}, plane={plane}");
                let expected_block_reads = if face.is_boundary_plane(plane) { 9 } else { 8 };
                assert_eq!(face_cache.query_counts(), (expected_block_reads, 9));

                let mut no_light_cache =
                    MeshReadCache::new_y_layer(BlockPos::new(0, 0, 0), 8).unwrap();
                let no_light = sample_ambient_occlusion_face(
                    &world,
                    block,
                    face,
                    plane,
                    false,
                    &mut no_light_cache,
                )
                .unwrap();
                assert_eq!(
                    no_light,
                    AmbientOcclusionFace {
                        shades: expected.shades,
                        corner_brightness: None,
                    }
                );
                assert_eq!(
                    no_light_cache.query_counts(),
                    (expected_block_reads, 0),
                    "light-free face_index={face_index}, plane={plane}"
                );
            }
        }

        let boundary_block = BlockPos::new(0, 8, 8);
        let boundary_reference =
            sample_ambient_occlusion_neighborhood(&world, boundary_block, true, None).unwrap();
        let mut boundary_cache = MeshReadCache::new_y_layer(BlockPos::new(0, 0, 0), 8).unwrap();
        let boundary_actual = sample_ambient_occlusion_face(
            &world,
            boundary_block,
            BlockFace::West,
            0,
            true,
            &mut boundary_cache,
        )
        .unwrap();
        let boundary_expected = AmbientOcclusionFace {
            shades: sample_face_ambient_occlusion(&boundary_reference, BlockFace::West, 0),
            corner_brightness: Some(sample_face_corner_brightness(
                &boundary_reference,
                BlockFace::West,
                0,
            )),
        };
        assert_eq!(boundary_actual, boundary_expected);
        assert_eq!(boundary_cache.query_counts(), (9, 10));
    }
}
