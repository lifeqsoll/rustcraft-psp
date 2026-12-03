//! Fixed-tick first-person movement and camera foundation for the playable slice.
//!
//! The step distance and free-motion default are diagnostic, not Minecraft 1.5.2
//! physics. An optional AABB clipping path handles supplied shapes only; gravity,
//! jump, sprint, sneak, horizontal acceleration, and full vanilla movement parity
//! remain unimplemented. The vertical-only path is checked against a private 1.5.2
//! falling fixture.

use crate::math::{Aabb, AabbMotion, DVec3, clip_aabb_movement};
use crate::world::BlockPos;

pub const ANGLE_UNITS_PER_DEGREE: i32 = 256;
pub const PLAYER_STEP_PER_TICK: f64 = 0.1;
pub const PLAYER_PITCH_LIMIT_UNITS: i32 = 89 * ANGLE_UNITS_PER_DEGREE;
pub const PLAYER_STICK_DEADZONE: u8 = 12;

const FULL_TURN_UNITS: i64 = 360 * 256;
const RADIANS_PER_ANGLE_UNIT: f64 = core::f64::consts::PI / (180.0 * ANGLE_UNITS_PER_DEGREE as f64);
const PLAYER_WIDTH: f64 = 0.6000000238418579;
const PLAYER_HEIGHT: f64 = 1.7999999523162842;
const PLAYER_EYE_HEIGHT: f64 = 1.6200000047683716;
const GRAVITY_PER_TICK: f64 = 0.08_f32 as f64;
const AIR_DRAG_PER_TICK: f64 = 0.98_f32 as f64;

/// Device-independent movement and look intent applied for one fixed tick.
///
/// Movement axes use signed values where `-127` is full reverse/left and `127`
/// is full forward/right. Look is quantized to 1/256 degree per input unit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayerInput {
    pub forward: i8,
    pub strafe: i8,
    /// Positive values turn left.
    pub yaw_delta: i16,
    /// Positive values look down.
    pub pitch_delta: i16,
}

impl PlayerInput {
    pub const fn new(forward: i8, strafe: i8, yaw_delta: i16, pitch_delta: i16) -> Self {
        Self {
            forward,
            strafe,
            yaw_delta,
            pitch_delta,
        }
    }
}

/// Converts an unsigned 0..255 stick sample centered at 128 into a signed axis.
///
/// The fixed dead zone is frontend ergonomics, not a Minecraft simulation rule.
pub fn normalize_analog_axis(raw: u8, invert: bool) -> i8 {
    let raw_delta = i16::from(raw) - 128;
    let full_scale = if raw_delta < 0 { 128 } else { 127 };
    let mut delta = raw_delta;
    if invert {
        delta = -delta;
    }
    let deadzone = i16::from(PLAYER_STICK_DEADZONE);
    if delta.abs() <= deadzone {
        return 0;
    }
    let magnitude = (delta.abs() - deadzone) * 127 / (full_scale - deadzone);
    (if delta < 0 { -magnitude } else { magnitude }).clamp(-127, 127) as i8
}

/// Invalid player controller input or state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerError {
    NonFinitePosition,
    PositionOverflow,
    TickIndexExhausted,
    RenderOriginOutOfRange,
}

/// Render-relative camera vectors and the block-aligned origin they use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerView {
    pub render_origin: BlockPos,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub up: [f32; 3],
}

/// Stable cross-target snapshot stored by the PSP diagnostic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerSnapshot {
    pub position: DVec3,
    pub yaw_units: i32,
    pub pitch_units: i32,
    pub tick_index: u64,
    pub render_origin: BlockPos,
}

impl PlayerSnapshot {
    pub const ENCODED_LEN: usize = 60;

    /// Encodes a versioned little-endian camera/movement snapshot.
    pub fn encode(self) -> [u8; Self::ENCODED_LEN] {
        let mut bytes = [0; Self::ENCODED_LEN];
        bytes[..8].copy_from_slice(b"B03PLY1\0");
        bytes[8..16].copy_from_slice(&self.position.x.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.position.y.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.position.z.to_le_bytes());
        bytes[32..36].copy_from_slice(&self.yaw_units.to_le_bytes());
        bytes[36..40].copy_from_slice(&self.pitch_units.to_le_bytes());
        bytes[40..48].copy_from_slice(&self.tick_index.to_le_bytes());
        bytes[48..52].copy_from_slice(&self.render_origin.x.to_le_bytes());
        bytes[52..56].copy_from_slice(&self.render_origin.y.to_le_bytes());
        bytes[56..60].copy_from_slice(&self.render_origin.z.to_le_bytes());
        bytes
    }
}

/// Authoritative f64 position and fixed-angle camera state for the vertical slice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerController {
    position: DVec3,
    vertical_velocity: f64,
    on_ground: bool,
    yaw_units: i32,
    pitch_units: i32,
    tick_index: u64,
}

impl PlayerController {
    pub fn new(position: DVec3) -> Result<Self, PlayerError> {
        Self::new_with_vertical_state(position, 0.0, false)
    }

    /// Creates a controller with exact initial vertical velocity and grounded state.
    pub fn new_with_vertical_state(
        position: DVec3,
        vertical_velocity: f64,
        on_ground: bool,
    ) -> Result<Self, PlayerError> {
        if !finite_vec(position) {
            return Err(PlayerError::NonFinitePosition);
        }
        if !vertical_velocity.is_finite() {
            return Err(PlayerError::PositionOverflow);
        }
        Ok(Self {
            position,
            vertical_velocity,
            on_ground,
            yaw_units: 0,
            pitch_units: 0,
            tick_index: 0,
        })
    }

    /// Applies one fixed diagnostic step without a world collision query.
    pub fn tick(&mut self, input: PlayerInput) -> Result<(), PlayerError> {
        self.tick_with_collisions(input, &[]).map(|_| ())
    }

    /// Applies one horizontal fixed step, clipping its player bounds against nearby shapes.
    ///
    /// This bounded collision hook is a foundation for world integration. It does not yet
    /// apply gravity, jump, sprint, sneak, fluids, or historical 1.5.2 acceleration.
    pub fn tick_with_collisions(
        &mut self,
        input: PlayerInput,
        collision_shapes: &[Aabb],
    ) -> Result<AabbMotion, PlayerError> {
        let next_tick = self
            .tick_index
            .checked_add(1)
            .ok_or(PlayerError::TickIndexExhausted)?;
        let yaw_units = (i64::from(self.yaw_units) + i64::from(input.yaw_delta))
            .rem_euclid(FULL_TURN_UNITS) as i32;
        let pitch_units = (self.pitch_units + i32::from(input.pitch_delta))
            .clamp(-PLAYER_PITCH_LIMIT_UNITS, PLAYER_PITCH_LIMIT_UNITS);

        let requested = horizontal_displacement(input, yaw_units);
        let collision =
            clip_aabb_movement(player_bounds(self.position)?, collision_shapes, requested)
                .map_err(|_| PlayerError::PositionOverflow)?;
        let position = DVec3::new(
            self.position.x + collision.displacement.x,
            self.position.y + collision.displacement.y,
            self.position.z + collision.displacement.z,
        );
        if !finite_vec(position) {
            return Err(PlayerError::PositionOverflow);
        }

        self.position = position;
        self.yaw_units = yaw_units;
        self.pitch_units = pitch_units;
        self.tick_index = next_tick;
        Ok(collision)
    }

    /// Applies diagnostic horizontal movement and the verified 1.5.2 vertical fall step.
    ///
    /// The vertical sequence moves by the prior velocity, clips against supplied shapes,
    /// resets velocity after a vertical collision, then applies gravity and drag. Horizontal
    /// velocity, jumping, sprinting, sneaking, fluids, and block-specific movement are not
    /// modeled by this method.
    pub fn tick_with_vertical_physics(
        &mut self,
        input: PlayerInput,
        collision_shapes: &[Aabb],
    ) -> Result<AabbMotion, PlayerError> {
        let next_tick = self
            .tick_index
            .checked_add(1)
            .ok_or(PlayerError::TickIndexExhausted)?;
        let yaw_units = (i64::from(self.yaw_units) + i64::from(input.yaw_delta))
            .rem_euclid(FULL_TURN_UNITS) as i32;
        let pitch_units = (self.pitch_units + i32::from(input.pitch_delta))
            .clamp(-PLAYER_PITCH_LIMIT_UNITS, PLAYER_PITCH_LIMIT_UNITS);
        let mut requested = horizontal_displacement(input, yaw_units);
        requested.y = self.vertical_velocity;
        let collision =
            clip_aabb_movement(player_bounds(self.position)?, collision_shapes, requested)
                .map_err(|_| PlayerError::PositionOverflow)?;
        let position = DVec3::new(
            self.position.x + collision.displacement.x,
            self.position.y + collision.displacement.y,
            self.position.z + collision.displacement.z,
        );
        if !finite_vec(position) {
            return Err(PlayerError::PositionOverflow);
        }

        let velocity_after_collision = if collision.collided_y {
            0.0
        } else {
            self.vertical_velocity
        };
        self.vertical_velocity = (velocity_after_collision - GRAVITY_PER_TICK) * AIR_DRAG_PER_TICK;
        self.on_ground = collision.on_ground;
        self.position = position;
        self.yaw_units = yaw_units;
        self.pitch_units = pitch_units;
        self.tick_index = next_tick;
        Ok(collision)
    }

    pub const fn position(&self) -> DVec3 {
        self.position
    }

    /// The current modeled velocity; only its vertical component is simulated so far.
    pub const fn velocity(&self) -> DVec3 {
        DVec3::new(0.0, self.vertical_velocity, 0.0)
    }

    pub const fn on_ground(&self) -> bool {
        self.on_ground
    }

    pub const fn yaw_units(&self) -> i32 {
        self.yaw_units
    }

    pub const fn pitch_units(&self) -> i32 {
        self.pitch_units
    }

    pub const fn tick_index(&self) -> u64 {
        self.tick_index
    }

    /// Returns the swept player bounds for the next diagnostic horizontal step.
    ///
    /// A world broadphase can use this to collect every collision shape that might
    /// constrain `tick_with_collisions` without scanning unrelated chunks.
    pub fn swept_collision_bounds(&self, input: PlayerInput) -> Result<Aabb, PlayerError> {
        let yaw_units = (i64::from(self.yaw_units) + i64::from(input.yaw_delta))
            .rem_euclid(FULL_TURN_UNITS) as i32;
        player_bounds(self.position)?
            .swept(horizontal_displacement(input, yaw_units))
            .map_err(|_| PlayerError::PositionOverflow)
    }

    /// Returns the next swept bounds including the current vertical velocity.
    pub fn swept_vertical_collision_bounds(&self, input: PlayerInput) -> Result<Aabb, PlayerError> {
        let yaw_units = (i64::from(self.yaw_units) + i64::from(input.yaw_delta))
            .rem_euclid(FULL_TURN_UNITS) as i32;
        let mut displacement = horizontal_displacement(input, yaw_units);
        displacement.y = self.vertical_velocity;
        player_bounds(self.position)?
            .swept(displacement)
            .map_err(|_| PlayerError::PositionOverflow)
    }

    /// Produces a camera whose nearby coordinates remain small at large positions.
    pub fn view(&self) -> Result<PlayerView, PlayerError> {
        let render_origin = render_origin(self.position)?;
        let local = [
            self.position.x - f64::from(render_origin.x),
            self.position.y - f64::from(render_origin.y),
            self.position.z - f64::from(render_origin.z),
        ];
        let yaw = f64::from(self.yaw_units) * RADIANS_PER_ANGLE_UNIT;
        let pitch = f64::from(self.pitch_units) * RADIANS_PER_ANGLE_UNIT;
        let sin_yaw = libm::sin(yaw);
        let cos_yaw = libm::cos(yaw);
        let sin_pitch = libm::sin(pitch);
        let cos_pitch = libm::cos(pitch);
        let forward = [-sin_yaw * cos_pitch, -sin_pitch, cos_yaw * cos_pitch];
        let up = [-sin_yaw * sin_pitch, cos_pitch, -cos_yaw * sin_pitch];
        let eye = local.map(|component| component as f32);
        let target = core::array::from_fn(|axis| (local[axis] + forward[axis]) as f32);
        let up = up.map(|component| component as f32);
        if eye
            .into_iter()
            .chain(target)
            .chain(up)
            .any(|component| !component.is_finite())
        {
            return Err(PlayerError::PositionOverflow);
        }
        Ok(PlayerView {
            render_origin,
            eye,
            target,
            up,
        })
    }

    pub fn snapshot(&self) -> Result<PlayerSnapshot, PlayerError> {
        Ok(PlayerSnapshot {
            position: self.position,
            yaw_units: self.yaw_units,
            pitch_units: self.pitch_units,
            tick_index: self.tick_index,
            render_origin: render_origin(self.position)?,
        })
    }
}

fn axis(value: i8) -> f64 {
    f64::from(i16::from(value).clamp(-127, 127)) / 127.0
}

fn horizontal_displacement(input: PlayerInput, yaw_units: i32) -> DVec3 {
    let mut forward = axis(input.forward);
    let mut strafe = axis(input.strafe);
    let magnitude = libm::sqrt(forward * forward + strafe * strafe);
    if magnitude > 1.0 {
        forward /= magnitude;
        strafe /= magnitude;
    }

    let yaw = f64::from(yaw_units) * RADIANS_PER_ANGLE_UNIT;
    let sin_yaw = libm::sin(yaw);
    let cos_yaw = libm::cos(yaw);
    DVec3::new(
        (-sin_yaw * forward + cos_yaw * strafe) * PLAYER_STEP_PER_TICK,
        0.0,
        (cos_yaw * forward + sin_yaw * strafe) * PLAYER_STEP_PER_TICK,
    )
}

fn finite_vec(position: DVec3) -> bool {
    position.x.is_finite() && position.y.is_finite() && position.z.is_finite()
}

fn player_bounds(position: DVec3) -> Result<Aabb, PlayerError> {
    let half_width = PLAYER_WIDTH / 2.0;
    let feet_y = position.y - PLAYER_EYE_HEIGHT;
    Aabb::new(
        DVec3::new(position.x - half_width, feet_y, position.z - half_width),
        DVec3::new(
            position.x + half_width,
            feet_y + PLAYER_HEIGHT,
            position.z + half_width,
        ),
    )
    .map_err(|_| PlayerError::PositionOverflow)
}

fn render_origin(position: DVec3) -> Result<BlockPos, PlayerError> {
    let align = |component: f64| {
        if !component.is_finite() {
            return None;
        }
        let block = libm::floor(component);
        if block < f64::from(i32::MIN) || block > f64::from(i32::MAX) {
            return None;
        }
        let block = block as i32;
        block.div_euclid(16).checked_mul(16)
    };
    let [Some(x), Some(y), Some(z)] = [align(position.x), align(position.y), align(position.z)]
    else {
        return Err(PlayerError::RenderOriginOutOfRange);
    };
    Ok(BlockPos::new(x, y, z))
}
