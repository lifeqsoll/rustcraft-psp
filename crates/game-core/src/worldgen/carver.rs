//! Independent Java 1.5.2 Overworld cave and ravine carving.
//!
//! Numeric behavior is checked against the verified 1.5.2 server oracle. This
//! module implements the mapped algorithm without carrying Java implementation
//! code into the game.

use alloc::vec::Vec;

use super::terrain::biome_surface_properties;
use crate::java_compat::{JavaRandom, JavaRandomError};

const CHUNK_SIZE: usize = 16;
const CHUNK_HEIGHT: usize = 128;
const BLOCKS_PER_CHUNK: usize = CHUNK_SIZE * CHUNK_SIZE * CHUNK_HEIGHT;
const BIOMES_PER_CHUNK: usize = CHUNK_SIZE * CHUNK_SIZE;
pub(super) const CARVER_RANGE: i32 = 8;
const STONE_ID: u8 = 1;
const GRASS_ID: u8 = 2;
const DIRT_ID: u8 = 3;
const FLOWING_WATER_ID: u8 = 8;
const WATER_ID: u8 = 9;
const FLOWING_LAVA_ID: u8 = 10;

/// Failure while applying an independently reconstructed 1.5.2 carver pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CarverError {
    InvalidBlockBuffer,
    InvalidBiomeBuffer,
    AllocationFailed,
    Random(JavaRandomError),
}

/// Allocation-free counters for validating generated carver work and PSP cost.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CarverStats {
    pub source_chunks_with_work: u32,
    pub systems: u32,
    pub tunnel_calls: u32,
    pub tunnel_steps: u32,
    pub water_blocked_steps: u32,
    pub ellipsoid_calls: u32,
    pub nonempty_bounds: u32,
    pub inside_ellipsoid_blocks: u32,
    pub replaceable_blocks_seen: u32,
    pub changed_blocks: u32,
}

impl From<JavaRandomError> for CarverError {
    fn from(value: JavaRandomError) -> Self {
        Self::Random(value)
    }
}

/// The 65,536-entry float sine table used by 1.5.2 `MathHelper`.
///
/// Keeping one table per active generator matches the reference lookup and
/// avoids calling a general trigonometric function for every carving step.
#[derive(Clone, Debug)]
pub struct LegacyOverworldCarver {
    sine_table: Vec<f32>,
}

impl LegacyOverworldCarver {
    /// Builds the exact-sized lookup table used by the original helper class.
    pub fn new() -> Result<Self, CarverError> {
        let mut sine_table = Vec::new();
        sine_table
            .try_reserve_exact(65_536)
            .map_err(|_| CarverError::AllocationFailed)?;
        for index in 0..65_536_u32 {
            let angle = (f64::from(index) * core::f64::consts::PI * 2.0) / 65_536.0;
            sine_table.push(libm::sin(angle) as f32);
        }
        Ok(Self { sine_table })
    }

    /// Carves caves into a surface-replaced 1.5.2 chunk.
    ///
    /// `blocks` uses the original x-major, z, then y layout (16×16×128).
    /// `biome_ids` uses the original z-major chunk biome layout (z changes
    /// slowest; local x changes fastest).
    pub fn carve_caves(
        &self,
        world_seed: i64,
        chunk_x: i32,
        chunk_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
    ) -> Result<CarverStats, CarverError> {
        if blocks.len() != BLOCKS_PER_CHUNK {
            return Err(CarverError::InvalidBlockBuffer);
        }
        if biome_ids.len() != BIOMES_PER_CHUNK {
            return Err(CarverError::InvalidBiomeBuffer);
        }

        let mut world_random = JavaRandom::new(world_seed);
        let seed_x = world_random.next_long();
        let seed_z = world_random.next_long();
        let mut stats = CarverStats::default();
        for source_x_offset in -CARVER_RANGE..=CARVER_RANGE {
            let source_x = chunk_x.wrapping_add(source_x_offset);
            for source_z_offset in -CARVER_RANGE..=CARVER_RANGE {
                let source_z = chunk_z.wrapping_add(source_z_offset);
                let source_seed = i64::from(source_x).wrapping_mul(seed_x)
                    ^ i64::from(source_z).wrapping_mul(seed_z)
                    ^ world_seed;
                let mut source_random = JavaRandom::new(source_seed);
                self.generate_source_chunk(
                    &mut source_random,
                    source_x,
                    source_z,
                    chunk_x,
                    chunk_z,
                    blocks,
                    biome_ids,
                    &mut stats,
                )?;
            }
        }
        Ok(stats)
    }

    /// Applies one mapped source-chunk pass to a target chunk.
    ///
    /// This is public so generation schedulers can spread the 17×17 source
    /// window across frames without changing the source-seed calculation.
    #[allow(clippy::too_many_arguments)]
    pub fn carve_cave_source_chunk(
        &self,
        world_seed: i64,
        source_x: i32,
        source_z: i32,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
    ) -> Result<CarverStats, CarverError> {
        if blocks.len() != BLOCKS_PER_CHUNK {
            return Err(CarverError::InvalidBlockBuffer);
        }
        if biome_ids.len() != BIOMES_PER_CHUNK {
            return Err(CarverError::InvalidBiomeBuffer);
        }
        let mut world_random = JavaRandom::new(world_seed);
        let seed_x = world_random.next_long();
        let seed_z = world_random.next_long();
        let source_seed = i64::from(source_x).wrapping_mul(seed_x)
            ^ i64::from(source_z).wrapping_mul(seed_z)
            ^ world_seed;
        let mut source_random = JavaRandom::new(source_seed);
        let mut stats = CarverStats::default();
        self.generate_source_chunk(
            &mut source_random,
            source_x,
            source_z,
            target_x,
            target_z,
            blocks,
            biome_ids,
            &mut stats,
        )?;
        Ok(stats)
    }

    /// Carves Java 1.5.2 ravines into a surface-replaced target chunk.
    ///
    /// A single 17×17 source-chunk window is processed in the same order as
    /// the original generator. Call this after [`Self::carve_caves`].
    pub fn carve_ravines(
        &self,
        world_seed: i64,
        chunk_x: i32,
        chunk_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
    ) -> Result<CarverStats, CarverError> {
        if blocks.len() != BLOCKS_PER_CHUNK {
            return Err(CarverError::InvalidBlockBuffer);
        }
        if biome_ids.len() != BIOMES_PER_CHUNK {
            return Err(CarverError::InvalidBiomeBuffer);
        }

        let mut world_random = JavaRandom::new(world_seed);
        let seed_x = world_random.next_long();
        let seed_z = world_random.next_long();
        let mut stats = CarverStats::default();
        for source_x_offset in -CARVER_RANGE..=CARVER_RANGE {
            let source_x = chunk_x.wrapping_add(source_x_offset);
            for source_z_offset in -CARVER_RANGE..=CARVER_RANGE {
                let source_z = chunk_z.wrapping_add(source_z_offset);
                let source_seed = i64::from(source_x).wrapping_mul(seed_x)
                    ^ i64::from(source_z).wrapping_mul(seed_z)
                    ^ world_seed;
                let mut source_random = JavaRandom::new(source_seed);
                self.generate_ravine_source_chunk(
                    &mut source_random,
                    source_x,
                    source_z,
                    chunk_x,
                    chunk_z,
                    blocks,
                    biome_ids,
                    &mut stats,
                )?;
            }
        }
        Ok(stats)
    }

    /// Applies one ravine source-chunk pass to a target chunk.
    ///
    /// This entry point lets the world-generation scheduler budget the source
    /// window over frames without changing source seeding or random order.
    #[allow(clippy::too_many_arguments)]
    pub fn carve_ravine_source_chunk(
        &self,
        world_seed: i64,
        source_x: i32,
        source_z: i32,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
    ) -> Result<CarverStats, CarverError> {
        if blocks.len() != BLOCKS_PER_CHUNK {
            return Err(CarverError::InvalidBlockBuffer);
        }
        if biome_ids.len() != BIOMES_PER_CHUNK {
            return Err(CarverError::InvalidBiomeBuffer);
        }
        let mut world_random = JavaRandom::new(world_seed);
        let seed_x = world_random.next_long();
        let seed_z = world_random.next_long();
        let source_seed = i64::from(source_x).wrapping_mul(seed_x)
            ^ i64::from(source_z).wrapping_mul(seed_z)
            ^ world_seed;
        let mut source_random = JavaRandom::new(source_seed);
        let mut stats = CarverStats::default();
        self.generate_ravine_source_chunk(
            &mut source_random,
            source_x,
            source_z,
            target_x,
            target_z,
            blocks,
            biome_ids,
            &mut stats,
        )?;
        Ok(stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_ravine_source_chunk(
        &self,
        random: &mut JavaRandom,
        source_x: i32,
        source_z: i32,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
        stats: &mut CarverStats,
    ) -> Result<(), CarverError> {
        if random.next_int_bound(50)? != 0 {
            return Ok(());
        }
        stats.source_chunks_with_work += 1;
        stats.systems += 1;

        let x = f64::from(
            source_x
                .wrapping_mul(CHUNK_SIZE as i32)
                .wrapping_add(random.next_int_bound(CHUNK_SIZE as i32)?),
        );
        let nested_y_bound = random.next_int_bound(40)? + 8;
        let y = f64::from(random.next_int_bound(nested_y_bound)? + 20);
        let z = f64::from(
            source_z
                .wrapping_mul(CHUNK_SIZE as i32)
                .wrapping_add(random.next_int_bound(CHUNK_SIZE as i32)?),
        );
        let yaw = random.next_float() * core::f32::consts::PI * 2.0;
        let pitch = (random.next_float() - 0.5) * 2.0 / 8.0;
        let width = (random.next_float() * 2.0 + random.next_float()) * 2.0;
        let tunnel_seed = random.next_long();
        self.carve_ravine_tunnel(
            tunnel_seed,
            target_x,
            target_z,
            blocks,
            biome_ids,
            x,
            y,
            z,
            width,
            yaw,
            pitch,
            0,
            0,
            3.0,
            stats,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_source_chunk(
        &self,
        random: &mut JavaRandom,
        source_x: i32,
        source_z: i32,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
        stats: &mut CarverStats,
    ) -> Result<(), CarverError> {
        let mut cave_systems = random.next_int_bound(40)? + 1;
        cave_systems = random.next_int_bound(cave_systems)? + 1;
        cave_systems = random.next_int_bound(cave_systems)?;
        if random.next_int_bound(15)? != 0 {
            cave_systems = 0;
        }
        if cave_systems > 0 {
            stats.source_chunks_with_work += 1;
            stats.systems += cave_systems as u32;
        }

        for _ in 0..cave_systems {
            let x = f64::from(
                source_x
                    .wrapping_mul(CHUNK_SIZE as i32)
                    .wrapping_add(random.next_int_bound(CHUNK_SIZE as i32)?),
            );
            let nested_y_bound = random.next_int_bound(120)? + 8;
            let y = f64::from(random.next_int_bound(nested_y_bound)?);
            let z = f64::from(
                source_z
                    .wrapping_mul(CHUNK_SIZE as i32)
                    .wrapping_add(random.next_int_bound(CHUNK_SIZE as i32)?),
            );

            let mut tunnel_count = 1;
            if random.next_int_bound(4)? == 0 {
                let room_seed = random.next_long();
                self.carve_room(
                    random, room_seed, target_x, target_z, blocks, biome_ids, x, y, z, stats,
                )?;
                tunnel_count += random.next_int_bound(4)?;
            }

            for _ in 0..tunnel_count {
                let yaw = random.next_float() * core::f32::consts::PI * 2.0;
                let pitch = (random.next_float() - 0.5) * 2.0 / 8.0;
                let mut width = random.next_float() * 2.0 + random.next_float();
                if random.next_int_bound(10)? == 0 {
                    width *= random.next_float() * random.next_float() * 3.0 + 1.0;
                }
                let tunnel_seed = random.next_long();
                self.carve_tunnel(
                    tunnel_seed,
                    target_x,
                    target_z,
                    blocks,
                    biome_ids,
                    x,
                    y,
                    z,
                    width,
                    yaw,
                    pitch,
                    0,
                    0,
                    1.0,
                    stats,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn carve_room(
        &self,
        map_random: &mut JavaRandom,
        seed: i64,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
        x: f64,
        y: f64,
        z: f64,
        stats: &mut CarverStats,
    ) -> Result<(), CarverError> {
        let width = 1.0 + map_random.next_float() * 6.0;
        self.carve_tunnel(
            seed, target_x, target_z, blocks, biome_ids, x, y, z, width, 0.0, 0.0, -1, -1, 0.5,
            stats,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn carve_tunnel(
        &self,
        seed: i64,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
        mut x: f64,
        mut y: f64,
        mut z: f64,
        width: f32,
        mut yaw: f32,
        mut pitch: f32,
        mut start_step: i32,
        mut max_steps: i32,
        vertical_scale: f64,
        stats: &mut CarverStats,
    ) -> Result<(), CarverError> {
        stats.tunnel_calls += 1;
        let center_x = f64::from(target_x.wrapping_mul(16).wrapping_add(8));
        let center_z = f64::from(target_z.wrapping_mul(16).wrapping_add(8));
        let mut random = JavaRandom::new(seed);

        if max_steps <= 0 {
            max_steps = CARVER_RANGE * 16 - 16;
            max_steps -= random.next_int_bound(max_steps / 4)?;
        }
        let mut is_room = false;
        if start_step == -1 {
            start_step = max_steps / 2;
            is_room = true;
        }
        let branch_step = random.next_int_bound(max_steps / 2)? + max_steps / 4;
        let gentle_pitch = random.next_int_bound(6)? == 0;
        let mut yaw_change = 0.0_f32;
        let mut pitch_change = 0.0_f32;

        for step in start_step..max_steps {
            stats.tunnel_steps += 1;
            let angle = step as f32 * core::f32::consts::PI / max_steps as f32;
            let horizontal_radius = 1.5 + f64::from(self.sin(angle) * width);
            let vertical_radius = horizontal_radius * vertical_scale;
            let cos_pitch = self.cos(pitch);
            x += f64::from(self.cos(yaw) * cos_pitch);
            y += f64::from(self.sin(pitch));
            z += f64::from(self.sin(yaw) * cos_pitch);
            pitch *= if gentle_pitch { 0.92 } else { 0.7 };
            pitch += pitch_change * 0.1;
            yaw += yaw_change * 0.1;
            pitch_change *= 0.9;
            yaw_change *= 0.75;
            pitch_change += (random.next_float() - random.next_float()) * random.next_float() * 2.0;
            yaw_change += (random.next_float() - random.next_float()) * random.next_float() * 4.0;

            if !is_room && step == branch_step && width > 1.0 && max_steps > 0 {
                let left_seed = random.next_long();
                let left_width = random.next_float() * 0.5 + 0.5;
                self.carve_tunnel(
                    left_seed,
                    target_x,
                    target_z,
                    blocks,
                    biome_ids,
                    x,
                    y,
                    z,
                    left_width,
                    yaw - core::f32::consts::FRAC_PI_2,
                    pitch / 3.0,
                    step,
                    max_steps,
                    1.0,
                    stats,
                )?;

                let right_seed = random.next_long();
                let right_width = random.next_float() * 0.5 + 0.5;
                self.carve_tunnel(
                    right_seed,
                    target_x,
                    target_z,
                    blocks,
                    biome_ids,
                    x,
                    y,
                    z,
                    right_width,
                    yaw + core::f32::consts::FRAC_PI_2,
                    pitch / 3.0,
                    step,
                    max_steps,
                    1.0,
                    stats,
                )?;
                return Ok(());
            }

            if !is_room && random.next_int_bound(4)? == 0 {
                continue;
            }

            let remaining = f64::from(max_steps - step);
            let dx = x - center_x;
            let dz = z - center_z;
            let cull_radius = f64::from(width + 2.0 + 16.0);
            if dx * dx + dz * dz - remaining * remaining > cull_radius * cull_radius {
                return Ok(());
            }

            let radius = horizontal_radius * 2.0;
            if x < center_x - 16.0 - radius
                || z < center_z - 16.0 - radius
                || x > center_x + 16.0 + radius
                || z > center_z + 16.0 + radius
            {
                continue;
            }

            let target_origin_x = target_x.wrapping_mul(16);
            let target_origin_z = target_z.wrapping_mul(16);
            let mut min_x = java_floor(x - horizontal_radius)
                .wrapping_sub(target_origin_x)
                .wrapping_sub(1);
            let mut max_x = java_floor(x + horizontal_radius)
                .wrapping_sub(target_origin_x)
                .wrapping_add(1);
            let mut min_y = java_floor(y - vertical_radius).wrapping_sub(1);
            let mut max_y = java_floor(y + vertical_radius).wrapping_add(1);
            let mut min_z = java_floor(z - horizontal_radius)
                .wrapping_sub(target_origin_z)
                .wrapping_sub(1);
            let mut max_z = java_floor(z + horizontal_radius)
                .wrapping_sub(target_origin_z)
                .wrapping_add(1);

            min_x = min_x.max(0);
            max_x = max_x.min(CHUNK_SIZE as i32);
            min_y = min_y.max(1);
            max_y = max_y.min(120);
            min_z = min_z.max(0);
            max_z = max_z.min(CHUNK_SIZE as i32);

            if self.boundary_contains_water(blocks, min_x, max_x, min_y, max_y, min_z, max_z) {
                stats.water_blocked_steps += 1;
                continue;
            }

            if min_x < max_x && min_y < max_y && min_z < max_z {
                stats.nonempty_bounds += 1;
            }
            stats.ellipsoid_calls += 1;
            self.carve_ellipsoid(
                blocks,
                biome_ids,
                target_origin_x,
                target_origin_z,
                min_x,
                max_x,
                min_y,
                max_y,
                min_z,
                max_z,
                x,
                y,
                z,
                horizontal_radius,
                vertical_radius,
                stats,
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn carve_ravine_tunnel(
        &self,
        seed: i64,
        target_x: i32,
        target_z: i32,
        blocks: &mut [u8],
        biome_ids: &[u8],
        mut x: f64,
        mut y: f64,
        mut z: f64,
        width: f32,
        mut yaw: f32,
        mut pitch: f32,
        mut start_step: i32,
        mut max_steps: i32,
        vertical_scale: f64,
        stats: &mut CarverStats,
    ) -> Result<(), CarverError> {
        stats.tunnel_calls += 1;
        let center_x = f64::from(target_x.wrapping_mul(16).wrapping_add(8));
        let center_z = f64::from(target_z.wrapping_mul(16).wrapping_add(8));
        let mut random = JavaRandom::new(seed);

        if max_steps <= 0 {
            max_steps = CARVER_RANGE * 16 - 16;
            max_steps -= random.next_int_bound(max_steps / 4)?;
        }
        let mut is_room = false;
        if start_step == -1 {
            start_step = max_steps / 2;
            is_room = true;
        }

        // The mapped implementation builds one 128-entry vertical profile
        // for each ravine path and reuses it for every step in that path.
        let mut vertical_profile = [0.0_f32; CHUNK_HEIGHT];
        let mut profile_scale = 1.0_f32;
        for (index, radius_scale) in vertical_profile.iter_mut().enumerate() {
            if index == 0 || random.next_int_bound(3)? == 0 {
                profile_scale = 1.0 + random.next_float() * random.next_float();
            }
            *radius_scale = profile_scale * profile_scale;
        }

        let mut yaw_change = 0.0_f32;
        let mut pitch_change = 0.0_f32;
        for step in start_step..max_steps {
            stats.tunnel_steps += 1;
            let angle = step as f32 * core::f32::consts::PI / max_steps as f32;
            let mut horizontal_radius = 1.5 + f64::from(self.sin(angle) * width);
            let mut vertical_radius = horizontal_radius * vertical_scale;
            horizontal_radius *= f64::from(random.next_float()) * 0.25 + 0.75;
            vertical_radius *= f64::from(random.next_float()) * 0.25 + 0.75;

            let cos_pitch = self.cos(pitch);
            x += f64::from(self.cos(yaw) * cos_pitch);
            y += f64::from(self.sin(pitch));
            z += f64::from(self.sin(yaw) * cos_pitch);

            pitch *= 0.7;
            pitch += pitch_change * 0.05;
            yaw += yaw_change * 0.05;
            pitch_change *= 0.8;
            yaw_change *= 0.5;
            pitch_change += (random.next_float() - random.next_float()) * random.next_float() * 2.0;
            yaw_change += (random.next_float() - random.next_float()) * random.next_float() * 4.0;

            if !is_room && random.next_int_bound(4)? == 0 {
                continue;
            }

            let remaining = f64::from(max_steps - step);
            let dx = x - center_x;
            let dz = z - center_z;
            let cull_radius = f64::from(width + 2.0 + 16.0);
            if dx * dx + dz * dz - remaining * remaining > cull_radius * cull_radius {
                return Ok(());
            }

            let radius = horizontal_radius * 2.0;
            if x < center_x - 16.0 - radius
                || z < center_z - 16.0 - radius
                || x > center_x + 16.0 + radius
                || z > center_z + 16.0 + radius
            {
                continue;
            }

            let target_origin_x = target_x.wrapping_mul(16);
            let target_origin_z = target_z.wrapping_mul(16);
            let mut min_x = java_floor(x - horizontal_radius)
                .wrapping_sub(target_origin_x)
                .wrapping_sub(1);
            let mut max_x = java_floor(x + horizontal_radius)
                .wrapping_sub(target_origin_x)
                .wrapping_add(1);
            let mut min_y = java_floor(y - vertical_radius).wrapping_sub(1);
            let mut max_y = java_floor(y + vertical_radius).wrapping_add(1);
            let mut min_z = java_floor(z - horizontal_radius)
                .wrapping_sub(target_origin_z)
                .wrapping_sub(1);
            let mut max_z = java_floor(z + horizontal_radius)
                .wrapping_sub(target_origin_z)
                .wrapping_add(1);

            min_x = min_x.max(0);
            max_x = max_x.min(CHUNK_SIZE as i32);
            min_y = min_y.max(1);
            max_y = max_y.min(120);
            min_z = min_z.max(0);
            max_z = max_z.min(CHUNK_SIZE as i32);

            if self.boundary_contains_water(blocks, min_x, max_x, min_y, max_y, min_z, max_z) {
                stats.water_blocked_steps += 1;
                continue;
            }
            if min_x < max_x && min_y < max_y && min_z < max_z {
                stats.nonempty_bounds += 1;
            }
            stats.ellipsoid_calls += 1;

            for local_x in min_x..max_x {
                let normalized_x =
                    (f64::from(local_x + target_origin_x) + 0.5 - x) / horizontal_radius;
                for local_z in min_z..max_z {
                    let normalized_z =
                        (f64::from(local_z + target_origin_z) + 0.5 - z) / horizontal_radius;
                    let horizontal_distance =
                        normalized_x * normalized_x + normalized_z * normalized_z;
                    if horizontal_distance >= 1.0 {
                        continue;
                    }

                    let mut local_y = max_y - 1;
                    while local_y >= min_y {
                        let normalized_y = (f64::from(local_y) + 0.5 - y) / vertical_radius;
                        let radius_factor = f64::from(vertical_profile[local_y as usize]);
                        if horizontal_distance * radius_factor + normalized_y * normalized_y / 6.0
                            < 1.0
                        {
                            stats.inside_ellipsoid_blocks += 1;
                            // As in the cave path, Java's array cursor tracks
                            // localY + 1 while the geometry tests localY.
                            let index = block_index(local_x, local_z, local_y + 1);
                            let block_id = blocks[index];
                            if block_id == STONE_ID || block_id == DIRT_ID || block_id == GRASS_ID {
                                stats.replaceable_blocks_seen += 1;
                                stats.changed_blocks += 1;
                                if local_y < 10 {
                                    blocks[index] = FLOWING_LAVA_ID;
                                } else {
                                    blocks[index] = 0;
                                    if block_id == GRASS_ID && local_y > 0 {
                                        let below = block_index(local_x, local_z, local_y);
                                        if blocks[below] == DIRT_ID {
                                            let biome_index =
                                                local_z as usize * CHUNK_SIZE + local_x as usize;
                                            if let Some(surface) =
                                                biome_surface_properties(biome_ids[biome_index])
                                            {
                                                blocks[below] = surface.top_block_id;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        local_y -= 1;
                    }
                }
            }

            if is_room {
                break;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn boundary_contains_water(
        &self,
        blocks: &[u8],
        min_x: i32,
        max_x: i32,
        min_y: i32,
        max_y: i32,
        min_z: i32,
        max_z: i32,
    ) -> bool {
        for local_x in min_x..max_x {
            for local_z in min_z..max_z {
                let mut local_y = max_y + 1;
                while local_y >= min_y - 1 {
                    if (0..CHUNK_HEIGHT as i32).contains(&local_y) {
                        let block = blocks[block_index(local_x, local_z, local_y)];
                        if block == FLOWING_WATER_ID || block == WATER_ID {
                            return true;
                        }
                    }

                    if local_y != min_y - 1
                        && local_x != min_x
                        && local_x != max_x - 1
                        && local_z != min_z
                        && local_z != max_z - 1
                    {
                        local_y = min_y;
                    }
                    local_y -= 1;
                }
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn carve_ellipsoid(
        &self,
        blocks: &mut [u8],
        biome_ids: &[u8],
        target_origin_x: i32,
        target_origin_z: i32,
        min_x: i32,
        max_x: i32,
        min_y: i32,
        max_y: i32,
        min_z: i32,
        max_z: i32,
        center_x: f64,
        center_y: f64,
        center_z: f64,
        horizontal_radius: f64,
        vertical_radius: f64,
        stats: &mut CarverStats,
    ) {
        for local_x in min_x..max_x {
            let normalized_x =
                (f64::from(local_x + target_origin_x) + 0.5 - center_x) / horizontal_radius;
            for local_z in min_z..max_z {
                let normalized_z =
                    (f64::from(local_z + target_origin_z) + 0.5 - center_z) / horizontal_radius;
                if normalized_x * normalized_x + normalized_z * normalized_z >= 1.0 {
                    continue;
                }

                let mut local_y = max_y - 1;
                while local_y >= min_y {
                    let normalized_y = (f64::from(local_y) + 0.5 - center_y) / vertical_radius;
                    if normalized_y > -0.7
                        && normalized_x * normalized_x
                            + normalized_y * normalized_y
                            + normalized_z * normalized_z
                            < 1.0
                    {
                        stats.inside_ellipsoid_blocks += 1;
                        // The 1.5.2 bytecode keeps the geometric Y in `local_y`
                        // but its running block-array cursor starts at maxY, so
                        // the tested voxel is stored at local_y + 1.
                        let index = block_index(local_x, local_z, local_y + 1);
                        let block_id = blocks[index];
                        if block_id == STONE_ID || block_id == DIRT_ID || block_id == GRASS_ID {
                            stats.replaceable_blocks_seen += 1;
                            stats.changed_blocks += 1;
                            if local_y < 10 {
                                blocks[index] = FLOWING_LAVA_ID;
                            } else {
                                blocks[index] = 0;
                                if block_id == GRASS_ID && local_y > 0 {
                                    let below = block_index(local_x, local_z, local_y);
                                    if blocks[below] == DIRT_ID {
                                        let biome_index =
                                            local_z as usize * CHUNK_SIZE + local_x as usize;
                                        if let Some(surface) =
                                            biome_surface_properties(biome_ids[biome_index])
                                        {
                                            blocks[below] = surface.top_block_id;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    local_y -= 1;
                }
            }
        }
    }

    #[inline]
    fn sin(&self, angle: f32) -> f32 {
        let index = (angle * 10_430.378_f32) as i32 as u16;
        self.sine_table[usize::from(index)]
    }

    /// Returns the 1.5.2 MathHelper table values used by terrain features.
    #[inline]
    pub(crate) fn sin_cos(&self, angle: f32) -> (f32, f32) {
        (self.sin(angle), self.cos(angle))
    }

    #[inline]
    fn cos(&self, angle: f32) -> f32 {
        let index = (angle * 10_430.378_f32 + 16_384.0_f32) as i32 as u16;
        self.sine_table[usize::from(index)]
    }
}

#[inline]
fn block_index(local_x: i32, local_z: i32, local_y: i32) -> usize {
    ((local_x as usize * CHUNK_SIZE + local_z as usize) * CHUNK_HEIGHT) + local_y as usize
}

#[inline]
fn java_floor(value: f64) -> i32 {
    libm::floor(value) as i32
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    #[test]
    fn mathhelper_sine_table_matches_152_jdk8_oracle_fingerprint() {
        let carver = LegacyOverworldCarver::new().unwrap();
        let mut crc = !0_u32;
        for value in &carver.sine_table {
            for byte in value.to_bits().to_be_bytes() {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    let mask = 0_u32.wrapping_sub(crc & 1);
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
        }
        assert_eq!(!crc, 0x6707_9e5f, "Rust/Java 1.5.2 sine table fingerprint");
    }
}
