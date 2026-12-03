//! Bounded full-cube section meshes built from world-ready chunk storage.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::chunks::{
    BlockQuery, ChunkError, ChunkHandle, ChunkLifecycle, ChunkMeshToken, ChunkStore,
};
use crate::mesh::{DrawMeshCommand, MeshVertex, MeshView};
use crate::world::{BlockPos, ChunkPos};

pub const MAX_SECTION_MESH_VERTICES: usize = 16 * 16 * 16 * 6 * 6;

const AIR: BlockState = BlockState::from_raw(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkMeshError {
    ChunkNotReady,
    Chunk(ChunkError),
    VertexBudgetTooLarge,
    VertexBudgetExceeded,
    AllocationFailed,
    ArithmeticOverflow,
    StorageError,
}

impl From<ChunkError> for ChunkMeshError {
    fn from(error: ChunkError) -> Self {
        Self::Chunk(error)
    }
}

/// One bounded opaque-cube section mesh and the source block revision it represents.
#[derive(Debug, PartialEq)]
pub struct ChunkMesh {
    handle: ChunkHandle,
    section_y: u8,
    origin: BlockPos,
    vertices: Vec<MeshVertex>,
    source_revision: u64,
    neighbor_tokens: [(ChunkPos, Option<ChunkMeshToken>); 4],
}

impl ChunkMesh {
    pub fn build(
        chunks: &ChunkStore,
        handle: ChunkHandle,
        section_y: u8,
        vertex_budget: usize,
    ) -> Result<Self, ChunkMeshError> {
        if usize::from(section_y) >= 16 {
            return Err(ChunkMeshError::Chunk(ChunkError::InvalidSectionY));
        }
        if vertex_budget > MAX_SECTION_MESH_VERTICES {
            return Err(ChunkMeshError::VertexBudgetTooLarge);
        }
        if chunks.lifecycle(handle)? != ChunkLifecycle::Ready {
            return Err(ChunkMeshError::ChunkNotReady);
        }

        let chunk_position = chunks.position(handle)?;
        let chunk_origin = chunk_position
            .block_origin()
            .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
        let origin = BlockPos::new(chunk_origin.x, i32::from(section_y) * 16, chunk_origin.z);
        let neighbor_positions = [
            ChunkPos::new(
                chunk_position
                    .x
                    .checked_sub(1)
                    .ok_or(ChunkMeshError::ArithmeticOverflow)?,
                chunk_position.z,
            ),
            ChunkPos::new(
                chunk_position
                    .x
                    .checked_add(1)
                    .ok_or(ChunkMeshError::ArithmeticOverflow)?,
                chunk_position.z,
            ),
            ChunkPos::new(
                chunk_position.x,
                chunk_position
                    .z
                    .checked_sub(1)
                    .ok_or(ChunkMeshError::ArithmeticOverflow)?,
            ),
            ChunkPos::new(
                chunk_position.x,
                chunk_position
                    .z
                    .checked_add(1)
                    .ok_or(ChunkMeshError::ArithmeticOverflow)?,
            ),
        ];
        let neighbor_tokens =
            neighbor_positions.map(|position| (position, chunks.mesh_token(position)));
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(vertex_budget)
            .map_err(|_| ChunkMeshError::AllocationFailed)?;

        for local_y in 0..16 {
            for local_z in 0..16 {
                for local_x in 0..16 {
                    let block =
                        BlockPos::new(origin.x + local_x, origin.y + local_y, origin.z + local_z);
                    let state = match chunks.block(block) {
                        BlockQuery::Loaded(state) => state,
                        BlockQuery::Unloaded => return Err(ChunkMeshError::ChunkNotReady),
                        BlockQuery::OutOfBounds => continue,
                        BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
                    };
                    if state == AIR {
                        continue;
                    }

                    for face in CubeFace::ALL {
                        let (dx, dy, dz) = face.offset();
                        let neighbor = block
                            .offset_checked(dx, dy, dz)
                            .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
                        let visible = match chunks.block(neighbor) {
                            BlockQuery::Loaded(neighbor_state) => neighbor_state == AIR,
                            BlockQuery::Unloaded => true,
                            BlockQuery::OutOfBounds => false,
                            BlockQuery::StorageError => return Err(ChunkMeshError::StorageError),
                        };
                        if visible {
                            append_face(&mut vertices, vertex_budget, block, origin, face)?;
                        }
                    }
                }
            }
        }

        Ok(Self {
            handle,
            section_y,
            origin,
            vertices,
            source_revision: chunks.revision(handle)?,
            neighbor_tokens,
        })
    }

    pub fn vertices(&self) -> &[MeshVertex] {
        &self.vertices
    }

    pub const fn section_y(&self) -> u8 {
        self.section_y
    }

    pub const fn origin(&self) -> BlockPos {
        self.origin
    }

    pub const fn source_revision(&self) -> u64 {
        self.source_revision
    }

    /// Returns true when this chunk was edited or its handle was evicted/reused.
    pub fn is_stale(&self, chunks: &ChunkStore) -> bool {
        if chunks.lifecycle(self.handle) != Ok(ChunkLifecycle::Ready)
            || chunks.revision(self.handle) != Ok(self.source_revision)
        {
            return true;
        }
        self.neighbor_tokens
            .iter()
            .any(|(position, token)| chunks.mesh_token(*position) != *token)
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

#[derive(Clone, Copy)]
enum CubeFace {
    West,
    East,
    Down,
    Up,
    North,
    South,
}

impl CubeFace {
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
    origin: BlockPos,
    face: CubeFace,
) -> Result<(), ChunkMeshError> {
    let new_len = vertices
        .len()
        .checked_add(6)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }
    let base = [
        (block.x - origin.x) as f32,
        (block.y - origin.y) as f32,
        (block.z - origin.z) as f32,
    ];
    let corners = face.corners();
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    for corner_index in [0, 1, 2, 0, 2, 3] {
        let corner = corners[corner_index];
        vertices.push(MeshVertex {
            position: [
                base[0] + corner[0],
                base[1] + corner[1],
                base[2] + corner[2],
            ],
            uv: uvs[corner_index],
            color: 0xffff_ffff,
        });
    }
    Ok(())
}
