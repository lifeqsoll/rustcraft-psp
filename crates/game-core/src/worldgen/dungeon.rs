//! Independent Java 1.5.2 monster-room geometry and loot generation.
//!
//! The result is detached: a world scheduler can publish the complete room,
//! chest inventories, and spawner state only after all touched chunks are
//! available. Structure RNG preceding the dungeon stage remains the caller's
//! responsibility.

use alloc::vec::Vec;

use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::BlockPos;

const AIR_ID: u8 = 0;
const COBBLESTONE_ID: u8 = 4;
const MOSSY_COBBLESTONE_ID: u8 = 48;
const SPAWNER_ID: u8 = 52;
const CHEST_ID: u8 = 54;
const BOOK_ID: u16 = 403;
const ENCHANTED_BOOK_CATALOG: [(u16, u8, u8); 22] = [
    (0, 1, 4),
    (1, 1, 4),
    (2, 1, 4),
    (3, 1, 4),
    (4, 1, 4),
    (5, 1, 3),
    (6, 1, 1),
    (7, 1, 3),
    (16, 1, 5),
    (17, 1, 5),
    (18, 1, 5),
    (19, 1, 2),
    (20, 1, 2),
    (21, 1, 3),
    (32, 1, 5),
    (33, 1, 1),
    (34, 1, 3),
    (35, 1, 3),
    (48, 1, 5),
    (49, 1, 2),
    (50, 1, 1),
    (51, 1, 1),
];
const CHEST_SLOTS: usize = 27;
const DUNGEON_UNWRITTEN: u16 = u16::MAX;
const DUNGEON_MAX_CELLS: usize = 9 * 5 * 9;

/// Read-only material data used to validate a dungeon site.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DungeonBlock {
    pub block_id: u8,
    pub is_air: bool,
    pub is_solid: bool,
}

struct DungeonGrid {
    min: BlockPos,
    width: usize,
    height: usize,
    depth: usize,
    cells: Vec<u16>,
}

impl DungeonGrid {
    fn index_of(&self, position: BlockPos) -> Option<usize> {
        grid_index_for(
            position,
            self.min.x,
            self.min.y,
            self.min.z,
            self.width,
            self.height,
            self.depth,
        )
    }

    fn stage(&mut self, position: BlockPos, block_id: u8) -> Result<(), DungeonFeatureError> {
        let index = self
            .index_of(position)
            .ok_or(DungeonFeatureError::WriteLimitExceeded)?;
        self.cells[index] = u16::from(block_id);
        Ok(())
    }
}

/// Terrain and resident-neighbor access needed by the original room feature.
/// `None` means the containing chunk is unavailable, never inferred air.
pub trait DungeonBlockAccess {
    fn block_at(&self, position: BlockPos) -> Option<DungeonBlock>;
}

/// One staged block update from a dungeon feature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DungeonBlockWrite {
    pub position: BlockPos,
    pub block_id: u8,
    pub metadata: u8,
}

/// One Java `StoredEnchantments` entry attached to an enchanted book.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct StoredEnchantment {
    pub id: u16,
    pub level: u8,
}

/// A chest stack produced by the dungeon loot table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DungeonLootStack {
    pub slot: u8,
    pub item_id: u16,
    pub count: u8,
    pub damage: u8,
    pub stored_enchantments: Vec<StoredEnchantment>,
}

/// Chest block position and its generated 27-slot inventory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DungeonChest {
    pub position: BlockPos,
    pub items: Vec<DungeonLootStack>,
}

/// Mob stored by the room's spawner block entity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DungeonSpawnerMob {
    Skeleton,
    Zombie,
    Spider,
}

impl DungeonSpawnerMob {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skeleton => "Skeleton",
            Self::Zombie => "Zombie",
            Self::Spider => "Spider",
        }
    }
}

/// Complete detached result from one 1.5.2 dungeon feature call.
#[derive(Debug, Eq, PartialEq)]
pub struct DungeonGeneration {
    pub placed: bool,
    pub writes: Vec<DungeonBlockWrite>,
    pub chests: Vec<DungeonChest>,
    pub spawner_mob: Option<DungeonSpawnerMob>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DungeonFeatureError {
    JavaRandom(JavaRandomError),
    UnavailableWorldData,
    AllocationFailed,
    WriteLimitExceeded,
}

/// Returns the exact 1.5.2 `EnchantedBookItem.ALL` random-choice table.
pub const fn enchanted_book_catalog() -> &'static [(u16, u8, u8)] {
    &ENCHANTED_BOOK_CATALOG
}

/// Generates one 1.5.2 monster room using its caller-supplied shared RNG.
pub fn generate_dungeon<A: DungeonBlockAccess + ?Sized>(
    random: &mut JavaRandom,
    origin: BlockPos,
    terrain: &A,
) -> Result<DungeonGeneration, DungeonFeatureError> {
    let size_x = 2 + next_int(random, 2)?;
    let size_z = 2 + next_int(random, 2)?;
    let min_x = origin.x.wrapping_sub(size_x + 1);
    let max_x = origin.x.wrapping_add(size_x + 1);
    let min_y = origin.y.wrapping_sub(1);
    let max_y = origin.y.wrapping_add(3);
    let min_z = origin.z.wrapping_sub(size_z + 1);
    let max_z = origin.z.wrapping_add(size_z + 1);
    let width = (max_x.wrapping_sub(min_x).wrapping_add(1)) as usize;
    let height = (max_y.wrapping_sub(min_y).wrapping_add(1)) as usize;
    let depth = (max_z.wrapping_sub(min_z).wrapping_add(1)) as usize;
    let cell_count = width
        .checked_mul(height)
        .and_then(|count| count.checked_mul(depth))
        .filter(|count| *count <= DUNGEON_MAX_CELLS)
        .ok_or(DungeonFeatureError::WriteLimitExceeded)?;
    let mut cells = Vec::new();
    cells
        .try_reserve_exact(cell_count)
        .map_err(|_| DungeonFeatureError::AllocationFailed)?;
    cells.resize(cell_count, DUNGEON_UNWRITTEN);
    let mut grid = DungeonGrid {
        min: BlockPos::new(min_x, min_y, min_z),
        width,
        height,
        depth,
        cells,
    };

    // The vanilla site check requires solid floor and ceiling across the full
    // room bounds and allows one through five two-block-high wall openings.
    let mut openings = 0_u8;
    for x in min_x..=max_x {
        for y in origin.y.wrapping_sub(1)..=origin.y.wrapping_add(4) {
            for z in min_z..=max_z {
                let position = BlockPos::new(x, y, z);
                let block = read_block(terrain, &grid, position)?;
                if (y == origin.y.wrapping_sub(1) || y == origin.y.wrapping_add(4))
                    && !block.is_solid
                {
                    return Ok(not_placed());
                }
                let wall = x == min_x || x == max_x || z == min_z || z == max_z;
                if wall && y == origin.y && block.is_air {
                    let above = read_block(terrain, &grid, BlockPos::new(x, y.wrapping_add(1), z))?;
                    if above.is_air {
                        openings = openings.saturating_add(1);
                    }
                }
            }
        }
    }
    if !(1..=5).contains(&openings) {
        return Ok(not_placed());
    }

    // Build walls/floor and clear the room in the original x, descending-y, z
    // iteration order. `removeBlock` writes are retained even for air cells.
    for x in min_x..=max_x {
        let mut y = max_y;
        while y >= min_y {
            for z in min_z..=max_z {
                let wall = x == min_x || x == max_x || z == min_z || z == max_z || y == min_y;
                let position = BlockPos::new(x, y, z);
                if wall {
                    if y >= 0 {
                        let below =
                            read_block(terrain, &grid, BlockPos::new(x, y.wrapping_sub(1), z))?;
                        if !below.is_solid {
                            grid.stage(position, AIR_ID)?;
                            continue;
                        }
                    }
                    let current = read_block(terrain, &grid, position)?;
                    if current.is_solid {
                        let block_id = if y == min_y && next_int(random, 4)? != 0 {
                            MOSSY_COBBLESTONE_ID
                        } else {
                            COBBLESTONE_ID
                        };
                        grid.stage(position, block_id)?;
                    }
                } else {
                    grid.stage(position, AIR_ID)?;
                }
            }
            if y == i32::MIN {
                break;
            }
            y -= 1;
        }
    }

    let mut chests = Vec::new();
    chests
        .try_reserve_exact(2)
        .map_err(|_| DungeonFeatureError::AllocationFailed)?;
    for _x_attempt in 0..2 {
        for _z_attempt in 0..3 {
            let x = origin
                .x
                .wrapping_add(next_int(random, size_x * 2 + 1)?)
                .wrapping_sub(size_x);
            let z = origin
                .z
                .wrapping_add(next_int(random, size_z * 2 + 1)?)
                .wrapping_sub(size_z);
            let position = BlockPos::new(x, origin.y, z);
            if !read_block(terrain, &grid, position)?.is_air {
                continue;
            }
            let mut adjacent_solid = 0_u8;
            for neighbor in [
                BlockPos::new(x.wrapping_sub(1), origin.y, z),
                BlockPos::new(x.wrapping_add(1), origin.y, z),
                BlockPos::new(x, origin.y, z.wrapping_sub(1)),
                BlockPos::new(x, origin.y, z.wrapping_add(1)),
            ] {
                if read_block(terrain, &grid, neighbor)?.is_solid {
                    adjacent_solid = adjacent_solid.saturating_add(1);
                }
            }
            if adjacent_solid != 1 {
                continue;
            }
            grid.stage(position, CHEST_ID)?;
            let mut slots: Vec<Option<DungeonLootStack>> = Vec::new();
            slots
                .try_reserve_exact(CHEST_SLOTS)
                .map_err(|_| DungeonFeatureError::AllocationFailed)?;
            slots.resize_with(CHEST_SLOTS, || None);
            for _ in 0..8 {
                if let Some(mut stack) = dungeon_loot(random)? {
                    let slot = next_int(random, CHEST_SLOTS as i32)? as usize;
                    stack.slot = slot as u8;
                    slots[slot] = Some(stack);
                }
            }
            let mut items = Vec::new();
            items
                .try_reserve_exact(CHEST_SLOTS)
                .map_err(|_| DungeonFeatureError::AllocationFailed)?;
            items.extend(slots.into_iter().flatten());
            chests.push(DungeonChest { position, items });
            break;
        }
    }

    grid.stage(origin, SPAWNER_ID)?;
    let spawner_mob = match next_int(random, 4)? {
        0 => DungeonSpawnerMob::Skeleton,
        1 | 2 => DungeonSpawnerMob::Zombie,
        _ => DungeonSpawnerMob::Spider,
    };

    let mut writes = Vec::new();
    writes
        .try_reserve_exact(cell_count)
        .map_err(|_| DungeonFeatureError::AllocationFailed)?;
    for x in 0..width {
        for y in 0..height {
            for z in 0..depth {
                let block_id = grid.cells[grid_index(x, y, z, width, depth)];
                if block_id == DUNGEON_UNWRITTEN {
                    continue;
                }
                let byte_id =
                    u8::try_from(block_id).map_err(|_| DungeonFeatureError::WriteLimitExceeded)?;
                writes.push(DungeonBlockWrite {
                    position: BlockPos::new(min_x + x as i32, min_y + y as i32, min_z + z as i32),
                    block_id: byte_id,
                    metadata: 0,
                });
            }
        }
    }

    Ok(DungeonGeneration {
        placed: true,
        writes,
        chests,
        spawner_mob: Some(spawner_mob),
    })
}

fn dungeon_loot(random: &mut JavaRandom) -> Result<Option<DungeonLootStack>, DungeonFeatureError> {
    let (item_id, count, damage, stored_enchantments) = match next_int(random, 12)? {
        0 => (329, 1, 0, Vec::new()),
        1 => (265, (1 + next_int(random, 4)?) as u8, 0, Vec::new()),
        2 => (297, 1, 0, Vec::new()),
        3 => (296, (1 + next_int(random, 4)?) as u8, 0, Vec::new()),
        4 => (289, (1 + next_int(random, 4)?) as u8, 0, Vec::new()),
        5 => (287, (1 + next_int(random, 4)?) as u8, 0, Vec::new()),
        6 => (325, 1, 0, Vec::new()),
        7 => {
            if next_int(random, 100)? != 0 {
                return Ok(None);
            }
            (322, 1, 0, Vec::new())
        }
        8 => {
            if next_int(random, 2)? != 0 {
                return Ok(None);
            }
            (331, (1 + next_int(random, 4)?) as u8, 0, Vec::new())
        }
        9 => {
            if next_int(random, 10)? != 0 {
                return Ok(None);
            }
            (2256 + next_int(random, 2)? as u16, 1, 0, Vec::new())
        }
        10 => (351, 1, 3, Vec::new()),
        _ => {
            let choice = next_int(random, ENCHANTED_BOOK_CATALOG.len() as i32)? as usize;
            let (id, min_level, max_level) = ENCHANTED_BOOK_CATALOG[choice];
            let level = if min_level >= max_level {
                min_level
            } else {
                min_level + next_int(random, i32::from(max_level - min_level + 1))? as u8
            };
            let mut enchantments = Vec::new();
            enchantments
                .try_reserve_exact(1)
                .map_err(|_| DungeonFeatureError::AllocationFailed)?;
            enchantments.push(StoredEnchantment { id, level });
            (BOOK_ID, 1, 0, enchantments)
        }
    };
    Ok(Some(DungeonLootStack {
        slot: 0,
        item_id,
        count,
        damage,
        stored_enchantments,
    }))
}

fn next_int(random: &mut JavaRandom, bound: i32) -> Result<i32, DungeonFeatureError> {
    random
        .next_int_bound(bound)
        .map_err(DungeonFeatureError::JavaRandom)
}

fn read_block<A: DungeonBlockAccess + ?Sized>(
    terrain: &A,
    grid: &DungeonGrid,
    position: BlockPos,
) -> Result<DungeonBlock, DungeonFeatureError> {
    if let Some(index) = grid.index_of(position) {
        let block_id = grid.cells[index];
        if block_id != DUNGEON_UNWRITTEN {
            let block_id =
                u8::try_from(block_id).map_err(|_| DungeonFeatureError::WriteLimitExceeded)?;
            return Ok(DungeonBlock {
                block_id,
                is_air: block_id == AIR_ID,
                is_solid: block_id != AIR_ID,
            });
        }
    }
    terrain
        .block_at(position)
        .ok_or(DungeonFeatureError::UnavailableWorldData)
}

fn grid_index_for(
    position: BlockPos,
    min_x: i32,
    min_y: i32,
    min_z: i32,
    width: usize,
    height: usize,
    depth: usize,
) -> Option<usize> {
    let x = position.x.checked_sub(min_x)?;
    let y = position.y.checked_sub(min_y)?;
    let z = position.z.checked_sub(min_z)?;
    if x < 0 || y < 0 || z < 0 || x as usize >= width || y as usize >= height || z as usize >= depth
    {
        return None;
    }
    Some(grid_index(x as usize, y as usize, z as usize, width, depth))
}

const fn grid_index(x: usize, y: usize, z: usize, width: usize, depth: usize) -> usize {
    (y * width + x) * depth + z
}

fn not_placed() -> DungeonGeneration {
    DungeonGeneration {
        placed: false,
        writes: Vec::new(),
        chests: Vec::new(),
        spawner_mob: None,
    }
}
