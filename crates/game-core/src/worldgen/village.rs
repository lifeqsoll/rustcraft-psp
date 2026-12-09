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

/// Inclusive world-space bounds for one Village structure piece.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillageBounds {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl VillageBounds {
    const fn new(min_x: i32, min_y: i32, min_z: i32, max_x: i32, max_y: i32, max_z: i32) -> Self {
        Self {
            min_x,
            min_y,
            min_z,
            max_x,
            max_y,
            max_z,
        }
    }

    const fn intersects(self, other: Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
            && self.min_z <= other.max_z
            && self.max_z >= other.min_z
    }
}

/// The root or one of its four initial road pieces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillageStartPieceKind {
    Root,
    Road,
}

/// Geometry and orientation for the Village root or one initial road.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillageStartPiece {
    pub kind: VillageStartPieceKind,
    /// Original orientation: 0 south, 1 west, 2 north, 3 east.
    pub direction: i32,
    pub depth: i32,
    pub bounds: VillageBounds,
}

/// The root and up to four initial roads before the start is moved vertically.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VillageStartGeometry {
    pub pieces: Vec<VillageStartPiece>,
    pub bounds: VillageBounds,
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

/// Builds the 1.5.2 root and its four first road pieces before height alignment.
///
/// `biome_allowed` supplies the result of the original biome-source query for
/// each road's center and radius. This function covers only root/road geometry;
/// it does not recursively expand roads, select buildings, place blocks, or
/// perform `StructureStart`'s later vertical adjustment.
pub fn village_start_geometry<BiomeAllowed>(
    source_chunk: ChunkPos,
    bootstrap: &mut VillageStartBootstrap,
    mut biome_allowed: BiomeAllowed,
) -> Result<VillageStartGeometry, JavaRandomError>
where
    BiomeAllowed: FnMut(i32, i32, i32) -> bool,
{
    let root_x = source_chunk.x.wrapping_shl(4).wrapping_add(2);
    let root_z = source_chunk.z.wrapping_shl(4).wrapping_add(2);
    let root_bounds = VillageBounds::new(
        root_x,
        64,
        root_z,
        root_x.wrapping_add(5),
        78,
        root_z.wrapping_add(5),
    );
    let root = VillageStartPiece {
        kind: VillageStartPieceKind::Root,
        direction: bootstrap.root_direction,
        depth: 0,
        bounds: root_bounds,
    };
    let mut pieces = Vec::with_capacity(5);
    pieces.push(root);

    // `VillagePiece.a(root, list, random)` opens the four exits in this order.
    let road_anchors = [
        (
            root_bounds.min_x.wrapping_sub(1),
            root_bounds.max_y.wrapping_sub(4),
            root_bounds.min_z.wrapping_add(1),
            1,
        ),
        (
            root_bounds.max_x.wrapping_add(1),
            root_bounds.max_y.wrapping_sub(4),
            root_bounds.min_z.wrapping_add(1),
            3,
        ),
        (
            root_bounds.min_x.wrapping_add(1),
            root_bounds.max_y.wrapping_sub(4),
            root_bounds.min_z.wrapping_sub(1),
            2,
        ),
        (
            root_bounds.min_x.wrapping_add(1),
            root_bounds.max_y.wrapping_sub(4),
            root_bounds.max_z.wrapping_add(1),
            0,
        ),
    ];

    for (x, y, z, direction) in road_anchors {
        if x.wrapping_sub(root_bounds.min_x).wrapping_abs() > 112
            || z.wrapping_sub(root_bounds.min_z).wrapping_abs() > 112
        {
            continue;
        }

        let Some(bounds) = first_village_road_bounds(x, y, z, direction, &pieces, bootstrap)?
        else {
            continue;
        };
        if bounds.min_y <= 10 {
            continue;
        }

        let center_x = bounds.min_x.wrapping_add(bounds.max_x) / 2;
        let center_z = bounds.min_z.wrapping_add(bounds.max_z) / 2;
        let width = bounds.max_x.wrapping_sub(bounds.min_x);
        let depth = bounds.max_z.wrapping_sub(bounds.min_z);
        let biome_radius = width.max(depth) / 2 + 4;
        if biome_allowed(center_x, center_z, biome_radius) {
            pieces.push(VillageStartPiece {
                kind: VillageStartPieceKind::Road,
                direction,
                depth: 0,
                bounds,
            });
        }
    }

    let mut aggregate = root_bounds;
    for piece in pieces.iter().skip(1) {
        aggregate.min_x = aggregate.min_x.min(piece.bounds.min_x);
        aggregate.min_y = aggregate.min_y.min(piece.bounds.min_y);
        aggregate.min_z = aggregate.min_z.min(piece.bounds.min_z);
        aggregate.max_x = aggregate.max_x.max(piece.bounds.max_x);
        aggregate.max_y = aggregate.max_y.max(piece.bounds.max_y);
        aggregate.max_z = aggregate.max_z.max(piece.bounds.max_z);
    }

    Ok(VillageStartGeometry {
        pieces,
        bounds: aggregate,
    })
}

fn first_village_road_bounds(
    x: i32,
    y: i32,
    z: i32,
    direction: i32,
    existing: &[VillageStartPiece],
    bootstrap: &mut VillageStartBootstrap,
) -> Result<Option<VillageBounds>, JavaRandomError> {
    let mut length = bootstrap
        .random
        .next_int_bound(3)?
        .wrapping_add(3)
        .wrapping_mul(7);
    while length >= 7 {
        let bounds = village_oriented_bounds(x, y, z, 3, 3, length, direction);
        if !existing.iter().any(|piece| piece.bounds.intersects(bounds)) {
            return Ok(Some(bounds));
        }
        length = length.wrapping_sub(7);
    }
    Ok(None)
}

fn village_oriented_bounds(
    x: i32,
    y: i32,
    z: i32,
    width: i32,
    height: i32,
    length: i32,
    direction: i32,
) -> VillageBounds {
    match direction {
        0 => VillageBounds::new(
            x,
            y,
            z,
            x.wrapping_add(width).wrapping_sub(1),
            y.wrapping_add(height).wrapping_sub(1),
            z.wrapping_add(length).wrapping_sub(1),
        ),
        1 => VillageBounds::new(
            x.wrapping_sub(length).wrapping_add(1),
            y,
            z,
            x,
            y.wrapping_add(height).wrapping_sub(1),
            z.wrapping_add(width).wrapping_sub(1),
        ),
        2 => VillageBounds::new(
            x,
            y,
            z.wrapping_sub(length).wrapping_add(1),
            x.wrapping_add(width).wrapping_sub(1),
            y.wrapping_add(height).wrapping_sub(1),
            z,
        ),
        3 => VillageBounds::new(
            x,
            y,
            z,
            x.wrapping_add(length).wrapping_sub(1),
            y.wrapping_add(height).wrapping_sub(1),
            z.wrapping_add(width).wrapping_sub(1),
        ),
        _ => unreachable!("Village road direction is one of four cardinal facings"),
    }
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
