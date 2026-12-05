//! Bounded synthetic world fixture used for engine and renderer smoke tests.
//!
//! This module is deliberately not a Minecraft profile: its flat terrain,
//! bounded shape set, block selection, and mutation rules are diagnostic only.

use alloc::vec::Vec;

use crate::{
    block_interaction::{
        BlockInteractionError, ChunkBlockHit, PlayerInteractionInput, PlayerInteractionTick,
        break_chunk_block, place_chunk_block, player_interaction_tick, ray_trace_chunk_blocks,
    },
    blocks::BlockState,
    chunk_mesh::{
        ChunkMesh, ChunkMeshError, ShapeBox, fence_collision_boxes_for_state,
        pane_bounds_for_state, shape_for_state,
    },
    chunks::{
        BlockQuery as ResidentBlockQuery, ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore,
        ChunkStoreConfig, GenerationOutcome,
    },
    math::{Aabb, DVec3, Ray, RayError, RayFace},
    player::PlayerController,
    world::{BlockPos, ChunkPos},
};

pub use crate::mesh::{DrawMeshCommand, MeshBuildError, MeshVertex, MeshView};

pub const SYNTHETIC_AIR: BlockState = BlockState::from_raw(0);
pub const SYNTHETIC_STONE: BlockState = BlockState::from_raw(1);

const WIDTH: usize = 8;
const DEPTH: usize = 8;
const HEIGHT: usize = 4;
const CELL_COUNT: usize = WIDTH * DEPTH * HEIGHT;
const MAX_MESH_VERTICES: usize = CELL_COUNT * 6 * 6;
const WORLD_ORIGIN: BlockPos = BlockPos::new(-4, 0, -4);

/// Result of querying the bounded synthetic fixture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockQuery {
    Loaded(BlockState),
    Unloaded,
    OutOfBounds,
}

/// A mutation/interaction rejected by the diagnostic fixture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DebugWorldError {
    Unloaded,
    OutOfBounds,
    StaleSelection,
    MissingFace,
    Occupied,
    AirPlacement,
    ArithmeticOverflow,
    RevisionOverflow,
}

/// Errors while constructing the bounded ChunkStore renderer fixture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkBackedDebugSceneError {
    Chunk(ChunkError),
    Mesh(ChunkMeshError),
    Interaction(BlockInteractionError),
    GenerationQueueEmpty,
    VertexCountOverflow,
    BlockCountOverflow,
    UnexpectedBlockQuery,
}

/// Failure while querying collision shapes from the bounded synthetic chunk scene.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollisionQueryError {
    InvalidBounds,
    CoordinateOutOfRange,
    QueryTooLarge,
    Unloaded,
    OutOfBounds,
    StorageError,
    UnsupportedBlockState,
    OutputCapacityExceeded,
}

impl From<ChunkError> for ChunkBackedDebugSceneError {
    fn from(error: ChunkError) -> Self {
        Self::Chunk(error)
    }
}

impl From<ChunkMeshError> for ChunkBackedDebugSceneError {
    fn from(error: ChunkMeshError) -> Self {
        Self::Mesh(error)
    }
}

impl From<BlockInteractionError> for ChunkBackedDebugSceneError {
    fn from(error: BlockInteractionError) -> Self {
        Self::Interaction(error)
    }
}

/// Compact host/PSP diagnostic data proving which resident chunk produced a mesh.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChunkBackedSceneRecord {
    pub chunk_position: ChunkPos,
    pub section_y: u8,
    pub lifecycle: ChunkLifecycle,
    pub block_revision: u64,
    pub occupied_blocks: u16,
    pub vertex_count: u32,
    pub mesh_stale: bool,
}

impl ChunkBackedSceneRecord {
    pub const ENCODED_LEN: usize = 40;

    /// Encodes a versioned little-endian renderer diagnostic record.
    pub fn encode(self) -> [u8; Self::ENCODED_LEN] {
        let mut bytes = [0; Self::ENCODED_LEN];
        bytes[..8].copy_from_slice(b"B03CHN1\0");
        bytes[8..12].copy_from_slice(&self.chunk_position.x.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.chunk_position.z.to_le_bytes());
        bytes[16] = self.section_y;
        bytes[17] = match self.lifecycle {
            ChunkLifecycle::Requested => 0,
            ChunkLifecycle::Loading => 9,
            ChunkLifecycle::Generating => 1,
            ChunkLifecycle::AwaitingPopulation => 2,
            ChunkLifecycle::Lighting => 3,
            ChunkLifecycle::MeshPending => 4,
            ChunkLifecycle::Ready => 5,
            ChunkLifecycle::EvictPending => 6,
            ChunkLifecycle::Saving => 7,
            ChunkLifecycle::Failed => 8,
        };
        bytes[18..20].copy_from_slice(&self.occupied_blocks.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.vertex_count.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.block_revision.to_le_bytes());
        bytes[32] = u8::from(self.mesh_stale);
        bytes
    }
}

/// Small synthetic renderer fixture stored and meshed through the real ChunkStore.
///
/// This is diagnostic geometry, not Minecraft terrain generation or a release world.
pub struct ChunkBackedDebugScene {
    chunks: ChunkStore,
    chunk: ChunkHandle,
    mesh: ChunkMesh,
    occupied_blocks: u16,
}

impl ChunkBackedDebugScene {
    const VERTEX_BUDGET: usize = 640;
    const OCCUPIED_BLOCKS: u16 = 10;
    const MAX_COLLISION_QUERY_CELLS: u64 = 4096;

    pub fn build() -> Result<Self, ChunkBackedDebugSceneError> {
        let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 8192, 1))?;
        let chunk = chunks.request_chunk(ChunkPos::new(0, 0))?;

        // A 3×3 pad and one raised center block make a compact, inspectable mesh.
        for z in 6..9 {
            for x in 6..9 {
                chunks.set_block(BlockPos::new(x, 0, z), SYNTHETIC_STONE)?;
            }
        }
        chunks.set_block(BlockPos::new(7, 1, 7), SYNTHETIC_STONE)?;

        chunks.enqueue_generation(chunk)?;
        let job = chunks
            .take_generation_job()
            .ok_or(ChunkBackedDebugSceneError::GenerationQueueEmpty)?;
        chunks.finish_generation_job(job, GenerationOutcome::Succeeded)?;
        for state in [
            ChunkLifecycle::Lighting,
            ChunkLifecycle::MeshPending,
            ChunkLifecycle::Ready,
        ] {
            chunks.advance_lifecycle(chunk, state)?;
        }

        let mesh = ChunkMesh::build(&chunks, chunk, 0, Self::VERTEX_BUDGET)?;
        Ok(Self {
            chunks,
            chunk,
            mesh,
            occupied_blocks: Self::OCCUPIED_BLOCKS,
        })
    }

    pub const fn mesh(&self) -> &ChunkMesh {
        &self.mesh
    }

    /// Selects a supported block from this ready, chunk-backed diagnostic scene.
    pub fn select_block(
        &self,
        ray: Ray,
        max_t: f64,
    ) -> Result<Option<ChunkBlockHit>, ChunkBackedDebugSceneError> {
        Ok(ray_trace_chunk_blocks(&self.chunks, ray, max_t)?)
    }

    /// Resolves the player's eye ray and one Attack/Use press edge against this scene.
    pub fn player_interaction_tick(
        &self,
        player: &PlayerController,
        input: PlayerInteractionInput,
        max_reach: f64,
    ) -> Result<PlayerInteractionTick, ChunkBackedDebugSceneError> {
        Ok(player_interaction_tick(
            &self.chunks,
            player,
            input,
            max_reach,
        )?)
    }

    /// Breaks a current selection and reports whether its rendered mesh is stale.
    pub fn break_selected(
        &mut self,
        hit: ChunkBlockHit,
    ) -> Result<bool, ChunkBackedDebugSceneError> {
        let next_count = self
            .occupied_blocks
            .checked_sub(1)
            .ok_or(ChunkBackedDebugSceneError::UnexpectedBlockQuery)?;
        break_chunk_block(&mut self.chunks, hit)?;
        self.occupied_blocks = next_count;
        Ok(self.mesh.is_stale(&self.chunks))
    }

    /// Places a supported block beside a current selection and reports mesh staleness.
    pub fn place_selected(
        &mut self,
        hit: ChunkBlockHit,
        state: BlockState,
    ) -> Result<(BlockPos, bool), ChunkBackedDebugSceneError> {
        let next_count = self
            .occupied_blocks
            .checked_add(1)
            .ok_or(ChunkBackedDebugSceneError::BlockCountOverflow)?;
        let target = place_chunk_block(&mut self.chunks, hit, state)?;
        self.occupied_blocks = next_count;
        Ok((target, self.mesh.is_stale(&self.chunks)))
    }

    /// Writes modeled block collision boxes intersecting `query` into fixed storage.
    ///
    /// This diagnostic scene recognizes the modeled shape families. Queries over
    /// unloaded data or other states fail explicitly; missing data is never air.
    pub fn collision_shapes_in(
        &self,
        query: Aabb,
        output: &mut [Aabb],
    ) -> Result<usize, CollisionQueryError> {
        Self::collision_shapes_in_chunk_store(&self.chunks, query, output)
    }

    /// Writes supported collision shapes from ready chunks into caller storage.
    ///
    /// This is shared by the small diagnostic scene and the interactive synthetic arena.
    /// It keeps unloaded, invalid, and unsupported blocks distinct.
    pub fn collision_shapes_in_chunk_store(
        chunks: &ChunkStore,
        query: Aabb,
        output: &mut [Aabb],
    ) -> Result<usize, CollisionQueryError> {
        if query.is_empty() {
            return Ok(0);
        }
        let min = query.min();
        let max = query.max();
        let min_x = block_coordinate(min.x)?;
        let min_y = block_coordinate(min.y)?;
        let min_z = block_coordinate(min.z)?;
        let max_x = block_coordinate(max.x)?;
        let max_y = block_coordinate(max.y)?;
        let max_z = block_coordinate(max.z)?;
        let width = u64::try_from(i64::from(max_x) - i64::from(min_x) + 1)
            .map_err(|_| CollisionQueryError::QueryTooLarge)?;
        let height = u64::try_from(i64::from(max_y) - i64::from(min_y) + 1)
            .map_err(|_| CollisionQueryError::QueryTooLarge)?;
        let depth = u64::try_from(i64::from(max_z) - i64::from(min_z) + 1)
            .map_err(|_| CollisionQueryError::QueryTooLarge)?;
        let cells = width
            .checked_mul(height)
            .and_then(|count| count.checked_mul(depth))
            .ok_or(CollisionQueryError::QueryTooLarge)?;
        if cells > Self::MAX_COLLISION_QUERY_CELLS {
            return Err(CollisionQueryError::QueryTooLarge);
        }

        let mut written = 0;
        let result = (|| {
            for y in min_y..=max_y {
                for z in min_z..=max_z {
                    for x in min_x..=max_x {
                        let block = BlockPos::new(x, y, z);
                        match chunks.block(block) {
                            ResidentBlockQuery::Loaded(state) => {
                                if matches!(state.legacy_id().raw(), 85 | 113) {
                                    let (boxes, count) =
                                        fence_collision_boxes_for_state(chunks, block, state)
                                            .map_err(map_collision_shape_error)?;
                                    for local_box in boxes.into_iter().take(count) {
                                        let slot = output
                                            .get_mut(written)
                                            .ok_or(CollisionQueryError::OutputCapacityExceeded)?;
                                        *slot =
                                            world_local_box(block, local_box.min, local_box.max)?;
                                        written += 1;
                                    }
                                    continue;
                                }
                                if matches!(state.legacy_id().raw(), 101 | 102) {
                                    let (local_min, local_max) =
                                        pane_bounds_for_state(chunks, block, state)
                                            .map_err(map_collision_shape_error)?;
                                    let slot = output
                                        .get_mut(written)
                                        .ok_or(CollisionQueryError::OutputCapacityExceeded)?;
                                    *slot = world_local_box(block, local_min, local_max)?;
                                    written += 1;
                                    continue;
                                }
                                if state.legacy_id().raw() == 78 {
                                    if state.metadata() > 7 {
                                        return Err(map_collision_shape_error(
                                            ChunkMeshError::UnsupportedBlockState(state),
                                        ));
                                    }
                                    // The original 1.5.2 snow selection/render bounds
                                    // are one layer taller than its collision AABB.
                                    // Metadata zero produces the original zero-height AABB;
                                    // the movement broadphase treats that box as empty.
                                    let height = f64::from(state.metadata()) / 8.0;
                                    let slot = output
                                        .get_mut(written)
                                        .ok_or(CollisionQueryError::OutputCapacityExceeded)?;
                                    *slot = world_local_box(block, [0.0; 3], [1.0, height, 1.0])?;
                                    written += 1;
                                    continue;
                                }
                                let shape = shape_for_state(chunks, block, state)
                                    .map_err(map_collision_shape_error)?;
                                let (boxes, count) = shape.collision_boxes();
                                for shape_box in boxes.into_iter().take(count) {
                                    let slot = output
                                        .get_mut(written)
                                        .ok_or(CollisionQueryError::OutputCapacityExceeded)?;
                                    *slot = world_shape_box(block, shape_box)?;
                                    written += 1;
                                }
                            }
                            ResidentBlockQuery::Unloaded => {
                                return Err(CollisionQueryError::Unloaded);
                            }
                            ResidentBlockQuery::OutOfBounds => {
                                return Err(CollisionQueryError::OutOfBounds);
                            }
                            ResidentBlockQuery::StorageError => {
                                return Err(CollisionQueryError::StorageError);
                            }
                        }
                    }
                }
            }
            Ok(written)
        })();
        if result.is_err() {
            output[..written].fill(Aabb::EMPTY);
        }
        result
    }

    /// Edits resident fixture data and reports whether the current section mesh became stale.
    pub fn set_block(
        &mut self,
        position: BlockPos,
        state: BlockState,
    ) -> Result<bool, ChunkBackedDebugSceneError> {
        let previous = match self.chunks.resident_block(self.chunk, position)? {
            ResidentBlockQuery::Loaded(state) => state,
            _ => return Err(ChunkBackedDebugSceneError::UnexpectedBlockQuery),
        };
        let was_occupied = previous != SYNTHETIC_AIR;
        let is_occupied = state != SYNTHETIC_AIR;
        let next_count = match (was_occupied, is_occupied) {
            (false, true) => self
                .occupied_blocks
                .checked_add(1)
                .ok_or(ChunkBackedDebugSceneError::BlockCountOverflow)?,
            (true, false) => self
                .occupied_blocks
                .checked_sub(1)
                .ok_or(ChunkBackedDebugSceneError::UnexpectedBlockQuery)?,
            _ => self.occupied_blocks,
        };
        self.chunks.set_block(position, state)?;
        self.occupied_blocks = next_count;
        Ok(self.mesh.is_stale(&self.chunks))
    }

    /// Rebuilds only when the source chunk or a mesh-relevant neighbor changed.
    pub fn refresh_mesh_if_stale(&mut self) -> Result<bool, ChunkBackedDebugSceneError> {
        if !self.mesh.is_stale(&self.chunks) {
            return Ok(false);
        }
        let mesh = ChunkMesh::build(&self.chunks, self.chunk, 0, Self::VERTEX_BUDGET)?;
        self.mesh = mesh;
        Ok(true)
    }

    pub fn record(&self) -> Result<ChunkBackedSceneRecord, ChunkBackedDebugSceneError> {
        let vertex_count = u32::try_from(self.mesh.vertices().len())
            .map_err(|_| ChunkBackedDebugSceneError::VertexCountOverflow)?;
        Ok(ChunkBackedSceneRecord {
            chunk_position: self.chunks.position(self.chunk)?,
            section_y: self.mesh.section_y(),
            lifecycle: self.chunks.lifecycle(self.chunk)?,
            block_revision: self.chunks.revision(self.chunk)?,
            occupied_blocks: self.occupied_blocks,
            vertex_count,
            mesh_stale: self.mesh.is_stale(&self.chunks),
        })
    }
}

fn block_coordinate(value: f64) -> Result<i32, CollisionQueryError> {
    if !value.is_finite() {
        return Err(CollisionQueryError::InvalidBounds);
    }
    let floored = libm::floor(value);
    if floored < f64::from(i32::MIN) || floored > f64::from(i32::MAX) {
        return Err(CollisionQueryError::CoordinateOutOfRange);
    }
    Ok(floored as i32)
}

fn world_shape_box(block: BlockPos, shape_box: ShapeBox) -> Result<Aabb, CollisionQueryError> {
    let scale = |axis: usize| f64::from(shape_box.min[axis]) * 0.5;
    let max_scale = |axis: usize| f64::from(shape_box.max[axis]) * 0.5;
    Aabb::new(
        DVec3::new(
            f64::from(block.x) + scale(0),
            f64::from(block.y) + scale(1),
            f64::from(block.z) + scale(2),
        ),
        DVec3::new(
            f64::from(block.x) + max_scale(0),
            f64::from(block.y) + max_scale(1),
            f64::from(block.z) + max_scale(2),
        ),
    )
    .map_err(|_| CollisionQueryError::CoordinateOutOfRange)
}

fn world_local_box(
    block: BlockPos,
    min: [f64; 3],
    max: [f64; 3],
) -> Result<Aabb, CollisionQueryError> {
    Aabb::new(
        DVec3::new(
            f64::from(block.x) + min[0],
            f64::from(block.y) + min[1],
            f64::from(block.z) + min[2],
        ),
        DVec3::new(
            f64::from(block.x) + max[0],
            f64::from(block.y) + max[1],
            f64::from(block.z) + max[2],
        ),
    )
    .map_err(|_| CollisionQueryError::CoordinateOutOfRange)
}

fn map_collision_shape_error(error: ChunkMeshError) -> CollisionQueryError {
    match error {
        ChunkMeshError::UnsupportedBlockState(_) | ChunkMeshError::UnsupportedBlockTexture(_) => {
            CollisionQueryError::UnsupportedBlockState
        }
        ChunkMeshError::StorageError => CollisionQueryError::StorageError,
        ChunkMeshError::ArithmeticOverflow => CollisionQueryError::CoordinateOutOfRange,
        ChunkMeshError::ChunkNotReady | ChunkMeshError::Chunk(ChunkError::ChunkNotResident) => {
            CollisionQueryError::Unloaded
        }
        ChunkMeshError::Chunk(ChunkError::BlockOutOfBounds) => CollisionQueryError::OutOfBounds,
        _ => CollisionQueryError::UnsupportedBlockState,
    }
}

/// Fixed-size 8×4×8 fixture with a synthetic flat opaque floor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntheticFlatWorld {
    blocks: [BlockState; CELL_COUNT],
    revision: u64,
}

impl Default for SyntheticFlatWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntheticFlatWorld {
    /// Creates the diagnostic flat floor; this is not versioned world generation.
    pub fn new() -> Self {
        let mut world = Self::empty();
        for z in 0..DEPTH {
            for x in 0..WIDTH {
                world.blocks[world.index_unchecked(x, 0, z)] = SYNTHETIC_STONE;
            }
        }
        world
    }

    /// Creates an empty bounded fixture for isolated interaction and mesh tests.
    pub const fn empty() -> Self {
        Self {
            blocks: [SYNTHETIC_AIR; CELL_COUNT],
            revision: 0,
        }
    }

    pub const fn origin(&self) -> BlockPos {
        WORLD_ORIGIN
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Reads a block, preserving the distinction between unloaded and invalid Y.
    pub fn block(&self, pos: BlockPos) -> BlockQuery {
        match self.index(pos) {
            Ok(index) => BlockQuery::Loaded(self.blocks[index]),
            Err(DebugWorldError::Unloaded) => BlockQuery::Unloaded,
            Err(_) => BlockQuery::OutOfBounds,
        }
    }

    /// Sets one fixture state and increments the mesh revision on actual change.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Result<(), DebugWorldError> {
        let index = self.index(pos)?;
        if self.blocks[index] == state {
            return Ok(());
        }
        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(DebugWorldError::RevisionOverflow)?;
        self.blocks[index] = state;
        self.revision = next_revision;
        Ok(())
    }

    fn index(&self, pos: BlockPos) -> Result<usize, DebugWorldError> {
        if pos.y < WORLD_ORIGIN.y || pos.y >= WORLD_ORIGIN.y + HEIGHT as i32 {
            return Err(DebugWorldError::OutOfBounds);
        }
        if pos.x < WORLD_ORIGIN.x
            || pos.x >= WORLD_ORIGIN.x + WIDTH as i32
            || pos.z < WORLD_ORIGIN.z
            || pos.z >= WORLD_ORIGIN.z + DEPTH as i32
        {
            return Err(DebugWorldError::Unloaded);
        }
        let x = (pos.x - WORLD_ORIGIN.x) as usize;
        let y = (pos.y - WORLD_ORIGIN.y) as usize;
        let z = (pos.z - WORLD_ORIGIN.z) as usize;
        Ok(self.index_unchecked(x, y, z))
    }

    const fn index_unchecked(&self, x: usize, y: usize, z: usize) -> usize {
        (y * DEPTH + z) * WIDTH + x
    }
}

/// One full-cube selection result in the synthetic fixture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockHit {
    pub block: BlockPos,
    pub state: BlockState,
    pub face: Option<RayFace>,
    pub t: f64,
    pub point: DVec3,
}

/// Finds the nearest full unit cube intersected by a caller-provided camera ray.
/// This bounded scan is a test/debug aid, not the historical gameplay DDA.
pub fn select_block(
    world: &SyntheticFlatWorld,
    ray: Ray,
    max_t: f64,
) -> Result<Option<BlockHit>, RayError> {
    if !max_t.is_finite() || max_t < 0.0 {
        return Err(RayError::InvalidRange);
    }
    let mut nearest: Option<BlockHit> = None;
    for y in 0..HEIGHT {
        for z in 0..DEPTH {
            for x in 0..WIDTH {
                let block = BlockPos::new(
                    WORLD_ORIGIN.x + x as i32,
                    WORLD_ORIGIN.y + y as i32,
                    WORLD_ORIGIN.z + z as i32,
                );
                let state = match world.block(block) {
                    BlockQuery::Loaded(state) if state != SYNTHETIC_AIR => state,
                    _ => continue,
                };
                let bounds = Aabb::new(
                    DVec3::new(f64::from(block.x), f64::from(block.y), f64::from(block.z)),
                    DVec3::new(
                        f64::from(block.x) + 1.0,
                        f64::from(block.y) + 1.0,
                        f64::from(block.z) + 1.0,
                    ),
                )
                .map_err(|_| RayError::NonFinite)?;
                if let Some(hit) = ray.intersect_aabb(bounds, max_t)?
                    && nearest.is_none_or(|current| hit.t < current.t)
                {
                    nearest = Some(BlockHit {
                        block,
                        state,
                        face: hit.face,
                        t: hit.t,
                        point: hit.position,
                    });
                }
            }
        }
    }
    Ok(nearest)
}

/// Removes the selected fixture block if it still has the observed state.
pub fn break_block(world: &mut SyntheticFlatWorld, hit: BlockHit) -> Result<(), DebugWorldError> {
    if world.block(hit.block) != BlockQuery::Loaded(hit.state) || hit.state == SYNTHETIC_AIR {
        return Err(DebugWorldError::StaleSelection);
    }
    world.set_block(hit.block, SYNTHETIC_AIR)
}

/// Places a non-air state in the adjacent cell indicated by a full-cube hit face.
pub fn place_adjacent(
    world: &mut SyntheticFlatWorld,
    hit: BlockHit,
    state: BlockState,
) -> Result<BlockPos, DebugWorldError> {
    if state == SYNTHETIC_AIR {
        return Err(DebugWorldError::AirPlacement);
    }
    if world.block(hit.block) != BlockQuery::Loaded(hit.state) || hit.state == SYNTHETIC_AIR {
        return Err(DebugWorldError::StaleSelection);
    }
    let face = hit.face.ok_or(DebugWorldError::MissingFace)?;
    let (dx, dy, dz) = face_offset(face);
    let target = hit
        .block
        .offset_checked(dx, dy, dz)
        .map_err(|_| DebugWorldError::ArithmeticOverflow)?;
    match world.block(target) {
        BlockQuery::Loaded(SYNTHETIC_AIR) => world.set_block(target, state)?,
        BlockQuery::Loaded(_) => return Err(DebugWorldError::Occupied),
        BlockQuery::Unloaded => return Err(DebugWorldError::Unloaded),
        BlockQuery::OutOfBounds => return Err(DebugWorldError::OutOfBounds),
    }
    Ok(target)
}

const fn face_offset(face: RayFace) -> (i32, i32, i32) {
    match face {
        RayFace::West => (-1, 0, 0),
        RayFace::East => (1, 0, 0),
        RayFace::Down => (0, -1, 0),
        RayFace::Up => (0, 1, 0),
        RayFace::North => (0, 0, -1),
        RayFace::South => (0, 0, 1),
    }
}

/// Bounded opaque full-cube mesh built from one fixture revision.
#[derive(Debug, PartialEq)]
pub struct WorldMesh {
    vertices: Vec<MeshVertex>,
    source_revision: u64,
}

impl WorldMesh {
    /// Builds deterministic exposed full-cube faces with a caller-supplied cap.
    pub fn build(world: &SyntheticFlatWorld, vertex_budget: usize) -> Result<Self, MeshBuildError> {
        if vertex_budget > MAX_MESH_VERTICES {
            return Err(MeshBuildError::VertexBudgetTooLarge);
        }
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(vertex_budget)
            .map_err(|_| MeshBuildError::AllocationFailed)?;

        for y in 0..HEIGHT {
            for z in 0..DEPTH {
                for x in 0..WIDTH {
                    let block = BlockPos::new(
                        WORLD_ORIGIN.x + x as i32,
                        WORLD_ORIGIN.y + y as i32,
                        WORLD_ORIGIN.z + z as i32,
                    );
                    let BlockQuery::Loaded(state) = world.block(block) else {
                        continue;
                    };
                    if state == SYNTHETIC_AIR {
                        continue;
                    }
                    for face in Face::ALL {
                        let (dx, dy, dz) = face.offset();
                        let neighbor = block
                            .offset_checked(dx, dy, dz)
                            .map_err(|_| MeshBuildError::ArithmeticOverflow)?;
                        let face_visible = match world.block(neighbor) {
                            BlockQuery::Loaded(neighbor_state) => neighbor_state == SYNTHETIC_AIR,
                            BlockQuery::Unloaded => true,
                            BlockQuery::OutOfBounds => false,
                        };
                        if face_visible {
                            append_face(&mut vertices, vertex_budget, block, face)?;
                        }
                    }
                }
            }
        }

        Ok(Self {
            vertices,
            source_revision: world.revision(),
        })
    }

    pub fn vertices(&self) -> &[MeshVertex] {
        &self.vertices
    }

    pub const fn origin(&self) -> BlockPos {
        WORLD_ORIGIN
    }

    pub const fn source_revision(&self) -> u64 {
        self.source_revision
    }

    pub const fn is_stale(&self, world: &SyntheticFlatWorld) -> bool {
        self.source_revision != world.revision()
    }

    pub fn view(&self) -> MeshView<'_> {
        MeshView {
            vertices: &self.vertices,
            origin: WORLD_ORIGIN,
        }
    }

    pub fn draw_command(&self) -> DrawMeshCommand<'_> {
        DrawMeshCommand { mesh: self.view() }
    }
}

#[derive(Clone, Copy)]
enum Face {
    West,
    East,
    Down,
    Up,
    North,
    South,
}

impl Face {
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

    const fn corners(self) -> [[f32; 3]; 4] {
        match self {
            Self::West => [
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
                [0.0, 1.0, 0.0],
            ],
            Self::East => [
                [1.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 1.0, 1.0],
            ],
            Self::Down => [
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 1.0],
            ],
            Self::Up => [
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0],
                [1.0, 1.0, 0.0],
            ],
            Self::North => [
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
            ],
            Self::South => [
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                [0.0, 1.0, 1.0],
            ],
        }
    }
}

fn append_face(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    block: BlockPos,
    face: Face,
) -> Result<(), MeshBuildError> {
    let new_len = vertices
        .len()
        .checked_add(6)
        .ok_or(MeshBuildError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(MeshBuildError::VertexBudgetExceeded);
    }
    let base = [
        (block.x - WORLD_ORIGIN.x) as f32,
        (block.y - WORLD_ORIGIN.y) as f32,
        (block.z - WORLD_ORIGIN.z) as f32,
    ];
    let corners = face.corners();
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let color = 0xffff_ffff;
    for corner_index in [0, 1, 2, 0, 2, 3] {
        let corner = corners[corner_index];
        vertices.push(MeshVertex {
            position: [
                base[0] + corner[0],
                base[1] + corner[1],
                base[2] + corner[2],
            ],
            uv: uvs[corner_index],
            texture: crate::texture_atlas::TextureTile::Stone,
            color,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BlockQuery, DebugWorldError, SYNTHETIC_AIR, SYNTHETIC_STONE, SyntheticFlatWorld};
    use crate::world::BlockPos;

    #[test]
    fn revision_overflow_does_not_mutate_the_block() {
        let mut world = SyntheticFlatWorld::empty();
        let pos = BlockPos::new(0, 1, 0);
        world.set_block(pos, SYNTHETIC_STONE).unwrap();
        world.revision = u64::MAX;

        assert_eq!(
            world.set_block(pos, SYNTHETIC_AIR),
            Err(DebugWorldError::RevisionOverflow)
        );
        assert_eq!(world.block(pos), BlockQuery::Loaded(SYNTHETIC_STONE));
        assert_eq!(world.revision(), u64::MAX);
    }
}
