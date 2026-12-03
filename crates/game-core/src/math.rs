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
