//! Detached Minecraft Java 1.5.2 lake feature generation.
//!
//! Writes stay private until the feature has completed. The caller can then
//! verify that every touched chunk is resident and publish the feature as one
//! population transaction.

use alloc::vec::Vec;

use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::BlockPos;

const AIR_ID: u8 = 0;
const GRASS_ID: u8 = 2;
const DIRT_ID: u8 = 3;
const STONE_ID: u8 = 1;
const ICE_ID: u8 = 79;
const MYCELIUM_ID: u8 = 110;
const LAKE_EDGE: usize = 16;
const LAKE_HEIGHT: usize = 8;
const LAKE_VOLUME: usize = LAKE_EDGE * LAKE_EDGE * LAKE_HEIGHT;
const WORLD_HEIGHT: i32 = 256;

/// The material properties a lake feature reads from one world block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LakeBlock {
    pub block_id: u8,
    pub is_liquid: bool,
    pub is_solid: bool,
    pub blocks_movement: bool,
}

/// Read-only terrain and climate queries needed by the vanilla lake feature.
/// Missing chunks must be reported as `None`, never inferred as air.
pub trait LakeBlockAccess {
    fn block_at(&self, position: BlockPos) -> Option<LakeBlock>;
    fn biome_top_block_at(&self, x: i32, z: i32) -> Option<u8>;
    fn skylight_at(&self, position: BlockPos) -> Option<u8>;
    fn can_freeze_at(&self, position: BlockPos) -> Option<bool>;
}

/// One position written by the detached feature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LakeBlockWrite {
    pub position: BlockPos,
    pub block_id: u8,
    pub metadata: u8,
}

/// Final result of one Java 1.5.2 lake feature call.
#[derive(Debug)]
pub struct LakeGeneration {
    pub placed: bool,
    pub writes: Vec<LakeBlockWrite>,
}

/// The two lake checks performed by `OverworldChunkGenerator.populate` before
/// its eight dungeon attempts. `*_attempted` means the feature was invoked.
#[derive(Debug)]
pub struct LakePopulationGeneration {
    pub water_attempted: bool,
    pub water_placed: bool,
    pub lava_attempted: bool,
    pub lava_placed: bool,
    pub writes: Vec<LakeBlockWrite>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LakeFeatureError {
    JavaRandom(JavaRandomError),
    UnavailableWorldData,
    AllocationFailed,
    WriteLimitExceeded,
    InvalidLakeBlock,
}

/// Runs the 1.5.2 ellipsoid lake feature for an exact origin and shared RNG.
///
/// IDs 9 and 11 are the stationary water and lava lakes used by the vanilla
/// population caller. The caller remains responsible for the source-chunk
/// random schedule, including structure, lake-attempt, and dungeon ordering.
pub fn generate_lake_feature<A: LakeBlockAccess>(
    block_id: u8,
    random: &mut JavaRandom,
    origin: BlockPos,
    terrain: &A,
) -> Result<LakeGeneration, LakeFeatureError> {
    if !matches!(block_id, 9 | 11) {
        return Err(LakeFeatureError::InvalidLakeBlock);
    }

    let origin_x = origin.x.wrapping_sub(8);
    let origin_z = origin.z.wrapping_sub(8);
    let mut base_y = origin.y;
    while base_y > 5
        && terrain
            .block_at(BlockPos::new(origin_x, base_y, origin_z))
            .ok_or(LakeFeatureError::UnavailableWorldData)?
            .block_id
            == AIR_ID
    {
        base_y -= 1;
    }
    if base_y <= 4 {
        return Ok(LakeGeneration {
            placed: false,
            writes: Vec::new(),
        });
    }
    base_y -= 4;
    let lake_origin = BlockPos::new(origin_x, base_y, origin_z);

    let mut mask = Vec::new();
    mask.try_reserve_exact(LAKE_VOLUME)
        .map_err(|_| LakeFeatureError::AllocationFailed)?;
    mask.resize(LAKE_VOLUME, false);
    let mut staged = Vec::new();
    staged
        .try_reserve_exact(LAKE_VOLUME)
        .map_err(|_| LakeFeatureError::AllocationFailed)?;
    staged.resize(LAKE_VOLUME, u16::MAX);

    let ellipsoids = random
        .next_int_bound(4)
        .map_err(LakeFeatureError::JavaRandom)?
        + 4;
    for _ in 0..ellipsoids {
        let size_x = 3.0 + random.next_double() * 6.0;
        let size_y = 2.0 + random.next_double() * 4.0;
        let size_z = 3.0 + random.next_double() * 6.0;
        let center_x = random.next_double() * (16.0 - size_x - 2.0) + 1.0 + size_x / 2.0;
        let center_y = random.next_double() * (8.0 - size_y - 4.0) + 2.0 + size_y / 2.0;
        let center_z = random.next_double() * (16.0 - size_z - 2.0) + 1.0 + size_z / 2.0;

        for x in 1..15 {
            for z in 1..15 {
                for y in 1..7 {
                    let dx = (x as f64 - center_x) / (size_x / 2.0);
                    let dy = (y as f64 - center_y) / (size_y / 2.0);
                    let dz = (z as f64 - center_z) / (size_z / 2.0);
                    if dx * dx + dy * dy + dz * dz < 1.0 {
                        mask[grid_index(x, z, y)] = true;
                    }
                }
            }
        }
    }

    for x in 0..16 {
        for z in 0..16 {
            for y in 0..8 {
                let index = grid_index(x, z, y);
                if mask[index] || !has_mask_neighbor(&mask, x, z, y) {
                    continue;
                }
                let block = block_at(terrain, &staged, lake_origin, (x, z, y))?;
                if y >= 4 && block.is_liquid {
                    return complete(false, origin_x, base_y, origin_z, staged);
                }
                if y < 4 && !block.blocks_movement {
                    stage_world_write(&mut staged, index, block_id, base_y, y)?;
                }
            }
        }
    }

    for x in 0..16 {
        for z in 0..16 {
            for y in 0..8 {
                if mask[grid_index(x, z, y)] {
                    let id = if y >= 4 { AIR_ID } else { block_id };
                    stage_world_write(&mut staged, grid_index(x, z, y), id, base_y, y)?;
                }
            }
        }
    }

    for x in 0..16 {
        for z in 0..16 {
            for y in 4..8 {
                let index = grid_index(x, z, y);
                if !mask[index] {
                    continue;
                }
                let below = grid_index(x, z, y - 1);
                if block_at(terrain, &staged, lake_origin, (x, z, y - 1))?.block_id != DIRT_ID {
                    continue;
                }
                let position = world_position(origin_x, base_y, origin_z, x, z, y);
                if skylight_at(terrain, position)? == 0 {
                    continue;
                }
                let top_block = terrain
                    .biome_top_block_at(position.x, position.z)
                    .ok_or(LakeFeatureError::UnavailableWorldData)?;
                stage_world_write(
                    &mut staged,
                    below,
                    if top_block == MYCELIUM_ID {
                        MYCELIUM_ID
                    } else {
                        GRASS_ID
                    },
                    base_y,
                    y - 1,
                )?;
            }
        }
    }

    if block_id == 11 {
        for x in 0..16 {
            for z in 0..16 {
                for y in 0..8 {
                    if mask[grid_index(x, z, y)] || !has_mask_neighbor(&mask, x, z, y) {
                        continue;
                    }
                    if y >= 4
                        && random
                            .next_int_bound(2)
                            .map_err(LakeFeatureError::JavaRandom)?
                            == 0
                    {
                        continue;
                    }
                    let index = grid_index(x, z, y);
                    if block_at(terrain, &staged, lake_origin, (x, z, y))?.is_solid {
                        stage_world_write(&mut staged, index, STONE_ID, base_y, y)?;
                    }
                }
            }
        }
    } else {
        for x in 0..16 {
            for z in 0..16 {
                let index = grid_index(x, z, 4);
                let position = world_position(origin_x, base_y, origin_z, x, z, 4);
                if terrain
                    .can_freeze_at(position)
                    .ok_or(LakeFeatureError::UnavailableWorldData)?
                {
                    stage_world_write(&mut staged, index, ICE_ID, base_y, 4)?;
                }
            }
        }
    }

    complete(true, origin_x, base_y, origin_z, staged)
}

/// Runs the water-then-lava lake attempt stage from the 1.5.2 Overworld
/// population method. The caller supplies the shared RNG after structure
/// generation and the village result produced by that earlier stage.
pub fn generate_standard_lake_stage<A: LakeBlockAccess>(
    random: &mut JavaRandom,
    chunk_x: i32,
    chunk_z: i32,
    village_generated: bool,
    terrain: &A,
) -> Result<LakePopulationGeneration, LakeFeatureError> {
    let mut generated = LakePopulationGeneration {
        water_attempted: false,
        water_placed: false,
        lava_attempted: false,
        lava_placed: false,
        writes: Vec::new(),
    };

    if village_generated {
        return Ok(generated);
    }

    let chunk_origin_x = chunk_x.wrapping_mul(16);
    let chunk_origin_z = chunk_z.wrapping_mul(16);
    if random
        .next_int_bound(4)
        .map_err(LakeFeatureError::JavaRandom)?
        == 0
    {
        let origin = BlockPos::new(
            chunk_origin_x
                .wrapping_add(
                    random
                        .next_int_bound(16)
                        .map_err(LakeFeatureError::JavaRandom)?,
                )
                .wrapping_add(8),
            random
                .next_int_bound(128)
                .map_err(LakeFeatureError::JavaRandom)?,
            chunk_origin_z
                .wrapping_add(
                    random
                        .next_int_bound(16)
                        .map_err(LakeFeatureError::JavaRandom)?,
                )
                .wrapping_add(8),
        );
        let feature = generate_lake_feature(9, random, origin, terrain)?;
        generated.water_attempted = true;
        generated.water_placed = feature.placed;
        append_writes(&mut generated.writes, feature.writes)?;
    }

    if random
        .next_int_bound(8)
        .map_err(LakeFeatureError::JavaRandom)?
        == 0
    {
        let origin_x = chunk_origin_x
            .wrapping_add(
                random
                    .next_int_bound(16)
                    .map_err(LakeFeatureError::JavaRandom)?,
            )
            .wrapping_add(8);
        let origin_y_bound = random
            .next_int_bound(120)
            .map_err(LakeFeatureError::JavaRandom)?
            .wrapping_add(8);
        let origin_y = random
            .next_int_bound(origin_y_bound)
            .map_err(LakeFeatureError::JavaRandom)?;
        let origin_z = chunk_origin_z
            .wrapping_add(
                random
                    .next_int_bound(16)
                    .map_err(LakeFeatureError::JavaRandom)?,
            )
            .wrapping_add(8);
        if origin_y < 63
            || random
                .next_int_bound(10)
                .map_err(LakeFeatureError::JavaRandom)?
                == 0
        {
            let origin = BlockPos::new(origin_x, origin_y, origin_z);
            let overlay = LakeOverlay {
                terrain,
                writes: &generated.writes,
            };
            let feature = generate_lake_feature(11, random, origin, &overlay)?;
            generated.lava_attempted = true;
            generated.lava_placed = feature.placed;
            append_writes(&mut generated.writes, feature.writes)?;
        }
    }

    Ok(generated)
}

fn complete(
    placed: bool,
    origin_x: i32,
    base_y: i32,
    origin_z: i32,
    staged: Vec<u16>,
) -> Result<LakeGeneration, LakeFeatureError> {
    let mut writes = Vec::new();
    writes
        .try_reserve_exact(staged.iter().filter(|value| **value != u16::MAX).count())
        .map_err(|_| LakeFeatureError::AllocationFailed)?;
    for x in 0..16 {
        for z in 0..16 {
            for y in 0..8 {
                let value = staged[grid_index(x, z, y)];
                if value != u16::MAX {
                    writes.push(LakeBlockWrite {
                        position: world_position(origin_x, base_y, origin_z, x, z, y),
                        block_id: (value >> 4) as u8,
                        metadata: (value & 15) as u8,
                    });
                }
            }
        }
    }
    Ok(LakeGeneration { placed, writes })
}

fn block_at<A: LakeBlockAccess>(
    terrain: &A,
    staged: &[u16],
    origin: BlockPos,
    cell: (usize, usize, usize),
) -> Result<LakeBlock, LakeFeatureError> {
    let (x, z, y) = cell;
    let index = grid_index(x, z, y);
    if staged[index] != u16::MAX {
        return Ok(feature_block((staged[index] >> 4) as u8));
    }
    let position = world_position(origin.x, origin.y, origin.z, x, z, y);
    if !(0..WORLD_HEIGHT).contains(&position.y) {
        return Ok(feature_block(AIR_ID));
    }
    terrain
        .block_at(position)
        .ok_or(LakeFeatureError::UnavailableWorldData)
}

fn skylight_at<A: LakeBlockAccess>(
    terrain: &A,
    position: BlockPos,
) -> Result<u8, LakeFeatureError> {
    terrain
        .skylight_at(position)
        .ok_or(LakeFeatureError::UnavailableWorldData)
}

fn stage_write(staged: &mut [u16], index: usize, block_id: u8) -> Result<(), LakeFeatureError> {
    if index >= staged.len() {
        return Err(LakeFeatureError::WriteLimitExceeded);
    }
    staged[index] = u16::from(block_id) << 4;
    Ok(())
}

fn stage_world_write(
    staged: &mut [u16],
    index: usize,
    block_id: u8,
    base_y: i32,
    local_y: usize,
) -> Result<(), LakeFeatureError> {
    if !(0..WORLD_HEIGHT).contains(&base_y.wrapping_add(local_y as i32)) {
        return Ok(());
    }
    stage_write(staged, index, block_id)
}

fn append_writes(
    destination: &mut Vec<LakeBlockWrite>,
    source: Vec<LakeBlockWrite>,
) -> Result<(), LakeFeatureError> {
    destination
        .try_reserve(source.len())
        .map_err(|_| LakeFeatureError::AllocationFailed)?;
    destination.extend(source);
    Ok(())
}

const fn feature_block(block_id: u8) -> LakeBlock {
    match block_id {
        AIR_ID => LakeBlock {
            block_id,
            is_liquid: false,
            is_solid: false,
            blocks_movement: false,
        },
        8..=11 => LakeBlock {
            block_id,
            is_liquid: true,
            is_solid: false,
            blocks_movement: false,
        },
        _ => LakeBlock {
            block_id,
            is_liquid: false,
            is_solid: true,
            blocks_movement: true,
        },
    }
}

struct LakeOverlay<'a, A> {
    terrain: &'a A,
    writes: &'a [LakeBlockWrite],
}

impl<A: LakeBlockAccess> LakeBlockAccess for LakeOverlay<'_, A> {
    fn block_at(&self, position: BlockPos) -> Option<LakeBlock> {
        self.writes
            .iter()
            .rev()
            .find(|write| write.position == position)
            .map(|write| feature_block(write.block_id))
            .or_else(|| self.terrain.block_at(position))
    }

    fn biome_top_block_at(&self, x: i32, z: i32) -> Option<u8> {
        self.terrain.biome_top_block_at(x, z)
    }

    fn skylight_at(&self, position: BlockPos) -> Option<u8> {
        self.terrain.skylight_at(position)
    }

    fn can_freeze_at(&self, position: BlockPos) -> Option<bool> {
        self.terrain.can_freeze_at(position)
    }
}

fn grid_index(x: usize, z: usize, y: usize) -> usize {
    (x * LAKE_EDGE + z) * LAKE_HEIGHT + y
}

fn world_position(
    origin_x: i32,
    base_y: i32,
    origin_z: i32,
    x: usize,
    z: usize,
    y: usize,
) -> BlockPos {
    BlockPos::new(
        origin_x.wrapping_add(x as i32),
        base_y.wrapping_add(y as i32),
        origin_z.wrapping_add(z as i32),
    )
}

fn has_mask_neighbor(mask: &[bool], x: usize, z: usize, y: usize) -> bool {
    (x < 15 && mask[grid_index(x + 1, z, y)])
        || (x > 0 && mask[grid_index(x - 1, z, y)])
        || (z < 15 && mask[grid_index(x, z + 1, y)])
        || (z > 0 && mask[grid_index(x, z - 1, y)])
        || (y < 7 && mask[grid_index(x, z, y + 1)])
        || (y > 0 && mask[grid_index(x, z, y - 1)])
}
