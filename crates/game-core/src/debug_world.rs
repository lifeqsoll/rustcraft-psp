//! Bounded synthetic world fixture used for engine and renderer smoke tests.
//!
//! This module is deliberately not a Minecraft profile: its flat terrain,
//! full-cube shapes, block selection, and mutation rules are diagnostic only.

use alloc::vec::Vec;

use crate::{
    blocks::BlockState,
    math::{Aabb, DVec3, Ray, RayError, RayFace},
    world::BlockPos,
};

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

/// Platform-neutral vertex for a bounded triangle-list world mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub color: u32,
}

/// Borrowed mesh data and the block-coordinate origin to pass to a platform adapter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshView<'a> {
    pub vertices: &'a [MeshVertex],
    pub origin: BlockPos,
}

/// Portable draw operation; the adapter converts its origin to a backend transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawMeshCommand<'a> {
    pub mesh: MeshView<'a>,
}

/// A rejected mesh build.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeshBuildError {
    VertexBudgetTooLarge,
    VertexBudgetExceeded,
    AllocationFailed,
    ArithmeticOverflow,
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
