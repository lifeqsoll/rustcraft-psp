//! Exact 1.5.2 Overworld population seeding primitives.
//!
//! Feature ordering is intentionally orchestrated separately: the vanilla
//! population pass shares one RNG across structures, lakes, dungeons, biome
//! decoration, and surface freezing.

use crate::java_compat::JavaRandom;

/// The source-chunk seed multipliers used by Java's `MapGenBase`/`acw.place`.
///
/// This is separate from the odd-multiplier seed used by Overworld population.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapGeneratorSourceSeed {
    world_seed: i64,
    multiplier_x: i64,
    multiplier_z: i64,
}

impl MapGeneratorSourceSeed {
    /// Derives the two raw Java `nextLong` multipliers once per world seed.
    pub fn new(world_seed: i64) -> Self {
        let mut random = JavaRandom::new(world_seed);
        Self {
            world_seed,
            multiplier_x: random.next_long(),
            multiplier_z: random.next_long(),
        }
    }

    /// Returns the signed-wrapping seed for one source chunk.
    pub fn for_source_chunk(self, source_x: i32, source_z: i32) -> i64 {
        i64::from(source_x).wrapping_mul(self.multiplier_x)
            ^ i64::from(source_z).wrapping_mul(self.multiplier_z)
            ^ self.world_seed
    }

    /// Creates the independent Java RNG used for one source chunk.
    pub fn random_for_source_chunk(self, source_x: i32, source_z: i32) -> JavaRandom {
        JavaRandom::new(self.for_source_chunk(source_x, source_z))
    }
}

/// The per-chunk random seed used by the 1.5.2 Overworld population pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverworldPopulationSeed {
    pub multiplier_x: i64,
    pub multiplier_z: i64,
    pub seed: i64,
}

/// Derives the population RNG seed used by the 1.5.2 Overworld chunk generator.
///
/// Java signed-long overflow and truncating division are preserved. The
/// returned `seed` can initialize the single shared RNG used by the complete
/// population sequence for this source chunk.
pub fn overworld_population_seed(
    world_seed: i64,
    chunk_x: i32,
    chunk_z: i32,
) -> OverworldPopulationSeed {
    let mut random = JavaRandom::new(world_seed);
    let multiplier_x = odd_population_multiplier(random.next_long());
    let multiplier_z = odd_population_multiplier(random.next_long());
    let seed = (i64::from(chunk_x)
        .wrapping_mul(multiplier_x)
        .wrapping_add(i64::from(chunk_z).wrapping_mul(multiplier_z)))
        ^ world_seed;

    OverworldPopulationSeed {
        multiplier_x,
        multiplier_z,
        seed,
    }
}

impl OverworldPopulationSeed {
    /// Creates the shared 1.5.2 Java-compatible RNG for this chunk's pass.
    pub const fn random(self) -> JavaRandom {
        JavaRandom::new(self.seed)
    }
}

fn odd_population_multiplier(value: i64) -> i64 {
    (value / 2).wrapping_mul(2).wrapping_add(1)
}
