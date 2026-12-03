//! Floating-point geometry helpers. They do not define vanilla block-ray rules.

/// Three-dimensional double-precision vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DVec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl DVec3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    const fn component(self, axis: usize) -> f64 {
        match axis {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        }
    }

    const fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

/// Invalid axis-aligned bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AabbError {
    NonFinite,
    InvertedBounds,
}

/// Validated axis-aligned bounding box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    min: DVec3,
    max: DVec3,
}

impl Aabb {
    /// Degenerate scratch value for fixed-capacity shape buffers; it has no volume.
    pub const EMPTY: Self = Self {
        min: DVec3::new(0.0, 0.0, 0.0),
        max: DVec3::new(0.0, 0.0, 0.0),
    };

    pub fn new(min: DVec3, max: DVec3) -> Result<Self, AabbError> {
        if !min.is_finite() || !max.is_finite() {
            return Err(AabbError::NonFinite);
        }
        if min.x > max.x || min.y > max.y || min.z > max.z {
            return Err(AabbError::InvertedBounds);
        }
        Ok(Self { min, max })
    }

    pub const fn min(self) -> DVec3 {
        self.min
    }

    pub const fn max(self) -> DVec3 {
        self.max
    }

    /// Returns the smallest box containing both inputs.
    pub fn union(self, other: Self) -> Result<Self, AabbError> {
        Self::new(
            DVec3::new(
                self.min.x.min(other.min.x),
                self.min.y.min(other.min.y),
                self.min.z.min(other.min.z),
            ),
            DVec3::new(
                self.max.x.max(other.max.x),
                self.max.y.max(other.max.y),
                self.max.z.max(other.max.z),
            ),
        )
    }

    pub const fn is_empty(self) -> bool {
        self.min.x >= self.max.x || self.min.y >= self.max.y || self.min.z >= self.max.z
    }

    /// Returns the smallest box containing this box at its start and after displacement.
    pub fn swept(self, displacement: DVec3) -> Result<Self, AabbError> {
        if !displacement.is_finite() {
            return Err(AabbError::NonFinite);
        }
        Self::new(
            DVec3::new(
                self.min.x.min(self.min.x + displacement.x),
                self.min.y.min(self.min.y + displacement.y),
                self.min.z.min(self.min.z + displacement.z),
            ),
            DVec3::new(
                self.max.x.max(self.max.x + displacement.x),
                self.max.y.max(self.max.y + displacement.y),
                self.max.z.max(self.max.z + displacement.z),
            ),
        )
    }

    fn translated(self, displacement: DVec3) -> Result<Self, AabbError> {
        Self::new(
            DVec3::new(
                self.min.x + displacement.x,
                self.min.y + displacement.y,
                self.min.z + displacement.z,
            ),
            DVec3::new(
                self.max.x + displacement.x,
                self.max.y + displacement.y,
                self.max.z + displacement.z,
            ),
        )
    }
}

/// Result of resolving one requested AABB movement against nearby collision boxes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AabbMotion {
    pub bounds: Aabb,
    pub displacement: DVec3,
    pub collided_x: bool,
    pub collided_y: bool,
    pub collided_z: bool,
    /// True only when downward movement was clipped by a collision box.
    pub on_ground: bool,
}

/// Clips an AABB movement against caller-supplied collision boxes in Y, X, Z order.
///
/// The input boxes must cover every obstacle touched by the swept player bounds;
/// this routine deliberately does not query a world or allocate. Callers should
/// provide a bounded broadphase set of unit/block shapes for the current step.
pub fn clip_aabb_movement(
    bounds: Aabb,
    obstacles: &[Aabb],
    requested: DVec3,
) -> Result<AabbMotion, AabbError> {
    if !requested.is_finite() {
        return Err(AabbError::NonFinite);
    }

    let mut moved = bounds;
    let mut dy = requested.y;
    for obstacle in obstacles {
        if obstacle.is_empty() {
            continue;
        }
        if overlaps(moved.min.x, moved.max.x, obstacle.min.x, obstacle.max.x)
            && overlaps(moved.min.z, moved.max.z, obstacle.min.z, obstacle.max.z)
        {
            dy = clip_axis(moved.min.y, moved.max.y, obstacle.min.y, obstacle.max.y, dy);
        }
    }
    moved = moved.translated(DVec3::new(0.0, dy, 0.0))?;

    let mut dx = requested.x;
    for obstacle in obstacles {
        if obstacle.is_empty() {
            continue;
        }
        if overlaps(moved.min.y, moved.max.y, obstacle.min.y, obstacle.max.y)
            && overlaps(moved.min.z, moved.max.z, obstacle.min.z, obstacle.max.z)
        {
            dx = clip_axis(moved.min.x, moved.max.x, obstacle.min.x, obstacle.max.x, dx);
        }
    }
    moved = moved.translated(DVec3::new(dx, 0.0, 0.0))?;

    let mut dz = requested.z;
    for obstacle in obstacles {
        if obstacle.is_empty() {
            continue;
        }
        if overlaps(moved.min.x, moved.max.x, obstacle.min.x, obstacle.max.x)
            && overlaps(moved.min.y, moved.max.y, obstacle.min.y, obstacle.max.y)
        {
            dz = clip_axis(moved.min.z, moved.max.z, obstacle.min.z, obstacle.max.z, dz);
        }
    }
    moved = moved.translated(DVec3::new(0.0, 0.0, dz))?;

    Ok(AabbMotion {
        bounds: moved,
        displacement: DVec3::new(dx, dy, dz),
        collided_x: dx != requested.x,
        collided_y: dy != requested.y,
        collided_z: dz != requested.z,
        on_ground: requested.y < 0.0 && dy != requested.y,
    })
}

fn overlaps(min: f64, max: f64, other_min: f64, other_max: f64) -> bool {
    max > other_min && min < other_max
}

fn clip_axis(min: f64, max: f64, obstacle_min: f64, obstacle_max: f64, amount: f64) -> f64 {
    if amount > 0.0 && max <= obstacle_min {
        amount.min(obstacle_min - max)
    } else if amount < 0.0 && min >= obstacle_max {
        amount.max(obstacle_max - min)
    } else {
        amount
    }
}

/// Ray/AABB operation errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RayError {
    NonFinite,
    ZeroDirection,
    InvalidRange,
}

/// Face first entered by a ray, named using Minecraft's six block faces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RayFace {
    West,
    East,
    Down,
    Up,
    North,
    South,
}

/// A ray parameterized as `origin + direction * t`; direction is not normalized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    origin: DVec3,
    direction: DVec3,
}

/// Point and parameter for a successful ray intersection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub t: f64,
    pub position: DVec3,
    pub face: Option<RayFace>,
}

impl Ray {
    pub fn new(origin: DVec3, direction: DVec3) -> Result<Self, RayError> {
        if !origin.is_finite() || !direction.is_finite() {
            return Err(RayError::NonFinite);
        }
        if direction.x == 0.0 && direction.y == 0.0 && direction.z == 0.0 {
            return Err(RayError::ZeroDirection);
        }
        Ok(Self { origin, direction })
    }

    pub const fn origin(self) -> DVec3 {
        self.origin
    }

    pub const fn direction(self) -> DVec3 {
        self.direction
    }

    /// Returns the segment endpoint for a ray parameter, rejecting invalid ranges.
    pub fn segment_end(self, max_t: f64) -> Result<DVec3, RayError> {
        if !max_t.is_finite() || max_t < 0.0 {
            return Err(RayError::InvalidRange);
        }
        let end = DVec3::new(
            self.origin.x + self.direction.x * max_t,
            self.origin.y + self.direction.y * max_t,
            self.origin.z + self.direction.z * max_t,
        );
        if !end.is_finite() {
            return Err(RayError::NonFinite);
        }
        Ok(end)
    }

    /// Intersects a box at `0 <= t <= max_t` using deterministic X/Y/Z ties.
    /// Since direction is not normalized, `t` is a ray parameter, not a world distance.
    pub fn intersect_aabb(self, bounds: Aabb, max_t: f64) -> Result<Option<RayHit>, RayError> {
        if !max_t.is_finite() || max_t < 0.0 {
            return Err(RayError::InvalidRange);
        }

        let mut entry = f64::NEG_INFINITY;
        let mut exit = f64::INFINITY;
        let mut entry_face = None;
        for axis in 0..3 {
            let origin = self.origin.component(axis);
            let direction = self.direction.component(axis);
            let min = bounds.min.component(axis);
            let max = bounds.max.component(axis);
            if direction == 0.0 {
                if origin < min || origin > max {
                    return Ok(None);
                }
                continue;
            }

            let (near_t, far_t, face) = if direction > 0.0 {
                (
                    (min - origin) / direction,
                    (max - origin) / direction,
                    negative_face(axis),
                )
            } else {
                (
                    (max - origin) / direction,
                    (min - origin) / direction,
                    positive_face(axis),
                )
            };
            if !near_t.is_finite() || !far_t.is_finite() {
                return Err(RayError::NonFinite);
            }
            if near_t > entry {
                entry = near_t;
                entry_face = Some(face);
            }
            if far_t < exit {
                exit = far_t;
            }
            if entry > exit {
                return Ok(None);
            }
        }

        if exit < 0.0 || entry > max_t {
            return Ok(None);
        }
        let (t, face) = if entry < 0.0 {
            (0.0, None)
        } else {
            (entry, entry_face)
        };
        let position = DVec3::new(
            self.origin.x + self.direction.x * t,
            self.origin.y + self.direction.y * t,
            self.origin.z + self.direction.z * t,
        );
        if !position.is_finite() {
            return Err(RayError::NonFinite);
        }
        Ok(Some(RayHit { t, position, face }))
    }
}

const fn negative_face(axis: usize) -> RayFace {
    match axis {
        0 => RayFace::West,
        1 => RayFace::Down,
        _ => RayFace::North,
    }
}

const fn positive_face(axis: usize) -> RayFace {
    match axis {
        0 => RayFace::East,
        1 => RayFace::Up,
        _ => RayFace::South,
    }
}
