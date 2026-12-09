//! Exact 1.5.2 VillageStructure source-chunk candidate selection.

use alloc::vec::Vec;

use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::ChunkPos;
use crate::worldgen::population::MapGeneratorSourceSeed;

const VILLAGE_GRID_DISTANCE: i32 = 32;
const VILLAGE_MIN_DISTANCE: i32 = 8;
const VILLAGE_CANDIDATE_BOUND: i32 = VILLAGE_GRID_DISTANCE - VILLAGE_MIN_DISTANCE;
const VILLAGE_REGION_SALT: i32 = 10_387_312;
const VILLAGE_PIECE_ATTEMPTS: usize = 5;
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

/// One entry in the 1.5.2 village component-weight list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillagePieceWeight {
    /// Obfuscated class identifier in the verified 1.5.2 server.
    pub piece: VillagePieceClass,
    /// Relative selection weight used by the component planner.
    pub weight: i32,
    /// Number of instances placed so far; starts at zero.
    pub placed_count: i32,
    /// Maximum count rolled for this village size.
    pub max_count: i32,
}

/// The first class mapped from one Java Village weight ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillagePieceTicket {
    /// Index in the current component-weight list.
    pub weight_index: usize,
    /// Selected component class.
    pub piece: VillagePieceClass,
    /// Sum of every entry's weight, including entries already at their limit.
    pub total_weight: i32,
    /// The `nextInt(total_weight)` value used to choose this entry.
    pub ticket: i32,
    /// Whether `VillagePieceWeight` permits this class to spawn again.
    pub available: bool,
}

/// RNG and component-weight state at the start of 1.5.2 Village root expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct VillageStartBootstrap {
    /// Java `MapGenBase` source seed for this source chunk.
    pub source_seed: i64,
    /// Unconditional source-start skip draw consumed before construction.
    pub source_skip: i32,
    /// Size-dependent ordered weights created by the Java start constructor.
    pub piece_weights: Vec<VillagePieceWeight>,
    /// Root orientation drawn by the original `VillageStart` superclass.
    pub root_direction: i32,
    /// Exact Java RNG state after the root orientation draw, ready to continue.
    pub random: JavaRandom,
}

/// Result of one original Java Village component chooser call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillagePieceChoice {
    /// A registered component factory returned a piece.
    Weighted {
        weight_index: usize,
        piece: VillagePieceClass,
        total_weight: i32,
        ticket: i32,
    },
    /// All five weighted attempts failed and the `ahf` fallback factory worked.
    FallbackAhf,
}

/// Component classes registered by the original 1.5.2 VillagePieces table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillagePieceClass {
    Ahi,
    Ahk,
    Ahc,
    Ahj,
    Ahh,
    Ahd,
    Ahe,
    Ahl,
    Aho,
}

impl VillagePieceClass {
    /// Returns the original class identifier for fixture comparisons.
    pub const fn java_class_id(self) -> &'static str {
        match self {
            Self::Ahi => "ahi",
            Self::Ahk => "ahk",
            Self::Ahc => "ahc",
            Self::Ahj => "ahj",
            Self::Ahh => "ahh",
            Self::Ahd => "ahd",
            Self::Ahe => "ahe",
            Self::Ahl => "ahl",
            Self::Aho => "aho",
        }
    }
}

/// Creates the 1.5.2 village component weights and consumes their size rolls.
///
/// The class order and inclusive count ranges follow `ahb.a(Random, size)`.
/// Entries whose rolled maximum is zero are removed after all nine RNG draws,
/// matching Java's list construction and filtering order.
pub fn village_piece_weights(
    random: &mut JavaRandom,
    size: i32,
) -> Result<Vec<VillagePieceWeight>, JavaRandomError> {
    let definitions = [
        (
            VillagePieceClass::Ahi,
            4,
            size.wrapping_add(2),
            size.wrapping_mul(2).wrapping_add(4),
        ),
        (VillagePieceClass::Ahk, 20, size, size.wrapping_add(1)),
        (VillagePieceClass::Ahc, 20, size, size.wrapping_add(2)),
        (
            VillagePieceClass::Ahj,
            3,
            size.wrapping_add(2),
            size.wrapping_mul(3).wrapping_add(5),
        ),
        (VillagePieceClass::Ahh, 15, size, size.wrapping_add(2)),
        (
            VillagePieceClass::Ahd,
            3,
            size.wrapping_add(1),
            size.wrapping_add(4),
        ),
        (
            VillagePieceClass::Ahe,
            3,
            size.wrapping_add(2),
            size.wrapping_mul(2).wrapping_add(4),
        ),
        (VillagePieceClass::Ahl, 15, 0, size.wrapping_add(1)),
        (
            VillagePieceClass::Aho,
            8,
            size,
            size.wrapping_mul(2).wrapping_add(3),
        ),
    ];

    let mut weights = Vec::with_capacity(definitions.len());
    for (piece, weight, minimum, maximum) in definitions {
        let max_count = random_inclusive(random, minimum, maximum)?;
        if max_count != 0 {
            weights.push(VillagePieceWeight {
                piece,
                weight,
                placed_count: 0,
                max_count,
            });
        }
    }
    Ok(weights)
}

/// Reproduces the RNG prefix through the original Village root direction draw.
///
/// Call this only after the source chunk has passed Village candidate and biome
/// eligibility. Java's source structure generator consumes an unconditional
/// `nextInt()` before constructing the start. The constructor then builds the
/// size-dependent piece-weight list and the root's `nextInt(4)` direction.
pub fn village_start_bootstrap(
    world_seed: i64,
    source_x: i32,
    source_z: i32,
    size: i32,
) -> Result<VillageStartBootstrap, JavaRandomError> {
    let source_seed = MapGeneratorSourceSeed::new(world_seed).for_source_chunk(source_x, source_z);
    let mut random = JavaRandom::new(source_seed);
    let source_skip = random.next_int();
    let piece_weights = village_piece_weights(&mut random, size)?;
    let root_direction = random.next_int_bound(4)?;

    Ok(VillageStartBootstrap {
        source_seed,
        source_skip,
        piece_weights,
        root_direction,
        random,
    })
}

/// Draws and maps one 1.5.2 Village component ticket from the current list.
///
/// Java computes the total from all entries when at least one positive-limit
/// entry remains under its limit. It does not remove exhausted entries from
/// that sum; an exhausted entry may therefore receive the ticket and be
/// rejected by its per-entry availability check. A zero maximum is unlimited
/// for that per-entry check, but does not by itself make the list selectable.
/// The caller owns retries, component construction, and the five-attempt
/// fallback behavior.
pub fn draw_village_piece_ticket(
    weights: &[VillagePieceWeight],
    random: &mut JavaRandom,
) -> Result<Option<VillagePieceTicket>, JavaRandomError> {
    let Some(total_weight) = active_village_total_weight(weights) else {
        return Ok(None);
    };

    let drawn_ticket = random.next_int_bound(total_weight)?;
    let mut remaining = drawn_ticket;
    for (weight_index, weight) in weights.iter().enumerate() {
        remaining = remaining.wrapping_sub(weight.weight);
        if remaining < 0 {
            return Ok(Some(VillagePieceTicket {
                weight_index,
                piece: weight.piece,
                total_weight,
                ticket: drawn_ticket,
                available: weight.max_count == 0 || weight.placed_count < weight.max_count,
            }));
        }
    }
    Ok(None)
}

/// Runs the original 1.5.2 Village chooser control flow with caller-supplied
/// component factories.
///
/// A factory returning `false` matches a Java class factory returning `null`;
/// the same negative ticket then continues through later weight rows. An
/// unavailable row or the previous row ends that attempt. The caller supplies
/// the actual piece construction and fallback bounding-box checks separately.
pub fn choose_village_piece<Construct, Fallback>(
    weights: &mut Vec<VillagePieceWeight>,
    previous: Option<VillagePieceClass>,
    random: &mut JavaRandom,
    mut construct: Construct,
    mut fallback: Fallback,
) -> Result<Option<VillagePieceChoice>, JavaRandomError>
where
    Construct: FnMut(VillagePieceClass, &mut JavaRandom) -> Result<bool, JavaRandomError>,
    Fallback: FnMut(&mut JavaRandom) -> Result<bool, JavaRandomError>,
{
    let Some(total_weight) = active_village_total_weight(weights) else {
        return Ok(None);
    };

    for _ in 0..VILLAGE_PIECE_ATTEMPTS {
        let drawn_ticket = random.next_int_bound(total_weight)?;
        let mut remaining = drawn_ticket;
        let mut weight_index = 0;
        while weight_index < weights.len() {
            let weight = weights[weight_index];
            remaining = remaining.wrapping_sub(weight.weight);
            if remaining < 0 {
                if !village_weight_available(weight)
                    || (weights.len() > 1 && previous == Some(weight.piece))
                {
                    break;
                }

                if construct(weight.piece, random)? {
                    let selected = VillagePieceChoice::Weighted {
                        weight_index,
                        piece: weight.piece,
                        total_weight,
                        ticket: drawn_ticket,
                    };
                    weights[weight_index].placed_count =
                        weights[weight_index].placed_count.wrapping_add(1);
                    if !village_weight_available(weights[weight_index]) {
                        weights.remove(weight_index);
                    }
                    return Ok(Some(selected));
                }
            }
            weight_index += 1;
        }
    }

    if fallback(random)? {
        Ok(Some(VillagePieceChoice::FallbackAhf))
    } else {
        Ok(None)
    }
}

fn active_village_total_weight(weights: &[VillagePieceWeight]) -> Option<i32> {
    let mut has_available_limited_entry = false;
    let mut total_weight = 0_i32;
    for weight in weights {
        if weight.max_count > 0 && weight.placed_count < weight.max_count {
            has_available_limited_entry = true;
        }
        total_weight = total_weight.wrapping_add(weight.weight);
    }
    (has_available_limited_entry && total_weight > 0).then_some(total_weight)
}

fn village_weight_available(weight: VillagePieceWeight) -> bool {
    weight.max_count == 0 || weight.placed_count < weight.max_count
}

fn random_inclusive(
    random: &mut JavaRandom,
    minimum: i32,
    maximum: i32,
) -> Result<i32, JavaRandomError> {
    if minimum >= maximum {
        return Ok(minimum);
    }
    let bound = maximum.wrapping_sub(minimum).wrapping_add(1);
    Ok(minimum.wrapping_add(random.next_int_bound(bound)?))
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
