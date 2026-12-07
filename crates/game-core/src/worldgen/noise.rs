//! Version-neutral primitive noise algorithms used by versioned world generators.
//!
//! The initial implementation is checked against the original 1.5.2 server.

use alloc::vec::Vec;

use crate::java_compat::JavaRandom;

const MAX_NOISE_SAMPLES: usize = 65_536;
const MAX_NOISE_OCTAVES: usize = 32;

/// Failure while allocating or validating a bounded noise request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoiseGenerationError {
    InvalidOctaveCount,
    AreaTooLarge,
    AllocationFailed,
    InvalidRegionSlice,
}

/// Minecraft's permutation-table improved noise, initialized from Java RNG state.
#[derive(Clone, Debug)]
pub struct ImprovedNoise {
    permutation: [u8; 512],
    offset_x: f64,
    offset_y: f64,
    offset_z: f64,
}

impl ImprovedNoise {
    /// Creates the exact 1.5.2 permutation and offsets from the supplied RNG stream.
    pub fn new(random: &mut JavaRandom) -> Self {
        let offset_x = random.next_double() * 256.0;
        let offset_y = random.next_double() * 256.0;
        let offset_z = random.next_double() * 256.0;
        let mut permutation = [0_u8; 512];
        for (index, value) in permutation[..256].iter_mut().enumerate() {
            *value = index as u8;
        }

        for index in 0..256 {
            let swap_index = index
                + random
                    .next_int_bound(256 - index as i32)
                    .expect("the improved-noise shuffle has positive bounds")
                    as usize;
            permutation.swap(index, swap_index);
            permutation[index + 256] = permutation[index];
        }

        Self {
            permutation,
            offset_x,
            offset_y,
            offset_z,
        }
    }

    /// Samples the original three-dimensional improved-noise function.
    pub fn sample(&self, x: f64, y: f64, z: f64) -> f64 {
        let x = x + self.offset_x;
        let y = y + self.offset_y;
        let z = z + self.offset_z;
        let floor_x = java_floor(x);
        let floor_y = java_floor(y);
        let floor_z = java_floor(z);
        let ix = (floor_x & 255) as usize;
        let iy = (floor_y & 255) as usize;
        let iz = (floor_z & 255) as usize;
        let local_x = x - f64::from(floor_x);
        let local_y = y - f64::from(floor_y);
        let local_z = z - f64::from(floor_z);
        let fade_x = fade(local_x);
        let fade_y = fade(local_y);
        let fade_z = fade(local_z);

        let a = usize::from(self.permutation[ix]) + iy;
        let b = usize::from(self.permutation[ix + 1]) + iy;
        let aa = usize::from(self.permutation[a]) + iz;
        let ab = usize::from(self.permutation[a + 1]) + iz;
        let ba = usize::from(self.permutation[b]) + iz;
        let bb = usize::from(self.permutation[b + 1]) + iz;

        let x00 = lerp(
            fade_x,
            grad(self.permutation[aa], local_x, local_y, local_z),
            grad(self.permutation[ba], local_x - 1.0, local_y, local_z),
        );
        let x10 = lerp(
            fade_x,
            grad(self.permutation[ab], local_x, local_y - 1.0, local_z),
            grad(self.permutation[bb], local_x - 1.0, local_y - 1.0, local_z),
        );
        let x01 = lerp(
            fade_x,
            grad(self.permutation[aa + 1], local_x, local_y, local_z - 1.0),
            grad(
                self.permutation[ba + 1],
                local_x - 1.0,
                local_y,
                local_z - 1.0,
            ),
        );
        let x11 = lerp(
            fade_x,
            grad(
                self.permutation[ab + 1],
                local_x,
                local_y - 1.0,
                local_z - 1.0,
            ),
            grad(
                self.permutation[bb + 1],
                local_x - 1.0,
                local_y - 1.0,
                local_z - 1.0,
            ),
        );
        let z0 = lerp(fade_y, x00, x10);
        let z1 = lerp(fade_y, x01, x11);
        lerp(fade_z, z0, z1)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_region_3d(
        &self,
        output: &mut [f64],
        origin_x: f64,
        origin_y: f64,
        origin_z: f64,
        size_x: usize,
        size_y: usize,
        size_z: usize,
        scale_x: f64,
        scale_y: f64,
        scale_z: f64,
        amplitude: f64,
    ) {
        if size_y == 1 {
            self.add_region_2d(
                output, origin_x, origin_z, size_x, size_z, scale_x, scale_z, amplitude,
            );
            return;
        }

        for local_x_index in 0..size_x {
            let x = origin_x + local_x_index as f64 * scale_x + self.offset_x;
            let floor_x = java_floor(x);
            let ix = (floor_x & 255) as usize;
            let local_x = x - f64::from(floor_x);
            let fade_x = fade(local_x);

            for local_z_index in 0..size_z {
                let z = origin_z + local_z_index as f64 * scale_z + self.offset_z;
                let floor_z = java_floor(z);
                let iz = (floor_z & 255) as usize;
                let local_z = z - f64::from(floor_z);
                let fade_z = fade(local_z);
                let mut cached_y = None;
                let mut cached_gradients = [0.0; 4];

                for local_y_index in 0..size_y {
                    let y = origin_y + local_y_index as f64 * scale_y + self.offset_y;
                    let floor_y = java_floor(y);
                    let iy = (floor_y & 255) as usize;
                    let local_y = y - f64::from(floor_y);
                    let fade_y = fade(local_y);

                    // The original array filler reuses these four x-interpolated
                    // corner values while consecutive y samples stay in one cell.
                    if local_y_index == 0 || cached_y != Some(iy) {
                        let a = usize::from(self.permutation[ix]) + iy;
                        let b = usize::from(self.permutation[ix + 1]) + iy;
                        let aa = usize::from(self.permutation[a]) + iz;
                        let ab = usize::from(self.permutation[a + 1]) + iz;
                        let ba = usize::from(self.permutation[b]) + iz;
                        let bb = usize::from(self.permutation[b + 1]) + iz;
                        cached_gradients = [
                            lerp(
                                fade_x,
                                grad(self.permutation[aa], local_x, local_y, local_z),
                                grad(self.permutation[ba], local_x - 1.0, local_y, local_z),
                            ),
                            lerp(
                                fade_x,
                                grad(self.permutation[ab], local_x, local_y - 1.0, local_z),
                                grad(self.permutation[bb], local_x - 1.0, local_y - 1.0, local_z),
                            ),
                            lerp(
                                fade_x,
                                grad(self.permutation[aa + 1], local_x, local_y, local_z - 1.0),
                                grad(
                                    self.permutation[ba + 1],
                                    local_x - 1.0,
                                    local_y,
                                    local_z - 1.0,
                                ),
                            ),
                            lerp(
                                fade_x,
                                grad(
                                    self.permutation[ab + 1],
                                    local_x,
                                    local_y - 1.0,
                                    local_z - 1.0,
                                ),
                                grad(
                                    self.permutation[bb + 1],
                                    local_x - 1.0,
                                    local_y - 1.0,
                                    local_z - 1.0,
                                ),
                            ),
                        ];
                        cached_y = Some(iy);
                    }

                    let near = lerp(fade_y, cached_gradients[0], cached_gradients[1]);
                    let far = lerp(fade_y, cached_gradients[2], cached_gradients[3]);
                    let sample = lerp(fade_z, near, far);
                    let offset = (local_x_index * size_z + local_z_index) * size_y + local_y_index;
                    output[offset] += sample * amplitude;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_region_2d(
        &self,
        output: &mut [f64],
        origin_x: f64,
        origin_z: f64,
        size_x: usize,
        size_z: usize,
        scale_x: f64,
        scale_z: f64,
        amplitude: f64,
    ) {
        for local_x_index in 0..size_x {
            let x = origin_x + local_x_index as f64 * scale_x + self.offset_x;
            let floor_x = java_floor(x);
            let ix = (floor_x & 255) as usize;
            let local_x = x - f64::from(floor_x);
            let fade_x = fade(local_x);
            let a = usize::from(self.permutation[ix]);
            let b = usize::from(self.permutation[ix + 1]);

            for local_z_index in 0..size_z {
                let z = origin_z + local_z_index as f64 * scale_z + self.offset_z;
                let floor_z = java_floor(z);
                let iz = (floor_z & 255) as usize;
                let local_z = z - f64::from(floor_z);
                let fade_z = fade(local_z);
                let aa = usize::from(self.permutation[a]) + iz;
                let ba = usize::from(self.permutation[b]) + iz;
                let near = lerp(
                    fade_x,
                    grad_2d(self.permutation[aa], local_x, local_z),
                    grad_2d(self.permutation[ba], local_x - 1.0, local_z),
                );
                let far = lerp(
                    fade_x,
                    grad_2d(self.permutation[aa + 1], local_x, local_z - 1.0),
                    grad_2d(self.permutation[ba + 1], local_x - 1.0, local_z - 1.0),
                );
                let sample = lerp(fade_z, near, far);
                output[local_x_index * size_z + local_z_index] += sample * amplitude;
            }
        }
    }
}

/// A Java-style stack of improved-noise generators at halving frequencies.
#[derive(Clone, Debug)]
pub struct OctaveNoise {
    octaves: Vec<ImprovedNoise>,
}

impl OctaveNoise {
    /// Consumes the supplied Java RNG exactly once for each octave in order.
    pub fn new(random: &mut JavaRandom, octave_count: usize) -> Result<Self, NoiseGenerationError> {
        if octave_count > MAX_NOISE_OCTAVES {
            return Err(NoiseGenerationError::InvalidOctaveCount);
        }
        let mut octaves = Vec::new();
        octaves
            .try_reserve_exact(octave_count)
            .map_err(|_| NoiseGenerationError::AllocationFailed)?;
        for _ in 0..octave_count {
            octaves.push(ImprovedNoise::new(random));
        }
        Ok(Self { octaves })
    }

    /// Generates a bounded 3-D region using the 1.5.2 octave coordinates and order.
    ///
    /// Output is x-major, then z, then y, matching `NoiseGeneratorOctaves`.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_region_3d(
        &self,
        origin_x: i32,
        origin_y: i32,
        origin_z: i32,
        size_x: usize,
        size_y: usize,
        size_z: usize,
        scale_x: f64,
        scale_y: f64,
        scale_z: f64,
    ) -> Result<Vec<f64>, NoiseGenerationError> {
        let sample_count = size_x
            .checked_mul(size_y)
            .and_then(|value| value.checked_mul(size_z))
            .filter(|value| *value <= MAX_NOISE_SAMPLES)
            .ok_or(NoiseGenerationError::AreaTooLarge)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(sample_count)
            .map_err(|_| NoiseGenerationError::AllocationFailed)?;
        output.resize(sample_count, 0.0);

        let mut frequency = 1.0;
        for octave in &self.octaves {
            let x = f64::from(origin_x) * frequency * scale_x;
            let y = f64::from(origin_y) * frequency * scale_y;
            let z = f64::from(origin_z) * frequency * scale_z;
            let x_floor = libm::floor(x) as i64;
            let z_floor = libm::floor(z) as i64;
            let x_base = x - x_floor as f64 + (x_floor % 16_777_216) as f64;
            let z_base = z - z_floor as f64 + (z_floor % 16_777_216) as f64;
            let x_step = scale_x * frequency;
            let y_step = scale_y * frequency;
            let z_step = scale_z * frequency;
            let amplitude = 1.0 / frequency;

            octave.add_region_3d(
                &mut output,
                x_base,
                y,
                z_base,
                size_x,
                size_y,
                size_z,
                x_step,
                y_step,
                z_step,
                amplitude,
            );
            frequency /= 2.0;
        }

        Ok(output)
    }

    /// Fills one x-major plane of a 3-D region using the same coordinates and
    /// octave order as [`Self::generate_region_3d`]. The output is z-major,
    /// then y, and must contain exactly `size_y * size_z` samples.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_region_3d_x_slice_into(
        &self,
        origin_x: i32,
        origin_y: i32,
        origin_z: i32,
        size_x: usize,
        x_index: usize,
        size_y: usize,
        size_z: usize,
        scale_x: f64,
        scale_y: f64,
        scale_z: f64,
        output: &mut [f64],
    ) -> Result<(), NoiseGenerationError> {
        let plane_len = size_y
            .checked_mul(size_z)
            .filter(|length| *length <= MAX_NOISE_SAMPLES)
            .ok_or(NoiseGenerationError::AreaTooLarge)?;
        let sample_count = size_x
            .checked_mul(plane_len)
            .filter(|length| *length <= MAX_NOISE_SAMPLES)
            .ok_or(NoiseGenerationError::AreaTooLarge)?;
        if x_index >= size_x || output.len() != plane_len || sample_count == 0 {
            return Err(NoiseGenerationError::InvalidRegionSlice);
        }
        output.fill(0.0);

        let mut frequency = 1.0;
        for octave in &self.octaves {
            let x = f64::from(origin_x) * frequency * scale_x;
            let y = f64::from(origin_y) * frequency * scale_y;
            let z = f64::from(origin_z) * frequency * scale_z;
            let x_floor = libm::floor(x) as i64;
            let z_floor = libm::floor(z) as i64;
            let x_base = x - x_floor as f64 + (x_floor % 16_777_216) as f64;
            let z_base = z - z_floor as f64 + (z_floor % 16_777_216) as f64;
            let x_step = scale_x * frequency;
            let slice_x = x_base + x_index as f64 * x_step;
            octave.add_region_3d(
                output,
                slice_x,
                y,
                z_base,
                1,
                size_y,
                size_z,
                x_step,
                scale_y * frequency,
                scale_z * frequency,
                1.0 / frequency,
            );
            frequency /= 2.0;
        }

        Ok(())
    }

    /// Fills one x/z column of a 3-D region, retaining its full-region noise
    /// coordinates. The output contains the column's Y samples in order.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_region_3d_xz_column_into(
        &self,
        origin_x: i32,
        origin_y: i32,
        origin_z: i32,
        size_x: usize,
        x_index: usize,
        size_y: usize,
        size_z: usize,
        z_index: usize,
        scale_x: f64,
        scale_y: f64,
        scale_z: f64,
        output: &mut [f64],
    ) -> Result<(), NoiseGenerationError> {
        let sample_count = size_x
            .checked_mul(size_y)
            .and_then(|count| count.checked_mul(size_z))
            .filter(|count| *count <= MAX_NOISE_SAMPLES)
            .ok_or(NoiseGenerationError::AreaTooLarge)?;
        if x_index >= size_x || z_index >= size_z || output.len() != size_y || sample_count == 0 {
            return Err(NoiseGenerationError::InvalidRegionSlice);
        }
        output.fill(0.0);

        let mut frequency = 1.0;
        for octave in &self.octaves {
            let x = f64::from(origin_x) * frequency * scale_x;
            let y = f64::from(origin_y) * frequency * scale_y;
            let z = f64::from(origin_z) * frequency * scale_z;
            let x_floor = libm::floor(x) as i64;
            let z_floor = libm::floor(z) as i64;
            let x_base = x - x_floor as f64 + (x_floor % 16_777_216) as f64;
            let z_base = z - z_floor as f64 + (z_floor % 16_777_216) as f64;
            let x_step = scale_x * frequency;
            let z_step = scale_z * frequency;
            octave.add_region_3d(
                output,
                x_base + x_index as f64 * x_step,
                y,
                z_base + z_index as f64 * z_step,
                1,
                size_y,
                1,
                x_step,
                scale_y * frequency,
                z_step,
                1.0 / frequency,
            );
            frequency /= 2.0;
        }
        Ok(())
    }

    /// Generates the original 1.5.2 two-dimensional Perlin region.
    pub fn generate_region_2d(
        &self,
        origin_x: i32,
        origin_z: i32,
        size_x: usize,
        size_z: usize,
        scale_x: f64,
        scale_z: f64,
    ) -> Result<Vec<f64>, NoiseGenerationError> {
        self.generate_region_3d(
            origin_x, 10, origin_z, size_x, 1, size_z, scale_x, 1.0, scale_z,
        )
    }
}

fn java_floor(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated.wrapping_sub(1)
    } else {
        truncated
    }
}

fn fade(value: f64) -> f64 {
    value * value * value * (value * (value * 6.0 - 15.0) + 10.0)
}

fn lerp(amount: f64, first: f64, second: f64) -> f64 {
    first + amount * (second - first)
}

fn grad(hash: u8, x: f64, y: f64, z: f64) -> f64 {
    let hash = hash & 15;
    let first = if hash < 8 { x } else { y };
    let second = if hash < 4 {
        y
    } else if hash == 12 || hash == 14 {
        x
    } else {
        z
    };
    let first = if hash & 1 == 0 { first } else { -first };
    let second = if hash & 2 == 0 { second } else { -second };
    first + second
}

fn grad_2d(hash: u8, x: f64, z: f64) -> f64 {
    let hash = hash & 15;
    let first = if hash & 8 == 0 { x } else { 0.0 };
    let second = if hash < 4 {
        0.0
    } else if hash == 12 || hash == 14 {
        x
    } else {
        z
    };
    let first = if hash & 1 == 0 { first } else { -first };
    let second = if hash & 2 == 0 { second } else { -second };
    first + second
}
