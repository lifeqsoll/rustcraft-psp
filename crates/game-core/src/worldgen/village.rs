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
    /// Size stored by the Java Village start and used by expansion depth gates.
    pub size: i32,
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

/// Result of applying a Java 1.5.2 `StructureStart` vertical adjustment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillageStartAlignment {
    pub y_shift: i32,
    pub random_bound: Option<i32>,
    pub random_value: Option<i32>,
}

/// Vertically aligns a complete Village start using the 1.5.2 StructureStart rule.
///
/// `bounds` must already enclose every accepted piece. The supplied iterator
/// must yield every piece box in that start. The caller owns the world-specific
/// biome and placement queries; this operation applies the shared Y shift and
/// consumes its optional Java random draw.
pub fn align_village_start_bounds<'a, Pieces>(
    bounds: &mut VillageBounds,
    pieces: Pieces,
    random: &mut JavaRandom,
    vertical_offset: i32,
) -> Result<VillageStartAlignment, JavaRandomError>
where
    Pieces: IntoIterator<Item = &'a mut VillageBounds>,
{
    let mut aligned_height = bounds.max_y.wrapping_sub(bounds.min_y).wrapping_add(2);
    let target_height = 63_i32.wrapping_sub(vertical_offset);
    let (random_bound, random_value) = if aligned_height < target_height {
        let bound = target_height.wrapping_sub(aligned_height);
        let value = random.next_int_bound(bound)?;
        aligned_height = aligned_height.wrapping_add(value);
        (Some(bound), Some(value))
    } else {
        (None, None)
    };
    let y_shift = aligned_height.wrapping_sub(bounds.max_y);

    bounds.min_y = bounds.min_y.wrapping_add(y_shift);
    bounds.max_y = bounds.max_y.wrapping_add(y_shift);
    for piece in pieces {
        piece.min_y = piece.min_y.wrapping_add(y_shift);
        piece.max_y = piece.max_y.wrapping_add(y_shift);
    }

    Ok(VillageStartAlignment {
        y_shift,
        random_bound,
        random_value,
    })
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

/// One weighted component accepted while expanding a Village road.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VillageExpandedPiece {
    pub class: VillageExpandedPieceClass,
    pub direction: i32,
    pub depth: i32,
    pub bounds: VillageBounds,
}

/// Weighted Village component or the `ahf` default-house fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillageExpandedPieceClass {
    Weighted(VillagePieceClass),
    FallbackAhf,
}

impl VillageExpandedPieceClass {
    /// Returns the original 1.5.2 class identifier for fixture comparisons.
    pub const fn java_class_id(self) -> &'static str {
        match self {
            Self::Weighted(class) => class.java_class_id(),
            Self::FallbackAhf => "ahf",
        }
    }
}

/// Observable result of processing one queued `ahn` road.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VillageRoadExpansion {
    pub selected_queue_index: usize,
    pub selected_road: VillageStartPiece,
    pub children: Vec<VillageExpandedPiece>,
    pub roads_added: Vec<VillageStartPiece>,
}

/// A root, road, or selected component in Java's Village start insertion order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillageStartPlanPiece {
    /// Root or road added to the structure start.
    Start(VillageStartPiece),
    /// Building or fallback component added while expanding a road.
    Expanded(VillageExpandedPiece),
}

/// Complete detached Village start graph after Java height alignment.
#[derive(Clone, Debug, PartialEq)]
pub struct VillageStartPlan {
    /// Every piece in original structure-start insertion order.
    pub pieces: Vec<VillageStartPlanPiece>,
    /// Aligned aggregate bounds enclosing every accepted piece.
    pub bounds: VillageBounds,
    /// Shared StructureStart vertical alignment result.
    pub alignment: VillageStartAlignment,
    /// Java random stream after all start construction and alignment draws.
    pub final_random: JavaRandom,
}

/// An unsupported or invalid state while composing the detached Village start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillageStartPlanError {
    /// Java-compatible RNG rejected a bound during start construction.
    Random(JavaRandomError),
    /// A road expansion selected a factory that this scoped implementation cannot build.
    Expansion(VillageRoadExpansionError),
    /// Root geometry was missing from an otherwise successful geometry build.
    MissingRoot,
    /// The pending-component queue cannot be represented by Java's i32 list size.
    InvalidPendingQueueSize,
}

impl From<JavaRandomError> for VillageStartPlanError {
    fn from(error: JavaRandomError) -> Self {
        Self::Random(error)
    }
}

impl From<VillageRoadExpansionError> for VillageStartPlanError {
    fn from(error: VillageRoadExpansionError) -> Self {
        Self::Expansion(error)
    }
}

/// Builds the detached 1.5.2 Village start graph, then applies StructureStart alignment.
///
/// Biome results are supplied in the exact order requested by the root roads and
/// branch roads. The function publishes a result only after every road expansion
/// succeeds; unsupported component factories return an error without exposing a
/// partial plan. It does not place blocks, mutate a world, or run population.
pub fn generate_village_start_plan<BiomeAllowed>(
    world_seed: i64,
    source_chunk: ChunkPos,
    size: i32,
    mut biome_allowed: BiomeAllowed,
) -> Result<VillageStartPlan, VillageStartPlanError>
where
    BiomeAllowed: FnMut(i32, i32, i32) -> bool,
{
    let mut bootstrap = village_start_bootstrap(world_seed, source_chunk.x, source_chunk.z, size)?;
    let geometry = village_start_geometry(source_chunk, &mut bootstrap, &mut biome_allowed)?;
    let root_bounds = geometry
        .pieces
        .iter()
        .find(|piece| piece.kind == VillageStartPieceKind::Root)
        .map(|piece| piece.bounds)
        .ok_or(VillageStartPlanError::MissingRoot)?;

    let mut pieces: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .map(VillageStartPlanPiece::Start)
        .collect();
    let mut road_queue: Vec<_> = geometry
        .pieces
        .iter()
        .copied()
        .filter(|piece| piece.kind == VillageStartPieceKind::Road)
        .collect();
    let mut occupied_bounds: Vec<_> = geometry.pieces.iter().map(|piece| piece.bounds).collect();
    let mut previous_piece = None;

    while let Some(expansion) = expand_village_road_once(
        &mut road_queue,
        &mut occupied_bounds,
        root_bounds,
        &mut bootstrap,
        &mut previous_piece,
        &mut biome_allowed,
    )? {
        pieces.extend(
            expansion
                .children
                .into_iter()
                .map(VillageStartPlanPiece::Expanded),
        );
        pieces.extend(
            expansion
                .roads_added
                .into_iter()
                .map(VillageStartPlanPiece::Start),
        );
    }

    // `aha.<init>` drains the second `ahm.i` list only after the road list
    // (`ahm.j`) is empty. The concrete building pieces in this scoped graph
    // inherit StructureComponent's no-op expansion method, but Java still
    // consumes one nextInt(list.len()) while removing each pending entry.
    let pending_component_count = pieces
        .iter()
        .filter(|piece| matches!(piece, VillageStartPlanPiece::Expanded(_)))
        .count();
    let pending_component_count = i32::try_from(pending_component_count)
        .map_err(|_| VillageStartPlanError::InvalidPendingQueueSize)?;
    for pending_size in (1..=pending_component_count).rev() {
        bootstrap.random.next_int_bound(pending_size)?;
    }

    let mut aligned_bounds = pieces
        .first()
        .copied()
        .map(plan_piece_bounds)
        .ok_or(VillageStartPlanError::MissingRoot)?;
    for piece in pieces.iter().skip(1).copied() {
        let piece_bounds = plan_piece_bounds(piece);
        aligned_bounds.min_x = aligned_bounds.min_x.min(piece_bounds.min_x);
        aligned_bounds.min_y = aligned_bounds.min_y.min(piece_bounds.min_y);
        aligned_bounds.min_z = aligned_bounds.min_z.min(piece_bounds.min_z);
        aligned_bounds.max_x = aligned_bounds.max_x.max(piece_bounds.max_x);
        aligned_bounds.max_y = aligned_bounds.max_y.max(piece_bounds.max_y);
        aligned_bounds.max_z = aligned_bounds.max_z.max(piece_bounds.max_z);
    }
    let alignment = align_village_start_bounds(
        &mut aligned_bounds,
        pieces.iter_mut().map(plan_piece_bounds_mut),
        &mut bootstrap.random,
        10,
    )?;

    Ok(VillageStartPlan {
        pieces,
        bounds: aligned_bounds,
        alignment,
        final_random: bootstrap.random,
    })
}

fn plan_piece_bounds(piece: VillageStartPlanPiece) -> VillageBounds {
    match piece {
        VillageStartPlanPiece::Start(start) => start.bounds,
        VillageStartPlanPiece::Expanded(expanded) => expanded.bounds,
    }
}

fn plan_piece_bounds_mut(piece: &mut VillageStartPlanPiece) -> &mut VillageBounds {
    match piece {
        VillageStartPlanPiece::Start(start) => &mut start.bounds,
        VillageStartPlanPiece::Expanded(expanded) => &mut expanded.bounds,
    }
}

/// A Java Village component factory not yet represented by this scoped slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VillageRoadExpansionError {
    Random(JavaRandomError),
    UnsupportedFactory(VillagePieceClass),
    InvalidQueueSize,
    InvalidQueueEntry,
}

impl From<JavaRandomError> for VillageRoadExpansionError {
    fn from(error: JavaRandomError) -> Self {
        Self::Random(error)
    }
}

#[derive(Clone, Copy)]
struct VillageRoadSite {
    x: i32,
    y: i32,
    z: i32,
    direction: i32,
    depth: i32,
}

struct VillagePieceFactoryContext<'a> {
    occupied_bounds: &'a [VillageBounds],
    staged_bounds: &'a [VillageBounds],
    random: &'a mut JavaRandom,
}

struct VillageRoadBranchContext<'a> {
    root_bounds: VillageBounds,
    road_queue: &'a mut Vec<VillageStartPiece>,
    occupied_bounds: &'a [VillageBounds],
    staged_bounds: &'a mut Vec<VillageBounds>,
    roads_added: &'a mut Vec<VillageStartPiece>,
    random: &'a mut JavaRandom,
    structure_size: i32,
    biome_allowed: &'a mut dyn FnMut(i32, i32, i32) -> bool,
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
        size,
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

/// Expands the next queued Village road using the original one-step chooser.
///
/// The queue contains road pieces only; `occupied_bounds` contains every
/// already accepted start, road, and component box. This scoped implementation
/// has concrete factories for `ahc`, `ahj`, `ahe`, `ahl`, `ahi`, and the `ahf`
/// fallback; encountering any other selected weighted class returns an
/// explicit error and leaves all supplied state unchanged. The callback
/// supplies the original biome-source result for a road continuation.
pub fn expand_village_road_once<BiomeAllowed>(
    road_queue: &mut Vec<VillageStartPiece>,
    occupied_bounds: &mut Vec<VillageBounds>,
    root_bounds: VillageBounds,
    bootstrap: &mut VillageStartBootstrap,
    previous_piece: &mut Option<VillagePieceClass>,
    mut biome_allowed: BiomeAllowed,
) -> Result<Option<VillageRoadExpansion>, VillageRoadExpansionError>
where
    BiomeAllowed: FnMut(i32, i32, i32) -> bool,
{
    if road_queue.is_empty() {
        return Ok(None);
    }

    // Java mutates its start, component list, and random stream together. Stage
    // this one step so an unsupported factory cannot leave a half-expanded graph.
    let mut staged_queue = road_queue.clone();
    let mut staged_bounds = Vec::with_capacity(8);
    let mut staged_bootstrap = bootstrap.clone();
    let mut staged_previous = *previous_piece;
    let expansion = expand_village_road_staged(
        &mut staged_queue,
        occupied_bounds,
        &mut staged_bounds,
        root_bounds,
        &mut staged_bootstrap,
        &mut staged_previous,
        &mut biome_allowed,
    )?;

    *road_queue = staged_queue;
    occupied_bounds.extend(staged_bounds);
    *bootstrap = staged_bootstrap;
    *previous_piece = staged_previous;
    Ok(Some(expansion))
}

fn expand_village_road_staged<BiomeAllowed>(
    road_queue: &mut Vec<VillageStartPiece>,
    occupied_bounds: &[VillageBounds],
    staged_bounds: &mut Vec<VillageBounds>,
    root_bounds: VillageBounds,
    bootstrap: &mut VillageStartBootstrap,
    previous_piece: &mut Option<VillagePieceClass>,
    biome_allowed: &mut BiomeAllowed,
) -> Result<VillageRoadExpansion, VillageRoadExpansionError>
where
    BiomeAllowed: FnMut(i32, i32, i32) -> bool,
{
    let queue_len =
        i32::try_from(road_queue.len()).map_err(|_| VillageRoadExpansionError::InvalidQueueSize)?;
    let selected_queue_index = usize::try_from(bootstrap.random.next_int_bound(queue_len)?)
        .map_err(|_| VillageRoadExpansionError::InvalidQueueSize)?;
    let selected_road = road_queue.remove(selected_queue_index);
    if selected_road.kind != VillageStartPieceKind::Road {
        return Err(VillageRoadExpansionError::InvalidQueueEntry);
    }
    let mut children = Vec::new();
    let mut roads_added = Vec::new();
    let road_length = match selected_road.direction {
        0 | 2 => selected_road
            .bounds
            .max_z
            .wrapping_sub(selected_road.bounds.min_z)
            .wrapping_add(1),
        1 | 3 => selected_road
            .bounds
            .max_x
            .wrapping_sub(selected_road.bounds.min_x)
            .wrapping_add(1),
        _ => return Err(VillageRoadExpansionError::InvalidQueueEntry),
    };
    let mut any_child = false;

    for side in 0..2 {
        let mut offset = bootstrap.random.next_int_bound(5)?;
        while offset < road_length.wrapping_sub(8) {
            let site = village_road_side_anchor(selected_road, side, offset);
            let child = {
                let mut factory_context = VillagePieceFactoryContext {
                    occupied_bounds,
                    staged_bounds,
                    random: &mut bootstrap.random,
                };
                choose_village_road_component(
                    site,
                    &mut factory_context,
                    &mut bootstrap.piece_weights,
                    previous_piece,
                )?
            };
            if let Some(child) = child {
                offset = offset.wrapping_add(village_bounds_horizontal_span(child.bounds));
                staged_bounds.push(child.bounds);
                children.push(child);
                any_child = true;
            }
            offset = offset
                .wrapping_add(2)
                .wrapping_add(bootstrap.random.next_int_bound(5)?);
        }
    }

    if any_child {
        let mut branch_context = VillageRoadBranchContext {
            root_bounds,
            road_queue,
            occupied_bounds,
            staged_bounds,
            roads_added: &mut roads_added,
            random: &mut bootstrap.random,
            structure_size: bootstrap.size,
            biome_allowed,
        };
        if branch_context.random.next_int_bound(3)? > 0 {
            append_village_road_branch(selected_road, false, &mut branch_context)?;
        }
        if branch_context.random.next_int_bound(3)? > 0 {
            append_village_road_branch(selected_road, true, &mut branch_context)?;
        }
    }

    Ok(VillageRoadExpansion {
        selected_queue_index,
        selected_road,
        children,
        roads_added,
    })
}

fn village_road_side_anchor(road: VillageStartPiece, side: usize, offset: i32) -> VillageRoadSite {
    let bounds = road.bounds;
    match (road.direction, side) {
        (0 | 2, 0) => VillageRoadSite {
            x: bounds.min_x.wrapping_sub(1),
            y: bounds.min_y,
            z: bounds.min_z.wrapping_add(offset),
            direction: 1,
            depth: road.depth.wrapping_add(1),
        },
        (0 | 2, 1) => VillageRoadSite {
            x: bounds.max_x.wrapping_add(1),
            y: bounds.min_y,
            z: bounds.min_z.wrapping_add(offset),
            direction: 3,
            depth: road.depth.wrapping_add(1),
        },
        (1 | 3, 0) => VillageRoadSite {
            x: bounds.min_x.wrapping_add(offset),
            y: bounds.min_y,
            z: bounds.min_z.wrapping_sub(1),
            direction: 2,
            depth: road.depth.wrapping_add(1),
        },
        (1 | 3, 1) => VillageRoadSite {
            x: bounds.min_x.wrapping_add(offset),
            y: bounds.min_y,
            z: bounds.max_z.wrapping_add(1),
            direction: 0,
            depth: road.depth.wrapping_add(1),
        },
        _ => unreachable!("a Village road side uses one of two sides and four facings"),
    }
}

fn choose_village_road_component(
    site: VillageRoadSite,
    context: &mut VillagePieceFactoryContext<'_>,
    weights: &mut Vec<VillagePieceWeight>,
    previous_piece: &mut Option<VillagePieceClass>,
) -> Result<Option<VillageExpandedPiece>, VillageRoadExpansionError> {
    let Some(total_weight) = active_village_total_weight(weights) else {
        return Ok(None);
    };

    for _ in 0..VILLAGE_PIECE_ATTEMPTS {
        let drawn_ticket = context.random.next_int_bound(total_weight)?;
        let mut remaining = drawn_ticket;
        let mut weight_index = 0;
        while weight_index < weights.len() {
            let weight = weights[weight_index];
            remaining = remaining.wrapping_sub(weight.weight);
            if remaining < 0 {
                if !village_weight_available(weight)
                    || (weights.len() > 1 && *previous_piece == Some(weight.piece))
                {
                    break;
                }

                let Some(piece) = construct_village_road_piece(weight.piece, site, context)? else {
                    weight_index += 1;
                    continue;
                };

                weights[weight_index].placed_count =
                    weights[weight_index].placed_count.wrapping_add(1);
                if !village_weight_available(weights[weight_index]) {
                    weights.remove(weight_index);
                }
                *previous_piece = Some(weight.piece);
                return Ok(Some(piece));
            }
            weight_index += 1;
        }
    }

    let fallback_bounds = village_oriented_bounds(site.x, site.y, site.z, 3, 4, 2, site.direction);
    if context
        .occupied_bounds
        .iter()
        .chain(context.staged_bounds)
        .any(|existing| existing.intersects(fallback_bounds))
    {
        return Ok(None);
    }
    Ok(Some(VillageExpandedPiece {
        class: VillageExpandedPieceClass::FallbackAhf,
        direction: site.direction,
        depth: site.depth,
        bounds: fallback_bounds,
    }))
}

fn construct_village_road_piece(
    class: VillagePieceClass,
    site: VillageRoadSite,
    context: &mut VillagePieceFactoryContext<'_>,
) -> Result<Option<VillageExpandedPiece>, VillageRoadExpansionError> {
    let (width, height, length) = match class {
        VillagePieceClass::Ahd => (13, 4, 9),
        VillagePieceClass::Ahh => (9, 7, 11),
        VillagePieceClass::Ahi => (5, 6, 5),
        VillagePieceClass::Ahl => (10, 6, 7),
        VillagePieceClass::Ahe => (7, 4, 9),
        VillagePieceClass::Ahj => (4, 6, 5),
        VillagePieceClass::Ahc => (9, 9, 6),
        _ => return Err(VillageRoadExpansionError::UnsupportedFactory(class)),
    };
    if class == VillagePieceClass::Ahd && site.y <= 10 {
        return Ok(None);
    }
    let bounds = village_oriented_bounds(
        site.x,
        site.y,
        site.z,
        width,
        height,
        length,
        site.direction,
    );
    if context
        .occupied_bounds
        .iter()
        .chain(context.staged_bounds)
        .any(|existing| existing.intersects(bounds))
    {
        return Ok(None);
    }

    match class {
        VillagePieceClass::Ahi => {
            context.random.next_boolean();
        }
        VillagePieceClass::Ahd => {
            for _ in 0..4 {
                context.random.next_int_bound(5)?;
            }
        }
        VillagePieceClass::Ahe => {
            context.random.next_int_bound(5)?;
            context.random.next_int_bound(5)?;
        }
        VillagePieceClass::Ahj => {
            context.random.next_boolean();
            context.random.next_int_bound(3)?;
        }
        VillagePieceClass::Ahl | VillagePieceClass::Ahc | VillagePieceClass::Ahh => {}
        _ => unreachable!("only supported Village factories reach constructor RNG"),
    }

    Ok(Some(VillageExpandedPiece {
        class: VillageExpandedPieceClass::Weighted(class),
        direction: site.direction,
        depth: site.depth,
        bounds,
    }))
}

fn append_village_road_branch(
    parent: VillageStartPiece,
    second_branch: bool,
    context: &mut VillageRoadBranchContext<'_>,
) -> Result<(), VillageRoadExpansionError> {
    if parent.depth > context.structure_size.wrapping_add(3) {
        return Ok(());
    }
    let parent_bounds = parent.bounds;
    let (x, z, direction) = match (parent.direction, second_branch) {
        (2, false) => (parent_bounds.min_x.wrapping_sub(1), parent_bounds.min_z, 1),
        (0, false) => (
            parent_bounds.min_x.wrapping_sub(1),
            parent_bounds.max_z.wrapping_sub(2),
            1,
        ),
        (3, false) => (
            parent_bounds.max_x.wrapping_sub(2),
            parent_bounds.min_z.wrapping_sub(1),
            2,
        ),
        (1, false) => (parent_bounds.min_x, parent_bounds.min_z.wrapping_sub(1), 2),
        (2, true) => (parent_bounds.max_x.wrapping_add(1), parent_bounds.min_z, 3),
        (0, true) => (
            parent_bounds.max_x.wrapping_add(1),
            parent_bounds.max_z.wrapping_sub(2),
            3,
        ),
        (3, true) => (
            parent_bounds.max_x.wrapping_sub(2),
            parent_bounds.max_z.wrapping_add(1),
            0,
        ),
        (1, true) => (parent_bounds.min_x, parent_bounds.max_z.wrapping_add(1), 0),
        _ => return Err(VillageRoadExpansionError::InvalidQueueEntry),
    };
    if x.wrapping_sub(context.root_bounds.min_x).wrapping_abs() > 112
        || z.wrapping_sub(context.root_bounds.min_z).wrapping_abs() > 112
    {
        return Ok(());
    }

    let mut length = context
        .random
        .next_int_bound(3)?
        .wrapping_add(3)
        .wrapping_mul(7);
    while length >= 7 {
        let bounds = village_oriented_bounds(x, parent_bounds.min_y, z, 3, 3, length, direction);
        if !context
            .occupied_bounds
            .iter()
            .chain(context.staged_bounds.iter())
            .any(|existing| existing.intersects(bounds))
        {
            if bounds.min_y <= 10 {
                return Ok(());
            }
            let center_x = bounds.min_x.wrapping_add(bounds.max_x) / 2;
            let center_z = bounds.min_z.wrapping_add(bounds.max_z) / 2;
            let width = bounds.max_x.wrapping_sub(bounds.min_x);
            let depth = bounds.max_z.wrapping_sub(bounds.min_z);
            let radius = width.max(depth) / 2 + 4;
            if !(context.biome_allowed)(center_x, center_z, radius) {
                return Ok(());
            }
            let road = VillageStartPiece {
                kind: VillageStartPieceKind::Road,
                direction,
                depth: parent.depth,
                bounds,
            };
            context.road_queue.push(road);
            context.staged_bounds.push(bounds);
            context.roads_added.push(road);
            return Ok(());
        }
        length = length.wrapping_sub(7);
    }
    Ok(())
}

fn village_bounds_horizontal_span(bounds: VillageBounds) -> i32 {
    let x_span = bounds.max_x.wrapping_sub(bounds.min_x).wrapping_add(1);
    let z_span = bounds.max_z.wrapping_sub(bounds.min_z).wrapping_add(1);
    x_span.max(z_span)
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
