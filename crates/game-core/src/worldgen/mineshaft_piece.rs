//! Independent block-write kernels for Minecraft 1.5.2 mineshaft pieces.
//!
//! Piece writes are staged as world-space updates so the caller can validate
//! resident chunks and commit a cross-chunk feature with `ChunkStore`'s atomic
//! batch API. Corridor minecart loot and CaveSpider entity initialization
//! remain separate from the verified block-write plans.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::chunks::ChunkBlockWrite;
use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::BlockPos;
use crate::worldgen::structure::{MineshaftBoundingBox, MineshaftPiece, MineshaftPieceKind};

/// Failure while preparing a mineshaft piece write batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MineshaftPieceWriteError {
    InvalidDirection,
    InvalidBounds,
    AllocationFailed,
    MissingBlockData,
    InvalidRandomBound,
    LiquidBoundary,
    UnsupportedMinecartChest,
    UnsupportedPieceKind(MineshaftPieceKind),
}

/// Block writes from a corridor placement plus an optional CaveSpider spawner.
/// The spawner position is reported separately because its tile entity and mob
/// initialization are not part of this block-only planner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MineshaftCorridorWritePlan {
    pub writes: Vec<ChunkBlockWrite>,
    pub cave_spawner: Option<BlockPos>,
}

/// Bounds and constructor-selected branches needed to place one corridor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MineshaftCorridorSpec {
    pub bounds: MineshaftBoundingBox,
    pub direction: i32,
    pub has_rails: bool,
    pub has_spiders: bool,
    pub clip: MineshaftBoundingBox,
}

/// Plans the block writes for a Java 1.5.2 mineshaft room.
///
/// `openings` are the room's entrance bounds in world coordinates. The
/// supplied block reader must return `None` for unavailable positions in the
/// clip, including positions inspected by the liquid-boundary check.
pub fn plan_mineshaft_room_piece_writes<F>(
    bounds: MineshaftBoundingBox,
    clip: MineshaftBoundingBox,
    openings: &[MineshaftBoundingBox],
    mut block_at: F,
) -> Result<Vec<ChunkBlockWrite>, MineshaftPieceWriteError>
where
    F: FnMut(BlockPos) -> Option<BlockState>,
{
    if !valid_bounds(bounds) || !valid_bounds(clip) || openings.iter().any(|&b| !valid_bounds(b)) {
        return Err(MineshaftPieceWriteError::InvalidBounds);
    }
    if piece_touches_liquid(bounds, clip, &mut block_at)? {
        return Err(MineshaftPieceWriteError::LiquidBoundary);
    }

    let clip_volume = clipped_volume(clip, clip)?;
    let mut reserve = clipped_volume(bounds, clip)?;
    for &opening in openings {
        reserve = reserve
            .checked_add(clipped_volume(opening, clip)?)
            .ok_or(MineshaftPieceWriteError::AllocationFailed)?;
    }
    reserve = reserve.min(clip_volume);
    let mut writes = Vec::new();
    writes
        .try_reserve_exact(reserve)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;

    // Java first fills only non-air blocks on the room's floor with dirt.
    if (clip.min_y..=clip.max_y).contains(&bounds.min_y) {
        let min_x = bounds.min_x.max(clip.min_x);
        let max_x = bounds.max_x.min(clip.max_x);
        let min_z = bounds.min_z.max(clip.min_z);
        let max_z = bounds.max_z.min(clip.max_z);
        if min_x <= max_x && min_z <= max_z {
            for x in min_x..=max_x {
                for z in min_z..=max_z {
                    let position = BlockPos::new(x, bounds.min_y, z);
                    if read_block(&mut block_at, position)?.legacy_id().raw() != 0 {
                        push_final_write(&mut writes, clip, position, BlockState::from_raw(3));
                    }
                }
            }
        }
    }

    // Carve the lower room volume, each entrance, then the upper volume. The
    // order mirrors the original structure component and makes overlaps exact.
    push_world_air_box(
        &mut writes,
        clip,
        MineshaftBoundingBox {
            min_x: bounds.min_x,
            min_y: bounds.min_y.saturating_add(1),
            min_z: bounds.min_z,
            max_x: bounds.max_x,
            max_y: bounds.max_y.min(bounds.min_y.saturating_add(3)),
            max_z: bounds.max_z,
        },
    );
    for opening in openings {
        push_world_air_box(
            &mut writes,
            clip,
            MineshaftBoundingBox {
                min_x: opening.min_x,
                min_y: opening.max_y.saturating_sub(2),
                min_z: opening.min_z,
                max_x: opening.max_x,
                max_y: opening.max_y,
                max_z: opening.max_z,
            },
        );
    }
    push_world_ellipsoid_air(
        &mut writes,
        clip,
        MineshaftBoundingBox {
            min_x: bounds.min_x,
            min_y: bounds.min_y.saturating_add(4),
            min_z: bounds.min_z,
            max_x: bounds.max_x,
            max_y: bounds.max_y,
            max_z: bounds.max_z,
        },
    );

    sort_writes(&mut writes);
    Ok(writes)
}

/// Plans one supported topology piece for the supplied per-chunk clip.
///
/// Room, corridor, crossing, and stairs block writes have separate planners;
/// unsupported piece kinds fail explicitly so callers cannot silently omit
/// those components.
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

/// Plans the block portion of a Java 1.5.2 mineshaft corridor placement.
///
/// `block_at` must return `None` for unavailable world data. `is_opaque` must
/// match the version's opaque-block table, which controls rail placement.
/// Java RNG consumption is preserved for the supported block-only paths.
/// Minecart chest loot generation returns an explicit unsupported error, and
/// a spider spawner is reported without claiming its CaveSpider tile entity is
/// initialized.
pub fn plan_mineshaft_corridor_piece_writes<F, O>(
    corridor: MineshaftCorridorSpec,
    random: &mut JavaRandom,
    mut block_at: F,
    is_opaque: O,
) -> Result<MineshaftCorridorWritePlan, MineshaftPieceWriteError>
where
    F: FnMut(BlockPos) -> Option<BlockState>,
    O: FnMut(BlockState) -> bool,
{
    let MineshaftCorridorSpec {
        bounds,
        direction,
        has_rails,
        has_spiders,
        clip,
    } = corridor;
    if !(0..=3).contains(&direction) {
        return Err(MineshaftPieceWriteError::InvalidDirection);
    }

    let width = bounds
        .max_x
        .checked_sub(bounds.min_x)
        .and_then(|difference| difference.checked_add(1))
        .ok_or(MineshaftPieceWriteError::InvalidBounds)?;
    let height = bounds
        .max_y
        .checked_sub(bounds.min_y)
        .and_then(|difference| difference.checked_add(1))
        .ok_or(MineshaftPieceWriteError::InvalidBounds)?;
    let depth = bounds
        .max_z
        .checked_sub(bounds.min_z)
        .and_then(|difference| difference.checked_add(1))
        .ok_or(MineshaftPieceWriteError::InvalidBounds)?;
    let (cross_section, length) = if direction == 0 || direction == 2 {
        (width, depth)
    } else {
        (depth, width)
    };
    if height != 3 || cross_section != 3 || ![10, 15, 20].contains(&length) {
        return Err(MineshaftPieceWriteError::InvalidBounds);
    }
    let segments = length / 5;
    let last_z = segments * 5 - 1;
    if piece_touches_liquid(bounds, clip, &mut block_at)? {
        return Err(MineshaftPieceWriteError::LiquidBoundary);
    }

    let reserve = usize::try_from(length)
        .ok()
        .and_then(|value| value.checked_mul(24))
        .ok_or(MineshaftPieceWriteError::AllocationFailed)?;
    let mut writes = Vec::new();
    writes
        .try_reserve_exact(reserve)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;

    // Clear the corridor volume, then apply the randomized roof and web shell.
    write_local_box(
        &mut writes,
        corridor,
        local_box(0, 0, 0, 2, 1, last_z),
        BlockState::from_raw(0),
        BlockState::from_raw(0),
    );
    random_local_box(
        &mut writes,
        corridor,
        random,
        0.8,
        local_box(0, 2, 0, 2, 2, last_z),
        BlockState::from_raw(0),
        BlockState::from_raw(0),
    );
    if has_spiders {
        random_local_box(
            &mut writes,
            corridor,
            random,
            0.6,
            local_box(0, 0, 0, 2, 1, last_z),
            BlockState::from_raw(30),
            BlockState::from_raw(0),
        );
    }

    let mut cave_spawner = None;
    for segment in 0..segments {
        let z = 2 + segment * 5;
        write_local_box(
            &mut writes,
            corridor,
            local_box(0, 0, z, 0, 1, z),
            BlockState::from_raw(85),
            BlockState::from_raw(85),
        );
        write_local_box(
            &mut writes,
            corridor,
            local_box(2, 0, z, 2, 1, z),
            BlockState::from_raw(85),
            BlockState::from_raw(85),
        );

        match next_int(random, 4)? {
            0 => {
                write_local_box(
                    &mut writes,
                    corridor,
                    local_box(0, 2, z, 0, 2, z),
                    BlockState::from_raw(5),
                    BlockState::from_raw(5),
                );
                write_local_box(
                    &mut writes,
                    corridor,
                    local_box(2, 2, z, 2, 2, z),
                    BlockState::from_raw(5),
                    BlockState::from_raw(5),
                );
            }
            _ => {
                write_local_box(
                    &mut writes,
                    corridor,
                    local_box(0, 2, z, 2, 2, z),
                    BlockState::from_raw(5),
                    BlockState::from_raw(5),
                );
            }
        }

        for (chance, x, y, offset, block) in [
            (0.1, 0, 2, -1, 30),
            (0.1, 2, 2, -1, 30),
            (0.1, 0, 2, 1, 30),
            (0.1, 2, 2, 1, 30),
            (0.05, 0, 2, -2, 30),
            (0.05, 2, 2, -2, 30),
            (0.05, 0, 2, 2, 30),
            (0.05, 2, 2, 2, 30),
            (0.05, 1, 2, -1, 50),
            (0.05, 1, 2, 1, 50),
        ] {
            if random.next_float() < chance {
                push_local_state(
                    &mut writes,
                    corridor,
                    BlockPos::new(x, y, z + offset),
                    BlockState::from_raw(block),
                );
            }
        }

        // The original creates a loot-bearing chest minecart here. Its loot
        // table and entity effects are outside this block-only plan.
        if next_int(random, 100)? == 0 {
            return Err(MineshaftPieceWriteError::UnsupportedMinecartChest);
        }
        if next_int(random, 100)? == 0 {
            return Err(MineshaftPieceWriteError::UnsupportedMinecartChest);
        }

        if has_spiders && cave_spawner.is_none() {
            let spawner_z = z - 1 + next_int(random, 3)?;
            let position = local_to_world(bounds, direction, 1, 0, spawner_z);
            if contains(clip, position) {
                cave_spawner = Some(position);
                push_final_write(&mut writes, clip, position, BlockState::from_raw(52));
            }
        }
    }

    // Fill open floor supports before evaluating the rail support predicate.
    for x in 0..=2 {
        for z in 0..=last_z {
            let position = local_to_world(bounds, direction, x, -1, z);
            if read_staged_state(&writes, clip, position, &mut block_at)?
                .legacy_id()
                .raw()
                == 0
            {
                push_local_state(
                    &mut writes,
                    corridor,
                    BlockPos::new(x, -1, z),
                    BlockState::from_raw(5),
                );
            }
        }
    }

    if has_rails {
        let mut is_opaque = is_opaque;
        for z in 0..=last_z {
            let support = local_to_world(bounds, direction, 1, -1, z);
            let state = read_staged_state(&writes, clip, support, &mut block_at)?;
            if state.legacy_id().raw() > 0 && is_opaque(state) && random.next_float() < 0.7 {
                let metadata = if direction == 1 || direction == 3 {
                    1
                } else {
                    0
                };
                push_local_state(
                    &mut writes,
                    corridor,
                    BlockPos::new(1, 0, z),
                    BlockState::from_raw(66 | (metadata << 12)),
                );
            }
        }
    }

    sort_writes(&mut writes);
    Ok(MineshaftCorridorWritePlan {
        writes,
        cave_spawner,
    })
}

fn next_int(random: &mut JavaRandom, bound: i32) -> Result<i32, MineshaftPieceWriteError> {
    random.next_int_bound(bound).map_err(|error| match error {
        JavaRandomError::InvalidBound => MineshaftPieceWriteError::InvalidRandomBound,
    })
}

fn piece_touches_liquid<F: FnMut(BlockPos) -> Option<BlockState>>(
    bounds: MineshaftBoundingBox,
    clip: MineshaftBoundingBox,
    block_at: &mut F,
) -> Result<bool, MineshaftPieceWriteError> {
    let min_x = bounds.min_x.wrapping_sub(1).max(clip.min_x);
    let min_y = bounds.min_y.wrapping_sub(1).max(clip.min_y);
    let min_z = bounds.min_z.wrapping_sub(1).max(clip.min_z);
    let max_x = bounds.max_x.wrapping_add(1).min(clip.max_x);
    let max_y = bounds.max_y.wrapping_add(1).min(clip.max_y);
    let max_z = bounds.max_z.wrapping_add(1).min(clip.max_z);

    for x in min_x..=max_x {
        for z in min_z..=max_z {
            for y in [min_y, max_y] {
                if is_liquid(read_block(block_at, BlockPos::new(x, y, z))?) {
                    return Ok(true);
                }
            }
        }
    }
    for x in min_x..=max_x {
        for y in min_y..=max_y {
            for z in [min_z, max_z] {
                if is_liquid(read_block(block_at, BlockPos::new(x, y, z))?) {
                    return Ok(true);
                }
            }
        }
    }
    for y in min_y..=max_y {
        for z in min_z..=max_z {
            for x in [min_x, max_x] {
                if is_liquid(read_block(block_at, BlockPos::new(x, y, z))?) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn valid_bounds(bounds: MineshaftBoundingBox) -> bool {
    bounds.min_x <= bounds.max_x && bounds.min_y <= bounds.max_y && bounds.min_z <= bounds.max_z
}

fn clipped_volume(
    bounds: MineshaftBoundingBox,
    clip: MineshaftBoundingBox,
) -> Result<usize, MineshaftPieceWriteError> {
    let min_x = bounds.min_x.max(clip.min_x);
    let min_y = bounds.min_y.max(clip.min_y);
    let min_z = bounds.min_z.max(clip.min_z);
    let max_x = bounds.max_x.min(clip.max_x);
    let max_y = bounds.max_y.min(clip.max_y);
    let max_z = bounds.max_z.min(clip.max_z);
    if min_x > max_x || min_y > max_y || min_z > max_z {
        return Ok(0);
    }

    let width = usize::try_from(i64::from(max_x) - i64::from(min_x) + 1)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;
    let height = usize::try_from(i64::from(max_y) - i64::from(min_y) + 1)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;
    let depth = usize::try_from(i64::from(max_z) - i64::from(min_z) + 1)
        .map_err(|_| MineshaftPieceWriteError::AllocationFailed)?;
    width
        .checked_mul(height)
        .and_then(|area| area.checked_mul(depth))
        .ok_or(MineshaftPieceWriteError::AllocationFailed)
}

fn read_block<F: FnMut(BlockPos) -> Option<BlockState>>(
    block_at: &mut F,
    position: BlockPos,
) -> Result<BlockState, MineshaftPieceWriteError> {
    block_at(position).ok_or(MineshaftPieceWriteError::MissingBlockData)
}

fn read_staged_state<F: FnMut(BlockPos) -> Option<BlockState>>(
    writes: &[ChunkBlockWrite],
    clip: MineshaftBoundingBox,
    position: BlockPos,
    block_at: &mut F,
) -> Result<BlockState, MineshaftPieceWriteError> {
    if !contains(clip, position) {
        return Ok(BlockState::from_raw(0));
    }
    writes
        .iter()
        .rev()
        .find(|write| write.position == position)
        .map(|write| write.state)
        .map_or_else(|| read_block(block_at, position), Ok)
}

fn is_liquid(state: BlockState) -> bool {
    matches!(state.legacy_id().raw(), 8..=11)
}

fn random_local_box(
    writes: &mut Vec<ChunkBlockWrite>,
    corridor: MineshaftCorridorSpec,
    random: &mut JavaRandom,
    chance: f32,
    area: MineshaftBoundingBox,
    boundary: BlockState,
    inside: BlockState,
) {
    for y in area.min_y..=area.max_y {
        for x in area.min_x..=area.max_x {
            for z in area.min_z..=area.max_z {
                if random.next_float() <= chance {
                    let state = if x == area.min_x
                        || x == area.max_x
                        || y == area.min_y
                        || y == area.max_y
                        || z == area.min_z
                        || z == area.max_z
                    {
                        boundary
                    } else {
                        inside
                    };
                    push_local_state(writes, corridor, BlockPos::new(x, y, z), state);
                }
            }
        }
    }
}

fn write_local_box(
    writes: &mut Vec<ChunkBlockWrite>,
    corridor: MineshaftCorridorSpec,
    area: MineshaftBoundingBox,
    boundary: BlockState,
    inside: BlockState,
) {
    for y in area.min_y..=area.max_y {
        for x in area.min_x..=area.max_x {
            for z in area.min_z..=area.max_z {
                let state = if x == area.min_x
                    || x == area.max_x
                    || y == area.min_y
                    || y == area.max_y
                    || z == area.min_z
                    || z == area.max_z
                {
                    boundary
                } else {
                    inside
                };
                push_local_state(writes, corridor, BlockPos::new(x, y, z), state);
            }
        }
    }
}

fn push_local_state(
    writes: &mut Vec<ChunkBlockWrite>,
    corridor: MineshaftCorridorSpec,
    local: BlockPos,
    state: BlockState,
) {
    push_final_write(
        writes,
        corridor.clip,
        local_to_world(
            corridor.bounds,
            corridor.direction,
            local.x,
            local.y,
            local.z,
        ),
        state,
    );
}

const fn local_box(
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
    if !valid_bounds(area) {
        return;
    }
    let min_x = area.min_x.max(clip.min_x);
    let min_y = area.min_y.max(clip.min_y);
    let min_z = area.min_z.max(clip.min_z);
    let max_x = area.max_x.min(clip.max_x);
    let max_y = area.max_y.min(clip.max_y);
    let max_z = area.max_z.min(clip.max_z);
    if min_x > max_x || min_y > max_y || min_z > max_z {
        return;
    }
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            for z in min_z..=max_z {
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

fn push_world_ellipsoid_air(
    writes: &mut Vec<ChunkBlockWrite>,
    clip: MineshaftBoundingBox,
    area: MineshaftBoundingBox,
) {
    if !valid_bounds(area) {
        return;
    }
    let size_x = (i64::from(area.max_x) - i64::from(area.min_x) + 1) as f32;
    let size_y = (i64::from(area.max_y) - i64::from(area.min_y) + 1) as f32;
    let size_z = (i64::from(area.max_z) - i64::from(area.min_z) + 1) as f32;
    let center_x = area.min_x as f32 + size_x / 2.0;
    let center_z = area.min_z as f32 + size_z / 2.0;
    let min_x = area.min_x.max(clip.min_x);
    let min_y = area.min_y.max(clip.min_y);
    let min_z = area.min_z.max(clip.min_z);
    let max_x = area.max_x.min(clip.max_x);
    let max_y = area.max_y.min(clip.max_y);
    let max_z = area.max_z.min(clip.max_z);
    if min_x > max_x || min_y > max_y || min_z > max_z {
        return;
    }
    for y in min_y..=max_y {
        let normalized_y = (y as f32 - area.min_y as f32) / size_y;
        for x in min_x..=max_x {
            let normalized_x = (x as f32 - center_x) / (size_x * 0.5);
            for z in min_z..=max_z {
                let normalized_z = (z as f32 - center_z) / (size_z * 0.5);
                let distance = normalized_x * normalized_x
                    + normalized_y * normalized_y
                    + normalized_z * normalized_z;
                if distance <= 1.05 {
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
