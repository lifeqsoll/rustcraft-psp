//! Platform-neutral triangle-list mesh data shared by world fixtures and chunk meshes.

use crate::texture_atlas::TextureTile;
use crate::world::BlockPos;

/// Platform-neutral vertex for a bounded triangle-list world mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub texture: TextureTile,
    pub color: u32,
}

/// Borrowed mesh data and the block-coordinate origin for a platform adapter.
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

/// A rejected bounded mesh build.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeshBuildError {
    VertexBudgetTooLarge,
    VertexBudgetExceeded,
    AllocationFailed,
    ArithmeticOverflow,
}
