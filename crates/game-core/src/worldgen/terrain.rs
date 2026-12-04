//! Partial original 1.5.2 Overworld terrain density generation.

use alloc::vec::Vec;

use crate::java_compat::JavaRandom;

use super::noise::{NoiseGenerationError, OctaveNoise};
use super::{BiomeGenerationError, BiomeQuery, BiomeSource, LegacyWorldType};

const TERRAIN_WIDTH: usize = 5;
const TERRAIN_HEIGHT: usize = 17;
const BIOME_BORDER: usize = 5;

const BIOME_TERRAIN: [(f32, f32); 23] = [
    (-1.0, 0.4), // Ocean
    (0.1, 0.3),  // Plains
    (0.1, 0.2),  // Desert
    (0.3, 1.5),  // Extreme Hills
    (0.1, 0.3),  // Forest
    (0.1, 0.4),  // Taiga
    (-0.2, 0.1), // Swampland
    (-0.5, 0.0), // River
    (0.1, 0.3),  // Hell
    (0.1, 0.3),  // Sky
    (-1.0, 0.5), // Frozen Ocean
    (-0.5, 0.0), // Frozen River
    (0.1, 0.3),  // Ice Plains
    (0.3, 1.3),  // Ice Mountains
    (0.2, 1.0),  // Mushroom Island
    (-1.0, 0.1), // Mushroom Island Shore
    (0.0, 0.1),  // Beach
    (0.3, 0.8),  // Desert Hills
    (0.3, 0.7),  // Forest Hills
    (0.3, 0.8),  // Taiga Hills
    (0.2, 0.8),  // Extreme Hills Edge
    (0.2, 0.4),  // Jungle
    (1.8, 0.5),  // Jungle Hills
];

/// Returns the original 1.5.2 base-height and height-variation floats for a biome ID.
pub fn biome_terrain_properties(biome_id: u8) -> Option<(f32, f32)> {
    BIOME_TERRAIN.get(usize::from(biome_id)).copied()
}

/// Failure while generating a bounded legacy terrain density map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerrainGenerationError {
    Biome(BiomeGenerationError),
    Noise(NoiseGenerationError),
    InvalidBiomeId(u8),
    InvalidBiomeArea,
}

impl From<BiomeGenerationError> for TerrainGenerationError {
    fn from(value: BiomeGenerationError) -> Self {
        Self::Biome(value)
    }
}

impl From<NoiseGenerationError> for TerrainGenerationError {
    fn from(value: NoiseGenerationError) -> Self {
        Self::Noise(value)
    }
}

/// The raw density samples and biome/noise intermediates for one chunk's 5×17×5 grid.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainDensityMap {
    /// 10×10 noise-resolution biome IDs, z-major.
    pub biome_ids: Vec<u8>,
    /// The original 5×5 biome blending kernel, encoded as Java `f32` values.
    pub biome_weights: [f32; 25],
    /// Density values in x-major, then z, then y order.
    pub density: Vec<f64>,
}

/// The exact 1.5.2 noise stack needed by the first Overworld density pass.
#[derive(Clone, Debug)]
pub struct LegacyOverworldGenerator {
    biome_source: BiomeSource,
    min_limit_noise: OctaveNoise,
    max_limit_noise: OctaveNoise,
    terrain_noise: OctaveNoise,
    scale_noise: OctaveNoise,
    depth_noise: OctaveNoise,
}

impl LegacyOverworldGenerator {
    /// Builds the 1.5.2 Overworld RNG/noise constructor chain for a world seed.
    pub fn new(seed: i64, world_type: LegacyWorldType) -> Result<Self, TerrainGenerationError> {
        let mut random = JavaRandom::new(seed);
        let min_limit_noise = OctaveNoise::new(&mut random, 16)?;
        let max_limit_noise = OctaveNoise::new(&mut random, 16)?;
        let terrain_noise = OctaveNoise::new(&mut random, 8)?;
        // The original constructor creates these stacks before the two density
        // surface fields, so they must consume the shared Java RNG in this order.
        let _perlin_noise_3 = OctaveNoise::new(&mut random, 4)?;
        let scale_noise = OctaveNoise::new(&mut random, 10)?;
        let depth_noise = OctaveNoise::new(&mut random, 16)?;
        let _forest_noise = OctaveNoise::new(&mut random, 8)?;

        Ok(Self {
            biome_source: BiomeSource::new(seed, world_type),
            min_limit_noise,
            max_limit_noise,
            terrain_noise,
            scale_noise,
            depth_noise,
        })
    }

    /// Generates the original 5×17×5 density lattice for a chunk coordinate.
    pub fn density_map_for_chunk(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<TerrainDensityMap, TerrainGenerationError> {
        let biome_x = chunk_x.wrapping_mul(4).wrapping_sub(2);
        let biome_z = chunk_z.wrapping_mul(4).wrapping_sub(2);
        let biome_ids = self.biome_source.biome_ids(
            BiomeQuery::Noise,
            biome_x,
            biome_z,
            TERRAIN_WIDTH + BIOME_BORDER,
            TERRAIN_WIDTH + BIOME_BORDER,
        )?;
        let density = self.generate_density(
            &biome_ids,
            chunk_x.wrapping_mul(4),
            chunk_z.wrapping_mul(4),
            TERRAIN_WIDTH,
            TERRAIN_HEIGHT,
            TERRAIN_WIDTH,
        )?;
        let biome_weights = build_biome_weights();
        Ok(TerrainDensityMap {
            biome_ids,
            biome_weights,
            density,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_density(
        &mut self,
        biome_ids: &[u8],
        origin_x: i32,
        origin_z: i32,
        size_x: usize,
        size_y: usize,
        size_z: usize,
    ) -> Result<Vec<f64>, TerrainGenerationError> {
        let biome_width = size_x
            .checked_add(BIOME_BORDER)
            .ok_or(TerrainGenerationError::InvalidBiomeArea)?;
        let biome_height = size_z
            .checked_add(BIOME_BORDER)
            .ok_or(TerrainGenerationError::InvalidBiomeArea)?;
        if biome_width.checked_mul(biome_height) != Some(biome_ids.len()) {
            return Err(TerrainGenerationError::InvalidBiomeArea);
        }

        let mut density = zeroed_noise_area(size_x, size_y, size_z)?;
        let _scale_noise = self
            .scale_noise
            .generate_region_2d(origin_x, origin_z, size_x, size_z, 1.121, 1.121)?;
        let depth_noise = self
            .depth_noise
            .generate_region_2d(origin_x, origin_z, size_x, size_z, 200.0, 200.0)?;
        let noise_scale_xz = 684.412 / 80.0;
        let noise_scale_y = 684.412 / 160.0;
        let terrain_noise = self.terrain_noise.generate_region_3d(
            origin_x,
            0,
            origin_z,
            size_x,
            size_y,
            size_z,
            noise_scale_xz,
            noise_scale_y,
            noise_scale_xz,
        )?;
        let min_limit = self.min_limit_noise.generate_region_3d(
            origin_x, 0, origin_z, size_x, size_y, size_z, 684.412, 684.412, 684.412,
        )?;
        let max_limit = self.max_limit_noise.generate_region_3d(
            origin_x, 0, origin_z, size_x, size_y, size_z, 684.412, 684.412, 684.412,
        )?;
        let weights = build_biome_weights();
        let mut density_index = 0;
        let mut column_index = 0;

        for local_x in 0..size_x {
            for local_z in 0..size_z {
                let center_index = (local_z + 2) * biome_width + local_x + 2;
                let (center_height, _) = biome_terrain_properties(biome_ids[center_index]).ok_or(
                    TerrainGenerationError::InvalidBiomeId(biome_ids[center_index]),
                )?;
                let mut variation_sum = 0.0_f32;
                let mut height_sum = 0.0_f32;
                let mut weight_sum = 0.0_f32;

                for neighbor_x in -2_i32..=2 {
                    for neighbor_z in -2_i32..=2 {
                        let biome_index = ((local_z as i32 + neighbor_z + 2) as usize)
                            * biome_width
                            + (local_x as i32 + neighbor_x + 2) as usize;
                        let id = biome_ids[biome_index];
                        let (base_height, height_variation) = biome_terrain_properties(id)
                            .ok_or(TerrainGenerationError::InvalidBiomeId(id))?;
                        let weight_index =
                            (neighbor_z + 2) as usize * 5 + (neighbor_x + 2) as usize;
                        let mut neighbor_weight = weights[weight_index] / (base_height + 2.0);
                        if base_height > center_height {
                            neighbor_weight /= 2.0;
                        }
                        variation_sum += height_variation * neighbor_weight;
                        height_sum += base_height * neighbor_weight;
                        weight_sum += neighbor_weight;
                    }
                }

                let average_variation = (variation_sum / weight_sum) * 0.9 + 0.1;
                let average_height = ((height_sum / weight_sum) * 4.0 - 1.0) / 8.0;
                let mut depth = depth_noise[column_index] / 8000.0;
                if depth < 0.0 {
                    depth = -depth * 0.3;
                }
                depth = depth * 3.0 - 2.0;
                if depth < 0.0 {
                    depth /= 2.0;
                    if depth < -1.0 {
                        depth = -1.0;
                    }
                    depth /= 1.4;
                    depth /= 2.0;
                } else {
                    if depth > 1.0 {
                        depth = 1.0;
                    }
                    depth /= 8.0;
                }

                let adjusted_height =
                    (f64::from(average_height) + depth * 0.2) * size_y as f64 / 16.0;
                let density_offset = size_y as f64 / 2.0 + adjusted_height * 4.0;
                for local_y in 0..size_y {
                    let mut vertical = (local_y as f64 - density_offset) * 12.0;
                    vertical *= 128.0;
                    vertical /= 128.0;
                    vertical /= f64::from(average_variation);
                    if vertical < 0.0 {
                        vertical *= 4.0;
                    }

                    let min_noise = min_limit[density_index] / 512.0;
                    let max_noise = max_limit[density_index] / 512.0;
                    let blend = (terrain_noise[density_index] / 10.0 + 1.0) / 2.0;
                    let selected_noise = if blend < 0.0 {
                        min_noise
                    } else if blend > 1.0 {
                        max_noise
                    } else {
                        min_noise + (max_noise - min_noise) * blend
                    };
                    let mut value = selected_noise - vertical;
                    if local_y > size_y - 4 {
                        let fade = ((local_y - (size_y - 4)) as f32 / 3.0) as f64;
                        value = value * (1.0 - fade) + -10.0 * fade;
                    }
                    density[density_index] = value;
                    density_index += 1;
                }
                column_index += 1;
            }
        }

        Ok(density)
    }
}

fn build_biome_weights() -> [f32; 25] {
    let mut weights = [0.0; 25];
    for dx in -2_i32..=2 {
        for dz in -2_i32..=2 {
            let squared_distance = (dx * dx + dz * dz) as f32;
            let denominator = libm::sqrtf(squared_distance + 0.2);
            weights[(dz + 2) as usize * 5 + (dx + 2) as usize] = 10.0 / denominator;
        }
    }
    weights
}

fn zeroed_noise_area(
    size_x: usize,
    size_y: usize,
    size_z: usize,
) -> Result<Vec<f64>, NoiseGenerationError> {
    let count = size_x
        .checked_mul(size_y)
        .and_then(|value| value.checked_mul(size_z))
        .filter(|value| *value <= 65_536)
        .ok_or(NoiseGenerationError::AreaTooLarge)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(count)
        .map_err(|_| NoiseGenerationError::AllocationFailed)?;
    output.resize(count, 0.0);
    Ok(output)
}
