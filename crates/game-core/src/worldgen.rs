//! Seeded 1.5.2 Overworld biome layers, reconstructed from mapped reference behavior.
//!
//! Biome layers, terrain density and surface replacement are independent stages.
//! Newly generated Overworld chunks then receive the mapped cave and ravine
//! passes. Structures, population, and alternate-dimension generators remain
//! separate work.

pub mod carver;
pub mod dungeon;
pub mod java_hash_map_order;
pub mod lake;
pub mod mineshaft_piece;
pub mod noise;
pub mod ore;
pub mod population;
pub mod structure;
pub mod terrain;
pub mod tree;
pub mod village;

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::world::ChunkPos;

const MAX_BIOME_AREA: usize = 65_536;
const JAVA_LAYER_MULTIPLIER: i64 = 6_364_136_223_846_793_005;
const JAVA_LAYER_ADDEND: i64 = 1_442_695_040_888_963_407;

const OCEAN: i32 = 0;
const PLAINS: i32 = 1;
const DESERT: i32 = 2;
const EXTREME_HILLS: i32 = 3;
const FOREST: i32 = 4;
const TAIGA: i32 = 5;
const SWAMP: i32 = 6;
const RIVER: i32 = 7;
const FROZEN_RIVER: i32 = 11;
const ICE_PLAINS: i32 = 12;
const ICE_MOUNTAINS: i32 = 13;
const MUSHROOM_ISLAND: i32 = 14;
const MUSHROOM_SHORE: i32 = 15;
const BEACH: i32 = 16;
const DESERT_HILLS: i32 = 17;
const FOREST_HILLS: i32 = 18;
const TAIGA_HILLS: i32 = 19;
const EXTREME_HILLS_EDGE: i32 = 20;
const JUNGLE: i32 = 21;
const JUNGLE_HILLS: i32 = 22;

/// The Overworld biome-layer variants observed in Minecraft 1.5.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyWorldType {
    Default,
    LargeBiomes,
    Default1_1,
}

/// Selects one of the two biome-source query resolutions used by 1.5.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BiomeQuery {
    /// The mixed biome/river layer used by terrain generation.
    Noise,
    /// The Voronoi-expanded biome layer used by block-coordinate queries.
    Block,
}

/// Failure while constructing a bounded biome query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BiomeGenerationError {
    EmptyArea,
    AreaTooLarge,
    AllocationFailed,
    InvalidBiomeId(i32),
    InvalidLayerGraph,
}

/// The deterministic biome-source graph used by the original 1.5.2 Overworld.
#[derive(Clone, Debug)]
pub struct BiomeSource {
    noise_root: Layer,
    block_root: Layer,
}

impl BiomeSource {
    /// Builds the 1.5.2 biome chain for a world seed and historical world type.
    pub fn new(seed: i64, world_type: LegacyWorldType) -> Self {
        let base = base_island_layers();
        let large_biomes = world_type == LegacyWorldType::LargeBiomes;
        let legacy_biomes = world_type == LegacyWorldType::Default1_1;
        let extra_zoom_layers = if large_biomes { 6 } else { 4 };

        let river_seed = normal_zooms(base.clone(), 1000, 0);
        let river_seed = Layer::new(LayerOp::RiverInit, 100, Some(river_seed), None);
        let river_seed = normal_zooms(river_seed, 1000, extra_zoom_layers + 2);
        let river_seed = Layer::new(LayerOp::River, 1, Some(river_seed), None);
        let river_root = Layer::new(LayerOp::Smooth, 1000, Some(river_seed), None);

        let biome_seed = normal_zooms(base, 1000, 0);
        let biome_seed = Layer::new(
            LayerOp::BiomeInit { legacy_biomes },
            200,
            Some(biome_seed),
            None,
        );
        let biome_seed = normal_zooms(biome_seed, 1000, 2);
        let biome_seed = Layer::new(LayerOp::Hills, 1000, Some(biome_seed), None);

        let mut biome_seed = biome_seed;
        for layer_index in 0..extra_zoom_layers {
            biome_seed = Layer::new(
                LayerOp::Zoom,
                1000 + layer_index as i64,
                Some(biome_seed),
                None,
            );
            if layer_index == 0 {
                biome_seed = Layer::new(LayerOp::AddIsland, 3, Some(biome_seed), None);
            }
            if layer_index == 1 {
                biome_seed = Layer::new(LayerOp::Shore, 1000, Some(biome_seed), None);
                biome_seed = Layer::new(LayerOp::HumidLakes, 1000, Some(biome_seed), None);
            }
        }
        let biome_root = Layer::new(LayerOp::Smooth, 1000, Some(biome_seed), None);
        let noise_root = Layer::new(LayerOp::RiverMix, 100, Some(biome_root), Some(river_root));
        let block_root = Layer::new(LayerOp::Voronoi, 10, Some(noise_root.clone()), None);

        let mut source = Self {
            noise_root,
            block_root,
        };
        source.noise_root.set_world_seed(seed);
        source.block_root.set_world_seed(seed);
        source
    }

    /// Checks the 1.5.2 village biome whitelist at a chunk center.
    ///
    /// The original `WorldChunkManager.areBiomesViable` query uses the
    /// generation-resolution biome layer after shifting block coordinates
    /// right by two, even when its radius is zero. Village candidates are
    /// allowed only in plains and desert (legacy IDs 1 and 2).
    pub fn is_village_biome_at_chunk(
        &mut self,
        chunk: ChunkPos,
    ) -> Result<bool, BiomeGenerationError> {
        let block_x = chunk.x.wrapping_mul(16).wrapping_add(8);
        let block_z = chunk.z.wrapping_mul(16).wrapping_add(8);
        let biome = self.biome_ids(BiomeQuery::Noise, block_x >> 2, block_z >> 2, 1, 1)?[0];
        Ok(matches!(i32::from(biome), PLAINS | DESERT))
    }

    /// Returns row-major biome IDs for a signed-coordinate rectangle.
    ///
    /// The output order is z-major (x changes fastest), matching the mapped 1.5.2
    /// layer arrays. Queries are bounded to avoid untrusted dimensions exhausting PSP RAM.
    pub fn biome_ids(
        &mut self,
        query: BiomeQuery,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<u8>, BiomeGenerationError> {
        validate_area(width, height)?;
        let values = match query {
            BiomeQuery::Noise => self.noise_root.get_area(x, z, width, height)?,
            BiomeQuery::Block => self.block_root.get_area(x, z, width, height)?,
        };
        values
            .into_iter()
            .map(|id| u8::try_from(id).map_err(|_| BiomeGenerationError::InvalidBiomeId(id)))
            .collect()
    }
}

fn base_island_layers() -> Layer {
    let layer = Layer::new(LayerOp::Island, 1, None, None);
    let layer = Layer::new(LayerOp::FuzzyZoom, 2000, Some(layer), None);
    let layer = Layer::new(LayerOp::AddIsland, 1, Some(layer), None);
    let layer = Layer::new(LayerOp::Zoom, 2001, Some(layer), None);
    let layer = Layer::new(LayerOp::AddIsland, 2, Some(layer), None);
    let layer = Layer::new(LayerOp::AddSnow, 2, Some(layer), None);
    let layer = Layer::new(LayerOp::Zoom, 2002, Some(layer), None);
    let layer = Layer::new(LayerOp::AddIsland, 3, Some(layer), None);
    let layer = Layer::new(LayerOp::Zoom, 2003, Some(layer), None);
    let layer = Layer::new(LayerOp::AddIsland, 4, Some(layer), None);
    Layer::new(LayerOp::AddMushroom, 5, Some(layer), None)
}

fn normal_zooms(mut layer: Layer, seed: i64, count: usize) -> Layer {
    for index in 0..count {
        layer = Layer::new(LayerOp::Zoom, seed + index as i64, Some(layer), None);
    }
    layer
}

#[derive(Clone, Copy, Debug)]
enum LayerOp {
    Island,
    FuzzyZoom,
    Zoom,
    AddIsland,
    AddSnow,
    AddMushroom,
    RiverInit,
    River,
    Smooth,
    BiomeInit { legacy_biomes: bool },
    Hills,
    Shore,
    HumidLakes,
    RiverMix,
    Voronoi,
}

#[derive(Clone, Debug)]
struct Layer {
    op: LayerOp,
    base_seed: i64,
    world_seed: i64,
    chunk_seed: i64,
    parent: Option<Box<Layer>>,
    second_parent: Option<Box<Layer>>,
}

impl Layer {
    fn new(
        op: LayerOp,
        layer_seed: i64,
        parent: Option<Self>,
        second_parent: Option<Self>,
    ) -> Self {
        let mut base_seed = layer_seed;
        for _ in 0..3 {
            base_seed = layer_mix(base_seed, layer_seed);
        }
        Self {
            op,
            base_seed,
            world_seed: 0,
            chunk_seed: 0,
            parent: parent.map(Box::new),
            second_parent: second_parent.map(Box::new),
        }
    }

    fn set_world_seed(&mut self, seed: i64) {
        if let Some(parent) = self.parent.as_mut() {
            parent.set_world_seed(seed);
        }
        if let Some(parent) = self.second_parent.as_mut() {
            parent.set_world_seed(seed);
        }
        self.world_seed = seed;
        for _ in 0..3 {
            self.world_seed = layer_mix(self.world_seed, self.base_seed);
        }
    }

    fn init_chunk_seed(&mut self, x: i32, z: i32) {
        self.chunk_seed = self.world_seed;
        for coordinate in [x, z, x, z] {
            self.chunk_seed = layer_mix(self.chunk_seed, i64::from(coordinate));
        }
    }

    fn next_int(&mut self, bound: i32) -> i32 {
        let mut result = ((self.chunk_seed >> 24) % i64::from(bound)) as i32;
        if result < 0 {
            result += bound;
        }
        self.chunk_seed = layer_mix(self.chunk_seed, self.world_seed);
        result
    }

    fn get_area(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        validate_area(width, height)?;
        match self.op {
            LayerOp::Island => self.island(x, z, width, height),
            LayerOp::FuzzyZoom => self.zoom(x, z, width, height, true),
            LayerOp::Zoom => self.zoom(x, z, width, height, false),
            LayerOp::AddIsland => self.add_island(x, z, width, height),
            LayerOp::AddSnow => self.add_snow(x, z, width, height),
            LayerOp::AddMushroom => self.add_mushroom(x, z, width, height),
            LayerOp::RiverInit => self.river_init(x, z, width, height),
            LayerOp::River => self.river(x, z, width, height),
            LayerOp::Smooth => self.smooth(x, z, width, height),
            LayerOp::BiomeInit { legacy_biomes } => {
                self.biome_init(x, z, width, height, legacy_biomes)
            }
            LayerOp::Hills => self.hills(x, z, width, height),
            LayerOp::Shore => self.shore(x, z, width, height),
            LayerOp::HumidLakes => self.humid_lakes(x, z, width, height),
            LayerOp::RiverMix => self.river_mix(x, z, width, height),
            LayerOp::Voronoi => self.voronoi(x, z, width, height),
        }
    }

    fn parent_area(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        self.parent
            .as_mut()
            .ok_or(BiomeGenerationError::InvalidLayerGraph)?
            .get_area(x, z, width, height)
    }

    fn second_parent_area(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        self.second_parent
            .as_mut()
            .ok_or(BiomeGenerationError::InvalidLayerGraph)?
            .get_area(x, z, width, height)
    }

    fn island(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let world_x = x.wrapping_add(local_x as i32);
                let world_z = z.wrapping_add(local_z as i32);
                self.init_chunk_seed(world_x, world_z);
                output[index(local_x, local_z, width)] = i32::from(self.next_int(10) == 0);
            }
        }
        if x > (width as i32).wrapping_neg()
            && x <= 0
            && z > (height as i32).wrapping_neg()
            && z <= 0
        {
            let origin_x = x.wrapping_neg() as usize;
            let origin_z = z.wrapping_neg() as usize;
            output[index(origin_x, origin_z, width)] = 1;
        }
        Ok(output)
    }

    fn zoom(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
        fuzzy: bool,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x >> 1;
        let parent_z = z >> 1;
        let parent_width = (width >> 1)
            .checked_add(3)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = (height >> 1)
            .checked_add(3)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let expanded_width = parent_width
            .checked_mul(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let expanded_height = parent_height
            .checked_mul(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let mut expanded = zero_area(expanded_width, expanded_height)?;

        for parent_z_index in 0..parent_height - 1 {
            for parent_x_index in 0..parent_width - 1 {
                let p00 = parent[index(parent_x_index, parent_z_index, parent_width)];
                let p10 = parent[index(parent_x_index + 1, parent_z_index, parent_width)];
                let p01 = parent[index(parent_x_index, parent_z_index + 1, parent_width)];
                let p11 = parent[index(parent_x_index + 1, parent_z_index + 1, parent_width)];
                let chunk_x = (parent_x.wrapping_add(parent_x_index as i32)).wrapping_shl(1);
                let chunk_z = (parent_z.wrapping_add(parent_z_index as i32)).wrapping_shl(1);
                self.init_chunk_seed(chunk_x, chunk_z);

                let out_x = parent_x_index * 2;
                let out_z = parent_z_index * 2;
                let bottom_left = self.zoom_pick(p00, p01);
                let top_right = self.zoom_pick(p00, p10);
                let bottom_right = if fuzzy {
                    self.zoom_pick_four(p00, p10, p01, p11)
                } else {
                    self.mode_or_random(p00, p10, p01, p11)
                };
                expanded[index(out_x, out_z, expanded_width)] = p00;
                expanded[index(out_x + 1, out_z, expanded_width)] = top_right;
                expanded[index(out_x, out_z + 1, expanded_width)] = bottom_left;
                expanded[index(out_x + 1, out_z + 1, expanded_width)] = bottom_right;
            }
        }

        let offset_x = (x & 1) as usize;
        let offset_z = (z & 1) as usize;
        crop_area(&expanded, expanded_width, offset_x, offset_z, width, height)
    }

    fn zoom_pick(&mut self, first: i32, second: i32) -> i32 {
        if self.next_int(2) == 0 { first } else { second }
    }

    fn zoom_pick_four(&mut self, a: i32, b: i32, c: i32, d: i32) -> i32 {
        [a, b, c, d][self.next_int(4) as usize]
    }

    fn mode_or_random(&mut self, a: i32, b: i32, c: i32, d: i32) -> i32 {
        let values = [a, b, c, d];
        let mut paired_value = None;
        let mut has_two_pairs = false;
        for index in 0..values.len() {
            if values[..index].contains(&values[index]) {
                continue;
            }
            let count = values
                .iter()
                .filter(|value| **value == values[index])
                .count();
            if count >= 3 {
                return values[index];
            }
            if count == 2 {
                if paired_value.is_some() {
                    has_two_pairs = true;
                } else {
                    paired_value = Some(values[index]);
                }
            }
        }
        if let Some(value) = paired_value.filter(|_| !has_two_pairs) {
            return value;
        }
        values[self.next_int(4) as usize]
    }

    fn add_island(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x.wrapping_sub(1);
        let parent_z = z.wrapping_sub(1);
        let parent_width = width
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = height
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let northwest = parent[index(local_x, local_z, parent_width)];
                let northeast = parent[index(local_x + 2, local_z, parent_width)];
                let southwest = parent[index(local_x, local_z + 2, parent_width)];
                let southeast = parent[index(local_x + 2, local_z + 2, parent_width)];
                let center = parent[index(local_x + 1, local_z + 1, parent_width)];
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );

                let result = if center == OCEAN
                    && [northwest, northeast, southwest, southeast]
                        .iter()
                        .any(|value| *value != OCEAN)
                {
                    let mut selected = OCEAN;
                    let mut available = 1;
                    for neighbor in [northwest, northeast, southwest, southeast] {
                        if neighbor != OCEAN {
                            if self.next_int(available) == 0 {
                                selected = neighbor;
                            }
                            available += 1;
                        }
                    }
                    if self.next_int(3) == 0 {
                        selected
                    } else if selected == ICE_PLAINS {
                        10
                    } else {
                        OCEAN
                    }
                } else if center > OCEAN
                    && [northwest, northeast, southwest, southeast].contains(&OCEAN)
                {
                    if self.next_int(5) == 0 {
                        if center == ICE_PLAINS { 10 } else { OCEAN }
                    } else {
                        center
                    }
                } else {
                    center
                };
                output[index(local_x, local_z, width)] = result;
            }
        }
        Ok(output)
    }

    fn add_snow(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent = self.parent_area(x, z, width, height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let offset = index(local_x, local_z, width);
                let center = parent[offset];
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );
                output[offset] = if center == OCEAN {
                    OCEAN
                } else if self.next_int(5) == 0 {
                    ICE_PLAINS
                } else {
                    1
                };
            }
        }
        Ok(output)
    }

    fn add_mushroom(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x.wrapping_sub(1);
        let parent_z = z.wrapping_sub(1);
        let parent_width = width
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = height
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let northwest = parent[index(local_x, local_z, parent_width)];
                let northeast = parent[index(local_x + 2, local_z, parent_width)];
                let southwest = parent[index(local_x, local_z + 2, parent_width)];
                let southeast = parent[index(local_x + 2, local_z + 2, parent_width)];
                let center = parent[index(local_x + 1, local_z + 1, parent_width)];
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );
                output[index(local_x, local_z, width)] = if center == OCEAN
                    && northwest == OCEAN
                    && northeast == OCEAN
                    && southwest == OCEAN
                    && southeast == OCEAN
                    && self.next_int(100) == 0
                {
                    MUSHROOM_ISLAND
                } else {
                    center
                };
            }
        }
        Ok(output)
    }

    fn river_init(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent = self.parent_area(x, z, width, height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let offset = index(local_x, local_z, width);
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );
                output[offset] = if parent[offset] > 0 {
                    self.next_int(2) + 2
                } else {
                    0
                };
            }
        }
        Ok(output)
    }

    fn river(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x.wrapping_sub(1);
        let parent_z = z.wrapping_sub(1);
        let parent_width = width
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = height
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let center = parent[index(local_x + 1, local_z + 1, parent_width)];
                let north = parent[index(local_x + 1, local_z, parent_width)];
                let south = parent[index(local_x + 1, local_z + 2, parent_width)];
                let west = parent[index(local_x, local_z + 1, parent_width)];
                let east = parent[index(local_x + 2, local_z + 1, parent_width)];
                output[index(local_x, local_z, width)] = if center != 0
                    && center == north
                    && center == south
                    && center == west
                    && center == east
                {
                    -1
                } else {
                    RIVER
                };
            }
        }
        Ok(output)
    }

    fn smooth(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x.wrapping_sub(1);
        let parent_z = z.wrapping_sub(1);
        let parent_width = width
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = height
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let center = parent[index(local_x + 1, local_z + 1, parent_width)];
                let north = parent[index(local_x + 1, local_z, parent_width)];
                let south = parent[index(local_x + 1, local_z + 2, parent_width)];
                let west = parent[index(local_x, local_z + 1, parent_width)];
                let east = parent[index(local_x + 2, local_z + 1, parent_width)];
                let result = if west == east && north == south {
                    self.init_chunk_seed(
                        x.wrapping_add(local_x as i32),
                        z.wrapping_add(local_z as i32),
                    );
                    if self.next_int(2) == 0 { west } else { north }
                } else if west == east {
                    west
                } else if north == south {
                    north
                } else {
                    center
                };
                output[index(local_x, local_z, width)] = result;
            }
        }
        Ok(output)
    }

    fn biome_init(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
        legacy_biomes: bool,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent = self.parent_area(x, z, width, height)?;
        let mut output = zero_area(width, height)?;
        let allowed = if legacy_biomes {
            [DESERT, FOREST, EXTREME_HILLS, SWAMP, PLAINS, TAIGA, -1]
        } else {
            [DESERT, FOREST, EXTREME_HILLS, SWAMP, PLAINS, TAIGA, JUNGLE]
        };
        let allowed_count = if legacy_biomes { 6 } else { 7 };
        for local_z in 0..height {
            for local_x in 0..width {
                let offset = index(local_x, local_z, width);
                let center = parent[offset];
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );
                output[offset] = if center == OCEAN || center == MUSHROOM_ISLAND {
                    center
                } else if center == 1 {
                    allowed[self.next_int(allowed_count) as usize]
                } else {
                    let chosen = allowed[self.next_int(allowed_count) as usize];
                    if chosen == TAIGA { TAIGA } else { ICE_PLAINS }
                };
            }
        }
        Ok(output)
    }

    fn hills(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x.wrapping_sub(1);
        let parent_z = z.wrapping_sub(1);
        let parent_width = width
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = height
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let center = parent[index(local_x + 1, local_z + 1, parent_width)];
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );
                let result = if self.next_int(3) != 0 {
                    center
                } else {
                    let hill = match center {
                        DESERT => DESERT_HILLS,
                        FOREST => FOREST_HILLS,
                        TAIGA => TAIGA_HILLS,
                        PLAINS => FOREST,
                        ICE_PLAINS => ICE_MOUNTAINS,
                        JUNGLE => JUNGLE_HILLS,
                        _ => center,
                    };
                    if hill == center {
                        center
                    } else {
                        let north = parent[index(local_x + 1, local_z, parent_width)];
                        let south = parent[index(local_x + 1, local_z + 2, parent_width)];
                        let west = parent[index(local_x, local_z + 1, parent_width)];
                        let east = parent[index(local_x + 2, local_z + 1, parent_width)];
                        if north == center && south == center && west == center && east == center {
                            hill
                        } else {
                            center
                        }
                    }
                };
                output[index(local_x, local_z, width)] = result;
            }
        }
        Ok(output)
    }

    fn shore(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent_x = x.wrapping_sub(1);
        let parent_z = z.wrapping_sub(1);
        let parent_width = width
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = height
            .checked_add(2)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let center = parent[index(local_x + 1, local_z + 1, parent_width)];
                let north = parent[index(local_x + 1, local_z, parent_width)];
                let south = parent[index(local_x + 1, local_z + 2, parent_width)];
                let west = parent[index(local_x, local_z + 1, parent_width)];
                let east = parent[index(local_x + 2, local_z + 1, parent_width)];
                let result = if center == MUSHROOM_ISLAND {
                    if [north, south, west, east].contains(&OCEAN) {
                        MUSHROOM_SHORE
                    } else {
                        center
                    }
                } else if center == EXTREME_HILLS {
                    if north != center || south != center || west != center || east != center {
                        EXTREME_HILLS_EDGE
                    } else {
                        center
                    }
                } else if center == OCEAN || center == RIVER || center == SWAMP {
                    center
                } else if [north, south, west, east].contains(&OCEAN) {
                    BEACH
                } else {
                    center
                };
                output[index(local_x, local_z, width)] = result;
            }
        }
        Ok(output)
    }

    fn humid_lakes(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let parent = self.parent_area(x, z, width, height)?;
        let mut output = zero_area(width, height)?;
        for local_z in 0..height {
            for local_x in 0..width {
                let offset = index(local_x, local_z, width);
                let center = parent[offset];
                self.init_chunk_seed(
                    x.wrapping_add(local_x as i32),
                    z.wrapping_add(local_z as i32),
                );
                output[offset] = if (center == SWAMP && self.next_int(6) == 0)
                    || ((center == JUNGLE || center == JUNGLE_HILLS) && self.next_int(8) == 0)
                {
                    RIVER
                } else {
                    center
                };
            }
        }
        Ok(output)
    }

    fn river_mix(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let biomes = self.parent_area(x, z, width, height)?;
        let rivers = self.second_parent_area(x, z, width, height)?;
        let mut output = zero_area(width, height)?;
        for index in 0..output.len() {
            let biome = biomes[index];
            let river = rivers[index];
            output[index] = if biome == OCEAN || river < 0 {
                biome
            } else if biome == ICE_PLAINS {
                FROZEN_RIVER
            } else if biome == MUSHROOM_ISLAND || biome == MUSHROOM_SHORE {
                MUSHROOM_SHORE
            } else {
                river
            };
        }
        Ok(output)
    }

    fn voronoi(
        &mut self,
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    ) -> Result<Vec<i32>, BiomeGenerationError> {
        let shifted_x = x.wrapping_sub(2);
        let shifted_z = z.wrapping_sub(2);
        let parent_x = shifted_x >> 2;
        let parent_z = shifted_z >> 2;
        let parent_width = (width >> 2)
            .checked_add(3)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent_height = (height >> 2)
            .checked_add(3)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let parent = self.parent_area(parent_x, parent_z, parent_width, parent_height)?;
        let expanded_width = parent_width
            .checked_mul(4)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let expanded_height = parent_height
            .checked_mul(4)
            .ok_or(BiomeGenerationError::AreaTooLarge)?;
        let mut expanded = zero_area(expanded_width, expanded_height)?;
        let jitter_scale = 3.6_f64;

        for parent_z_index in 0..parent_height - 1 {
            for parent_x_index in 0..parent_width - 1 {
                let cell_x = parent_x.wrapping_add(parent_x_index as i32);
                let cell_z = parent_z.wrapping_add(parent_z_index as i32);
                let (x00, z00) = self.voronoi_jitter(
                    cell_x.wrapping_shl(2),
                    cell_z.wrapping_shl(2),
                    0.0,
                    0.0,
                    jitter_scale,
                );
                let (x10, z10) = self.voronoi_jitter(
                    cell_x.wrapping_add(1).wrapping_shl(2),
                    cell_z.wrapping_shl(2),
                    4.0,
                    0.0,
                    jitter_scale,
                );
                let (x01, z01) = self.voronoi_jitter(
                    cell_x.wrapping_shl(2),
                    cell_z.wrapping_add(1).wrapping_shl(2),
                    0.0,
                    4.0,
                    jitter_scale,
                );
                let (x11, z11) = self.voronoi_jitter(
                    cell_x.wrapping_add(1).wrapping_shl(2),
                    cell_z.wrapping_add(1).wrapping_shl(2),
                    4.0,
                    4.0,
                    jitter_scale,
                );
                let p00 = parent[index(parent_x_index, parent_z_index, parent_width)];
                let p10 = parent[index(parent_x_index + 1, parent_z_index, parent_width)];
                let p01 = parent[index(parent_x_index, parent_z_index + 1, parent_width)];
                let p11 = parent[index(parent_x_index + 1, parent_z_index + 1, parent_width)];

                for local_z in 0..4 {
                    for local_x in 0..4 {
                        let dx = local_x as f64;
                        let dz = local_z as f64;
                        let d00 = square(dz - z00) + square(dx - x00);
                        let d10 = square(dz - z10) + square(dx - x10);
                        let d01 = square(dz - z01) + square(dx - x01);
                        let d11 = square(dz - z11) + square(dx - x11);
                        let selected = if d00 < d10 && d00 < d01 && d00 < d11 {
                            p00
                        } else if d10 < d00 && d10 < d01 && d10 < d11 {
                            p10
                        } else if d01 < d00 && d01 < d10 && d01 < d11 {
                            p01
                        } else {
                            p11
                        };
                        let out_x = parent_x_index * 4 + local_x;
                        let out_z = parent_z_index * 4 + local_z;
                        expanded[index(out_x, out_z, expanded_width)] = selected;
                    }
                }
            }
        }

        let offset_x = (shifted_x & 3) as usize;
        let offset_z = (shifted_z & 3) as usize;
        crop_area(&expanded, expanded_width, offset_x, offset_z, width, height)
    }

    fn voronoi_jitter(
        &mut self,
        x: i32,
        z: i32,
        offset_x: f64,
        offset_z: f64,
        jitter_scale: f64,
    ) -> (f64, f64) {
        self.init_chunk_seed(x, z);
        let jitter_x = (f64::from(self.next_int(1024)) / 1024.0 - 0.5) * jitter_scale + offset_x;
        let jitter_z = (f64::from(self.next_int(1024)) / 1024.0 - 0.5) * jitter_scale + offset_z;
        (jitter_x, jitter_z)
    }
}

fn layer_mix(value: i64, salt: i64) -> i64 {
    value
        .wrapping_mul(
            value
                .wrapping_mul(JAVA_LAYER_MULTIPLIER)
                .wrapping_add(JAVA_LAYER_ADDEND),
        )
        .wrapping_add(salt)
}

fn validate_area(width: usize, height: usize) -> Result<usize, BiomeGenerationError> {
    if width == 0 || height == 0 {
        return Err(BiomeGenerationError::EmptyArea);
    }
    let size = width
        .checked_mul(height)
        .filter(|size| *size <= MAX_BIOME_AREA)
        .ok_or(BiomeGenerationError::AreaTooLarge)?;
    if width > i32::MAX as usize || height > i32::MAX as usize {
        return Err(BiomeGenerationError::AreaTooLarge);
    }
    Ok(size)
}

fn zero_area(width: usize, height: usize) -> Result<Vec<i32>, BiomeGenerationError> {
    let size = validate_area(width, height)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(size)
        .map_err(|_| BiomeGenerationError::AllocationFailed)?;
    values.resize(size, 0);
    Ok(values)
}

fn index(x: usize, z: usize, width: usize) -> usize {
    x + z * width
}

fn crop_area(
    source: &[i32],
    source_width: usize,
    offset_x: usize,
    offset_z: usize,
    width: usize,
    height: usize,
) -> Result<Vec<i32>, BiomeGenerationError> {
    let mut output = zero_area(width, height)?;
    for row in 0..height {
        let source_start = (row + offset_z) * source_width + offset_x;
        let target_start = row * width;
        output[target_start..target_start + width]
            .copy_from_slice(&source[source_start..source_start + width]);
    }
    Ok(output)
}

fn square(value: f64) -> f64 {
    value * value
}

#[cfg(test)]
mod internal_layer_oracle_tests {
    use super::{BiomeGenerationError, BiomeSource, Layer, LayerOp, LegacyWorldType};
    use alloc::collections::{BTreeMap, BTreeSet};
    use alloc::vec::Vec;

    type StageTrace = (char, usize, &'static str, Vec<i32>);

    #[derive(Clone, Copy)]
    struct TestArea {
        x: i32,
        z: i32,
        width: usize,
        height: usize,
    }

    fn mapped_layer_name(op: LayerOp) -> &'static str {
        match op {
            LayerOp::Island => "IslandLayer",
            LayerOp::FuzzyZoom => "FuzzyZoomLayer",
            LayerOp::Zoom => "NormalZoomLayer",
            LayerOp::AddIsland => "AddIslandLayer",
            LayerOp::AddSnow => "AddSnowyBiomesLayer",
            LayerOp::AddMushroom => "AddMushroomIslandLayer",
            LayerOp::RiverInit => "RiverInitLayer",
            LayerOp::River => "RiverLayer",
            LayerOp::Smooth => "SmoothLayer",
            LayerOp::BiomeInit { .. } => "BiomeInitLayer",
            LayerOp::Hills => "RegionHillsLayer",
            LayerOp::Shore => "ShoreLayer",
            LayerOp::HumidLakes => "HumidLakesLayer",
            LayerOp::RiverMix => "OceanRiverMixerLayer",
            LayerOp::Voronoi => "VoronoiZoomLayer",
        }
    }

    fn collect_stages(
        layer: &mut Layer,
        branch: char,
        depth: usize,
        area: TestArea,
        traces: &mut Vec<StageTrace>,
    ) -> Result<(), BiomeGenerationError> {
        traces.push((
            branch,
            depth,
            mapped_layer_name(layer.op),
            layer.get_area(area.x, area.z, area.width, area.height)?,
        ));
        if let Some(parent) = layer.parent.as_mut() {
            collect_stages(parent, branch, depth + 1, area, traces)?;
        }
        Ok(())
    }

    #[test]
    fn internal_biome_stages_match_vanilla_152_across_wg02_seed_set() {
        let fixture = include_str!("../tests/fixtures/mc152-biome-layer-stages-v1.tsv");
        let mut cases: BTreeMap<&str, Vec<Vec<&str>>> = BTreeMap::new();
        for line in fixture
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let fields: Vec<_> = line.split('|').collect();
            assert_eq!(fields.len(), 11, "malformed internal-stage fixture row");
            cases.entry(fields[0]).or_default().push(fields);
        }

        assert_eq!(
            cases.len(),
            16,
            "WG-02 biome-stage slice requires 16 distinct fixed seeds"
        );
        let seeds: BTreeSet<i64> = cases
            .values()
            .map(|rows| rows[0][1].parse().unwrap())
            .collect();
        assert_eq!(seeds.len(), 16, "fixture seeds must be unique");
        for required in [0, 1, -1, i64::MIN, i64::MAX] {
            assert!(seeds.contains(&required), "missing edge seed {required}");
        }
        let coordinates: BTreeSet<(i32, i32)> = cases
            .values()
            .map(|rows| (rows[0][3].parse().unwrap(), rows[0][4].parse().unwrap()))
            .collect();
        assert_eq!(
            coordinates.len(),
            16,
            "each seed needs a fixed coordinate case"
        );
        for boundary in [(-512, -512), (-1, -1), (0, 0), (15, 16), (511, 512)] {
            assert!(
                coordinates.contains(&boundary),
                "missing signed or chunk-boundary coordinate {boundary:?}"
            );
        }
        let world_types: BTreeSet<&str> = cases.values().map(|rows| rows[0][2]).collect();
        assert!(
            ["default", "largeBiomes", "default_1_1"]
                .iter()
                .all(|world_type| world_types.contains(world_type)),
            "fixture must cover every historical generator type"
        );

        for (case_id, rows) in cases {
            let first = &rows[0];
            let seed = first[1].parse::<i64>().unwrap();
            let world_type = match first[2] {
                "default" => LegacyWorldType::Default,
                "largeBiomes" => LegacyWorldType::LargeBiomes,
                "default_1_1" => LegacyWorldType::Default1_1,
                other => panic!("unknown world type {other} in {case_id}"),
            };
            let x = first[3].parse::<i32>().unwrap();
            let z = first[4].parse::<i32>().unwrap();
            let width = first[5].parse::<usize>().unwrap();
            let height = first[6].parse::<usize>().unwrap();
            assert_eq!(width * height, 64, "each seed needs at least 64 columns");
            let area = TestArea {
                x,
                z,
                width,
                height,
            };

            let mut source = BiomeSource::new(seed, world_type);
            let mut actual = Vec::new();
            actual.push((
                'n',
                0,
                mapped_layer_name(source.noise_root.op),
                source.noise_root.get_area(x, z, width, height).unwrap(),
            ));
            actual.push((
                'v',
                0,
                mapped_layer_name(source.block_root.op),
                source.block_root.get_area(x, z, width, height).unwrap(),
            ));
            collect_stages(
                source.noise_root.parent.as_mut().unwrap(),
                'b',
                0,
                area,
                &mut actual,
            )
            .unwrap();
            collect_stages(
                source.noise_root.second_parent.as_mut().unwrap(),
                'c',
                0,
                area,
                &mut actual,
            )
            .unwrap();
            assert_eq!(actual.len(), rows.len(), "stage count in {case_id}");

            for (row, (branch, depth, layer_name, actual_values)) in rows.iter().zip(actual) {
                assert_eq!(
                    row[7].parse::<char>().unwrap(),
                    branch,
                    "branch in {case_id}"
                );
                assert_eq!(
                    row[8].parse::<usize>().unwrap(),
                    depth,
                    "depth in {case_id}"
                );
                assert_eq!(
                    row[9], layer_name,
                    "mapped layer in {case_id} stage {depth}"
                );
                let expected: Vec<i32> = row[10]
                    .split(',')
                    .map(|value| value.parse().unwrap())
                    .collect();
                assert_eq!(
                    actual_values, expected,
                    "vanilla 1.5.2 mismatch in {case_id}, branch {branch}, stage {depth} ({layer_name})"
                );
            }
        }
    }
}
