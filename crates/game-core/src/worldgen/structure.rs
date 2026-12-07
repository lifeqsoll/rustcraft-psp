//! 1.5.2 structure-start source-chunk decisions.
//!
//! This module currently covers the mineshaft start predicate only. Structure
//! pieces and their population pass remain separate work.

use crate::java_compat::JavaRandom;
use crate::worldgen::population::MapGeneratorSourceSeed;

/// Default chance configured by the 1.5.2 mineshaft map generator.
pub const MINESHAFT_CHANCE: f64 = 0.01;

/// The mineshaft source-chunk start predicate from `MineshaftStructure`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MineshaftStartPredicate {
    chance: f64,
}

impl Default for MineshaftStartPredicate {
    fn default() -> Self {
        Self {
            chance: MINESHAFT_CHANCE,
        }
    }
}

impl MineshaftStartPredicate {
    /// Creates a predicate with the configured Java `chance` value.
    pub const fn with_chance(chance: f64) -> Self {
        Self { chance }
    }

    /// Tests one source chunk using the already-initialized MapGen RNG.
    ///
    /// The caller must first consume `StructureFeature`'s unconditional
    /// `nextInt()` draw. Java's `Math.abs(i32::MIN)` overflow behavior is
    /// preserved with wrapping absolute value.
    pub fn is_feature_chunk(self, random: &mut JavaRandom, source_x: i32, source_z: i32) -> bool {
        if random.next_double() >= self.chance {
            return false;
        }

        let distance = source_x.wrapping_abs().max(source_z.wrapping_abs());
        random
            .next_int_bound(80)
            .expect("mineshaft distance bound is positive")
            < distance
    }

    /// Replays the structure base's per-source-chunk RNG setup and
    /// mineshaft candidate predicate for a world seed.
    pub fn is_source_chunk(self, world_seed: i64, source_x: i32, source_z: i32) -> bool {
        let source_seed = MapGeneratorSourceSeed::new(world_seed);
        let mut random = source_seed.random_for_source_chunk(source_x, source_z);
        let _structure_feature_skip = random.next_int();
        self.is_feature_chunk(&mut random, source_x, source_z)
    }
}
