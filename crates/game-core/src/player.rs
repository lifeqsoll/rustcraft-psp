//! Fixed-tick first-person movement and camera foundation for the playable slice.
//!
//! The step distance and free-motion default are diagnostic, not Minecraft 1.5.2
//! physics. The bounded collision path has reference-checked flat walking,
//! vertical falling/landing, grounded jumping, one straight-stair step-height
//! trace, and Creative flight input, momentum, and forward acceleration.
//! Sneak-height transitions, sprint, fluids, ladders, ice, other step shapes,
//! and full vanilla movement parity remain unimplemented.

use crate::math::{Aabb, AabbMotion, DVec3, Ray, RayError, clip_aabb_movement};
use crate::world::BlockPos;

pub const ANGLE_UNITS_PER_DEGREE: i32 = 256;
pub const PLAYER_STEP_PER_TICK: f64 = 0.1;
pub const PLAYER_PITCH_LIMIT_UNITS: i32 = 90 * ANGLE_UNITS_PER_DEGREE;
pub const PLAYER_STICK_DEADZONE: u8 = 12;

const FULL_TURN_UNITS: i64 = 360 * 256;
const RADIANS_PER_ANGLE_UNIT: f64 = core::f64::consts::PI / (180.0 * ANGLE_UNITS_PER_DEGREE as f64);
const PLAYER_WIDTH: f64 = 0.6000000238418579;
const PLAYER_HEIGHT: f64 = 1.7999999523162842;
pub const PLAYER_EYE_HEIGHT: f64 = 1.6200000047683716;
const PLAYER_STEP_HEIGHT: f64 = 0.5_f32 as f64;
const WALK_SPEED: f32 = 0.1;
const AIR_SPEED: f32 = 0.02;
const MOVEMENT_INPUT_DAMPING: f32 = 0.98;
const AIR_FRICTION: f32 = 0.91;
const STONE_SLIPPERINESS: f32 = 0.6;
const GROUND_ACCELERATION_FACTOR: f32 = 0.16277136;
const GRAVITY_PER_TICK: f64 = 0.08_f32 as f64;
const AIR_DRAG_PER_TICK: f64 = 0.98_f32 as f64;
const JUMP_VELOCITY: f64 = 0.42_f32 as f64;
const FLIGHT_SPEED: f32 = 0.05;
const FLIGHT_VERTICAL_INPUT: f64 = 0.15_f32 as f64;
const FLIGHT_VERTICAL_DRAG: f64 = 0.6;
const DOUBLE_TAP_JUMP_TICKS: u8 = 7;
const MOTION_EPSILON: f64 = 0.005;

/// Device-independent movement and look intent applied for one fixed tick.
///
/// Movement axes use signed values where `-127` is full reverse/left and `127`
/// is full forward/right. Look is quantized to 1/256 degree per input unit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlayerInput {
    pub forward: i8,
    pub strafe: i8,
    /// Jump held for this simulation tick. Also rises during Creative flight.
    pub jump: bool,
    /// Sneak held for this simulation tick. Descends during Creative flight.
    pub sneak: bool,
    /// One-tick sprint intent; movement physics does not yet apply sprint rules.
    pub sprint_requested: bool,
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
            jump: false,
            sneak: false,
            sprint_requested: false,
            yaw_delta,
            pitch_delta,
        }
    }

    pub const fn with_jump(mut self, jump: bool) -> Self {
        self.jump = jump;
        self
    }

    pub const fn with_sneak(mut self, sneak: bool) -> Self {
        self.sneak = sneak;
        self
    }

    pub const fn with_sprint_request(mut self, sprint_requested: bool) -> Self {
        self.sprint_requested = sprint_requested;
        self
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

/// Maps physical left/right controls to the player's strafe axis.
///
/// Positive player strafe points toward screen-left for the default camera
/// facing +Z, so the horizontal stick and digital directions are inverted.
pub fn player_strafe_input(analog_x: u8, left: bool, right: bool) -> i8 {
    let analog = normalize_analog_axis(analog_x, true);
    let digital = i16::from(left) * 127 - i16::from(right) * 127;
    (i16::from(analog) + digital).clamp(-127, 127) as i8
}

/// Invalid player controller input or state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerError {
    NonFinitePosition,
    PositionOverflow,
    InvalidViewAngles,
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
    velocity: DVec3,
    on_ground: bool,
    yaw_units: i32,
    pitch_units: i32,
    tick_index: u64,
    flight_allowed: bool,
    flying: bool,
    previous_jump_held: bool,
    double_tap_jump_timer: u8,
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
        Self::new_with_state(position, DVec3::new(0.0, vertical_velocity, 0.0), on_ground)
    }

    /// Creates a controller with an exact initial velocity and grounded state.
    pub fn new_with_state(
        position: DVec3,
        velocity: DVec3,
        on_ground: bool,
    ) -> Result<Self, PlayerError> {
        if !finite_vec(position) {
            return Err(PlayerError::NonFinitePosition);
        }
        if !finite_vec(velocity) {
            return Err(PlayerError::PositionOverflow);
        }
        Ok(Self {
            position,
            velocity,
            on_ground,
            yaw_units: 0,
            pitch_units: 0,
            tick_index: 0,
            flight_allowed: false,
            flying: false,
            previous_jump_held: false,
            double_tap_jump_timer: 0,
        })
    }

    /// Creates a controller from Minecraft-style feet coordinates.
    ///
    /// The controller's current internal position is the camera eye point;
    /// Anvil player `Pos` and safe world spawns are feet coordinates. Keep the
    /// conversion at that boundary so rendering, raycasts, and collision bounds
    /// use one consistent eye-relative position.
    pub fn new_from_feet_with_vertical_state(
        feet_position: DVec3,
        vertical_velocity: f64,
        on_ground: bool,
    ) -> Result<Self, PlayerError> {
        let eye_position = eye_position_from_feet(feet_position)?;
        Self::new_with_vertical_state(eye_position, vertical_velocity, on_ground)
    }

    /// Creates a controller from Minecraft-style feet coordinates and velocity.
    pub fn new_from_feet_with_state(
        feet_position: DVec3,
        velocity: DVec3,
        on_ground: bool,
    ) -> Result<Self, PlayerError> {
        let eye_position = eye_position_from_feet(feet_position)?;
        Self::new_with_state(eye_position, velocity, on_ground)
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

    /// Applies forward/strafe movement, bounded collision, and Creative flight.
    ///
    /// Captured traces cover flat stone movement, falling/landing, one-tick grounded
    /// jumping, one straight stair orientation with 0.5-block step height, rejection
    /// of a two-block wall, and Creative double-tap flight with forward/up movement.
    /// Sneak eye-height transitions, other stair states, block slipperiness, yaw parity,
    /// sprinting, fluids, ladders, and complete held-jump parity remain unmodeled.
    pub fn tick_with_movement_physics(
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
        let (flying, double_tap_jump_timer) = self.next_flight_state(input);
        let (acceleration_x, acceleration_z, horizontal_friction) =
            self.horizontal_acceleration(input, yaw_units, flying);
        // 1.5.2 MobEntity.mobTick clears each motion component below this threshold
        // before the entity applies its next movement step.
        let velocity = DVec3::new(
            clear_small_motion(self.velocity.x),
            clear_small_motion(self.velocity.y),
            clear_small_motion(self.velocity.z),
        );
        let requested_y = if flying {
            velocity.y
                + FLIGHT_VERTICAL_INPUT
                    * (f64::from(u8::from(input.jump)) - f64::from(u8::from(input.sneak)))
        } else if input.jump && self.on_ground {
            JUMP_VELOCITY
        } else {
            velocity.y
        };
        let requested = DVec3::new(
            velocity.x + acceleration_x,
            requested_y,
            velocity.z + acceleration_z,
        );
        let collision_bounds = player_bounds(self.position)?;
        let normal_collision = clip_aabb_movement(collision_bounds, collision_shapes, requested)
            .map_err(|_| PlayerError::PositionOverflow)?;
        let collision = clip_aabb_movement_with_step_height(
            collision_bounds,
            collision_shapes,
            requested,
            normal_collision,
            self.on_ground || normal_collision.on_ground,
        )
        .map_err(|_| PlayerError::PositionOverflow)?;
        let position = DVec3::new(
            self.position.x + collision.displacement.x,
            self.position.y + collision.displacement.y,
            self.position.z + collision.displacement.z,
        );
        if !finite_vec(position) {
            return Err(PlayerError::PositionOverflow);
        }

        self.velocity = DVec3::new(
            if collision.collided_x {
                0.0
            } else {
                requested.x
            } * f64::from(horizontal_friction),
            if flying {
                requested_y * FLIGHT_VERTICAL_DRAG
            } else {
                (if collision.collided_y {
                    0.0
                } else {
                    requested.y
                } - GRAVITY_PER_TICK)
                    * AIR_DRAG_PER_TICK
            },
            if collision.collided_z {
                0.0
            } else {
                requested.z
            } * f64::from(horizontal_friction),
        );
        self.on_ground = collision.on_ground;
        self.flying = flying && !collision.on_ground;
        self.double_tap_jump_timer = double_tap_jump_timer;
        self.previous_jump_held = input.jump;
        self.position = position;
        self.yaw_units = yaw_units;
        self.pitch_units = pitch_units;
        self.tick_index = next_tick;
        Ok(collision)
    }

    pub const fn position(&self) -> DVec3 {
        self.position
    }

    /// Returns the player feet position used by Java Anvil player records.
    pub fn feet_position(&self) -> DVec3 {
        DVec3::new(
            self.position.x,
            self.position.y - PLAYER_EYE_HEIGHT,
            self.position.z,
        )
    }

    /// Current modeled velocity; horizontal parity is scoped to normal flat walking.
    pub const fn velocity(&self) -> DVec3 {
        self.velocity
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

    /// Restore vanilla `Rotation` values expressed in degrees.
    ///
    /// Yaw wraps to one full turn and pitch is clamped to the supported
    /// vertical look range. The player state is unchanged when either angle
    /// is non-finite.
    pub fn set_view_angles_degrees(&mut self, yaw: f32, pitch: f32) -> Result<(), PlayerError> {
        if !yaw.is_finite() || !pitch.is_finite() {
            return Err(PlayerError::InvalidViewAngles);
        }
        let mut yaw_degrees = libm::fmod(f64::from(yaw), 360.0);
        if yaw_degrees < 0.0 {
            yaw_degrees += 360.0;
        }
        let yaw_units = (libm::round(yaw_degrees * f64::from(ANGLE_UNITS_PER_DEGREE)) as i64)
            .rem_euclid(FULL_TURN_UNITS) as i32;
        let pitch_degrees = f64::from(pitch).clamp(-90.0, 90.0);
        let pitch_units = libm::round(pitch_degrees * f64::from(ANGLE_UNITS_PER_DEGREE)) as i32;
        self.yaw_units = yaw_units;
        self.pitch_units = pitch_units;
        Ok(())
    }

    pub const fn tick_index(&self) -> u64 {
        self.tick_index
    }

    /// Enables the 1.5.2 Creative flight ability for this controller.
    pub fn set_flight_allowed(&mut self, allowed: bool) {
        self.flight_allowed = allowed;
        if !allowed {
            self.flying = false;
            self.double_tap_jump_timer = 0;
        }
    }

    pub const fn is_flying(&self) -> bool {
        self.flying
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

    /// Returns the next swept bounds, including a grounded/downward step candidate.
    pub fn swept_movement_collision_bounds(&self, input: PlayerInput) -> Result<Aabb, PlayerError> {
        let yaw_units = (i64::from(self.yaw_units) + i64::from(input.yaw_delta))
            .rem_euclid(FULL_TURN_UNITS) as i32;
        let (flying, _) = self.next_flight_state(input);
        let (acceleration_x, acceleration_z, _) =
            self.horizontal_acceleration(input, yaw_units, flying);
        let velocity = DVec3::new(
            clear_small_motion(self.velocity.x),
            clear_small_motion(self.velocity.y),
            clear_small_motion(self.velocity.z),
        );
        let displacement = DVec3::new(
            velocity.x + acceleration_x,
            if flying {
                velocity.y
                    + FLIGHT_VERTICAL_INPUT
                        * (f64::from(u8::from(input.jump)) - f64::from(u8::from(input.sneak)))
            } else if input.jump && self.on_ground {
                JUMP_VELOCITY
            } else {
                velocity.y
            },
            velocity.z + acceleration_z,
        );
        let bounds = player_bounds(self.position)?;
        let normal_sweep = bounds
            .swept(displacement)
            .map_err(|_| PlayerError::PositionOverflow)?;
        if (self.on_ground && !flying) || displacement.y < 0.0 {
            let step_sweep = bounds
                .swept(DVec3::new(
                    displacement.x,
                    PLAYER_STEP_HEIGHT,
                    displacement.z,
                ))
                .map_err(|_| PlayerError::PositionOverflow)?;
            normal_sweep
                .union(step_sweep)
                .map_err(|_| PlayerError::PositionOverflow)
        } else {
            Ok(normal_sweep)
        }
    }

    fn next_flight_state(&self, input: PlayerInput) -> (bool, u8) {
        let mut flying = self.flying && self.flight_allowed;
        let mut jump_timer = self.double_tap_jump_timer;
        if self.flight_allowed && input.jump && !self.previous_jump_held {
            if jump_timer == 0 {
                jump_timer = DOUBLE_TAP_JUMP_TICKS;
            } else {
                flying = !flying;
                jump_timer = 0;
            }
        }
        jump_timer = jump_timer.saturating_sub(1);
        (flying, jump_timer)
    }

    fn horizontal_acceleration(
        &self,
        input: PlayerInput,
        yaw_units: i32,
        flying: bool,
    ) -> (f64, f64, f32) {
        let horizontal_friction = if self.on_ground {
            STONE_SLIPPERINESS * AIR_FRICTION
        } else {
            AIR_FRICTION
        };
        let base_speed = if self.on_ground {
            let friction_squared = horizontal_friction * horizontal_friction;
            let friction_cubed = friction_squared * horizontal_friction;
            WALK_SPEED * (GROUND_ACCELERATION_FACTOR / friction_cubed)
        } else if flying {
            FLIGHT_SPEED
        } else {
            AIR_SPEED
        };
        let mut strafe = movement_axis(input.strafe) * MOVEMENT_INPUT_DAMPING;
        let mut forward = movement_axis(input.forward) * MOVEMENT_INPUT_DAMPING;
        let magnitude_squared = strafe * strafe + forward * forward;
        if magnitude_squared < 1.0e-4 {
            return (0.0, 0.0, horizontal_friction);
        }
        let mut magnitude = libm::sqrtf(magnitude_squared);
        if magnitude < 1.0 {
            magnitude = 1.0;
        }
        let scale = base_speed / magnitude;
        strafe *= scale;
        forward *= scale;

        let yaw_radians = yaw_units as f32 * (core::f32::consts::PI / (180.0 * 256.0));
        let sin_yaw = libm::sinf(yaw_radians);
        let cos_yaw = libm::cosf(yaw_radians);
        let acceleration_x = strafe * cos_yaw - forward * sin_yaw;
        let acceleration_z = forward * cos_yaw + strafe * sin_yaw;
        (
            f64::from(acceleration_x),
            f64::from(acceleration_z),
            horizontal_friction,
        )
    }

    /// Produces a camera whose nearby coordinates remain small at large positions.
    pub fn view(&self) -> Result<PlayerView, PlayerError> {
        let render_origin = render_origin(self.position)?;
        let local = [
            self.position.x - f64::from(render_origin.x),
            self.position.y - f64::from(render_origin.y),
            self.position.z - f64::from(render_origin.z),
        ];
        let (forward, up) = self.orientation_vectors();
        let eye = local.map(|component| component as f32);
        let target = core::array::from_fn(|axis| (local[axis] + f64::from(forward[axis])) as f32);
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

    /// Direction used by the 1.5.2 entity look vector for the current yaw and pitch.
    ///
    /// The calculation follows `MobEntity.getLookVector(float)` and its
    /// `MathHelper.sin/cos` lookup-table calls. The compact implementation
    /// evaluates the selected table entries on demand instead of storing the
    /// original 65,536-entry table in PSP memory.
    pub fn look_direction(&self) -> DVec3 {
        let (forward, _) = self.orientation_vectors();
        DVec3::new(
            f64::from(forward[0]),
            f64::from(forward[1]),
            f64::from(forward[2]),
        )
    }

    /// A world-space look ray beginning at the player's eye position.
    pub fn look_ray(&self) -> Result<Ray, RayError> {
        Ray::new(self.position, self.look_direction())
    }

    fn orientation_vectors(&self) -> ([f32; 3], [f32; 3]) {
        // Derive the render basis from the absolute stored angles on every call.
        // The second vector is camera-up, with the pitch sign paired to the
        // Java look vector so `forward × up` stays the yaw-only right axis.
        let yaw_degrees = self.yaw_units as f32 / ANGLE_UNITS_PER_DEGREE as f32;
        let pitch_degrees = self.pitch_units as f32 / ANGLE_UNITS_PER_DEGREE as f32;
        let yaw_radians = -yaw_degrees * 0.017453292_f32 - core::f32::consts::PI;
        let pitch_radians = -pitch_degrees * 0.017453292_f32;
        let sin_yaw = math_helper_sin(yaw_radians);
        let cos_yaw = math_helper_cos(yaw_radians);
        let sin_pitch = math_helper_sin(pitch_radians);
        let cos_pitch = math_helper_cos(pitch_radians);
        let negative_cos_pitch = -cos_pitch;
        (
            [
                sin_yaw * negative_cos_pitch,
                sin_pitch,
                cos_yaw * negative_cos_pitch,
            ],
            [sin_yaw * sin_pitch, cos_pitch, cos_yaw * sin_pitch],
        )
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

fn math_helper_sin(angle: f32) -> f32 {
    let index = (angle * 10_430.378_f32) as i32 & 0xffff;
    math_helper_sine_table_entry(index)
}

fn math_helper_cos(angle: f32) -> f32 {
    let index = (angle * 10_430.378_f32 + 16_384.0_f32) as i32 & 0xffff;
    math_helper_sine_table_entry(index)
}

fn math_helper_sine_table_entry(index: i32) -> f32 {
    let radians = f64::from(index) * core::f64::consts::PI * 2.0 / 65_536.0;
    libm::sin(radians) as f32
}

fn axis(value: i8) -> f64 {
    f64::from(i16::from(value).clamp(-127, 127)) / 127.0
}

fn movement_axis(value: i8) -> f32 {
    f32::from(value.clamp(-127, 127)) / 127.0
}

fn clear_small_motion(value: f64) -> f64 {
    if value.abs() < MOTION_EPSILON {
        0.0
    } else {
        value
    }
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

fn eye_position_from_feet(feet: DVec3) -> Result<DVec3, PlayerError> {
    if !finite_vec(feet) {
        return Err(PlayerError::NonFinitePosition);
    }
    let eye = DVec3::new(feet.x, feet.y + PLAYER_EYE_HEIGHT, feet.z);
    if !finite_vec(eye) {
        return Err(PlayerError::PositionOverflow);
    }
    Ok(eye)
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

fn clip_aabb_movement_with_step_height(
    bounds: Aabb,
    obstacles: &[Aabb],
    requested: DVec3,
    normal: AabbMotion,
    can_step: bool,
) -> Result<AabbMotion, crate::math::AabbError> {
    if !can_step || !(normal.collided_x || normal.collided_z) {
        return Ok(normal);
    }

    let raised = clip_aabb_movement(
        bounds,
        obstacles,
        DVec3::new(requested.x, PLAYER_STEP_HEIGHT, requested.z),
    )?;
    let descended = clip_aabb_movement(
        raised.bounds,
        obstacles,
        DVec3::new(0.0, -PLAYER_STEP_HEIGHT, 0.0),
    )?;
    let candidate_bounds = descended.bounds;
    let candidate_displacement = DVec3::new(
        raised.displacement.x,
        raised.displacement.y + descended.displacement.y,
        raised.displacement.z,
    );
    let candidate_distance_squared = candidate_displacement.x * candidate_displacement.x
        + candidate_displacement.z * candidate_displacement.z;
    let normal_distance_squared = normal.displacement.x * normal.displacement.x
        + normal.displacement.z * normal.displacement.z;
    if candidate_distance_squared <= normal_distance_squared {
        return Ok(normal);
    }

    Ok(AabbMotion {
        bounds: candidate_bounds,
        displacement: candidate_displacement,
        collided_x: candidate_displacement.x != requested.x,
        collided_y: candidate_displacement.y != requested.y,
        collided_z: candidate_displacement.z != requested.z,
        on_ground: requested.y < 0.0 && candidate_displacement.y != requested.y,
    })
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
