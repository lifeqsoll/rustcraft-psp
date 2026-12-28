//! Bounded legacy block targeting and edits against world-ready chunk storage.
//!
//! The current profile resolves air, cubes, stone slabs, and modeled stairs.
//! Other non-air states fail explicitly until their 1.5.2 shapes are implemented.

use crate::{
    blocks::BlockState,
    chunk_mesh::{ChunkMeshError, SelectionShape, selection_shape_for_state},
    chunks::{BlockQuery, ChunkBlockWrite, ChunkError, ChunkStore},
    fluids::blocks_flow,
    inventory::BucketKind,
    math::{DVec3, Ray, RayError, RayFace},
    player::PlayerController,
    world::BlockPos,
};

const AIR_ID: u16 = 0;
const STONE_ID: u16 = 1;
const DOUBLE_STONE_SLAB_ID: u16 = 43;
const STONE_SLAB_ID: u16 = 44;
const TORCH_ID: u16 = 50;
const MAX_DDA_STEPS: usize = 200;
const NO_CROSSING: f64 = 999.0;

/// The original client interaction manager's survival block reach (`bdr.d()`).
pub const SURVIVAL_BLOCK_REACH: f64 = 4.5;
/// The original client interaction manager's creative block reach (`bdr.d()`).
pub const CREATIVE_BLOCK_REACH: f64 = 5.0;

/// A targeting/edit failure that preserves missing, invalid and unsupported data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockInteractionError {
    Ray(RayError),
    CoordinateOutOfRange,
    UnloadedChunk,
    OutOfWorldBounds,
    StorageError,
    UnsupportedBlockState,
    StaleSelection,
    Occupied,
    AirPlacement,
    EmptyBucketPlacement,
    BucketSourceNotFound,
    ArithmeticOverflow,
    ConflictingPresses,
    Chunk(ChunkError),
}

/// Attack/use values supplied here are press edges from the input tracker.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayerInteractionInput {
    pub attack_pressed: bool,
    pub use_pressed: bool,
}

/// A player-facing interaction intent, ready for the mining or item-use system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerInteractionAction {
    None,
    Attack(ChunkBlockHit),
    Use(ChunkBlockHit),
}

/// Target and one press-edge intent resolved for the current simulation tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerInteractionTick {
    pub target: Option<ChunkBlockHit>,
    pub action: PlayerInteractionAction,
}

/// A ray hit tied to the observed chunk revision so old selections cannot edit newer data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChunkBlockHit {
    pub block: BlockPos,
    pub state: BlockState,
    pub face: RayFace,
    pub t: f64,
    pub point: DVec3,
    chunk_revision: u64,
}

/// Traverses at most the original 1.5.2 World ray's 200 voxel steps.
///
/// Full cubes, double slabs, half slabs, and the currently modeled stair
/// families use their 1.5.2 selection bounds. Other shapes fail explicitly.
pub fn ray_trace_chunk_blocks(
    chunks: &ChunkStore,
    ray: Ray,
    max_t: f64,
) -> Result<Option<ChunkBlockHit>, BlockInteractionError> {
    ray_trace_chunk_blocks_with_stop_on_liquid(chunks, ray, max_t, false)
}

/// Traces the normal block selection path, optionally matching the 1.5.2
/// `stopOnLiquid` ray mode used by an empty bucket. Only source liquid levels
/// are collidable in that mode; ordinary targeting still ignores liquids.
pub fn ray_trace_chunk_blocks_with_stop_on_liquid(
    chunks: &ChunkStore,
    ray: Ray,
    max_t: f64,
    stop_on_liquid: bool,
) -> Result<Option<ChunkBlockHit>, BlockInteractionError> {
    let end = ray.segment_end(max_t).map_err(BlockInteractionError::Ray)?;
    let mut cell = BlockPos::new(
        floor_block(ray.origin().x)?,
        floor_block(ray.origin().y)?,
        floor_block(ray.origin().z)?,
    );
    let target = BlockPos::new(
        floor_block(end.x)?,
        floor_block(end.y)?,
        floor_block(end.z)?,
    );
    let mut point = ray.origin();

    for step in 0..=MAX_DDA_STEPS {
        let state = query_supported_state(chunks, cell)?;
        let liquid = matches!(state.legacy_id().raw(), 8..=11);
        let shape = if stop_on_liquid && liquid {
            (state.metadata() == 0).then_some(SelectionShape::LocalAabb {
                min: [0.0; 3],
                max: [1.0; 3],
            })
        } else {
            Some(selection_shape_for_state(chunks, cell, state).map_err(map_shape_error)?)
        };
        if let Some(shape) = shape
            && !shape.is_empty()
            && let Some((t, hit_point, face)) =
                intersect_block_shape(ray, max_t, cell, state, shape)?
        {
            let revision = chunks
                .ready_revision(cell.chunk())
                .ok_or(BlockInteractionError::UnloadedChunk)?;
            return Ok(Some(ChunkBlockHit {
                block: cell,
                state,
                face,
                t,
                point: hit_point,
                chunk_revision: revision,
            }));
        }
        if cell == target || step == MAX_DDA_STEPS {
            return Ok(None);
        }

        let delta = DVec3::new(end.x - point.x, end.y - point.y, end.z - point.z);
        let x_boundary = crossing_boundary(cell.x, target.x);
        let y_boundary = crossing_boundary(cell.y, target.y);
        let z_boundary = crossing_boundary(cell.z, target.z);
        let tx = crossing_fraction(x_boundary, point.x, delta.x)?;
        let ty = crossing_fraction(y_boundary, point.y, delta.y)?;
        let tz = crossing_fraction(z_boundary, point.z, delta.z)?;

        // The original compares strictly: ties fall through to Z, then Y.
        if tx < ty && tx < tz {
            let boundary = x_boundary.ok_or(BlockInteractionError::ArithmeticOverflow)?;
            point = interpolate(point, delta, tx, 0, f64::from(boundary));
            (cell, point) = cell_after_crossing(point, 0, target.x < cell.x)?;
        } else if ty < tz {
            let boundary = y_boundary.ok_or(BlockInteractionError::ArithmeticOverflow)?;
            point = interpolate(point, delta, ty, 1, f64::from(boundary));
            (cell, point) = cell_after_crossing(point, 1, target.y < cell.y)?;
        } else {
            let boundary = z_boundary.ok_or(BlockInteractionError::ArithmeticOverflow)?;
            point = interpolate(point, delta, tz, 2, f64::from(boundary));
            (cell, point) = cell_after_crossing(point, 2, target.z < cell.z)?;
        }
    }

    Ok(None)
}

/// Resolves the current player's look target and routes one Attack/Use press edge.
///
/// This deliberately returns intents instead of instantly editing blocks:
/// mining progress, item use, placement collision and game-mode rules belong to
/// their own behavior systems. `max_reach` is the scalar used to extend the
/// historical look vector, which is not normalized again here.
pub fn player_interaction_tick(
    chunks: &ChunkStore,
    player: &PlayerController,
    input: PlayerInteractionInput,
    max_reach: f64,
) -> Result<PlayerInteractionTick, BlockInteractionError> {
    player_interaction_tick_with_stop_on_liquid(chunks, player, input, max_reach, false)
}

/// Resolves an interaction with an explicit historical liquid-ray mode.
pub fn player_interaction_tick_with_stop_on_liquid(
    chunks: &ChunkStore,
    player: &PlayerController,
    input: PlayerInteractionInput,
    max_reach: f64,
    stop_on_liquid: bool,
) -> Result<PlayerInteractionTick, BlockInteractionError> {
    if input.attack_pressed && input.use_pressed {
        return Err(BlockInteractionError::ConflictingPresses);
    }
    let ray = player.look_ray().map_err(BlockInteractionError::Ray)?;
    let target =
        ray_trace_chunk_blocks_with_stop_on_liquid(chunks, ray, max_reach, stop_on_liquid)?;
    let action = match (target, input.attack_pressed, input.use_pressed) {
        (Some(hit), true, false) => PlayerInteractionAction::Attack(hit),
        (Some(hit), false, true) => PlayerInteractionAction::Use(hit),
        _ => PlayerInteractionAction::None,
    };
    Ok(PlayerInteractionTick { target, action })
}

/// Removes the selected block only while its source chunk revision is unchanged.
pub fn break_chunk_block(
    chunks: &mut ChunkStore,
    hit: ChunkBlockHit,
) -> Result<(), BlockInteractionError> {
    let write = prepare_break_chunk_block(chunks, hit)?;
    chunks
        .set_block(write.position, write.state)
        .map_err(map_chunk_error)
}

/// Validate a selected target and return its removal without changing storage.
/// Runtime transactions use the write to reserve liquid ticks before commit.
pub fn prepare_break_chunk_block(
    chunks: &ChunkStore,
    hit: ChunkBlockHit,
) -> Result<ChunkBlockWrite, BlockInteractionError> {
    validate_hit(chunks, hit)?;
    Ok(ChunkBlockWrite::new(hit.block, BlockState::from_raw(0)))
}

/// Places a modeled, non-air block state against the selected face.
/// Torch metadata is derived from that face, as in the original 1.5.2 client.
pub fn place_chunk_block(
    chunks: &mut ChunkStore,
    hit: ChunkBlockHit,
    state: BlockState,
) -> Result<BlockPos, BlockInteractionError> {
    let write = prepare_place_chunk_block(chunks, hit, state)?;
    chunks
        .set_block(write.position, write.state)
        .map_err(map_chunk_error)?;
    Ok(write.position)
}

/// Validate placement, collision and block shape without changing storage.
/// Runtime transactions combine this write with neighbor/fluid wake-ups.
pub fn prepare_place_chunk_block(
    chunks: &ChunkStore,
    hit: ChunkBlockHit,
    state: BlockState,
) -> Result<ChunkBlockWrite, BlockInteractionError> {
    validate_hit(chunks, hit)?;
    if state.legacy_id().raw() == AIR_ID {
        return Err(BlockInteractionError::AirPlacement);
    }
    let (dx, dy, dz) = face_offset(hit.face);
    let target = hit
        .block
        .offset_checked(dx, dy, dz)
        .map_err(|_| BlockInteractionError::ArithmeticOverflow)?;
    let state = placement_state(state, hit.face)?;
    let placement_shape =
        selection_shape_for_state(chunks, target, state).map_err(map_shape_error)?;
    if placement_shape.is_empty() {
        return Err(BlockInteractionError::UnsupportedBlockState);
    }
    match query_supported_state(chunks, target) {
        Ok(state) if state.legacy_id().raw() == AIR_ID => {}
        Ok(_) => return Err(BlockInteractionError::Occupied),
        Err(error) => return Err(error),
    }
    Ok(ChunkBlockWrite::new(target, state))
}

/// Prepares the source block placed by a filled Java 1.5.2 bucket. Water and
/// lava buckets place the flowing block at metadata zero; Creative use does
/// not consume or transform the inventory item.
pub fn prepare_bucket_placement(
    chunks: &ChunkStore,
    hit: ChunkBlockHit,
    bucket: BucketKind,
) -> Result<ChunkBlockWrite, BlockInteractionError> {
    validate_hit(chunks, hit)?;
    let state = match bucket {
        BucketKind::Empty => return Err(BlockInteractionError::EmptyBucketPlacement),
        BucketKind::Water => BlockState::from_raw(8),
        BucketKind::Lava => BlockState::from_raw(10),
    };
    let (dx, dy, dz) = face_offset(hit.face);
    let target = hit
        .block
        .offset_checked(dx, dy, dz)
        .map_err(|_| BlockInteractionError::ArithmeticOverflow)?;
    match chunks.block(target) {
        BlockQuery::Loaded(existing)
            if existing.legacy_id().raw() == AIR_ID && existing.metadata() == 0 => {}
        BlockQuery::Loaded(existing) if !blocks_flow(existing) => {}
        BlockQuery::Loaded(_) => return Err(BlockInteractionError::Occupied),
        BlockQuery::Unloaded => return Err(BlockInteractionError::UnloadedChunk),
        BlockQuery::OutOfBounds => return Err(BlockInteractionError::OutOfWorldBounds),
        BlockQuery::StorageError => return Err(BlockInteractionError::StorageError),
    }
    Ok(ChunkBlockWrite::new(target, state))
}

/// Classifies the only block states an empty 1.5.2 bucket can remove: source
/// level zero from water or lava, whether the block is flowing or stationary.
pub const fn bucket_pickup_kind(state: BlockState) -> Option<BucketKind> {
    if state.metadata() != 0 {
        return None;
    }
    match state.legacy_id().raw() {
        8 | 9 => Some(BucketKind::Water),
        10 | 11 => Some(BucketKind::Lava),
        _ => None,
    }
}

/// Validates the selected liquid source and returns its atomic removal write.
pub fn prepare_bucket_pickup(
    chunks: &ChunkStore,
    hit: ChunkBlockHit,
) -> Result<Option<(BucketKind, ChunkBlockWrite)>, BlockInteractionError> {
    validate_hit(chunks, hit)?;
    Ok(bucket_pickup_kind(hit.state).map(|bucket| {
        (
            bucket,
            ChunkBlockWrite::new(hit.block, BlockState::from_raw(AIR_ID)),
        )
    }))
}

/// A creative bucket interaction keeps the held bucket identity and count.
/// The legacy client removes a picked source but returns the original empty
/// bucket stack; placing a filled bucket likewise leaves it filled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreativeBucketAction {
    PickedUp(BucketKind),
    Placed(BucketKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PreparedCreativeBucketAction {
    pub edit: ChunkBlockWrite,
    pub action: CreativeBucketAction,
    pub held_bucket_after: BucketKind,
}

/// Prepares a Creative bucket operation without changing its inventory stack.
pub fn prepare_creative_bucket_action(
    chunks: &ChunkStore,
    hit: ChunkBlockHit,
    bucket: BucketKind,
) -> Result<PreparedCreativeBucketAction, BlockInteractionError> {
    match bucket {
        BucketKind::Empty => {
            let Some((liquid, edit)) = prepare_bucket_pickup(chunks, hit)? else {
                return Err(BlockInteractionError::BucketSourceNotFound);
            };
            Ok(PreparedCreativeBucketAction {
                edit,
                action: CreativeBucketAction::PickedUp(liquid),
                held_bucket_after: BucketKind::Empty,
            })
        }
        BucketKind::Water | BucketKind::Lava => Ok(PreparedCreativeBucketAction {
            edit: prepare_bucket_placement(chunks, hit, bucket)?,
            action: CreativeBucketAction::Placed(bucket),
            held_bucket_after: bucket,
        }),
    }
}

fn placement_state(state: BlockState, face: RayFace) -> Result<BlockState, BlockInteractionError> {
    if state.legacy_id().raw() != TORCH_ID {
        return Ok(state);
    }
    let metadata: u16 = match face {
        RayFace::East => 1,
        RayFace::West => 2,
        RayFace::South => 3,
        RayFace::North => 4,
        RayFace::Up => 5,
        RayFace::Down => return Err(BlockInteractionError::UnsupportedBlockState),
    };
    Ok(BlockState::from_raw(TORCH_ID | (metadata << 12)))
}

fn validate_hit(chunks: &ChunkStore, hit: ChunkBlockHit) -> Result<(), BlockInteractionError> {
    let current_revision = chunks
        .ready_revision(hit.block.chunk())
        .ok_or(BlockInteractionError::UnloadedChunk)?;
    if current_revision != hit.chunk_revision
        || query_supported_state(chunks, hit.block)? != hit.state
        || hit.state.legacy_id().raw() == AIR_ID
    {
        return Err(BlockInteractionError::StaleSelection);
    }
    Ok(())
}

fn query_supported_state(
    chunks: &ChunkStore,
    position: BlockPos,
) -> Result<BlockState, BlockInteractionError> {
    match chunks.block(position) {
        BlockQuery::Loaded(state) if state.legacy_id().raw() == AIR_ID && state.metadata() == 0 => {
            Ok(BlockState::from_raw(0))
        }
        BlockQuery::Loaded(state) => {
            selection_shape_for_state(chunks, position, state).map_err(map_shape_error)?;
            Ok(state)
        }
        BlockQuery::Unloaded => Err(BlockInteractionError::UnloadedChunk),
        BlockQuery::OutOfBounds => Err(BlockInteractionError::OutOfWorldBounds),
        BlockQuery::StorageError => Err(BlockInteractionError::StorageError),
    }
}

fn intersect_block_shape(
    ray: Ray,
    max_t: f64,
    block: BlockPos,
    state: BlockState,
    shape: SelectionShape,
) -> Result<Option<(f64, DVec3, RayFace)>, BlockInteractionError> {
    let min = [f64::from(block.x), f64::from(block.y), f64::from(block.z)];
    let shape = match shape {
        SelectionShape::LocalAabb {
            min: local_min,
            max: local_max,
        } => {
            return intersect_box(
                ray,
                max_t,
                [
                    min[0] + local_min[0],
                    min[1] + local_min[1],
                    min[2] + local_min[2],
                ],
                [
                    min[0] + local_max[0],
                    min[1] + local_max[1],
                    min[2] + local_max[2],
                ],
            );
        }
        SelectionShape::HalfCells(shape) => shape,
    };
    let full_cube = matches!(state.legacy_id().raw(), STONE_ID | DOUBLE_STONE_SLAB_ID);
    if full_cube {
        return intersect_box(ray, max_t, min, [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0]);
    }
    if state.legacy_id().raw() == STONE_SLAB_ID {
        let (min_y, max_y) = if state.metadata() & 0x08 == 0 {
            (0.0, 0.5)
        } else {
            (0.5, 1.0)
        };
        return intersect_box(
            ray,
            max_t,
            [min[0], min[1] + min_y, min[2]],
            [min[0] + 1.0, min[1] + max_y, min[2] + 1.0],
        );
    }

    let mut nearest = None;
    // BlockStairs.rayTrace tests each oriented half-cell and retains the
    // closest intersection from the ray origin. Cell index is y*4+z*2+x.
    for index in 0..8 {
        let x = (index & 1) as u8;
        let y = ((index >> 2) & 1) as u8;
        let z = ((index >> 1) & 1) as u8;
        if !shape.occupied(x, y, z) {
            continue;
        }
        let half_min = [
            min[0] + f64::from(x) * 0.5,
            min[1] + f64::from(y) * 0.5,
            min[2] + f64::from(z) * 0.5,
        ];
        let half_max = [half_min[0] + 0.5, half_min[1] + 0.5, half_min[2] + 0.5];
        if let Some(hit) = intersect_box(ray, max_t, half_min, half_max)?
            && nearest.is_none_or(|current: (f64, DVec3, RayFace)| hit.0 < current.0)
        {
            nearest = Some(hit);
        }
    }
    Ok(nearest)
}

fn intersect_box(
    ray: Ray,
    max_t: f64,
    min: [f64; 3],
    max: [f64; 3],
) -> Result<Option<(f64, DVec3, RayFace)>, BlockInteractionError> {
    let origin = ray.origin();
    let direction = ray.direction();
    let origins = [origin.x, origin.y, origin.z];
    let directions = [direction.x, direction.y, direction.z];
    let mut nearest: Option<(f64, DVec3, RayFace)> = None;
    // Block.rayTrace tests west/east, down/up, north/south planes in this order.
    for (axis, plane, face) in [
        (0, min[0], RayFace::West),
        (0, max[0], RayFace::East),
        (1, min[1], RayFace::Down),
        (1, max[1], RayFace::Up),
        (2, min[2], RayFace::North),
        (2, max[2], RayFace::South),
    ] {
        let component = directions[axis];
        if component == 0.0 {
            continue;
        }
        let t = (plane - origins[axis]) / component;
        if !t.is_finite() || !(0.0..=max_t).contains(&t) {
            continue;
        }
        let point = DVec3::new(
            origin.x + direction.x * t,
            origin.y + direction.y * t,
            origin.z + direction.z * t,
        );
        let coords = [point.x, point.y, point.z];
        if (0..3).any(|other_axis| {
            other_axis != axis
                && (coords[other_axis] < min[other_axis] || coords[other_axis] > max[other_axis])
        }) {
            continue;
        }
        if nearest.is_none_or(|current| t < current.0) {
            nearest = Some((t, point, face));
        }
    }
    Ok(nearest)
}

fn map_shape_error(error: ChunkMeshError) -> BlockInteractionError {
    match error {
        ChunkMeshError::UnsupportedBlockState(_) | ChunkMeshError::UnsupportedBlockTexture(_) => {
            BlockInteractionError::UnsupportedBlockState
        }
        ChunkMeshError::StorageError => BlockInteractionError::StorageError,
        ChunkMeshError::ArithmeticOverflow => BlockInteractionError::ArithmeticOverflow,
        ChunkMeshError::ChunkNotReady => BlockInteractionError::UnloadedChunk,
        ChunkMeshError::Chunk(error) => map_chunk_error(error),
        _ => BlockInteractionError::UnsupportedBlockState,
    }
}

fn floor_block(value: f64) -> Result<i32, BlockInteractionError> {
    if !value.is_finite() {
        return Err(BlockInteractionError::CoordinateOutOfRange);
    }
    let floor = libm::floor(value);
    if floor < f64::from(i32::MIN) || floor > f64::from(i32::MAX) {
        return Err(BlockInteractionError::CoordinateOutOfRange);
    }
    Ok(floor as i32)
}

fn crossing_boundary(current: i32, target: i32) -> Option<i32> {
    if target > current {
        current.checked_add(1)
    } else if target < current {
        Some(current)
    } else {
        None
    }
}

fn crossing_fraction(
    boundary: Option<i32>,
    current: f64,
    delta: f64,
) -> Result<f64, BlockInteractionError> {
    let Some(boundary) = boundary else {
        return Ok(NO_CROSSING);
    };
    if delta == 0.0 {
        return Err(BlockInteractionError::ArithmeticOverflow);
    }
    let fraction = (f64::from(boundary) - current) / delta;
    if fraction.is_finite() {
        Ok(fraction)
    } else {
        Err(BlockInteractionError::CoordinateOutOfRange)
    }
}

fn interpolate(point: DVec3, delta: DVec3, fraction: f64, axis: usize, boundary: f64) -> DVec3 {
    let mut next = DVec3::new(
        point.x + delta.x * fraction,
        point.y + delta.y * fraction,
        point.z + delta.z * fraction,
    );
    match axis {
        0 => next.x = boundary,
        1 => next.y = boundary,
        _ => next.z = boundary,
    }
    next
}

fn cell_after_crossing(
    point: DVec3,
    axis: usize,
    moving_negative: bool,
) -> Result<(BlockPos, DVec3), BlockInteractionError> {
    let mut cell = BlockPos::new(
        floor_block(point.x)?,
        floor_block(point.y)?,
        floor_block(point.z)?,
    );
    if moving_negative {
        match axis {
            0 => {
                cell.x = cell
                    .x
                    .checked_sub(1)
                    .ok_or(BlockInteractionError::CoordinateOutOfRange)?;
            }
            1 => {
                cell.y = cell
                    .y
                    .checked_sub(1)
                    .ok_or(BlockInteractionError::CoordinateOutOfRange)?;
            }
            _ => {
                cell.z = cell
                    .z
                    .checked_sub(1)
                    .ok_or(BlockInteractionError::CoordinateOutOfRange)?;
            }
        }
    }
    Ok((cell, point))
}

fn map_chunk_error(error: ChunkError) -> BlockInteractionError {
    match error {
        ChunkError::BlockOutOfBounds => BlockInteractionError::OutOfWorldBounds,
        ChunkError::ChunkNotResident | ChunkError::StaleChunkHandle => {
            BlockInteractionError::UnloadedChunk
        }
        other => BlockInteractionError::Chunk(other),
    }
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
