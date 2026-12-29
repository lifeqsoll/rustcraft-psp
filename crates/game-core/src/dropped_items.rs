//! Fixed-capacity dropped block stacks for the playable Creative slice.
//!
//! Movement constants and age/pickup ordering are checked against the local
//! 1.5.2 `EntityItem` bytecode. Fluid interactions, block-specific slipperiness,
//! merge arbitration, and NBT persistence remain separate compatibility work.

use crate::{
    inventory::{CreativeHotbar, ItemStack},
    math::{Aabb, AabbError, DVec3, clip_aabb_movement},
};

pub const ITEM_ENTITY_WIDTH: f64 = 0.25;
pub const ITEM_ENTITY_HEIGHT: f64 = 0.25;
pub const ITEM_GRAVITY: f64 = 0.04;
pub const ITEM_AIR_DRAG: f64 = 0.98;
pub const ITEM_GROUND_DRAG: f64 = 0.588;
pub const PLAYER_DROP_PICKUP_DELAY_TICKS: u16 = 40;
pub const ITEM_DESPAWN_TICKS: u32 = 6_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DroppedItemError {
    Capacity,
    InvalidPosition,
    InvalidStack,
    InvalidSlot,
    Movement(AabbError),
}

/// One world item stack. Position denotes the center of its 0.25 block AABB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DroppedItem {
    stack: ItemStack,
    position: DVec3,
    velocity: DVec3,
    age_ticks: u32,
    pickup_delay_ticks: u16,
    on_ground: bool,
}

impl DroppedItem {
    pub const fn stack(self) -> ItemStack {
        self.stack
    }

    pub const fn position(self) -> DVec3 {
        self.position
    }

    pub const fn velocity(self) -> DVec3 {
        self.velocity
    }

    pub const fn age_ticks(self) -> u32 {
        self.age_ticks
    }

    pub const fn pickup_delay_ticks(self) -> u16 {
        self.pickup_delay_ticks
    }

    pub const fn on_ground(self) -> bool {
        self.on_ground
    }

    fn bounds(self) -> Result<Aabb, DroppedItemError> {
        let half_width = ITEM_ENTITY_WIDTH / 2.0;
        let half_height = ITEM_ENTITY_HEIGHT / 2.0;
        Aabb::new(
            DVec3::new(
                self.position.x - half_width,
                self.position.y - half_height,
                self.position.z - half_width,
            ),
            DVec3::new(
                self.position.x + half_width,
                self.position.y + half_height,
                self.position.z + half_width,
            ),
        )
        .map_err(DroppedItemError::Movement)
    }
}

/// Bounded item entity storage; no world-sized allocation or per-entity heap use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DroppedItemPool<const CAPACITY: usize> {
    items: [Option<DroppedItem>; CAPACITY],
}

impl<const CAPACITY: usize> DroppedItemPool<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            items: [None; CAPACITY],
        }
    }

    pub const fn items(&self) -> &[Option<DroppedItem>; CAPACITY] {
        &self.items
    }

    pub fn is_full(&self) -> bool {
        self.items.iter().all(Option::is_some)
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|item| item.is_some()).count()
    }

    /// Adds one complete inventory stack without replacing existing entities.
    pub fn spawn(
        &mut self,
        stack: ItemStack,
        position: DVec3,
        velocity: DVec3,
        pickup_delay_ticks: u16,
    ) -> Result<usize, DroppedItemError> {
        if !finite(position) || !finite(velocity) {
            return Err(DroppedItemError::InvalidPosition);
        }
        let index = self
            .items
            .iter()
            .position(Option::is_none)
            .ok_or(DroppedItemError::Capacity)?;
        self.items[index] = Some(DroppedItem {
            stack,
            position,
            velocity,
            age_ticks: 0,
            pickup_delay_ticks,
            on_ground: false,
        });
        Ok(index)
    }

    /// Atomically transfers one selected item into this world pool.
    pub fn drop_selected_one(
        &mut self,
        hotbar: &mut CreativeHotbar,
        position: DVec3,
        velocity: DVec3,
        pickup_delay_ticks: u16,
    ) -> Result<bool, DroppedItemError> {
        let Some(stack) = hotbar.selected_stack() else {
            return Ok(false);
        };
        let dropped = ItemStack::new_kind(stack.item_kind(), 1)
            .map_err(|_| DroppedItemError::InvalidStack)?;
        let index = self.spawn(dropped, position, velocity, pickup_delay_ticks)?;
        if hotbar.drop_selected_one() != Some(dropped) {
            self.items[index] = None;
            return Err(DroppedItemError::InvalidSlot);
        }
        Ok(true)
    }

    /// Atomically transfers the entire selected stack into this world pool.
    pub fn drop_selected_stack(
        &mut self,
        hotbar: &mut CreativeHotbar,
        position: DVec3,
        velocity: DVec3,
        pickup_delay_ticks: u16,
    ) -> Result<bool, DroppedItemError> {
        let Some(stack) = hotbar.selected_stack() else {
            return Ok(false);
        };
        let index = self.spawn(stack, position, velocity, pickup_delay_ticks)?;
        if hotbar.drop_selected_stack() != Some(stack) {
            self.items[index] = None;
            return Err(DroppedItemError::InvalidSlot);
        }
        Ok(true)
    }

    /// Swept broadphase bounds required before ticking one item against a world.
    pub fn swept_bounds_for(&self, index: usize) -> Result<Option<Aabb>, DroppedItemError> {
        let item = self
            .items
            .get(index)
            .copied()
            .ok_or(DroppedItemError::InvalidSlot)?;
        let Some(item) = item else {
            return Ok(None);
        };
        let mut velocity = item.velocity;
        velocity.y -= ITEM_GRAVITY;
        item.bounds()?
            .swept(velocity)
            .map(Some)
            .map_err(DroppedItemError::Movement)
    }

    /// Advances one entity using the caller's complete nearby block collision set.
    /// Returns false for an empty or just-despawned slot.
    pub fn tick_slot(
        &mut self,
        index: usize,
        obstacles: &[Aabb],
    ) -> Result<bool, DroppedItemError> {
        let item = self
            .items
            .get_mut(index)
            .ok_or(DroppedItemError::InvalidSlot)?;
        let Some(mut entity) = *item else {
            return Ok(false);
        };

        if entity.pickup_delay_ticks > 0 {
            entity.pickup_delay_ticks -= 1;
        }
        let mut requested = entity.velocity;
        requested.y -= ITEM_GRAVITY;
        let motion = clip_aabb_movement(entity.bounds()?, obstacles, requested)
            .map_err(DroppedItemError::Movement)?;
        let min = motion.bounds.min();
        let max = motion.bounds.max();
        entity.position = DVec3::new(
            (min.x + max.x) / 2.0,
            (min.y + max.y) / 2.0,
            (min.z + max.z) / 2.0,
        );
        if motion.collided_x {
            requested.x = 0.0;
        }
        if motion.collided_y {
            requested.y = 0.0;
        }
        if motion.collided_z {
            requested.z = 0.0;
        }
        entity.on_ground = motion.on_ground;

        let drag = if entity.on_ground {
            ITEM_GROUND_DRAG
        } else {
            ITEM_AIR_DRAG
        };
        entity.velocity = DVec3::new(
            requested.x * drag,
            requested.y * ITEM_AIR_DRAG,
            requested.z * drag,
        );
        entity.age_ticks = entity.age_ticks.saturating_add(1);
        if entity.age_ticks >= ITEM_DESPAWN_TICKS {
            *item = None;
            return Ok(false);
        }
        *item = Some(entity);
        Ok(true)
    }

    /// Advances all entities against one broadphase set.
    pub fn tick(&mut self, obstacles: &[Aabb]) -> Result<(), DroppedItemError> {
        for index in 0..CAPACITY {
            self.tick_slot(index, obstacles)?;
        }
        Ok(())
    }

    /// Collects nearby, unlocked stacks, returning the number of moved items.
    /// Any remainder stays in its world entity if the hotbar is full.
    pub fn collect_near(&mut self, player_position: DVec3, hotbar: &mut CreativeHotbar) -> u16 {
        let mut collected = 0_u16;
        for item in &mut self.items {
            let Some(mut entity) = *item else {
                continue;
            };
            if entity.pickup_delay_ticks > 0 {
                continue;
            }
            let dx = entity.position.x - player_position.x;
            let dy = entity.position.y - player_position.y;
            let dz = entity.position.z - player_position.z;
            if dx * dx + dy * dy + dz * dz >= 1.0 {
                continue;
            }
            let count_before = entity.stack.count();
            match hotbar.collect_stack(entity.stack) {
                None => *item = None,
                Some(leftover) => {
                    entity.stack = leftover;
                    *item = Some(entity);
                }
            }
            collected = collected.saturating_add(u16::from(count_before - item_count(*item)));
        }
        collected
    }
}

impl<const CAPACITY: usize> Default for DroppedItemPool<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

const fn item_count(item: Option<DroppedItem>) -> u8 {
    match item {
        Some(entity) => entity.stack.count(),
        None => 0,
    }
}

fn finite(vector: DVec3) -> bool {
    vector.x.is_finite() && vector.y.is_finite() && vector.z.is_finite()
}
