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

The Rust core now has oracle-checked population seed derivation, detached
oak/birch tree, ore-vein, and lake feature kernels, the water/lava lake attempt
stage from `OverworldChunkGenerator.populate`, and the complete eight feature
calls in the decorator's `placeVeins` stage. They are tested against outputs
from the local, hash-verified 1.5.2 server JAR. Feature writes are detached,
cross-chunk coordinates are retained, and unavailable neighbor data is
rejected instead of being treated as air. The lake-stage trace includes a
case where a water lake overlaps the later lava lake, so the second feature
reads staged water-lake writes.

The lake-stage entry point expects the shared RNG after structure generation
and the village-result flag from that stage. Its controlled fixtures exercise
both village outcomes but do not run mineshaft, village, stronghold, or temple
generation. Dungeon attempts and later biome decoration/snow stages are not
included. These are verified kernels and stage slices only; they are not
connected to runtime and do not change the playable world or current PSP EBOOT.
Structures, dungeon attempts, sand/clay/gravel patches, biome-selected
vegetation, snow/ice, saved population state, and population-aware streaming
remain incomplete.

## Evidence

- Private pinned-server mapping, bytecode, and oracle records are kept under
  `.agent-private/oracle/1.5.2/worldgen-population/`.
- Host fixtures: `crates/game-core/tests/fixtures/mc152-population-seeds-v1.tsv`,
  `mc152-tree-feature-v1.tsv`, `mc152-lake-feature-v1.tsv`, and
  `mc152-lake-stage-v1.tsv`.
- Host checks: `cargo test --offline --locked -p rustcraft-core` in debug and
  release, plus strict Clippy and formatting checks.
- The last EBOOT and PPSSPP results describe base terrain only; see the current
  world-generation checkpoint in `STATUS.md`. No physical PSP generation
  performance result is claimed here.

## Next implementation slice

Continue the original 1.5.2 population call chain. Implement and trace the
structure generators and dungeon attempts before connecting lake or ore
stages to runtime. Then represent bounded cross-chunk writes, source-chunk
ordering, and persisted population completion without publishing partial
results.
