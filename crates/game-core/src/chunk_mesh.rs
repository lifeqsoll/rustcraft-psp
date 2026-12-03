//! Bounded section meshes for the verified full-cube and stone-slab shapes.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::chunks::{
    BlockQuery, ChunkError, ChunkHandle, ChunkLifecycle, ChunkMeshToken, ChunkStore,
};
use crate::mesh::{DrawMeshCommand, MeshVertex, MeshView};
use crate::world::{BlockPos, ChunkPos};

pub const MAX_SECTION_MESH_VERTICES: usize = 16 * 16 * 16 * 6 * 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkMeshError {
    ChunkNotReady,
    Chunk(ChunkError),
    UnsupportedBlockState(BlockState),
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

/// One bounded opaque section mesh and the source block revision it represents.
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
                    let shape = BlockShape::from_state(state)?;
                    if shape.is_empty() {
                        continue;
                    }

                    for face in BlockFace::ALL {
                        for plane in face.planes() {
                            let neighbor_shape = if face.is_boundary_plane(plane) {
                                let (dx, dy, dz) = face.offset();
                                let neighbor = block
                                    .offset_checked(dx, dy, dz)
                                    .map_err(|_| ChunkMeshError::ArithmeticOverflow)?;
                                match chunks.block(neighbor) {
                                    BlockQuery::Loaded(neighbor_state) => {
                                        BlockShape::from_state(neighbor_state)?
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

                            let mut visible = [[false; 2]; 2];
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

                            append_visible_rectangles(
                                &mut vertices,
                                vertex_budget,
                                block,
                                origin,
                                face,
                                plane,
                                visible,
                            )?;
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
struct BlockShape(u8);

impl BlockShape {
    const EMPTY: Self = Self(0);
    const FULL: Self = Self(u8::MAX);
    const LOWER_SLAB: Self = Self(0x0f);
    const UPPER_SLAB: Self = Self(0xf0);

    fn from_state(state: BlockState) -> Result<Self, ChunkMeshError> {
        let shape = match state.legacy_id().raw() {
            0 if state.metadata() == 0 => Self::EMPTY,
            1 | 43 => Self::FULL,
            44 if state.metadata() & 0x08 == 0 => Self::LOWER_SLAB,
            44 => Self::UPPER_SLAB,
            _ => return Err(ChunkMeshError::UnsupportedBlockState(state)),
        };
        Ok(shape)
    }

    const fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn occupied(self, x: u8, y: u8, z: u8) -> bool {
        let bit = y * 4 + z * 2 + x;
        self.0 & (1 << bit) != 0
    }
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
    block: BlockPos,
    origin: BlockPos,
    face: BlockFace,
    plane: u8,
    mut visible: [[bool; 2]; 2],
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
                block,
                origin,
                face,
                plane,
                (u0, u0 + width, v0, v0 + height),
            )?;
        }
    }
    Ok(())
}

fn append_face_rect(
    vertices: &mut Vec<MeshVertex>,
    vertex_budget: usize,
    block: BlockPos,
    origin: BlockPos,
    face: BlockFace,
    plane: u8,
    (u0, u1, v0, v1): (usize, usize, usize, usize),
) -> Result<(), ChunkMeshError> {
    let new_len = vertices
        .len()
        .checked_add(6)
        .ok_or(ChunkMeshError::ArithmeticOverflow)?;
    if new_len > vertex_budget {
        return Err(ChunkMeshError::VertexBudgetExceeded);
    }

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
        (block.x - origin.x) as f32,
        (block.y - origin.y) as f32,
        (block.z - origin.z) as f32,
    ];
    let u_extent = u1 - u0;
    let v_extent = v1 - v0;
    let uvs = [
        [0.0, 0.0],
        [u_extent, 0.0],
        [u_extent, v_extent],
        [0.0, v_extent],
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
            color: 0xffff_ffff,
        });
    }
    Ok(())
}
