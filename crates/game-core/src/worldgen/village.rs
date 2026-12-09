//! Exact 1.5.2 VillageStructure source-chunk candidate selection.

use crate::java_compat::JavaRandom;
use crate::world::ChunkPos;

const VILLAGE_GRID_DISTANCE: i32 = 32;
const VILLAGE_MIN_DISTANCE: i32 = 8;
const VILLAGE_CANDIDATE_BOUND: i32 = VILLAGE_GRID_DISTANCE - VILLAGE_MIN_DISTANCE;
const VILLAGE_REGION_SALT: i32 = 10_387_312;
const WORLD_RANDOM_MULTIPLIER_X: i64 = 341_873_128_712;
const WORLD_RANDOM_MULTIPLIER_Z: i64 = 132_897_987_541;

/// The chosen 1.5.2 village source candidate for one source chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillageStartCandidate {
    /// Spacing region selected using Java's negative-coordinate adjustment.
    pub region: ChunkPos,
    /// The sole chunk selected from that 32×32 region.
    pub chunk: ChunkPos,
    /// Whether the selected chunk is in a plains or desert biome.
    pub biome_allowed: bool,
    /// Whether the supplied source chunk is the selected, biome-valid start.
    pub is_start_chunk: bool,
}

/// Reproduces `VillageStructure.canSpawnAt` for a known biome query result.
///
/// The caller supplies the result of the original radius-zero biome whitelist
/// query. The returned `chunk` is identical for all source chunks in the same
/// spacing region. StructureFeature's independent per-source `nextInt()` skip
/// is not part of this method; the source-map caller consumes it before
/// constructing a start.
pub fn village_start_candidate(
    world_seed: i64,
    source_x: i32,
    source_z: i32,
    biome_allowed: bool,
) -> VillageStartCandidate {
    let region = ChunkPos::new(village_region(source_x), village_region(source_z));
    let random_seed = i64::from(region.x)
        .wrapping_mul(WORLD_RANDOM_MULTIPLIER_X)
        .wrapping_add(i64::from(region.z).wrapping_mul(WORLD_RANDOM_MULTIPLIER_Z))
        .wrapping_add(world_seed)
        .wrapping_add(i64::from(VILLAGE_REGION_SALT));
    let mut random = JavaRandom::new(random_seed);
    let candidate_x = region.x.wrapping_mul(VILLAGE_GRID_DISTANCE).wrapping_add(
        random
            .next_int_bound(VILLAGE_CANDIDATE_BOUND)
            .expect("village spacing bound is positive"),
    );
    let candidate_z = region.z.wrapping_mul(VILLAGE_GRID_DISTANCE).wrapping_add(
        random
            .next_int_bound(VILLAGE_CANDIDATE_BOUND)
            .expect("village spacing bound is positive"),
    );
    let chunk = ChunkPos::new(candidate_x, candidate_z);
    let is_start_chunk = biome_allowed && source_x == candidate_x && source_z == candidate_z;

    VillageStartCandidate {
        region,
        chunk,
        biome_allowed,
        is_start_chunk,
    }
}

fn village_region(chunk: i32) -> i32 {
    let adjusted = if chunk < 0 {
        chunk.wrapping_sub(VILLAGE_GRID_DISTANCE - 1)
    } else {
        chunk
    };
    adjusted / VILLAGE_GRID_DISTANCE
}
