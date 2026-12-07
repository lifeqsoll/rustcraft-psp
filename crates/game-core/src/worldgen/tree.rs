//! Deterministic, staged Overworld tree features from Minecraft Java 1.5.2.
//!
//! The feature returns its writes instead of mutating a live chunk immediately.
//! Callers can validate chunk availability and publish the writes atomically.

use alloc::vec::Vec;

use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::BlockPos;

const AIR_ID: u8 = 0;
const GRASS_ID: u8 = 2;
const DIRT_ID: u8 = 3;
const LOG_ID: u8 = 17;
const LEAVES_ID: u8 = 18;
const MAX_TREE_BLOCK_WRITES: usize = 256;
const WORLD_HEIGHT: i32 = 256;

/// The ordinary deciduous Overworld tree features used by the original biome
/// tree chooser. Other 1.5.2 feature variants are tracked separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyTreeKind {
    Oak,
    Birch,
}

/// Read-only terrain access used while validating a candidate feature.
/// `None` means the containing chunk is unavailable, not that it is air.
pub trait TreeBlockAccess {
    fn block_id_at(&self, position: BlockPos) -> Option<u8>;
}

/// One block update produced by a verified tree feature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TreeBlockWrite {
    pub position: BlockPos,
    pub block_id: u8,
    pub metadata: u8,
}

/// A tree result remains detached from live chunk state until its caller
/// publishes all writes.
#[derive(Debug)]
pub struct TreeGeneration {
    pub placed: bool,
    pub writes: Vec<TreeBlockWrite>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeFeatureError {
    JavaRandom(JavaRandomError),
    UnavailableBlock(BlockPos),
    AllocationFailed,
    WriteLimitExceeded,
}

/// Generates the original 1.5.2 oak or birch feature at an exact block origin.
/// RNG draws, clearance scan order, canopy corner decisions, and write order
/// match the mapped server feature for these tree types.
pub fn generate_tree<A: TreeBlockAccess>(
    kind: LegacyTreeKind,
    random: &mut JavaRandom,
    origin: BlockPos,
    terrain: &A,
) -> Result<TreeGeneration, TreeFeatureError> {
    let (height, log_metadata, leaves_metadata, oak_clearance) = match kind {
        LegacyTreeKind::Oak => (
            4 + random
                .next_int_bound(3)
                .map_err(TreeFeatureError::JavaRandom)?,
            0,
            0,
            true,
        ),
        LegacyTreeKind::Birch => (
            5 + random
                .next_int_bound(3)
                .map_err(TreeFeatureError::JavaRandom)?,
            2,
            2,
            false,
        ),
    };

    if origin.y < 1 || origin.y.wrapping_add(height).wrapping_add(1) > WORLD_HEIGHT {
        return Ok(not_placed());
    }

    for y in origin.y..=origin.y.wrapping_add(height).wrapping_add(1) {
        if !(0..WORLD_HEIGHT).contains(&y) {
            return Ok(not_placed());
        }
        let radius = if y == origin.y {
            0
        } else if y >= origin.y.wrapping_add(height).wrapping_sub(1) {
            2
        } else {
            1
        };
        for x_offset in -radius..=radius {
            for z_offset in -radius..=radius {
                let position = BlockPos::new(
                    origin.x.wrapping_add(x_offset),
                    y,
                    origin.z.wrapping_add(z_offset),
                );
                let block_id = terrain
                    .block_id_at(position)
                    .ok_or(TreeFeatureError::UnavailableBlock(position))?;
                let replaceable = block_id == AIR_ID
                    || block_id == LEAVES_ID
                    || (oak_clearance && matches!(block_id, GRASS_ID | DIRT_ID | LOG_ID));
                if !replaceable {
                    return Ok(not_placed());
                }
            }
        }
    }

    let ground = BlockPos::new(origin.x, origin.y.wrapping_sub(1), origin.z);
    let ground_id = terrain
        .block_id_at(ground)
        .ok_or(TreeFeatureError::UnavailableBlock(ground))?;
    if !matches!(ground_id, GRASS_ID | DIRT_ID)
        || origin.y >= WORLD_HEIGHT.wrapping_sub(height).wrapping_sub(1)
    {
        return Ok(not_placed());
    }

    let top = origin.y.wrapping_add(height);
    let mut writes = Vec::new();
    writes
        .try_reserve_exact(96)
        .map_err(|_| TreeFeatureError::AllocationFailed)?;
    stage_write(
        &mut writes,
        TreeBlockWrite {
            position: ground,
            block_id: DIRT_ID,
            metadata: 0,
        },
    )?;

    for leaf_y in top.wrapping_sub(3)..=top {
        let relative_y = leaf_y.wrapping_sub(top);
        let radius = 1 - relative_y / 2;
        for x_offset in -radius..=radius {
            for z_offset in -radius..=radius {
                if x_offset.abs() == radius && z_offset.abs() == radius {
                    let omit_corner = random
                        .next_int_bound(2)
                        .map_err(TreeFeatureError::JavaRandom)?
                        == 0
                        || relative_y == 0;
                    if omit_corner {
                        continue;
                    }
                }
                let position = BlockPos::new(
                    origin.x.wrapping_add(x_offset),
                    leaf_y,
                    origin.z.wrapping_add(z_offset),
                );
                let block_id = current_block_id(terrain, &writes, position)?;
                if block_id == AIR_ID || block_id == LEAVES_ID {
                    stage_write(
                        &mut writes,
                        TreeBlockWrite {
                            position,
                            block_id: LEAVES_ID,
                            metadata: leaves_metadata,
                        },
                    )?;
                }
            }
        }
    }

    for trunk_offset in 0..height {
        let position = BlockPos::new(origin.x, origin.y.wrapping_add(trunk_offset), origin.z);
        let block_id = current_block_id(terrain, &writes, position)?;
        if block_id == AIR_ID || block_id == LEAVES_ID {
            stage_write(
                &mut writes,
                TreeBlockWrite {
                    position,
                    block_id: LOG_ID,
                    metadata: log_metadata,
                },
            )?;
        }
    }

    Ok(TreeGeneration {
        placed: true,
        writes,
    })
}

fn current_block_id<A: TreeBlockAccess>(
    terrain: &A,
    writes: &[TreeBlockWrite],
    position: BlockPos,
) -> Result<u8, TreeFeatureError> {
    if let Some(write) = writes.iter().rev().find(|write| write.position == position) {
        return Ok(write.block_id);
    }
    terrain
        .block_id_at(position)
        .ok_or(TreeFeatureError::UnavailableBlock(position))
}

fn stage_write(
    writes: &mut Vec<TreeBlockWrite>,
    write: TreeBlockWrite,
) -> Result<(), TreeFeatureError> {
    if let Some(existing) = writes
        .iter_mut()
        .find(|existing| existing.position == write.position)
    {
        *existing = write;
        return Ok(());
    }
    if writes.len() >= MAX_TREE_BLOCK_WRITES {
        return Err(TreeFeatureError::WriteLimitExceeded);
    }
    writes
        .try_reserve(1)
        .map_err(|_| TreeFeatureError::AllocationFailed)?;
    writes.push(write);
    Ok(())
}

fn not_placed() -> TreeGeneration {
    TreeGeneration {
        placed: false,
        writes: Vec::new(),
    }
}
