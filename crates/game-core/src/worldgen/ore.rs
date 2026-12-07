//! Independent Minecraft Java 1.5.2 ore-vein feature geometry.
//!
//! A vein is staged into detached writes so callers can preserve population
//! ordering and publish changes only after all required chunks are available.

use alloc::vec::Vec;

use super::carver::LegacyOverworldCarver;
use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::BlockPos;

const MAX_VEIN_SIZE: u8 = 64;
const MAX_VEIN_WRITES: usize = 4096;
const MAX_ORE_STAGE_WRITES: usize = 65_536;

/// Read-only source blocks used while constructing a vein.
/// `None` means chunk data is unavailable, not that the block is air.
pub trait OreBlockAccess {
    fn block_id_at(&self, position: BlockPos) -> Option<u8>;
}

/// One staged ore or host-rock replacement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OreBlockWrite {
    pub position: BlockPos,
    pub block_id: u8,
    pub metadata: u8,
}

/// Result of one vanilla vein feature call.
#[derive(Debug)]
pub struct OreGeneration {
    pub placed: bool,
    pub writes: Vec<OreBlockWrite>,
}

/// All block writes produced by the original eight-attempt ore decorator
/// sequence, before sand/clay/gravel patches and later biome features.
#[derive(Debug)]
pub struct OrePopulationGeneration {
    pub attempted_veins: u16,
    pub writes: Vec<OreBlockWrite>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OreVeinError {
    JavaRandom(JavaRandomError),
    InvalidVeinSize,
    UnavailableBlock,
    WriteLimitExceeded,
    AllocationFailed,
}

/// Applies the mapped 1.5.2 `VeinFeature` algorithm for a single attempt.
///
/// `block_id` is the generated block, `replace_id` is the eligible host block,
/// and `vein_size` controls the original ellipsoid walk. The caller owns the
/// population RNG and supplies the exact attempt origin.
pub fn generate_ore_vein<A: OreBlockAccess>(
    math: &LegacyOverworldCarver,
    block_id: u8,
    vein_size: u8,
    replace_id: u8,
    random: &mut JavaRandom,
    origin: BlockPos,
    terrain: &A,
) -> Result<OreGeneration, OreVeinError> {
    if vein_size == 0 || vein_size > MAX_VEIN_SIZE {
        return Err(OreVeinError::InvalidVeinSize);
    }

    let angle = random.next_float() * core::f32::consts::PI;
    let (sin_angle, cos_angle) = math.sin_cos(angle);
    let horizontal_offset = (sin_angle * f32::from(vein_size)) / 8.0_f32;
    let x_start = (origin.x.wrapping_add(8) as f32 + horizontal_offset) as f64;
    let x_end = (origin.x.wrapping_add(8) as f32 - horizontal_offset) as f64;
    let z_offset = (cos_angle * f32::from(vein_size)) / 8.0_f32;
    let z_start = (origin.z.wrapping_add(8) as f32 + z_offset) as f64;
    let z_end = (origin.z.wrapping_add(8) as f32 - z_offset) as f64;
    let y_start = f64::from(
        origin
            .y
            .wrapping_add(random.next_int_bound(3).map_err(OreVeinError::JavaRandom)?)
            .wrapping_sub(2),
    );
    let y_end = f64::from(
        origin
            .y
            .wrapping_add(random.next_int_bound(3).map_err(OreVeinError::JavaRandom)?)
            .wrapping_sub(2),
    );

    let mut writes = Vec::new();
    writes
        .try_reserve_exact(128)
        .map_err(|_| OreVeinError::AllocationFailed)?;

    for step in 0..=vein_size {
        let step_f64 = f64::from(step);
        let size_f64 = f64::from(vein_size);
        let center_x = x_start + (x_end - x_start) * step_f64 / size_f64;
        let center_y = y_start + (y_end - y_start) * step_f64 / size_f64;
        let center_z = z_start + (z_end - z_start) * step_f64 / size_f64;

        let random_radius = random.next_double() * f64::from(vein_size) / 16.0;
        let angle = (f32::from(step) * core::f32::consts::PI) / f32::from(vein_size);
        let radius = f64::from(math.sin_cos(angle).0 + 1.0_f32) * random_radius + 1.0;
        let half_radius = radius / 2.0;
        let min_x = java_floor(center_x - half_radius);
        let max_x = java_floor(center_x + half_radius);
        let min_y = java_floor(center_y - half_radius);
        let max_y = java_floor(center_y + half_radius);
        let min_z = java_floor(center_z - half_radius);
        let max_z = java_floor(center_z + half_radius);

        for x in min_x..=max_x {
            let normalized_x = (f64::from(x) + 0.5 - center_x) / half_radius;
            if normalized_x * normalized_x >= 1.0 {
                continue;
            }
            for y in min_y..=max_y {
                let normalized_y = (f64::from(y) + 0.5 - center_y) / half_radius;
                if normalized_x * normalized_x + normalized_y * normalized_y >= 1.0 {
                    continue;
                }
                for z in min_z..=max_z {
                    let normalized_z = (f64::from(z) + 0.5 - center_z) / half_radius;
                    let distance = normalized_x * normalized_x
                        + normalized_y * normalized_y
                        + normalized_z * normalized_z;
                    if distance >= 1.0 {
                        continue;
                    }
                    let position = BlockPos::new(x, y, z);
                    if current_block_id(terrain, &writes, position)? == replace_id {
                        if writes.len() >= MAX_VEIN_WRITES {
                            return Err(OreVeinError::WriteLimitExceeded);
                        }
                        writes
                            .try_reserve(1)
                            .map_err(|_| OreVeinError::AllocationFailed)?;
                        writes.push(OreBlockWrite {
                            position,
                            block_id,
                            metadata: 0,
                        });
                    }
                }
            }
        }
    }

    Ok(OreGeneration {
        // The original feature returns true after attempting its full walk,
        // whether or not the host block was present.
        placed: true,
        writes,
    })
}

/// Generates the 1.5.2 biome decorator's complete `placeVeins` stage.
///
/// The supplied chunk coordinates are source-chunk coordinates. The original
/// decorator uses their 16-block origin and shares `random` with every later
/// population stage. This function only covers the eight ore/dirt/gravel
/// feature groups; it is not a complete chunk population pass.
pub fn generate_standard_ore_stage<A: OreBlockAccess>(
    math: &LegacyOverworldCarver,
    random: &mut JavaRandom,
    chunk_x: i32,
    chunk_z: i32,
    terrain: &A,
) -> Result<OrePopulationGeneration, OreVeinError> {
    let origin_x = chunk_x.wrapping_mul(16);
    let origin_z = chunk_z.wrapping_mul(16);
    let mut generated = OrePopulationGeneration {
        attempted_veins: 0,
        writes: Vec::new(),
    };

    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        20,
        3,
        32,
        0,
        128,
    )?;
    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        10,
        13,
        32,
        0,
        128,
    )?;
    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        20,
        16,
        16,
        0,
        128,
    )?;
    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        20,
        15,
        8,
        0,
        64,
    )?;
    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        2,
        14,
        8,
        0,
        32,
    )?;
    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        8,
        73,
        7,
        0,
        16,
    )?;
    place_linear_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        1,
        56,
        7,
        0,
        16,
    )?;
    place_triangular_veins(
        math,
        random,
        terrain,
        &mut generated,
        origin_x,
        origin_z,
        1,
        21,
        6,
        16,
        16,
    )?;

    Ok(generated)
}

#[allow(clippy::too_many_arguments)]
fn place_linear_veins<A: OreBlockAccess>(
    math: &LegacyOverworldCarver,
    random: &mut JavaRandom,
    terrain: &A,
    stage: &mut OrePopulationGeneration,
    origin_x: i32,
    origin_z: i32,
    attempts: u8,
    block_id: u8,
    vein_size: u8,
    min_y: i32,
    max_y: i32,
) -> Result<(), OreVeinError> {
    for _ in 0..attempts {
        let x = origin_x.wrapping_add(
            random
                .next_int_bound(16)
                .map_err(OreVeinError::JavaRandom)?,
        );
        let y = random
            .next_int_bound(max_y - min_y)
            .map_err(OreVeinError::JavaRandom)?
            .wrapping_add(min_y);
        let z = origin_z.wrapping_add(
            random
                .next_int_bound(16)
                .map_err(OreVeinError::JavaRandom)?,
        );
        place_one_vein(
            math,
            random,
            terrain,
            stage,
            block_id,
            vein_size,
            BlockPos::new(x, y, z),
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn place_triangular_veins<A: OreBlockAccess>(
    math: &LegacyOverworldCarver,
    random: &mut JavaRandom,
    terrain: &A,
    stage: &mut OrePopulationGeneration,
    origin_x: i32,
    origin_z: i32,
    attempts: u8,
    block_id: u8,
    vein_size: u8,
    center_y: i32,
    y_range: i32,
) -> Result<(), OreVeinError> {
    for _ in 0..attempts {
        let x = origin_x.wrapping_add(
            random
                .next_int_bound(16)
                .map_err(OreVeinError::JavaRandom)?,
        );
        let y = random
            .next_int_bound(y_range)
            .map_err(OreVeinError::JavaRandom)?
            .wrapping_add(
                random
                    .next_int_bound(y_range)
                    .map_err(OreVeinError::JavaRandom)?,
            )
            .wrapping_add(center_y)
            .wrapping_sub(y_range);
        let z = origin_z.wrapping_add(
            random
                .next_int_bound(16)
                .map_err(OreVeinError::JavaRandom)?,
        );
        place_one_vein(
            math,
            random,
            terrain,
            stage,
            block_id,
            vein_size,
            BlockPos::new(x, y, z),
        )?;
    }
    Ok(())
}

fn place_one_vein<A: OreBlockAccess>(
    math: &LegacyOverworldCarver,
    random: &mut JavaRandom,
    terrain: &A,
    stage: &mut OrePopulationGeneration,
    block_id: u8,
    vein_size: u8,
    origin: BlockPos,
) -> Result<(), OreVeinError> {
    let overlay = OreOverlay {
        terrain,
        writes: &stage.writes,
    };
    let vein = generate_ore_vein(math, block_id, vein_size, 1, random, origin, &overlay)?;
    if stage.writes.len().saturating_add(vein.writes.len()) > MAX_ORE_STAGE_WRITES {
        return Err(OreVeinError::WriteLimitExceeded);
    }
    stage
        .writes
        .try_reserve(vein.writes.len())
        .map_err(|_| OreVeinError::AllocationFailed)?;
    stage.writes.extend(vein.writes);
    stage.attempted_veins = stage
        .attempted_veins
        .checked_add(1)
        .ok_or(OreVeinError::WriteLimitExceeded)?;
    Ok(())
}

struct OreOverlay<'a, A> {
    terrain: &'a A,
    writes: &'a [OreBlockWrite],
}

impl<A: OreBlockAccess> OreBlockAccess for OreOverlay<'_, A> {
    fn block_id_at(&self, position: BlockPos) -> Option<u8> {
        self.writes
            .iter()
            .rev()
            .find(|write| write.position == position)
            .map(|write| write.block_id)
            .or_else(|| self.terrain.block_id_at(position))
    }
}

fn current_block_id<A: OreBlockAccess>(
    terrain: &A,
    writes: &[OreBlockWrite],
    position: BlockPos,
) -> Result<u8, OreVeinError> {
    if let Some(write) = writes.iter().rev().find(|write| write.position == position) {
        return Ok(write.block_id);
    }
    terrain
        .block_id_at(position)
        .ok_or(OreVeinError::UnavailableBlock)
}

fn java_floor(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated.wrapping_sub(1)
    } else {
        truncated
    }
}
