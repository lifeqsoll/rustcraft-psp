//! Independent block-write kernels for Minecraft 1.5.2 mineshaft pieces.
//!
//! Piece writes are staged as world-space updates so the caller can validate
//! resident chunks and commit a cross-chunk feature with `ChunkStore`'s atomic
//! batch API. Stairs and crossings are implemented; room and corridor placement
//! remains separate work.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::chunks::ChunkBlockWrite;
use crate::world::BlockPos;
use crate::worldgen::structure::{MineshaftBoundingBox, MineshaftPiece, MineshaftPieceKind};

/// Failure while preparing a mineshaft piece write batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MineshaftPieceWriteError {
    InvalidDirection,
    AllocationFailed,
    MissingBlockData,
    UnsupportedPieceKind(MineshaftPieceKind),
}

/// Plans one supported topology piece for the supplied per-chunk clip.
///
/// Room and corridor variants fail explicitly until their exact placement
/// traces are implemented; callers must not silently omit those components.
pub fn plan_mineshaft_piece_writes<F>(
    piece: MineshaftPiece,
    clip: MineshaftBoundingBox,
    block_at: F,
) -> Result<Vec<ChunkBlockWrite>, MineshaftPieceWriteError>
where
    F: FnMut(BlockPos) -> Option<BlockState>,
{
    match piece.kind {
        MineshaftPieceKind::Stairs => {
            plan_mineshaft_stairs_piece_writes(piece.bounds, piece.direction, clip)
        }
        MineshaftPieceKind::Crossing => {
            plan_mineshaft_crossing_piece_writes(piece.bounds, clip, block_at)
        }
        kind => Err(MineshaftPieceWriteError::UnsupportedPieceKind(kind)),
    }
}

/// Builds the 1.5.2 stairs-piece air carving for one clip box.
///
/// The source piece is three blocks wide and carves a stepped tunnel by
/// clearing its entrance, five descending center segments, and lower exit.
/// Coordinates follow `StructureComponent`'s four legacy facing transforms.
pub fn plan_mineshaft_stairs_piece_writes(
    bounds: MineshaftBoundingBox,
    direction: i32,
    clip: MineshaftBoundingBox,
) -> Result<Vec<ChunkBlockWrite>, MineshaftPieceWriteError> {
    if !(0..=3).contains(&direction) {
        return Err(MineshaftPieceWriteError::InvalidDirection);
    }

    let mut writes = Vec::new();
    writes
        .try_reserve_exact(96)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;

    // Upper entrance and lower exit clearances.
    push_local_air_box(
        &mut writes,
        bounds,
        clip,
        direction,
        MineshaftBoundingBox {
            min_x: 0,
            min_y: 5,
            min_z: 0,
            max_x: 2,
            max_y: 7,
            max_z: 1,
        },
    );
    push_local_air_box(
        &mut writes,
        bounds,
        clip,
        direction,
        MineshaftBoundingBox {
            min_x: 0,
            min_y: 0,
            min_z: 7,
            max_x: 2,
            max_y: 2,
            max_z: 8,
        },
    );

    // The descending flight narrows by one block per step and remains three
    // blocks wide. Java's fourth transition lowers the start by one fewer.
    for step in 0..5 {
        let start_y = 5 - step - if step < 4 { 1 } else { 0 };
        let end_y = 7 - step;
        let local_z = step + 2;
        push_local_air_box(
            &mut writes,
            bounds,
            clip,
            direction,
            MineshaftBoundingBox {
                min_x: 0,
                min_y: start_y,
                min_z: local_z,
                max_x: 2,
                max_y: end_y,
                max_z: local_z,
            },
        );
    }

    sort_writes(&mut writes);
    Ok(writes)
}

/// Builds the 1.5.2 crossing piece's intersecting tunnels, supports, and beams.
///
/// `block_at` must distinguish resident air from unavailable world data. The
/// fixtures cover the three-high cross and the taller crossing with an
/// intermediate chamber. Liquid-boundary rejection remains an explicit
/// follow-up before runtime integration.
pub fn plan_mineshaft_crossing_piece_writes<F>(
    bounds: MineshaftBoundingBox,
    clip: MineshaftBoundingBox,
    mut block_at: F,
) -> Result<Vec<ChunkBlockWrite>, MineshaftPieceWriteError>
where
    F: FnMut(BlockPos) -> Option<BlockState>,
{
    let height = bounds.max_y.wrapping_sub(bounds.min_y).wrapping_add(1);
    let mut writes = Vec::new();
    writes
        .try_reserve_exact(160)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;

    if height > 3 {
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x + 1,
                bounds.min_y,
                bounds.min_z,
                bounds.max_x - 1,
                bounds.min_y + 2,
                bounds.max_z,
            ),
        );
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x,
                bounds.min_y,
                bounds.min_z + 1,
                bounds.max_x,
                bounds.min_y + 2,
                bounds.max_z - 1,
            ),
        );
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x + 1,
                bounds.max_y - 2,
                bounds.min_z,
                bounds.max_x - 1,
                bounds.max_y,
                bounds.max_z,
            ),
        );
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x,
                bounds.max_y - 2,
                bounds.min_z + 1,
                bounds.max_x,
                bounds.max_y,
                bounds.max_z - 1,
            ),
        );
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x + 1,
                bounds.min_y + 3,
                bounds.min_z + 1,
                bounds.max_x - 1,
                bounds.max_y - 1,
                bounds.max_z - 1,
            ),
        );
    } else {
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x + 1,
                bounds.min_y,
                bounds.min_z,
                bounds.max_x - 1,
                bounds.max_y,
                bounds.max_z,
            ),
        );
        push_world_air_box(
            &mut writes,
            clip,
            box_coords(
                bounds.min_x,
                bounds.min_y,
                bounds.min_z + 1,
                bounds.max_x,
                bounds.max_y,
                bounds.max_z - 1,
            ),
        );
    }

    // Four wooden columns hold the opening at all occupied vertical levels.
    for x in [bounds.min_x + 1, bounds.max_x - 1] {
        for z in [bounds.min_z + 1, bounds.max_z - 1] {
            for y in bounds.min_y..=bounds.max_y {
                push_final_write(
                    &mut writes,
                    clip,
                    BlockPos::new(x, y, z),
                    BlockState::from_raw(5),
                );
            }
        }
    }

    // Java lays planks under any part of the crossing that has no floor.
    let support_y = bounds.min_y.wrapping_sub(1);
    for x in bounds.min_x..=bounds.max_x {
        for z in bounds.min_z..=bounds.max_z {
            let support = BlockPos::new(x, support_y, z);
            let state = block_at(support).ok_or(MineshaftPieceWriteError::MissingBlockData)?;
            if state.legacy_id().raw() == 0 {
                push_final_write(&mut writes, clip, support, BlockState::from_raw(5));
            }
        }
    }

    sort_writes(&mut writes);
    Ok(writes)
}

fn push_local_air_box(
    writes: &mut Vec<ChunkBlockWrite>,
    bounds: MineshaftBoundingBox,
    clip: MineshaftBoundingBox,
    direction: i32,
    area: MineshaftBoundingBox,
) {
    for local_y in area.min_y..=area.max_y {
        for local_x in area.min_x..=area.max_x {
            for local_z in area.min_z..=area.max_z {
                let position = local_to_world(bounds, direction, local_x, local_y, local_z);
                push_final_write(writes, clip, position, BlockState::from_raw(0));
            }
        }
    }
}

fn push_world_air_box(
    writes: &mut Vec<ChunkBlockWrite>,
    clip: MineshaftBoundingBox,
    area: MineshaftBoundingBox,
) {
    for y in area.min_y..=area.max_y {
        for x in area.min_x..=area.max_x {
            for z in area.min_z..=area.max_z {
                push_final_write(
                    writes,
                    clip,
                    BlockPos::new(x, y, z),
                    BlockState::from_raw(0),
                );
            }
        }
    }
}

const fn box_coords(
    min_x: i32,
    min_y: i32,
    min_z: i32,
    max_x: i32,
    max_y: i32,
    max_z: i32,
) -> MineshaftBoundingBox {
    MineshaftBoundingBox {
        min_x,
        min_y,
        min_z,
        max_x,
        max_y,
        max_z,
    }
}

fn push_final_write(
    writes: &mut Vec<ChunkBlockWrite>,
    clip: MineshaftBoundingBox,
    position: BlockPos,
    state: BlockState,
) {
    if !contains(clip, position) {
        return;
    }
    if let Some(existing) = writes.iter_mut().find(|write| write.position == position) {
        existing.state = state;
    } else {
        writes.push(ChunkBlockWrite::new(position, state));
    }
}

fn sort_writes(writes: &mut [ChunkBlockWrite]) {
    writes.sort_by_key(|write| (write.position.x, write.position.y, write.position.z));
}

fn local_to_world(
    bounds: MineshaftBoundingBox,
    direction: i32,
    local_x: i32,
    local_y: i32,
    local_z: i32,
) -> BlockPos {
    let (x, z) = match direction {
        0 => (
            bounds.min_x.wrapping_add(local_x),
            bounds.min_z.wrapping_add(local_z),
        ),
        1 => (
            bounds.max_x.wrapping_sub(local_z),
            bounds.min_z.wrapping_add(local_x),
        ),
        2 => (
            bounds.min_x.wrapping_add(local_x),
            bounds.max_z.wrapping_sub(local_z),
        ),
        3 => (
            bounds.min_x.wrapping_add(local_z),
            bounds.min_z.wrapping_add(local_x),
        ),
        _ => unreachable!("direction was validated before coordinate conversion"),
    };
    BlockPos::new(x, bounds.min_y.wrapping_add(local_y), z)
}

fn contains(bounds: MineshaftBoundingBox, position: BlockPos) -> bool {
    bounds.min_x <= position.x
        && position.x <= bounds.max_x
        && bounds.min_y <= position.y
        && position.y <= bounds.max_y
        && bounds.min_z <= position.z
        && position.z <= bounds.max_z
}
