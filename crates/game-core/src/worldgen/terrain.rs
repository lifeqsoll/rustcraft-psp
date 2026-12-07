//! Partial original 1.5.2 Overworld terrain density generation.

use alloc::vec::Vec;

use crate::blocks::BlockState;
use crate::chunks::{ChunkError, ChunkHandle, ChunkStore};
use crate::java_compat::{JavaRandom, JavaRandomError};
use crate::world::{BlockPos, ChunkPos};

use super::carver::{CARVER_RANGE, CarverError, LegacyOverworldCarver};
use super::noise::{NoiseGenerationError, OctaveNoise};
use super::{BiomeGenerationError, BiomeQuery, BiomeSource, LegacyWorldType};

const TERRAIN_WIDTH: usize = 5;
const TERRAIN_HEIGHT: usize = 17;
const BIOME_BORDER: usize = 5;
pub const LEGACY_BASE_CHUNK_HEIGHT: usize = 128;
const CHUNK_EDGE: usize = 16;
const BASE_CHUNK_BLOCKS: usize = CHUNK_EDGE * CHUNK_EDGE * LEGACY_BASE_CHUNK_HEIGHT;
const BASE_INTERPOLATION_WORK: usize = (TERRAIN_WIDTH - 1) * (TERRAIN_WIDTH - 1) * 16;
const SURFACE_REPLACEMENT_WORK: usize = CHUNK_EDGE * CHUNK_EDGE;
const DENSITY_GRID_SAMPLES: usize = TERRAIN_WIDTH * TERRAIN_HEIGHT * TERRAIN_WIDTH;
const DENSITY_COLUMNS: usize = TERRAIN_WIDTH * TERRAIN_WIDTH;
const DENSITY_NOISE_WORK: usize = DENSITY_COLUMNS * 4;
const DENSITY_PREPARATION_WORK: usize = DENSITY_NOISE_WORK + DENSITY_COLUMNS;
const DENSITY_WORK_UNITS_PER_FRAME: usize = 4;
const SURFACE_NOISE_WORK: usize = CHUNK_EDGE;
const SEA_LEVEL: usize = 63;
const AIR_ID: u8 = 0;
const STONE_ID: u8 = 1;
const WATER_ID: u8 = 9;
const BEDROCK_ID: u8 = 7;
const ICE_ID: u8 = 79;
const SAND_ID: u8 = 12;
const SANDSTONE_ID: u8 = 24;

const BIOME_TERRAIN: [(f32, f32); 23] = [
    (-1.0, 0.4), // Ocean
    (0.1, 0.3),  // Plains
    (0.1, 0.2),  // Desert
    (0.3, 1.5),  // Extreme Hills
    (0.1, 0.3),  // Forest
    (0.1, 0.4),  // Taiga
    (-0.2, 0.1), // Swampland
    (-0.5, 0.0), // River
    (0.1, 0.3),  // Hell
    (0.1, 0.3),  // Sky
    (-1.0, 0.5), // Frozen Ocean
    (-0.5, 0.0), // Frozen River
    (0.1, 0.3),  // Ice Plains
    (0.3, 1.3),  // Ice Mountains
    (0.2, 1.0),  // Mushroom Island
    (-1.0, 0.1), // Mushroom Island Shore
    (0.0, 0.1),  // Beach
    (0.3, 0.8),  // Desert Hills
    (0.3, 0.7),  // Forest Hills
    (0.3, 0.8),  // Taiga Hills
    (0.2, 0.8),  // Extreme Hills Edge
    (0.2, 0.4),  // Jungle
    (1.8, 0.5),  // Jungle Hills
];

const BIOME_SURFACE: [(u8, u8, f32); 23] = [
    (2, 3, 0.5),   // Ocean
    (2, 3, 0.8),   // Plains
    (12, 12, 2.0), // Desert
    (2, 3, 0.2),   // Extreme Hills
    (2, 3, 0.7),   // Forest
    (2, 3, 0.05),  // Taiga
    (2, 3, 0.8),   // Swampland
    (2, 3, 0.5),   // River
    (2, 3, 2.0),   // Hell
    (3, 3, 0.5),   // Sky
    (2, 3, 0.0),   // Frozen Ocean
    (2, 3, 0.0),   // Frozen River
    (2, 3, 0.0),   // Ice Plains
    (2, 3, 0.0),   // Ice Mountains
    (110, 3, 0.9), // Mushroom Island
    (110, 3, 0.9), // Mushroom Island Shore
    (12, 12, 0.8), // Beach
    (12, 12, 2.0), // Desert Hills
    (2, 3, 0.7),   // Forest Hills
    (2, 3, 0.05),  // Taiga Hills
    (2, 3, 0.2),   // Extreme Hills Edge
    (2, 3, 1.2),   // Jungle
    (2, 3, 1.2),   // Jungle Hills
];

/// The 1.5.2 surface blocks and base temperature used by the surface replacer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiomeSurfaceProperties {
    pub top_block_id: u8,
    pub filler_block_id: u8,
    pub temperature: f32,
}

/// Returns the original 1.5.2 base-height and height-variation floats for a biome ID.
pub fn biome_terrain_properties(biome_id: u8) -> Option<(f32, f32)> {
    BIOME_TERRAIN.get(usize::from(biome_id)).copied()
}

/// Returns the original 1.5.2 top/filler IDs and biome temperature.
pub fn biome_surface_properties(biome_id: u8) -> Option<BiomeSurfaceProperties> {
    BIOME_SURFACE
        .get(usize::from(biome_id))
        .map(
            |(top_block_id, filler_block_id, temperature)| BiomeSurfaceProperties {
                top_block_id: *top_block_id,
                filler_block_id: *filler_block_id,
                temperature: *temperature,
            },
        )
}

/// Failure while generating a bounded legacy terrain density map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerrainGenerationError {
    Biome(BiomeGenerationError),
    Noise(NoiseGenerationError),
    Carver(CarverError),
    InvalidBiomeId(u8),
    InvalidBiomeArea,
    AllocationFailed,
    GenerationIncomplete,
    GenerationPositionMismatch,
    Random(JavaRandomError),
    Chunk(ChunkError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DensityGenerationPass {
    DepthNoise,
    TerrainNoise,
    MinLimitNoise,
    MaxLimitNoise,
    Compose,
    Complete,
}

#[derive(Debug)]
struct PendingDensityMap {
    origin_x: i32,
    origin_z: i32,
    biome_ids: Vec<u8>,
    biome_weights: [f32; 25],
    depth_noise: Vec<f64>,
    terrain_noise: Vec<f64>,
    min_limit: Vec<f64>,
    max_limit: Vec<f64>,
    density: Vec<f64>,
    pass: DensityGenerationPass,
    cursor: usize,
}

impl PendingDensityMap {
    fn is_complete(&self) -> bool {
        self.pass == DensityGenerationPass::Complete
            || (self.pass == DensityGenerationPass::Compose && self.cursor == DENSITY_COLUMNS)
    }

    fn processed_work_units(&self) -> usize {
        match self.pass {
            DensityGenerationPass::DepthNoise => self.cursor,
            DensityGenerationPass::TerrainNoise => DENSITY_COLUMNS + self.cursor,
            DensityGenerationPass::MinLimitNoise => DENSITY_COLUMNS * 2 + self.cursor,
            DensityGenerationPass::MaxLimitNoise => DENSITY_COLUMNS * 3 + self.cursor,
            DensityGenerationPass::Compose => DENSITY_NOISE_WORK + self.cursor,
            DensityGenerationPass::Complete => DENSITY_PREPARATION_WORK,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChunkGenerationPass {
    Density,
    SurfaceNoise,
    BaseTerrain,
    Surface,
    Caves,
    Ravines,
    Complete,
}

/// A private, resumable 1.5.2 terrain result that is not visible to the world
/// until both historical carving passes have completed.
#[derive(Debug)]
pub struct PendingChunkGeneration {
    position: ChunkPos,
    blocks: Vec<u8>,
    biome_ids: Vec<u8>,
    density: PendingDensityMap,
    surface_noise: Vec<f64>,
    surface_random: JavaRandom,
    pass: ChunkGenerationPass,
    source_cursor: usize,
}

impl PendingChunkGeneration {
    /// Caps the noise-heavy terrain-density phase to a smaller frame budget.
    /// Other generation stages use the caller's full budget.
    pub fn recommended_work_budget(&self, frame_work_limit: usize) -> usize {
        if self.pass == ChunkGenerationPass::Density {
            frame_work_limit.min(DENSITY_WORK_UNITS_PER_FRAME)
        } else {
            frame_work_limit
        }
    }

    /// Number of terrain, surface, cave, and ravine work units already done.
    pub fn processed_work_units(&self) -> usize {
        let per_pass = Self::source_chunks_per_pass();
        match self.pass {
            ChunkGenerationPass::Density => self.density.processed_work_units(),
            ChunkGenerationPass::SurfaceNoise => DENSITY_PREPARATION_WORK + self.source_cursor,
            ChunkGenerationPass::BaseTerrain => {
                DENSITY_PREPARATION_WORK + SURFACE_NOISE_WORK + self.source_cursor
            }
            ChunkGenerationPass::Surface => {
                DENSITY_PREPARATION_WORK
                    + SURFACE_NOISE_WORK
                    + BASE_INTERPOLATION_WORK
                    + self.source_cursor
            }
            ChunkGenerationPass::Caves => {
                DENSITY_PREPARATION_WORK
                    + SURFACE_NOISE_WORK
                    + BASE_INTERPOLATION_WORK
                    + SURFACE_REPLACEMENT_WORK
                    + self.source_cursor
            }
            ChunkGenerationPass::Ravines => {
                DENSITY_PREPARATION_WORK
                    + SURFACE_NOISE_WORK
                    + BASE_INTERPOLATION_WORK
                    + SURFACE_REPLACEMENT_WORK
                    + per_pass
                    + self.source_cursor
            }
            ChunkGenerationPass::Complete => Self::total_work_units(),
        }
    }

    /// Total bounded work units across all generation stages.
    pub const fn total_work_units() -> usize {
        let side = (CARVER_RANGE as usize) * 2 + 1;
        DENSITY_PREPARATION_WORK
            + SURFACE_NOISE_WORK
            + BASE_INTERPOLATION_WORK
            + SURFACE_REPLACEMENT_WORK
            + side * side * 2
    }

    /// Returns whether all historical source windows have been applied.
    pub fn is_complete(&self) -> bool {
        self.pass == ChunkGenerationPass::Complete
    }

    const fn source_chunks_per_pass() -> usize {
        let side = (CARVER_RANGE as usize) * 2 + 1;
        side * side
    }
}

impl From<BiomeGenerationError> for TerrainGenerationError {
    fn from(value: BiomeGenerationError) -> Self {
        Self::Biome(value)
    }
}

impl From<NoiseGenerationError> for TerrainGenerationError {
    fn from(value: NoiseGenerationError) -> Self {
        Self::Noise(value)
    }
}

impl From<CarverError> for TerrainGenerationError {
    fn from(value: CarverError) -> Self {
        Self::Carver(value)
    }
}

impl From<JavaRandomError> for TerrainGenerationError {
    fn from(value: JavaRandomError) -> Self {
        Self::Random(value)
    }
}

impl From<ChunkError> for TerrainGenerationError {
    fn from(value: ChunkError) -> Self {
        Self::Chunk(value)
    }
}

/// The raw density samples and biome/noise intermediates for one chunk's 5×17×5 grid.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainDensityMap {
    /// 10×10 noise-resolution biome IDs, z-major.
    pub biome_ids: Vec<u8>,
    /// The original 5×5 biome blending kernel, encoded as Java `f32` values.
    pub biome_weights: [f32; 25],
    /// Density values in x-major, then z, then y order.
    pub density: Vec<f64>,
}

/// The exact 1.5.2 noise stack needed by the first Overworld density pass.
#[derive(Clone, Debug)]
pub struct LegacyOverworldGenerator {
    world_seed: i64,
    biome_source: BiomeSource,
    min_limit_noise: OctaveNoise,
    max_limit_noise: OctaveNoise,
    terrain_noise: OctaveNoise,
    surface_noise: OctaveNoise,
    depth_noise: OctaveNoise,
    carver: LegacyOverworldCarver,
}

impl LegacyOverworldGenerator {
    /// Builds the 1.5.2 Overworld RNG/noise constructor chain for a world seed.
    pub fn new(seed: i64, world_type: LegacyWorldType) -> Result<Self, TerrainGenerationError> {
        let mut random = JavaRandom::new(seed);
        let min_limit_noise = OctaveNoise::new(&mut random, 16)?;
        let max_limit_noise = OctaveNoise::new(&mut random, 16)?;
        let terrain_noise = OctaveNoise::new(&mut random, 8)?;
        // Surface noise is constructed between the terrain and density stacks.
        let surface_noise = OctaveNoise::new(&mut random, 4)?;
        let _scale_noise = OctaveNoise::new(&mut random, 10)?;
        let depth_noise = OctaveNoise::new(&mut random, 16)?;
        let _forest_noise = OctaveNoise::new(&mut random, 8)?;
        let carver = LegacyOverworldCarver::new()?;

        Ok(Self {
            world_seed: seed,
            biome_source: BiomeSource::new(seed, world_type),
            min_limit_noise,
            max_limit_noise,
            terrain_noise,
            surface_noise,
            depth_noise,
            carver,
        })
    }

    /// Generates the original 5×17×5 density lattice for a chunk coordinate.
    pub fn density_map_for_chunk(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<TerrainDensityMap, TerrainGenerationError> {
        let mut pending = self.begin_density_map(chunk_x, chunk_z)?;
        while !pending.is_complete() {
            self.advance_density_map(&mut pending, usize::MAX)?;
        }
        Ok(TerrainDensityMap {
            biome_ids: pending.biome_ids,
            biome_weights: pending.biome_weights,
            density: pending.density,
        })
    }

    fn begin_density_map(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<PendingDensityMap, TerrainGenerationError> {
        let biome_ids = self.biome_source.biome_ids(
            BiomeQuery::Noise,
            chunk_x.wrapping_mul(4).wrapping_sub(2),
            chunk_z.wrapping_mul(4).wrapping_sub(2),
            TERRAIN_WIDTH + BIOME_BORDER,
            TERRAIN_WIDTH + BIOME_BORDER,
        )?;
        Ok(PendingDensityMap {
            origin_x: chunk_x.wrapping_mul(4),
            origin_z: chunk_z.wrapping_mul(4),
            biome_ids,
            biome_weights: build_biome_weights(),
            depth_noise: zeroed_noise_area(TERRAIN_WIDTH, 1, TERRAIN_WIDTH)?,
            terrain_noise: zeroed_noise_area(TERRAIN_WIDTH, TERRAIN_HEIGHT, TERRAIN_WIDTH)?,
            min_limit: zeroed_noise_area(TERRAIN_WIDTH, TERRAIN_HEIGHT, TERRAIN_WIDTH)?,
            max_limit: zeroed_noise_area(TERRAIN_WIDTH, TERRAIN_HEIGHT, TERRAIN_WIDTH)?,
            density: zeroed_noise_area(TERRAIN_WIDTH, TERRAIN_HEIGHT, TERRAIN_WIDTH)?,
            pass: DensityGenerationPass::DepthNoise,
            cursor: 0,
        })
    }

    /// Advances density-noise inputs by X/Z columns, then composes density columns.
    /// Returns the number of bounded work units consumed.
    fn advance_density_map(
        &self,
        pending: &mut PendingDensityMap,
        work_budget: usize,
    ) -> Result<usize, TerrainGenerationError> {
        let mut remaining = work_budget;
        let mut processed = 0;
        while remaining > 0 {
            let stage_work = match pending.pass {
                DensityGenerationPass::DepthNoise
                | DensityGenerationPass::TerrainNoise
                | DensityGenerationPass::MinLimitNoise
                | DensityGenerationPass::MaxLimitNoise => DENSITY_COLUMNS,
                DensityGenerationPass::Compose => DENSITY_COLUMNS,
                DensityGenerationPass::Complete => break,
            };
            if pending.cursor == stage_work {
                pending.pass = match pending.pass {
                    DensityGenerationPass::DepthNoise => DensityGenerationPass::TerrainNoise,
                    DensityGenerationPass::TerrainNoise => DensityGenerationPass::MinLimitNoise,
                    DensityGenerationPass::MinLimitNoise => DensityGenerationPass::MaxLimitNoise,
                    DensityGenerationPass::MaxLimitNoise => DensityGenerationPass::Compose,
                    DensityGenerationPass::Compose => DensityGenerationPass::Complete,
                    DensityGenerationPass::Complete => break,
                };
                pending.cursor = 0;
                continue;
            }

            let x_index = pending.cursor / TERRAIN_WIDTH;
            let z_index = pending.cursor % TERRAIN_WIDTH;
            let noise_result = match pending.pass {
                DensityGenerationPass::DepthNoise => {
                    let start = pending.cursor;
                    self.depth_noise.generate_region_3d_xz_column_into(
                        pending.origin_x,
                        10,
                        pending.origin_z,
                        TERRAIN_WIDTH,
                        x_index,
                        1,
                        TERRAIN_WIDTH,
                        z_index,
                        200.0,
                        1.0,
                        200.0,
                        &mut pending.depth_noise[start..start + 1],
                    )
                }
                DensityGenerationPass::TerrainNoise => {
                    let start = pending.cursor * TERRAIN_HEIGHT;
                    self.terrain_noise.generate_region_3d_xz_column_into(
                        pending.origin_x,
                        0,
                        pending.origin_z,
                        TERRAIN_WIDTH,
                        x_index,
                        TERRAIN_HEIGHT,
                        TERRAIN_WIDTH,
                        z_index,
                        684.412 / 80.0,
                        684.412 / 160.0,
                        684.412 / 80.0,
                        &mut pending.terrain_noise[start..start + TERRAIN_HEIGHT],
                    )
                }
                DensityGenerationPass::MinLimitNoise => {
                    let start = pending.cursor * TERRAIN_HEIGHT;
                    self.min_limit_noise.generate_region_3d_xz_column_into(
                        pending.origin_x,
                        0,
                        pending.origin_z,
                        TERRAIN_WIDTH,
                        x_index,
                        TERRAIN_HEIGHT,
                        TERRAIN_WIDTH,
                        z_index,
                        684.412,
                        684.412,
                        684.412,
                        &mut pending.min_limit[start..start + TERRAIN_HEIGHT],
                    )
                }
                DensityGenerationPass::MaxLimitNoise => {
                    let start = pending.cursor * TERRAIN_HEIGHT;
                    self.max_limit_noise.generate_region_3d_xz_column_into(
                        pending.origin_x,
                        0,
                        pending.origin_z,
                        TERRAIN_WIDTH,
                        x_index,
                        TERRAIN_HEIGHT,
                        TERRAIN_WIDTH,
                        z_index,
                        684.412,
                        684.412,
                        684.412,
                        &mut pending.max_limit[start..start + TERRAIN_HEIGHT],
                    )
                }
                DensityGenerationPass::Compose => {
                    let local_x = pending.cursor / TERRAIN_WIDTH;
                    let local_z = pending.cursor % TERRAIN_WIDTH;
                    write_density_column(
                        &pending.biome_ids,
                        &pending.biome_weights,
                        &pending.depth_noise,
                        &pending.terrain_noise,
                        &pending.min_limit,
                        &pending.max_limit,
                        &mut pending.density,
                        local_x,
                        local_z,
                    )?;
                    pending.cursor += 1;
                    remaining -= 1;
                    processed += 1;
                    continue;
                }
                DensityGenerationPass::Complete => break,
            };
            noise_result?;
            pending.cursor += 1;
            remaining -= 1;
            processed += 1;
        }
        Ok(processed)
    }

    /// Interpolates the original 5×17×5 density lattice into a 16×16×128
    /// base terrain chunk. This is the vanilla terrain pass before biome
    /// surface replacement, bedrock, caves, and structures.
    ///
    /// Block bytes are laid out x-major, then z, then y, matching the 1.5.2
    /// chunk provider's legacy block array.
    pub fn base_block_ids_for_chunk(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<Vec<u8>, TerrainGenerationError> {
        let density_map = self.density_map_for_chunk(chunk_x, chunk_z)?;
        let mut blocks = Vec::new();
        blocks
            .try_reserve_exact(BASE_CHUNK_BLOCKS)
            .map_err(|_| TerrainGenerationError::AllocationFailed)?;
        blocks.resize(BASE_CHUNK_BLOCKS, AIR_ID);

        for work_index in 0..BASE_INTERPOLATION_WORK {
            let lattice_x = work_index / ((TERRAIN_WIDTH - 1) * 16);
            let lattice_z = (work_index / 16) % (TERRAIN_WIDTH - 1);
            let lattice_y = work_index % 16;
            write_base_density_cell(
                &density_map.density,
                &mut blocks,
                lattice_x,
                lattice_z,
                lattice_y,
            );
        }
        Ok(blocks)
    }

    /// Returns the 1.5.2 block-resolution biome IDs stored by a chunk.
    ///
    /// The returned 256 bytes are ordered z-major, with local X changing
    /// fastest, matching the legacy `Biomes` chunk array.
    pub fn biome_ids_for_chunk(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<Vec<u8>, TerrainGenerationError> {
        self.biome_source
            .biome_ids(
                BiomeQuery::Block,
                chunk_x.wrapping_mul(CHUNK_EDGE as i32),
                chunk_z.wrapping_mul(CHUNK_EDGE as i32),
                CHUNK_EDGE,
                CHUNK_EDGE,
            )
            .map_err(TerrainGenerationError::from)
    }

    /// Applies the original 1.5.2 biome surface replacer and bedrock pass to
    /// the interpolated base terrain.
    pub fn surface_block_ids_for_chunk(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<Vec<u8>, TerrainGenerationError> {
        self.surface_blocks_and_biomes_for_chunk(chunk_x, chunk_z)
            .map(|(blocks, _)| blocks)
    }

    fn surface_blocks_and_biomes_for_chunk(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<(Vec<u8>, Vec<u8>), TerrainGenerationError> {
        let mut blocks = self.base_block_ids_for_chunk(chunk_x, chunk_z)?;
        let block_biomes = self.biome_ids_for_chunk(chunk_x, chunk_z)?;
        let block_origin_x = chunk_x.wrapping_mul(CHUNK_EDGE as i32);
        let block_origin_z = chunk_z.wrapping_mul(CHUNK_EDGE as i32);
        let surface_noise = self.surface_noise.generate_region_3d(
            block_origin_x,
            block_origin_z,
            0,
            CHUNK_EDGE,
            CHUNK_EDGE,
            1,
            0.0625,
            0.0625,
            0.0625,
        )?;
        let mut random = JavaRandom::new(
            i64::from(chunk_x)
                .wrapping_mul(341_873_128_712)
                .wrapping_add(i64::from(chunk_z).wrapping_mul(132_897_987_541)),
        );

        // Java walks z outside and x inside. Keep that order so the shared
        // chunk-local RNG advances identically when the pass is sliced.
        for local_z in 0..CHUNK_EDGE {
            for local_x in 0..CHUNK_EDGE {
                write_surface_column(
                    &mut blocks,
                    &block_biomes,
                    &surface_noise,
                    &mut random,
                    local_x,
                    local_z,
                )?;
            }
        }
        Ok((blocks, block_biomes))
    }

    /// Starts terrain generation without synchronously building large noise
    /// regions. Density, surface noise, terrain, surface, and carvers advance
    /// through bounded work units.
    pub fn begin_chunk_generation(
        &mut self,
        position: ChunkPos,
    ) -> Result<PendingChunkGeneration, TerrainGenerationError> {
        position
            .block_origin()
            .map_err(|_| TerrainGenerationError::Chunk(ChunkError::ChunkCoordinateOutOfRange))?;
        let density = self.begin_density_map(position.x, position.z)?;
        let biome_ids = self.biome_ids_for_chunk(position.x, position.z)?;
        let surface_noise = zeroed_noise_area(CHUNK_EDGE, 1, CHUNK_EDGE)?;
        let mut blocks = Vec::new();
        blocks
            .try_reserve_exact(BASE_CHUNK_BLOCKS)
            .map_err(|_| TerrainGenerationError::AllocationFailed)?;
        blocks.resize(BASE_CHUNK_BLOCKS, AIR_ID);
        Ok(PendingChunkGeneration {
            position,
            blocks,
            biome_ids,
            density,
            surface_noise,
            surface_random: JavaRandom::new(
                i64::from(position.x)
                    .wrapping_mul(341_873_128_712)
                    .wrapping_add(i64::from(position.z).wrapping_mul(132_897_987_541)),
            ),
            pass: ChunkGenerationPass::Density,
            source_cursor: 0,
        })
    }

    /// Applies at most `work_budget` noise slices, terrain, surface, cave-source,
    /// or ravine-source units in original Java order. Zero is a no-op. Returns
    /// true only after the full chunk is ready for publication.
    pub fn advance_chunk_generation(
        &self,
        pending: &mut PendingChunkGeneration,
        work_budget: usize,
    ) -> Result<bool, TerrainGenerationError> {
        let side = (CARVER_RANGE as usize) * 2 + 1;
        let sources_per_pass = PendingChunkGeneration::source_chunks_per_pass();
        let mut remaining = work_budget;

        if work_budget == 0 {
            return Ok(pending.is_complete());
        }

        while remaining > 0 {
            match pending.pass {
                ChunkGenerationPass::Density => {
                    if pending.density.is_complete() {
                        pending.pass = ChunkGenerationPass::SurfaceNoise;
                        pending.source_cursor = 0;
                        continue;
                    }
                    let processed = self.advance_density_map(&mut pending.density, remaining)?;
                    if processed == 0 {
                        return Err(TerrainGenerationError::GenerationIncomplete);
                    }
                    remaining -= processed;
                }
                ChunkGenerationPass::SurfaceNoise => {
                    if pending.source_cursor == SURFACE_NOISE_WORK {
                        pending.pass = ChunkGenerationPass::BaseTerrain;
                        pending.source_cursor = 0;
                        continue;
                    }
                    let x_index = pending.source_cursor;
                    let plane_start = x_index * CHUNK_EDGE;
                    self.surface_noise.generate_region_3d_x_slice_into(
                        pending.position.x.wrapping_mul(CHUNK_EDGE as i32),
                        pending.position.z.wrapping_mul(CHUNK_EDGE as i32),
                        0,
                        CHUNK_EDGE,
                        x_index,
                        CHUNK_EDGE,
                        1,
                        0.0625,
                        0.0625,
                        0.0625,
                        &mut pending.surface_noise[plane_start..plane_start + CHUNK_EDGE],
                    )?;
                    pending.source_cursor += 1;
                    remaining -= 1;
                }
                ChunkGenerationPass::BaseTerrain => {
                    if pending.source_cursor == BASE_INTERPOLATION_WORK {
                        pending.pass = ChunkGenerationPass::Surface;
                        pending.source_cursor = 0;
                        continue;
                    }
                    let work_index = pending.source_cursor;
                    let lattice_x = work_index / ((TERRAIN_WIDTH - 1) * 16);
                    let lattice_z = (work_index / 16) % (TERRAIN_WIDTH - 1);
                    let lattice_y = work_index % 16;
                    write_base_density_cell(
                        &pending.density.density,
                        &mut pending.blocks,
                        lattice_x,
                        lattice_z,
                        lattice_y,
                    );
                    pending.source_cursor += 1;
                    remaining -= 1;
                }
                ChunkGenerationPass::Surface => {
                    if pending.source_cursor == SURFACE_REPLACEMENT_WORK {
                        pending.pass = ChunkGenerationPass::Caves;
                        pending.source_cursor = 0;
                        continue;
                    }
                    let local_z = pending.source_cursor / CHUNK_EDGE;
                    let local_x = pending.source_cursor % CHUNK_EDGE;
                    write_surface_column(
                        &mut pending.blocks,
                        &pending.biome_ids,
                        &pending.surface_noise,
                        &mut pending.surface_random,
                        local_x,
                        local_z,
                    )?;
                    pending.source_cursor += 1;
                    remaining -= 1;
                }
                ChunkGenerationPass::Caves | ChunkGenerationPass::Ravines => {
                    if pending.source_cursor == sources_per_pass {
                        pending.pass = if pending.pass == ChunkGenerationPass::Caves {
                            ChunkGenerationPass::Ravines
                        } else {
                            ChunkGenerationPass::Complete
                        };
                        pending.source_cursor = 0;
                        continue;
                    }
                    let source_x_offset = (pending.source_cursor / side) as i32 - CARVER_RANGE;
                    let source_z_offset = (pending.source_cursor % side) as i32 - CARVER_RANGE;
                    let source_x = pending.position.x.wrapping_add(source_x_offset);
                    let source_z = pending.position.z.wrapping_add(source_z_offset);
                    if pending.pass == ChunkGenerationPass::Caves {
                        self.carver.carve_cave_source_chunk(
                            self.world_seed,
                            source_x,
                            source_z,
                            pending.position.x,
                            pending.position.z,
                            &mut pending.blocks,
                            &pending.biome_ids,
                        )?;
                    } else {
                        self.carver.carve_ravine_source_chunk(
                            self.world_seed,
                            source_x,
                            source_z,
                            pending.position.x,
                            pending.position.z,
                            &mut pending.blocks,
                            &pending.biome_ids,
                        )?;
                    }
                    pending.source_cursor += 1;
                    remaining -= 1;
                }
                ChunkGenerationPass::Complete => break,
            }
        }
        advance_completed_chunk_pass(pending, sources_per_pass);
        Ok(pending.is_complete())
    }

    /// Publishes a completed chunk generation job into a requested ChunkStore
    /// slot. The store is untouched when the job is incomplete or mismatched.
    pub fn publish_chunk_generation(
        &self,
        chunks: &mut ChunkStore,
        handle: ChunkHandle,
        pending: &PendingChunkGeneration,
    ) -> Result<(), TerrainGenerationError> {
        if !pending.is_complete() {
            return Err(TerrainGenerationError::GenerationIncomplete);
        }
        if chunks.position(handle)? != pending.position {
            return Err(TerrainGenerationError::GenerationPositionMismatch);
        }
        if chunks.is_dirty(handle)? {
            return Err(TerrainGenerationError::Chunk(ChunkError::DirtyChunk));
        }
        let origin = pending
            .position
            .block_origin()
            .map_err(|_| TerrainGenerationError::Chunk(ChunkError::ChunkCoordinateOutOfRange))?;
        chunks.begin_chunk_load(handle)?;

        for local_x in 0..CHUNK_EDGE {
            for local_z in 0..CHUNK_EDGE {
                for y in 0..LEGACY_BASE_CHUNK_HEIGHT {
                    let index = (local_x * CHUNK_EDGE + local_z) * LEGACY_BASE_CHUNK_HEIGHT + y;
                    let block_id = pending.blocks[index];
                    if block_id == AIR_ID {
                        continue;
                    }
                    let block_position = BlockPos::new(
                        origin.x + local_x as i32,
                        y as i32,
                        origin.z + local_z as i32,
                    );
                    if let Err(error) = chunks.load_block(
                        handle,
                        block_position,
                        BlockState::from_raw(u16::from(block_id)),
                    ) {
                        let _ = chunks.fail_chunk_load(handle);
                        return Err(TerrainGenerationError::Chunk(error));
                    }
                }
            }
        }
        Ok(())
    }

    /// Synchronous compatibility wrapper over the resumable generation path.
    /// The legacy generator emits y=0..127; upper sections remain air.
    pub fn populate_chunk_store(
        &mut self,
        chunks: &mut ChunkStore,
        handle: ChunkHandle,
        position: ChunkPos,
    ) -> Result<(), TerrainGenerationError> {
        if chunks.position(handle)? != position {
            return Err(TerrainGenerationError::Chunk(ChunkError::ChunkNotResident));
        }
        if chunks.is_dirty(handle)? {
            return Err(TerrainGenerationError::Chunk(ChunkError::DirtyChunk));
        }
        let mut pending = self.begin_chunk_generation(position)?;
        while !self.advance_chunk_generation(&mut pending, usize::MAX)? {}
        self.publish_chunk_generation(chunks, handle, &pending)
    }
}

fn advance_completed_chunk_pass(pending: &mut PendingChunkGeneration, sources_per_pass: usize) {
    loop {
        let next_pass = match pending.pass {
            ChunkGenerationPass::Density if pending.density.is_complete() => {
                Some(ChunkGenerationPass::SurfaceNoise)
            }
            ChunkGenerationPass::SurfaceNoise if pending.source_cursor == SURFACE_NOISE_WORK => {
                Some(ChunkGenerationPass::BaseTerrain)
            }
            ChunkGenerationPass::BaseTerrain
                if pending.source_cursor == BASE_INTERPOLATION_WORK =>
            {
                Some(ChunkGenerationPass::Surface)
            }
            ChunkGenerationPass::Surface if pending.source_cursor == SURFACE_REPLACEMENT_WORK => {
                Some(ChunkGenerationPass::Caves)
            }
            ChunkGenerationPass::Caves if pending.source_cursor == sources_per_pass => {
                Some(ChunkGenerationPass::Ravines)
            }
            ChunkGenerationPass::Ravines if pending.source_cursor == sources_per_pass => {
                Some(ChunkGenerationPass::Complete)
            }
            _ => None,
        };
        let Some(next_pass) = next_pass else {
            return;
        };
        pending.pass = next_pass;
        pending.source_cursor = 0;
    }
}

#[allow(clippy::too_many_arguments)]
fn write_density_column(
    biome_ids: &[u8],
    weights: &[f32; 25],
    depth_noise: &[f64],
    terrain_noise: &[f64],
    min_limit: &[f64],
    max_limit: &[f64],
    density: &mut [f64],
    local_x: usize,
    local_z: usize,
) -> Result<(), TerrainGenerationError> {
    debug_assert_eq!(density.len(), DENSITY_GRID_SAMPLES);
    let biome_width = TERRAIN_WIDTH + BIOME_BORDER;
    if biome_width * (TERRAIN_WIDTH + BIOME_BORDER) != biome_ids.len() {
        return Err(TerrainGenerationError::InvalidBiomeArea);
    }
    let center_index = (local_z + 2) * biome_width + local_x + 2;
    let (center_height, _) = biome_terrain_properties(biome_ids[center_index]).ok_or(
        TerrainGenerationError::InvalidBiomeId(biome_ids[center_index]),
    )?;
    let mut variation_sum = 0.0_f32;
    let mut height_sum = 0.0_f32;
    let mut weight_sum = 0.0_f32;

    for neighbor_x in -2_i32..=2 {
        for neighbor_z in -2_i32..=2 {
            let biome_index = ((local_z as i32 + neighbor_z + 2) as usize) * biome_width
                + (local_x as i32 + neighbor_x + 2) as usize;
            let id = biome_ids[biome_index];
            let (base_height, height_variation) =
                biome_terrain_properties(id).ok_or(TerrainGenerationError::InvalidBiomeId(id))?;
            let weight_index = (neighbor_z + 2) as usize * 5 + (neighbor_x + 2) as usize;
            let mut neighbor_weight = weights[weight_index] / (base_height + 2.0);
            if base_height > center_height {
                neighbor_weight /= 2.0;
            }
            variation_sum += height_variation * neighbor_weight;
            height_sum += base_height * neighbor_weight;
            weight_sum += neighbor_weight;
        }
    }

    let average_variation = (variation_sum / weight_sum) * 0.9 + 0.1;
    let average_height = ((height_sum / weight_sum) * 4.0 - 1.0) / 8.0;
    let column_index = local_x * TERRAIN_WIDTH + local_z;
    let mut depth = depth_noise[column_index] / 8000.0;
    if depth < 0.0 {
        depth = -depth * 0.3;
    }
    depth = depth * 3.0 - 2.0;
    if depth < 0.0 {
        depth /= 2.0;
        if depth < -1.0 {
            depth = -1.0;
        }
        depth /= 1.4;
        depth /= 2.0;
    } else {
        if depth > 1.0 {
            depth = 1.0;
        }
        depth /= 8.0;
    }

    let adjusted_height = (f64::from(average_height) + depth * 0.2) * TERRAIN_HEIGHT as f64 / 16.0;
    let density_offset = TERRAIN_HEIGHT as f64 / 2.0 + adjusted_height * 4.0;
    let density_start = column_index * TERRAIN_HEIGHT;
    for local_y in 0..TERRAIN_HEIGHT {
        let mut vertical = (local_y as f64 - density_offset) * 12.0;
        vertical *= 128.0;
        vertical /= 128.0;
        vertical /= f64::from(average_variation);
        if vertical < 0.0 {
            vertical *= 4.0;
        }

        let density_index = density_start + local_y;
        let min_noise = min_limit[density_index] / 512.0;
        let max_noise = max_limit[density_index] / 512.0;
        let blend = (terrain_noise[density_index] / 10.0 + 1.0) / 2.0;
        let selected_noise = if blend < 0.0 {
            min_noise
        } else if blend > 1.0 {
            max_noise
        } else {
            min_noise + (max_noise - min_noise) * blend
        };
        let mut value = selected_noise - vertical;
        if local_y > TERRAIN_HEIGHT - 4 {
            let fade = ((local_y - (TERRAIN_HEIGHT - 4)) as f32 / 3.0) as f64;
            value = value * (1.0 - fade) + -10.0 * fade;
        }
        density[density_index] = value;
    }
    Ok(())
}

fn density_sample(density: &[f64], x: usize, z: usize, y: usize) -> f64 {
    density[(x * TERRAIN_WIDTH + z) * TERRAIN_HEIGHT + y]
}

fn write_base_density_cell(
    density: &[f64],
    blocks: &mut [u8],
    lattice_x: usize,
    lattice_z: usize,
    lattice_y: usize,
) {
    let mut lower_00 = density_sample(density, lattice_x, lattice_z, lattice_y);
    let mut lower_01 = density_sample(density, lattice_x, lattice_z + 1, lattice_y);
    let mut lower_10 = density_sample(density, lattice_x + 1, lattice_z, lattice_y);
    let mut lower_11 = density_sample(density, lattice_x + 1, lattice_z + 1, lattice_y);
    let step_y_00 =
        (density_sample(density, lattice_x, lattice_z, lattice_y + 1) - lower_00) * 0.125;
    let step_y_01 =
        (density_sample(density, lattice_x, lattice_z + 1, lattice_y + 1) - lower_01) * 0.125;
    let step_y_10 =
        (density_sample(density, lattice_x + 1, lattice_z, lattice_y + 1) - lower_10) * 0.125;
    let step_y_11 =
        (density_sample(density, lattice_x + 1, lattice_z + 1, lattice_y + 1) - lower_11) * 0.125;

    for sub_y in 0..8 {
        let step_x_00 = (lower_10 - lower_00) * 0.25;
        let step_x_01 = (lower_11 - lower_01) * 0.25;
        let mut x_00 = lower_00;
        let mut x_01 = lower_01;
        for sub_x in 0..4 {
            let step_z = (x_01 - x_00) * 0.25;
            let mut block_density = x_00 - step_z;
            for sub_z in 0..4 {
                block_density += step_z;
                let y = lattice_y * 8 + sub_y;
                let block_id = if block_density > 0.0 {
                    STONE_ID
                } else if y < SEA_LEVEL {
                    WATER_ID
                } else {
                    AIR_ID
                };
                let block_index = ((lattice_x * 4 + sub_x) * CHUNK_EDGE + lattice_z * 4 + sub_z)
                    * LEGACY_BASE_CHUNK_HEIGHT
                    + y;
                blocks[block_index] = block_id;
            }
            x_00 += step_x_00;
            x_01 += step_x_01;
        }
        lower_00 += step_y_00;
        lower_01 += step_y_01;
        lower_10 += step_y_10;
        lower_11 += step_y_11;
    }
}

fn write_surface_column(
    blocks: &mut [u8],
    biome_ids: &[u8],
    surface_noise: &[f64],
    random: &mut JavaRandom,
    local_x: usize,
    local_z: usize,
) -> Result<(), TerrainGenerationError> {
    let biome_id = biome_ids[local_z * CHUNK_EDGE + local_x];
    let surface = biome_surface_properties(biome_id)
        .ok_or(TerrainGenerationError::InvalidBiomeId(biome_id))?;
    let noise_index = local_x * CHUNK_EDGE + local_z;
    let depth = (surface_noise[noise_index] / 3.0 + 3.0 + random.next_double() * 0.25) as i32;
    let mut remaining = -1;
    let mut top_block_id = surface.top_block_id;
    let mut filler_block_id = surface.filler_block_id;

    for y in (0..LEGACY_BASE_CHUNK_HEIGHT).rev() {
        let block_index = (local_x * CHUNK_EDGE + local_z) * LEGACY_BASE_CHUNK_HEIGHT + y;
        if y <= random.next_int_bound(5)? as usize {
            blocks[block_index] = BEDROCK_ID;
            continue;
        }

        let block_id = blocks[block_index];
        if block_id == AIR_ID {
            remaining = -1;
            continue;
        }
        if block_id != STONE_ID {
            continue;
        }

        if remaining == -1 {
            if depth <= 0 {
                top_block_id = AIR_ID;
                filler_block_id = STONE_ID;
            } else if (SEA_LEVEL - 4..=SEA_LEVEL + 1).contains(&y) {
                top_block_id = surface.top_block_id;
                filler_block_id = surface.filler_block_id;
            }

            if y < SEA_LEVEL && top_block_id == AIR_ID {
                top_block_id = if surface.temperature < 0.15 {
                    ICE_ID
                } else {
                    WATER_ID
                };
            }

            remaining = depth;
            blocks[block_index] = if y >= SEA_LEVEL - 1 {
                top_block_id
            } else {
                filler_block_id
            };
        } else if remaining > 0 {
            remaining -= 1;
            blocks[block_index] = filler_block_id;
            if remaining == 0 && filler_block_id == SAND_ID {
                remaining = random.next_int_bound(4)?;
                filler_block_id = SANDSTONE_ID;
            }
        }
    }
    Ok(())
}

fn build_biome_weights() -> [f32; 25] {
    let mut weights = [0.0; 25];
    for dx in -2_i32..=2 {
        for dz in -2_i32..=2 {
            let squared_distance = (dx * dx + dz * dz) as f32;
            let denominator = libm::sqrtf(squared_distance + 0.2);
            weights[(dz + 2) as usize * 5 + (dx + 2) as usize] = 10.0 / denominator;
        }
    }
    weights
}

fn zeroed_noise_area(
    size_x: usize,
    size_y: usize,
    size_z: usize,
) -> Result<Vec<f64>, NoiseGenerationError> {
    let count = size_x
        .checked_mul(size_y)
        .and_then(|value| value.checked_mul(size_z))
        .filter(|value| *value <= 65_536)
        .ok_or(NoiseGenerationError::AreaTooLarge)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(count)
        .map_err(|_| NoiseGenerationError::AllocationFailed)?;
    output.resize(count, 0.0);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::{
        BASE_INTERPOLATION_WORK, ChunkGenerationPass, DENSITY_PREPARATION_WORK,
        LegacyOverworldGenerator, SURFACE_NOISE_WORK, SURFACE_REPLACEMENT_WORK,
    };
    use crate::world::ChunkPos;
    use crate::worldgen::LegacyWorldType;

    #[test]
    fn sliced_pre_carver_chunk_matches_synchronous_surface_path() {
        let position = ChunkPos::new(-4, -7);
        let mut expected_generator =
            LegacyOverworldGenerator::new(-987_654_321, LegacyWorldType::Default).unwrap();
        let (expected_blocks, expected_biomes) = expected_generator
            .surface_blocks_and_biomes_for_chunk(position.x, position.z)
            .unwrap();

        let mut generator =
            LegacyOverworldGenerator::new(-987_654_321, LegacyWorldType::Default).unwrap();
        let mut pending = generator.begin_chunk_generation(position).unwrap();
        let pre_carver_work = DENSITY_PREPARATION_WORK
            + SURFACE_NOISE_WORK
            + BASE_INTERPOLATION_WORK
            + SURFACE_REPLACEMENT_WORK;
        assert!(
            !generator
                .advance_chunk_generation(&mut pending, pre_carver_work)
                .unwrap()
        );
        assert_eq!(pending.pass, ChunkGenerationPass::Caves);
        assert_eq!(
            pending
                .blocks
                .iter()
                .zip(&expected_blocks)
                .position(|(actual, expected)| actual != expected),
            None,
            "first block mismatch before carvers"
        );
        assert_eq!(pending.biome_ids, expected_biomes);
    }

    #[test]
    fn density_noise_uses_a_smaller_recommended_frame_budget() {
        let position = ChunkPos::new(0, 0);
        let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
        let mut pending = generator.begin_chunk_generation(position).unwrap();
        assert_eq!(pending.recommended_work_budget(64), 4);

        assert!(
            !generator
                .advance_chunk_generation(&mut pending, 64)
                .unwrap()
        );
        assert_eq!(pending.recommended_work_budget(64), 4);
        assert!(
            !generator
                .advance_chunk_generation(&mut pending, 64)
                .unwrap()
        );
        assert_eq!(pending.pass, ChunkGenerationPass::SurfaceNoise);
        assert_eq!(pending.recommended_work_budget(64), 64);
    }
}
