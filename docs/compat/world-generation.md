# World generation status

RustCraft's generated Overworld chunks currently use the 1.5.2 biome layers,
density interpolation, biome surface replacement, cave carvers, and ravine
carvers. The stages run cooperatively before a chunk is published. This is a
base-terrain slice: it does not yet run the vanilla structure or natural
population pass, so new worlds do not yet have the Java tree, ore, lake, and
vegetation distribution.

## Population ordering evidence

The pinned 1.5.2 server's mapped `OverworldChunkGenerator.populate` method
(`acy.a(abt,int,int)` in the verified binary) establishes one shared Java
`Random` for a source chunk. It derives two odd multipliers from `nextLong()`,
then seeds that RNG with
`(chunkX * multiplierX + chunkZ * multiplierZ) XOR worldSeed`, using Java
signed-long wraparound. It calls the structure generators first, then the
water/lava lake and dungeon attempts, the selected biome decorator, and finally
the 16×16 snow/ice update pass. The decorator itself starts its ore sequence,
then sand/clay/gravel patches and biome-selected trees before later plants.

The Rust core now has oracle-checked population seed derivation and an isolated
oak/birch tree-feature kernel. Both are tested against outputs from the local,
hash-verified 1.5.2 server JAR. The tree kernel stages cross-chunk block writes
and rejects unavailable neighbor data instead of treating it as air.

Neither addition is connected to runtime chunk generation yet. They do not
change the blocks in a playable world or the current PSP EBOOT. Tree placement
must wait for the prior RNG-consuming population stages and source-chunk write
ordering; directly inserting trees after ravines would produce incorrect seed
compatibility. Structures, lakes, dungeons, ores, vegetation, snow/ice, saved
population state, and population-aware streaming remain incomplete.

## Evidence

- Private pinned-server mapping, bytecode, and oracle records are kept under
  `.agent-private/oracle/1.5.2/worldgen-population/`.
- Host fixtures: `crates/game-core/tests/fixtures/mc152-population-seeds-v1.tsv`
  and `crates/game-core/tests/fixtures/mc152-tree-feature-v1.tsv`.
- Host checks: `cargo test --offline --locked -p rustcraft-core` in debug and
  release, plus strict Clippy and formatting checks.
- The last EBOOT and PPSSPP results describe base terrain only; see the current
  world-generation checkpoint in `STATUS.md`. No physical PSP generation
  performance result is claimed here.

## Next implementation slice

Continue the original 1.5.2 population call chain from its first stage. Build
the deterministic feature-stage trace and implement earlier structure and
decoration stages in order, preserving the shared RNG state. Add runtime
population only once source-chunk dependencies, boundary writes, and persisted
population flags can be represented without publishing partial results.
