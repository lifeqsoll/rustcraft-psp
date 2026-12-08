//! 1.5.2 structure source-chunk decisions and detached mineshaft start topology.
//!
//! The mineshaft room/corridor/crossing/stairs graph is available for
//! differential host tests. Runtime piece placement and population remain
//! separate work.

use alloc::vec::Vec;

use crate::java_compat::JavaRandom;
use crate::worldgen::population::MapGeneratorSourceSeed;

/// Default chance configured by the 1.5.2 mineshaft map generator.
pub const MINESHAFT_CHANCE: f64 = 0.01;
pub const STRUCTURE_SOURCE_RANGE: i32 = 8;
const STRUCTURE_SOURCE_WINDOW_SIDE: usize = (STRUCTURE_SOURCE_RANGE as usize * 2) + 1;

/// Piece types used by the original 1.5.2 mineshaft start graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MineshaftPieceKind {
    Room,
    Corridor,
    Crossing,
    Stairs,
}

/// Inclusive six-sided bounds used by legacy structure pieces.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MineshaftBoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl MineshaftBoundingBox {
    fn width(self) -> i32 {
        self.max_x.wrapping_sub(self.min_x).wrapping_add(1)
    }

    fn height(self) -> i32 {
        self.max_y.wrapping_sub(self.min_y).wrapping_add(1)
    }

    fn depth(self) -> i32 {
        self.max_z.wrapping_sub(self.min_z).wrapping_add(1)
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
            && self.min_z <= other.max_z
            && self.max_z >= other.min_z
    }

    fn expand_to_include(&mut self, other: Self) {
        self.min_x = self.min_x.min(other.min_x);
        self.min_y = self.min_y.min(other.min_y);
        self.min_z = self.min_z.min(other.min_z);
        self.max_x = self.max_x.max(other.max_x);
        self.max_y = self.max_y.max(other.max_y);
        self.max_z = self.max_z.max(other.max_z);
    }

    fn move_y(&mut self, offset: i32) {
        self.min_y = self.min_y.wrapping_add(offset);
        self.max_y = self.max_y.wrapping_add(offset);
    }
}

/// One piece in the deterministic mineshaft start graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MineshaftPiece {
    pub kind: MineshaftPieceKind,
    /// Original direction value: 0 south, 1 west, 2 north, 3 east, -1 unset.
    pub direction: i32,
    /// Recursion depth stored by the Java structure piece.
    pub depth: i32,
    pub bounds: MineshaftBoundingBox,
    /// Java 1.5.2 corridor constructor selects rails when its first 1-in-3 roll is zero.
    pub has_rails: bool,
    /// Spider-corridor constructor flag, rolled only when rails were not selected.
    pub has_spiders: bool,
    expansion_direction: i32,
}

impl MineshaftPiece {
    pub const fn expansion_direction(self) -> i32 {
        self.expansion_direction
    }
}

/// Mineshaft topology produced by the 1.5.2 `MineshaftStart` constructor.
///
/// This reproduces the room/corridor/crossing/stairs graph and the original
/// below-sea-level vertical adjustment. Block placement and runtime
/// population scheduling remain separate stages.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MineshaftStartTopology {
    pub pieces: Vec<MineshaftPiece>,
    pub bounds: MineshaftBoundingBox,
    /// Entrance bounds recorded by the original root room as child pieces are accepted.
    pub room_openings: Vec<MineshaftBoundingBox>,
}

impl MineshaftStartTopology {
    /// Builds a start from the candidate RNG after the structure predicate.
    pub fn generate(source_x: i32, source_z: i32, random: &mut JavaRandom) -> Self {
        let room_x = source_x.wrapping_shl(4).wrapping_add(2);
        let room_z = source_z.wrapping_shl(4).wrapping_add(2);
        let root = MineshaftPiece {
            kind: MineshaftPieceKind::Room,
            direction: -1,
            depth: 0,
            bounds: MineshaftBoundingBox {
                min_x: room_x,
                min_y: 50,
                min_z: room_z,
                max_x: room_x.wrapping_add(7).wrapping_add(next_int(random, 6)),
                max_y: 54_i32.wrapping_add(next_int(random, 6)),
                max_z: room_z.wrapping_add(7).wrapping_add(next_int(random, 6)),
            },
            has_rails: false,
            has_spiders: false,
            expansion_direction: -1,
        };
        let mut pieces = Vec::new();
        pieces.push(root);
        let mut room_openings = Vec::new();
        expand_mineshaft_piece(0, &mut pieces, random, Some(&mut room_openings));

        let mut bounds = pieces[0].bounds;
        for piece in pieces.iter().skip(1) {
            bounds.expand_to_include(piece.bounds);
        }

        // StructureStart.moveBelowSeaLevel(world, random, 10), translated to
        // ordinary-coordinate operations while preserving Java integer wrap.
        let sea_target = 63 - 10;
        let mut y = bounds.height().wrapping_add(1);
        if y < sea_target {
            y = y.wrapping_add(next_int(random, sea_target.wrapping_sub(y)));
        }
        let y_offset = y.wrapping_sub(bounds.max_y);
        bounds.move_y(y_offset);
        for piece in &mut pieces {
            piece.bounds.move_y(y_offset);
        }

        Self {
            pieces,
            bounds,
            room_openings,
        }
    }
}

fn next_int(random: &mut JavaRandom, bound: i32) -> i32 {
    random
        .next_int_bound(bound)
        .expect("vanilla mineshaft random bounds are positive")
}

fn expand_mineshaft_piece(
    index: usize,
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
    room_openings: Option<&mut Vec<MineshaftBoundingBox>>,
) {
    let piece = pieces[index];
    match piece.kind {
        MineshaftPieceKind::Room => expand_room(
            piece,
            pieces,
            random,
            room_openings.expect("only the root room records room openings"),
        ),
        MineshaftPieceKind::Corridor => expand_corridor(piece, pieces, random),
        MineshaftPieceKind::Crossing => expand_crossing(piece, pieces, random),
        MineshaftPieceKind::Stairs => expand_stairs(piece, pieces, random),
    }
}

#[derive(Clone, Copy)]
struct MineshaftSpawnPoint {
    x: i32,
    y: i32,
    z: i32,
    direction: i32,
}

impl MineshaftSpawnPoint {
    const fn new(x: i32, y: i32, z: i32, direction: i32) -> Self {
        Self { x, y, z, direction }
    }
}

fn spawn_mineshaft_piece(
    parent: MineshaftPiece,
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
    spawn: MineshaftSpawnPoint,
) -> Option<MineshaftBoundingBox> {
    spawn_mineshaft_piece_at_depth(pieces, random, spawn, parent.depth)
}

fn spawn_mineshaft_piece_at_depth(
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
    spawn: MineshaftSpawnPoint,
    java_depth_argument: i32,
) -> Option<MineshaftBoundingBox> {
    let MineshaftSpawnPoint { x, y, z, direction } = spawn;
    // The Java expansion callback keeps passing the original room as the
    // `parent` argument to every descendant. MapGenStructure's 80-block
    // source bound is therefore measured from the start room, not from the
    // piece currently expanding.
    let start_bounds = pieces[0].bounds;
    if java_depth_argument > 8
        || x.wrapping_sub(start_bounds.min_x).wrapping_abs() > 80
        || z.wrapping_sub(start_bounds.min_z).wrapping_abs() > 80
    {
        return None;
    }

    let kind_roll = next_int(random, 100);
    let depth = java_depth_argument.wrapping_add(1);
    let bounds = if kind_roll >= 80 {
        crossing_bounds(pieces, random, x, y, z, direction)
            .map(|bounds| (MineshaftPieceKind::Crossing, bounds))
    } else if kind_roll >= 70 {
        stairs_bounds(pieces, x, y, z, direction).map(|bounds| (MineshaftPieceKind::Stairs, bounds))
    } else {
        corridor_bounds(pieces, random, x, y, z, direction)
            .map(|bounds| (MineshaftPieceKind::Corridor, bounds))
    };
    let (kind, bounds) = bounds?;

    let (has_rails, has_spiders) = if kind == MineshaftPieceKind::Corridor {
        // The original corridor constructor rolls the rail flag and, unless
        // rails were selected, the spider-corridor flag. Preserve these values
        // for later piece placement while consuming the exact Java draws.
        let rails = next_int(random, 3) == 0;
        let spiders = !rails && next_int(random, 23) == 0;
        (rails, spiders)
    } else {
        (false, false)
    };

    let child_index = pieces.len();
    pieces.push(MineshaftPiece {
        kind,
        direction: if kind == MineshaftPieceKind::Crossing {
            -1
        } else {
            direction
        },
        depth,
        bounds,
        has_rails,
        has_spiders,
        expansion_direction: direction,
    });
    expand_mineshaft_piece(child_index, pieces, random, None);
    Some(bounds)
}

fn is_clear(pieces: &[MineshaftPiece], bounds: MineshaftBoundingBox) -> bool {
    pieces.iter().all(|piece| !piece.bounds.intersects(bounds))
}

fn corridor_bounds(
    pieces: &[MineshaftPiece],
    random: &mut JavaRandom,
    x: i32,
    y: i32,
    z: i32,
    direction: i32,
) -> Option<MineshaftBoundingBox> {
    let mut segments = next_int(random, 3).wrapping_add(2);
    loop {
        let length = segments.wrapping_mul(5);
        let mut bounds = MineshaftBoundingBox {
            min_x: x,
            min_y: y,
            min_z: z,
            max_x: x,
            max_y: y.wrapping_add(2),
            max_z: z,
        };
        match direction {
            0 => {
                bounds.max_x = x.wrapping_add(2);
                bounds.max_z = z.wrapping_add(length).wrapping_sub(1);
            }
            1 => {
                bounds.min_x = x.wrapping_sub(length).wrapping_add(1);
                bounds.max_z = z.wrapping_add(2);
            }
            2 => {
                bounds.max_x = x.wrapping_add(2);
                bounds.min_z = z.wrapping_sub(length).wrapping_add(1);
            }
            3 => {
                bounds.max_x = x.wrapping_add(length).wrapping_sub(1);
                bounds.max_z = z.wrapping_add(2);
            }
            _ => return None,
        }
        if is_clear(pieces, bounds) {
            return Some(bounds);
        }
        segments = segments.wrapping_sub(1);
        if segments <= 0 {
            return None;
        }
    }
}

fn crossing_bounds(
    pieces: &[MineshaftPiece],
    random: &mut JavaRandom,
    x: i32,
    y: i32,
    z: i32,
    direction: i32,
) -> Option<MineshaftBoundingBox> {
    let mut bounds = MineshaftBoundingBox {
        min_x: x,
        min_y: y,
        min_z: z,
        max_x: x,
        max_y: y.wrapping_add(2),
        max_z: z,
    };
    if next_int(random, 4) == 0 {
        bounds.max_y = bounds.max_y.wrapping_add(4);
    }
    match direction {
        0 => {
            bounds.min_x = x.wrapping_sub(1);
            bounds.max_x = x.wrapping_add(3);
            bounds.max_z = z.wrapping_add(4);
        }
        1 => {
            bounds.min_x = x.wrapping_sub(4);
            bounds.min_z = z.wrapping_sub(1);
            bounds.max_z = z.wrapping_add(3);
        }
        2 => {
            bounds.min_x = x.wrapping_sub(1);
            bounds.max_x = x.wrapping_add(3);
            bounds.min_z = z.wrapping_sub(4);
        }
        3 => {
            bounds.max_x = x.wrapping_add(4);
            bounds.min_z = z.wrapping_sub(1);
            bounds.max_z = z.wrapping_add(3);
        }
        _ => return None,
    }
    is_clear(pieces, bounds).then_some(bounds)
}

fn stairs_bounds(
    pieces: &[MineshaftPiece],
    x: i32,
    y: i32,
    z: i32,
    direction: i32,
) -> Option<MineshaftBoundingBox> {
    let mut bounds = MineshaftBoundingBox {
        min_x: x,
        min_y: y.wrapping_sub(5),
        min_z: z,
        max_x: x,
        max_y: y.wrapping_add(2),
        max_z: z,
    };
    match direction {
        0 => {
            bounds.max_x = x.wrapping_add(2);
            bounds.max_z = z.wrapping_add(8);
        }
        1 => {
            bounds.min_x = x.wrapping_sub(8);
            bounds.max_z = z.wrapping_add(2);
        }
        2 => {
            bounds.max_x = x.wrapping_add(2);
            bounds.min_z = z.wrapping_sub(8);
        }
        3 => {
            bounds.max_x = x.wrapping_add(8);
            bounds.max_z = z.wrapping_add(2);
        }
        _ => return None,
    }
    is_clear(pieces, bounds).then_some(bounds)
}

fn expand_room(
    parent: MineshaftPiece,
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
    room_openings: &mut Vec<MineshaftBoundingBox>,
) {
    let bounds = parent.bounds;
    let height_bound = bounds.height().wrapping_sub(4).max(1);
    for direction in [2, 0] {
        let mut offset = 0;
        while offset < bounds.width() {
            offset = offset.wrapping_add(next_int(random, bounds.width()));
            if offset.wrapping_add(3) > bounds.width() {
                break;
            }
            let y = bounds
                .min_y
                .wrapping_add(next_int(random, height_bound))
                .wrapping_add(1);
            let z = if direction == 2 {
                bounds.min_z.wrapping_sub(1)
            } else {
                bounds.max_z.wrapping_add(1)
            };
            if let Some(child_bounds) = spawn_mineshaft_piece(
                parent,
                pieces,
                random,
                MineshaftSpawnPoint::new(bounds.min_x.wrapping_add(offset), y, z, direction),
            ) {
                room_openings.push(room_opening_bounds(bounds, child_bounds, direction));
            }
            offset = offset.wrapping_add(4);
        }
    }
    for direction in [1, 3] {
        let mut offset = 0;
        while offset < bounds.depth() {
            offset = offset.wrapping_add(next_int(random, bounds.depth()));
            if offset.wrapping_add(3) > bounds.depth() {
                break;
            }
            let y = bounds
                .min_y
                .wrapping_add(next_int(random, height_bound))
                .wrapping_add(1);
            let x = if direction == 1 {
                bounds.min_x.wrapping_sub(1)
            } else {
                bounds.max_x.wrapping_add(1)
            };
            if let Some(child_bounds) = spawn_mineshaft_piece(
                parent,
                pieces,
                random,
                MineshaftSpawnPoint::new(x, y, bounds.min_z.wrapping_add(offset), direction),
            ) {
                room_openings.push(room_opening_bounds(bounds, child_bounds, direction));
            }
            offset = offset.wrapping_add(4);
        }
    }
}

fn room_opening_bounds(
    room: MineshaftBoundingBox,
    child: MineshaftBoundingBox,
    direction: i32,
) -> MineshaftBoundingBox {
    match direction {
        0 => MineshaftBoundingBox {
            min_x: child.min_x,
            min_y: child.min_y,
            min_z: room.max_z.wrapping_sub(1),
            max_x: child.max_x,
            max_y: child.max_y,
            max_z: room.max_z,
        },
        1 => MineshaftBoundingBox {
            min_x: room.min_x,
            min_y: child.min_y,
            min_z: child.min_z,
            max_x: room.min_x.wrapping_add(1),
            max_y: child.max_y,
            max_z: child.max_z,
        },
        2 => MineshaftBoundingBox {
            min_x: child.min_x,
            min_y: child.min_y,
            min_z: room.min_z,
            max_x: child.max_x,
            max_y: child.max_y,
            max_z: room.min_z.wrapping_add(1),
        },
        3 => MineshaftBoundingBox {
            min_x: room.max_x.wrapping_sub(1),
            min_y: child.min_y,
            min_z: child.min_z,
            max_x: room.max_x,
            max_y: child.max_y,
            max_z: child.max_z,
        },
        _ => unreachable!("mineshaft room entrance direction is one of four facings"),
    }
}

fn expand_corridor(
    parent: MineshaftPiece,
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
) {
    let bounds = parent.bounds;
    let direction = parent.direction;
    let branch_roll = next_int(random, 4);
    let (x, y, z, branch_direction) = match direction {
        0 if branch_roll <= 1 => (
            bounds.min_x,
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.max_z.wrapping_add(1),
            0,
        ),
        0 if branch_roll == 2 => (
            bounds.min_x.wrapping_sub(1),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.max_z.wrapping_sub(3),
            1,
        ),
        0 => (
            bounds.max_x.wrapping_add(1),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.max_z.wrapping_sub(3),
            3,
        ),
        1 if branch_roll <= 1 => (
            bounds.min_x.wrapping_sub(1),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z,
            1,
        ),
        1 if branch_roll == 2 => (
            bounds.min_x,
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z.wrapping_sub(1),
            2,
        ),
        1 => (
            bounds.min_x,
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.max_z.wrapping_add(1),
            0,
        ),
        2 if branch_roll <= 1 => (
            bounds.min_x,
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z.wrapping_sub(1),
            2,
        ),
        2 if branch_roll == 2 => (
            bounds.min_x.wrapping_sub(1),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z,
            1,
        ),
        2 => (
            bounds.max_x.wrapping_add(1),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z,
            3,
        ),
        3 if branch_roll <= 1 => (
            bounds.max_x.wrapping_add(1),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z,
            3,
        ),
        3 if branch_roll == 2 => (
            bounds.max_x.wrapping_sub(3),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.min_z.wrapping_sub(1),
            2,
        ),
        3 => (
            bounds.max_x.wrapping_sub(3),
            bounds
                .min_y
                .wrapping_sub(1)
                .wrapping_add(next_int(random, 3)),
            bounds.max_z.wrapping_add(1),
            0,
        ),
        _ => return,
    };
    let _ = spawn_mineshaft_piece(
        parent,
        pieces,
        random,
        MineshaftSpawnPoint::new(x, y, z, branch_direction),
    );

    if parent.depth >= 8 {
        return;
    }
    if direction == 0 || direction == 2 {
        let mut z = bounds.min_z.wrapping_add(3);
        while z.wrapping_add(3) <= bounds.max_z {
            match next_int(random, 5) {
                0 => {
                    let _ = spawn_mineshaft_piece_at_depth(
                        pieces,
                        random,
                        MineshaftSpawnPoint::new(bounds.min_x.wrapping_sub(1), bounds.min_y, z, 1),
                        parent.depth.wrapping_add(1),
                    );
                }
                1 => {
                    let _ = spawn_mineshaft_piece_at_depth(
                        pieces,
                        random,
                        MineshaftSpawnPoint::new(bounds.max_x.wrapping_add(1), bounds.min_y, z, 3),
                        parent.depth.wrapping_add(1),
                    );
                }
                _ => {}
            }
            z = z.wrapping_add(5);
        }
    } else {
        let mut x = bounds.min_x.wrapping_add(3);
        while x.wrapping_add(3) <= bounds.max_x {
            let side_roll = next_int(random, 5);
            match side_roll {
                0 => {
                    let _ = spawn_mineshaft_piece_at_depth(
                        pieces,
                        random,
                        MineshaftSpawnPoint::new(x, bounds.min_y, bounds.min_z.wrapping_sub(1), 2),
                        parent.depth.wrapping_add(1),
                    );
                }
                1 => {
                    let _ = spawn_mineshaft_piece_at_depth(
                        pieces,
                        random,
                        MineshaftSpawnPoint::new(x, bounds.min_y, bounds.max_z.wrapping_add(1), 0),
                        parent.depth.wrapping_add(1),
                    );
                }
                _ => {}
            }
            x = x.wrapping_add(5);
        }
    }
}

fn expand_crossing(
    parent: MineshaftPiece,
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
) {
    let bounds = parent.bounds;
    let branch_points: [(i32, i32, i32, i32); 3] = match parent.expansion_direction {
        0 => [
            (bounds.min_x + 1, bounds.min_y, bounds.max_z + 1, 0),
            (bounds.min_x - 1, bounds.min_y, bounds.min_z + 1, 1),
            (bounds.max_x + 1, bounds.min_y, bounds.min_z + 1, 3),
        ],
        1 => [
            (bounds.min_x + 1, bounds.min_y, bounds.min_z - 1, 2),
            (bounds.min_x + 1, bounds.min_y, bounds.max_z + 1, 0),
            (bounds.min_x - 1, bounds.min_y, bounds.min_z + 1, 1),
        ],
        3 => [
            (bounds.min_x + 1, bounds.min_y, bounds.min_z - 1, 2),
            (bounds.min_x + 1, bounds.min_y, bounds.max_z + 1, 0),
            (bounds.max_x + 1, bounds.min_y, bounds.min_z + 1, 3),
        ],
        2 => [
            (bounds.min_x + 1, bounds.min_y, bounds.min_z - 1, 2),
            (bounds.min_x - 1, bounds.min_y, bounds.min_z + 1, 1),
            (bounds.max_x + 1, bounds.min_y, bounds.min_z + 1, 3),
        ],
        _ => return,
    };
    for (x, y, z, direction) in branch_points {
        let _ = spawn_mineshaft_piece(
            parent,
            pieces,
            random,
            MineshaftSpawnPoint::new(x, y, z, direction),
        );
    }

    if bounds.height() > 3 {
        let upper_y = bounds.min_y.wrapping_add(4);
        let upper_branches = [
            (bounds.min_x + 1, upper_y, bounds.min_z - 1, 2),
            (bounds.min_x - 1, upper_y, bounds.min_z + 1, 1),
            (bounds.max_x + 1, upper_y, bounds.min_z + 1, 3),
            (bounds.min_x + 1, upper_y, bounds.max_z + 1, 0),
        ];
        for (x, y, z, direction) in upper_branches {
            if random.next_boolean() {
                let _ = spawn_mineshaft_piece(
                    parent,
                    pieces,
                    random,
                    MineshaftSpawnPoint::new(x, y, z, direction),
                );
            }
        }
    }
}

fn expand_stairs(
    parent: MineshaftPiece,
    pieces: &mut Vec<MineshaftPiece>,
    random: &mut JavaRandom,
) {
    let bounds = parent.bounds;
    let (x, z, direction) = match parent.direction {
        0 => (bounds.min_x, bounds.max_z.wrapping_add(1), 0),
        1 => (bounds.min_x.wrapping_sub(1), bounds.min_z, 1),
        2 => (bounds.min_x, bounds.min_z.wrapping_sub(1), 2),
        3 => (bounds.max_x.wrapping_add(1), bounds.min_z, 3),
        _ => return,
    };
    let _ = spawn_mineshaft_piece(
        parent,
        pieces,
        random,
        MineshaftSpawnPoint::new(x, bounds.min_y, z, direction),
    );
}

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
