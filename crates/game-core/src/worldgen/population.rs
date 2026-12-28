//! Exact 1.5.2 Overworld population seeding primitives.
//!
//! Feature ordering is intentionally orchestrated separately: the vanilla
//! population pass shares one RNG across structures, lakes, dungeons, biome
//! decoration, and surface freezing.

use crate::java_compat::JavaRandom;

/// The source-chunk seed multipliers used by Java's `MapGenBase`/`acw.place`.
///
/// This is separate from the odd-multiplier seed used by Overworld population.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MapGeneratorSourceSeed {
    world_seed: i64,
    multiplier_x: i64,
    multiplier_z: i64,
}

impl MapGeneratorSourceSeed {
    /// Derives the two raw Java `nextLong` multipliers once per world seed.
    pub fn new(world_seed: i64) -> Self {
        let mut random = JavaRandom::new(world_seed);
        Self {
            world_seed,
            multiplier_x: random.next_long(),
            multiplier_z: random.next_long(),
        }
    }

    /// Returns the signed-wrapping seed for one source chunk.
    pub fn for_source_chunk(self, source_x: i32, source_z: i32) -> i64 {
        i64::from(source_x).wrapping_mul(self.multiplier_x)
            ^ i64::from(source_z).wrapping_mul(self.multiplier_z)
            ^ self.world_seed
    }

    /// Creates the independent Java RNG used for one source chunk.
    pub fn random_for_source_chunk(self, source_x: i32, source_z: i32) -> JavaRandom {
        JavaRandom::new(self.for_source_chunk(source_x, source_z))
    }
}

/// The per-chunk random seed used by the 1.5.2 Overworld population pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverworldPopulationSeed {
    pub multiplier_x: i64,
    pub multiplier_z: i64,
    pub seed: i64,
}

/// Derives the population RNG seed used by the 1.5.2 Overworld chunk generator.
///
/// Java signed-long overflow and truncating division are preserved. The
/// returned `seed` can initialize the single shared RNG used by the complete
/// population sequence for this source chunk.
pub fn overworld_population_seed(
    world_seed: i64,
    chunk_x: i32,
    chunk_z: i32,
) -> OverworldPopulationSeed {
    let mut random = JavaRandom::new(world_seed);
    let multiplier_x = odd_population_multiplier(random.next_long());
    let multiplier_z = odd_population_multiplier(random.next_long());
    let seed = (i64::from(chunk_x)
        .wrapping_mul(multiplier_x)
        .wrapping_add(i64::from(chunk_z).wrapping_mul(multiplier_z)))
        ^ world_seed;

    OverworldPopulationSeed {
        multiplier_x,
        multiplier_z,
        seed,
    }
}

impl OverworldPopulationSeed {
    /// Creates the shared 1.5.2 Java-compatible RNG for this chunk's pass.
    pub const fn random(self) -> JavaRandom {
        JavaRandom::new(self.seed)
    }
}

fn odd_population_multiplier(value: i64) -> i64 {
    (value / 2).wrapping_mul(2).wrapping_add(1)
}

use super::{
    carver::LegacyOverworldCarver,
    ore::{
        OreBlockAccess, OreVeinError, STANDARD_ORE_ATTEMPTS, generate_standard_ore_stage,
        standard_ore_attempt,
    },
    tree::{LegacyTreeKind, TreeBlockAccess, TreeFeatureError, generate_tree},
};
use crate::{
    blocks::{BlockState, LegacyBlockId},
    chunks::{BlockQuery, ChunkBlockWrite, ChunkError, ChunkHandle, ChunkStore},
    world::{BlockPos, ChunkPos},
};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PopulationError {
    Chunk(ChunkError),
    Tree(TreeFeatureError),
    Ore(OreVeinError),
    StaleSquare,
    InvalidWrite,
    AllocationFailed,
}

impl From<ChunkError> for PopulationError {
    fn from(value: ChunkError) -> Self {
        Self::Chunk(value)
    }
}

/// A bounded transaction over one resident 2x2 footprint. The caller supplies
/// the RNG at the proper stage of the shared sequence and owns eligibility.
/// No stage here sets TerrainPopulated or commits an incomplete decoration pass.
pub struct PopulationBatch {
    target: ChunkPos,
    handles: [ChunkHandle; 4],
    revisions: [u64; 4],
    writes: Vec<ChunkBlockWrite>,
}

impl PopulationBatch {
    pub fn begin(chunks: &ChunkStore, target: ChunkPos) -> Result<Option<Self>, ChunkError> {
        let Some(handles) = chunks.population_chunk_square(target)? else {
            return Ok(None);
        };
        let mut revisions = [0; 4];
        for (revision, handle) in revisions.iter_mut().zip(handles) {
            *revision = chunks.revision(handle)?;
        }
        Ok(Some(Self {
            target,
            handles,
            revisions,
            writes: Vec::new(),
        }))
    }

    fn validate(&self, chunks: &ChunkStore) -> Result<(), PopulationError> {
        if chunks.population_chunk_square(self.target)? != Some(self.handles) {
            return Err(PopulationError::StaleSquare);
        }
        for (handle, revision) in self.handles.into_iter().zip(self.revisions) {
            if chunks.revision(handle)? != revision {
                return Err(PopulationError::StaleSquare);
            }
        }
        Ok(())
    }

    fn index(&self, pos: BlockPos) -> Option<usize> {
        let chunk = pos.chunk();
        let x = chunk.x.checked_sub(self.target.x)?;
        let z = chunk.z.checked_sub(self.target.z)?;
        ((0..2).contains(&x) && (0..2).contains(&z) && (0..256).contains(&pos.y))
            .then(|| (x + 2 * z) as usize)
    }

    fn lookup(&self, pos: BlockPos) -> Result<usize, usize> {
        self.writes
            .binary_search_by_key(&(pos.y, pos.z, pos.x), |w| {
                (w.position.y, w.position.z, w.position.x)
            })
    }

    // Validate the whole stage before altering the overlay or consuming RNG.
    fn merge(
        &mut self,
        writes: impl ExactSizeIterator<Item = (BlockPos, u8, u8)> + Clone,
    ) -> Result<(), PopulationError> {
        if writes
            .clone()
            .any(|(pos, _, meta)| self.index(pos).is_none() || meta > 15)
        {
            return Err(PopulationError::InvalidWrite);
        }
        self.writes
            .try_reserve(writes.len())
            .map_err(|_| PopulationError::AllocationFailed)?;
        for (pos, id, meta) in writes {
            let state = BlockState::new(
                LegacyBlockId::new(u16::from(id)).expect("byte block ID"),
                meta,
            )
            .expect("validated metadata");
            let entry = ChunkBlockWrite::new(pos, state);
            match self.lookup(pos) {
                Ok(i) => self.writes[i] = entry,
                Err(i) => self.writes.insert(i, entry),
            }
        }
        Ok(())
    }

    pub fn stage_tree(
        &mut self,
        chunks: &ChunkStore,
        kind: LegacyTreeKind,
        random: &mut JavaRandom,
        origin: BlockPos,
    ) -> Result<bool, PopulationError> {
        self.validate(chunks)?;
        let mut next = *random;
        let tree = generate_tree(
            kind,
            &mut next,
            origin,
            &PopulationView {
                batch: self,
                chunks,
            },
        )
        .map_err(PopulationError::Tree)?;
        self.merge(
            tree.writes
                .iter()
                .map(|w| (w.position, w.block_id, w.metadata)),
        )?;
        *random = next;
        Ok(tree.placed)
    }

    /// Transfer exclusive ownership until the entire stage is ready. Dropping
    /// an interrupted job cannot publish part of a vein or advance caller RNG.
    pub fn begin_ores(self, random: JavaRandom) -> PendingOreStage {
        PendingOreStage {
            batch: self,
            random,
            attempted: 0,
        }
    }

    pub fn pending_writes(&self) -> &[ChunkBlockWrite] {
        &self.writes
    }

    pub fn stage_ores(
        &mut self,
        chunks: &ChunkStore,
        math: &LegacyOverworldCarver,
        random: &mut JavaRandom,
    ) -> Result<u16, PopulationError> {
        self.validate(chunks)?;
        let mut next = *random;
        let ores = generate_standard_ore_stage(
            math,
            &mut next,
            self.target.x,
            self.target.z,
            &PopulationView {
                batch: self,
                chunks,
            },
        )
        .map_err(PopulationError::Ore)?;
        self.merge(
            ores.writes
                .iter()
                .map(|w| (w.position, w.block_id, w.metadata)),
        )?;
        *random = next;
        Ok(ores.attempted_veins)
    }

    pub fn commit(self, chunks: &mut ChunkStore) -> Result<usize, PopulationError> {
        self.validate(chunks)?;
        Ok(chunks.set_blocks_atomic(&self.writes)?)
    }
}

struct PopulationView<'a> {
    batch: &'a PopulationBatch,
    chunks: &'a ChunkStore,
}

impl PopulationView<'_> {
    fn read(&self, position: BlockPos) -> Option<u8> {
        // Vein ellipsoids can extend below bedrock. Vertical out-of-world
        // reads are air, unlike horizontal reads into a missing neighbor.
        if !(0..256).contains(&position.y) {
            return Some(0);
        }
        let index = self.batch.index(position)?;
        let state = if let Ok(i) = self.batch.lookup(position) {
            self.batch.writes[i].state
        } else {
            let BlockQuery::Loaded(state) = self
                .chunks
                .resident_block(self.batch.handles[index], position)
                .ok()?
            else {
                return None;
            };
            state
        };
        u8::try_from(state.legacy_id().raw()).ok()
    }
}
impl TreeBlockAccess for PopulationView<'_> {
    fn block_id_at(&self, position: BlockPos) -> Option<u8> {
        self.read(position)
    }
}
impl OreBlockAccess for PopulationView<'_> {
    fn block_id_at(&self, position: BlockPos) -> Option<u8> {
        self.read(position)
    }
}

/// Work budget is measured in whole vein attempts, not milliseconds.
pub struct PendingOreStage {
    batch: PopulationBatch,
    random: JavaRandom,
    attempted: usize,
}

impl PendingOreStage {
    pub fn attempted(&self) -> usize {
        self.attempted
    }

    pub fn advance(
        &mut self,
        chunks: &ChunkStore,
        math: &LegacyOverworldCarver,
        budget: usize,
    ) -> Result<bool, PopulationError> {
        self.batch.validate(chunks)?;
        let end = self
            .attempted
            .saturating_add(budget)
            .min(STANDARD_ORE_ATTEMPTS);
        while self.attempted < end {
            let mut next = self.random;
            let vein = standard_ore_attempt(
                math,
                &mut next,
                self.batch.target.x,
                self.batch.target.z,
                self.attempted,
                &PopulationView {
                    batch: &self.batch,
                    chunks,
                },
            )
            .map_err(PopulationError::Ore)?;
            self.batch.merge(
                vein.writes
                    .iter()
                    .map(|w| (w.position, w.block_id, w.metadata)),
            )?;
            self.random = next;
            self.attempted += 1;
        }
        Ok(self.attempted == STANDARD_ORE_ATTEMPTS)
    }

    pub fn finish(self) -> Option<(PopulationBatch, JavaRandom)> {
        (self.attempted == STANDARD_ORE_ATTEMPTS).then_some((self.batch, self.random))
    }
}
