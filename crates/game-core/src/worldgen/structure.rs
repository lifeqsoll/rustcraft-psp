//! 1.5.2 structure-start source-chunk decisions.
//!
//! This module currently covers the mineshaft start predicate only. Structure
//! pieces and their population pass remain separate work.

use crate::java_compat::JavaRandom;
use crate::worldgen::population::MapGeneratorSourceSeed;

/// Default chance configured by the 1.5.2 mineshaft map generator.
pub const MINESHAFT_CHANCE: f64 = 0.01;
pub const STRUCTURE_SOURCE_RANGE: i32 = 8;
const STRUCTURE_SOURCE_WINDOW_SIDE: usize = (STRUCTURE_SOURCE_RANGE as usize * 2) + 1;

/// An original source chunk selected by the mineshaft predicate. The RNG is
/// left at the exact state expected by `MineshaftStart` construction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MineshaftStartCandidate {
    pub source_x: i32,
    pub source_z: i32,
    pub source_seed: i64,
    random: JavaRandom,
}

impl MineshaftStartCandidate {
    /// Takes the source RNG after the base skip and mineshaft predicate draws.
    pub const fn into_random(self) -> JavaRandom {
        self.random
    }
}

/// The 17×17 source-chunk order used by `MapGenBase.place`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapGeneratorSourceWindow {
    target_x: i32,
    target_z: i32,
    cursor: usize,
}

impl MapGeneratorSourceWindow {
    pub const fn new(target_x: i32, target_z: i32) -> Self {
        Self {
            target_x,
            target_z,
            cursor: 0,
        }
    }
}

impl Iterator for MapGeneratorSourceWindow {
    type Item = (i32, i32);

    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor == STRUCTURE_SOURCE_WINDOW_SIDE * STRUCTURE_SOURCE_WINDOW_SIDE {
            return None;
        }
        let x_offset = (self.cursor / STRUCTURE_SOURCE_WINDOW_SIDE) as i32;
        let z_offset = (self.cursor % STRUCTURE_SOURCE_WINDOW_SIDE) as i32;
        self.cursor += 1;
        Some((
            self.target_x
                .wrapping_sub(STRUCTURE_SOURCE_RANGE)
                .wrapping_add(x_offset),
            self.target_z
                .wrapping_sub(STRUCTURE_SOURCE_RANGE)
                .wrapping_add(z_offset),
        ))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = STRUCTURE_SOURCE_WINDOW_SIDE * STRUCTURE_SOURCE_WINDOW_SIDE - self.cursor;
        (remaining, Some(remaining))
    }
}

/// Scans candidate mineshaft starts around one generated target chunk.
///
/// This is a deterministic scan, not a persistent world-level start map;
/// callers must deduplicate starts across overlapping target windows just as
/// the vanilla `StructureFeature` map does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MineshaftStartWindow {
    source_seed: MapGeneratorSourceSeed,
    target: MapGeneratorSourceWindow,
    predicate: MineshaftStartPredicate,
}

impl MineshaftStartWindow {
    pub fn new(world_seed: i64, target_x: i32, target_z: i32) -> Self {
        Self {
            source_seed: MapGeneratorSourceSeed::new(world_seed),
            target: MapGeneratorSourceWindow::new(target_x, target_z),
            predicate: MineshaftStartPredicate::default(),
        }
    }
}

impl Iterator for MineshaftStartWindow {
    type Item = MineshaftStartCandidate;

    fn next(&mut self) -> Option<Self::Item> {
        for (source_x, source_z) in self.target.by_ref() {
            let source_seed = self.source_seed.for_source_chunk(source_x, source_z);
            let mut random = JavaRandom::new(source_seed);
            let _structure_feature_skip = random.next_int();
            if self
                .predicate
                .is_feature_chunk(&mut random, source_x, source_z)
            {
                return Some(MineshaftStartCandidate {
                    source_x,
                    source_z,
                    source_seed,
                    random,
                });
            }
        }
        None
    }
}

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
