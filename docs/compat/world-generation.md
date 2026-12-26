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
oak/birch tree, ore-vein, lake, and dungeon feature kernels, the water/lava
lake-attempt stage from `OverworldChunkGenerator.populate`, and the complete
eight feature calls in the decorator's `placeVeins` stage. The dungeon kernel
stages room blocks, up to two chests and their loot, stored book enchantments,
and the spawner entity. Its 65 controlled traces match the local, hash-verified
1.5.2 server JAR, including final RNG values. The rare golden-apple loot branch
is implemented from mapped bytecode but has not yet been hit by a fixture.
Feature writes are detached, cross-chunk coordinates are retained, and
unavailable neighbor data is rejected instead of being treated as air. The
lake-stage trace includes a case where a water lake overlaps the later lava
lake, so the second feature reads staged water-lake writes.

The common `MapGenBase` source-chunk RNG is now represented separately from
population seeding. It keeps the two raw world-seed `nextLong` multipliers and
reproduces signed-long source-chunk seeds. The cave and ravine passes use this
shared primitive; eight signed and boundary-coordinate vectors match the
Java-compatible oracle, while the existing full carver traces remain unchanged.

The mineshaft source-chunk candidate predicate is now implemented as a
detached kernel. It consumes the `StructureFeature` skip draw, then matches
the original 1% chance and distance-based check. 660 controlled vectors,
including signed extremes and successful candidates, match the verified server.
The shared source-window iterator also matches the 17×17, x-major/z-minor
`MapGenBase` order. Its mineshaft scan matches 21 candidate outputs across 15
controlled windows and returns each source RNG at the state needed to begin a
start. This does not construct a mineshaft start or place any of its pieces.

Detached Java 1.5.2 placement kernels now cover stairs, low/tall crossings,
corridors, and rooms. The room fixture matches three controlled traces with
1,843 final block writes and 11 entrance bounds. Room host tests also cover
chunk clipping, liquid-shell rejection, missing world data, and invalid bounds.
Corridor traces cover four directions, rail/web branches, torches, and the
CaveSpider spawner block. A separate 14-case entity fixture now matches chest-
minecart positions, sparse inventories, item stacks, enchanted-book data,
spawner position/entity ID, final block writes, and final RNG. Two cases sample
the enchanted-book loot entry, covering variable and fixed enchantment levels.
The outputs remain detached: runtime spawning,
complete spawner simulation/persistence, and population integration are not
implemented.

The topology fixture now covers all six preserved Java start vectors (718
pieces). The final divergence was traced to the source-distance guard: Java
passes the original room through every descendant expansion and measures the
80-block limit from that room, while Rust had measured it from the currently
expanding piece. Using the start room as the fixed anchor makes all six graphs
match in piece order, metadata, bounds, and final RNG. This is scoped oracle
coverage only; topology is still detached from runtime population.

The original 1.5.2 Anvil writer saves generated structure pieces as ordinary
section blocks and stores the `TerrainPopulated` flag; it does not write a
separate structure-start NBT record. The start map is rebuilt from deterministic
source chunks. Population completion and safe cross-chunk placement still need
runtime support.

The mineshaft structure-placement stage has a controlled Java trace for a
real source start and the shared per-chunk population RNG. Rust composes its
room, corridor, crossing, and stair planners in Java piece order, applies each
piece to a staged read overlay, and returns a unique last-write-wins batch.
One target clip matches all 521 final Java block states and the post-placement
RNG; the same batch commits atomically across four resident chunks and
invalidates their lighting. The trace also exposed valid five-block corridors
created when Java shortens a colliding corridor candidate.

A second controlled trace covers three mineshaft starts intersecting target
`(90,-77)`. The original `StructureFeature` iterates the starts in its
`HashMap.values()` order, which differs from source-chunk discovery order.
Rust's multi-start planner consumes that supplied order, shares population RNG
across starts, exposes earlier writes to later starts, and returns one atomic
batch. It matches all 293 final Java block states, the post-placement RNG, and
the one spawned chest minecart effect for this fresh three-entry Java map.
These are detached host/core slices; they are not runtime population.

The multi-start fixture models only the three starts discovered in this
controlled neighborhood and a fresh Java map. Runtime still does not rebuild
the complete structure-map contents or insertion history as chunks are
generated and reloaded. The map-order code below is a detached data-structure
model, not the runtime's structure map.

A bounded map-order model now covers the observed JDK 8 `HashMap<Long, V>`
linked-bin behavior. The original `MapGenBase` scan was run over the same
40×40 destination chunk set in three traversal orders. Each history discovered
38 starts and grew the default table to 64 buckets; the three final iteration
orders differed. Rust matches all three insertion/iteration traces, including
colliding linked bins and resize splits. The model explicitly reports an
unsupported tree-bin insertion instead of returning a guessed order. It is
still detached from runtime, and these controlled traversals do not establish
the actual map history used by streamed or reloaded worlds.

A route-specific fixture follows the RustCraft radius-two `ChunkWindow` order:
a 5×5 seed-3 start, then 100 one-chunk center shifts east, south, west, and
north. Feather-mapped 1.5.2 bytecode shows that `ServerChunkCache` calls the
generator's `placeStructures` method after a successful Anvil read; the
Overworld generator then runs the mineshaft `MapGenBase` scan. The private Java
oracle therefore invokes that original scan for all 2,025 stream loads,
including the 25 coordinates loaded again on returning to the start. There
are 2,000 unique destination coordinates. Repeated scans add no map entries,
and their final iteration order is identical to a trace that omits those
repeats. Java inserts 61 starts; its table reaches 128 buckets, with a longest
bin of 3 and no tree bins. Rust replays the same `ChunkWindow` plan, source
scan, and bounded map model against all six snapshots, including insertions
and `values()` order. This remains a bounded seed and route; tree-bin behavior
is unsupported outside this measured case, and the structure map is still
detached from runtime population. The original provider's actual filesystem
load call was not instrumented end-to-end.

In 1.5.2 the structure call clips to `[chunkX*16+8 .. chunkX*16+23]` and the
matching Z interval, which can touch four block chunks. The original chunk
population callback waits until the three east/south neighbors are available.
`ChunkStore::population_chunk_square` now resolves those four handles in
target/east/south/southeast order without allocating, and reports no result
until every chunk has published block data. It accepts generated chunks from
`AwaitingPopulation` onward and rejects missing, requested, loading, generating,
or failed chunks. This is a readiness primitive only: no feature queue invokes
it yet, and it does not set `TerrainPopulated` or publish partial population.
The complete ordered transaction is still not wired into streamed or saved
worlds.

The lake-stage entry point expects the shared RNG after structure generation
and the village-result flag from that stage. Its controlled fixtures exercise
both village outcomes but do not run mineshaft, village, stronghold, or temple
generation. The dungeon feature is verified independently; the eight dungeon
attempts at the population stage are not composed yet. These are verified
kernels and stage slices only; they are not connected to runtime and do not
change the playable world or current PSP EBOOT. Structures, dungeon attempts,
the remaining biome decoration and snow/ice stages, saved population state,
and population-aware streaming remain incomplete.

The Village source-candidate kernel now matches the pinned Java 1.5.2 server
over 16,641 source coordinates for seed `1522013`, including negative spacing
regions. It reproduces the 32-chunk region mapping, 8-chunk minimum separation,
seeded candidate selection, and the plains/desert biome gate using the same
generation-resolution biome lookup. The scan contains one accepted candidate
at `(-42, 51)`. This does not construct Village starts or pieces, update the
Java structure map, place blocks/entities, or affect runtime generation.

The next Village-start prerequisite is its weighted piece registry. Rust now
reproduces the nine registered class IDs, each size-dependent inclusive count
range, and removal of entries whose rolled maximum is zero. A standalone
oracle compares 35 seed/size pairs (294 surviving weight rows) and the Java
RNG state after all rolls. That registry alone does not construct Village
components; the captured live-server start trace is a private reference for
the construction and expansion stage.

The detached first-ticket kernel now reproduces the original ordered weighted
scan for 256 controlled Java-server chooser calls. Each trace records the
original `nextInt(91)` draw, and the Rust scan maps it through the nine class
weights in list order; the fixture covers all nine first-ticket classes.
Exhausted entries remain in the sum and can receive a rejected ticket, while
an unlimited entry is available only after another positive-limit entry keeps
the chooser active. The Java factory's eventual returned component is recorded
separately: constructors can reject candidates, so this slice does not claim
to reproduce retries, piece construction, graph expansion, or final Village
topology. It remains detached from runtime population.

The start-bootstrap kernel now composes the source-chunk seed, the
unconditional structure skip draw, the size-dependent weight registry, and the
root direction draw. Its controlled seed-`1522013` fixture for source chunk
`(-42, 51)` matches the verified server's size-zero registry (total weight 48),
root direction, and following RNG state. This reaches the Village start's RNG
prefix but does not construct its root bounds, roads, buildings, or terrain
placement.

The chooser control-flow kernel now covers the five weighted attempts from the
verified `ahb.c` bytecode: exhausted/previous rows end an attempt, a null
factory continues scanning later rows with the same ticket, successful rows
increment and leave the list at their maximum, and the `ahf` fallback runs
after attempt five. Four host tests cover these branches and Java RNG draw
consumption. Concrete class factories, recursive candidate boxes, full
environment checks, and the complete Village graph still require
implementations and direct differential fixtures.

The root/initial-road geometry slice now builds the Village root and its four initial road
bounds from the saved start bootstrap, before `StructureStart` height alignment.
For seed `1522013` and source chunk `(-42, 51)`, a pinned-server fixture matches
the root plus west/east/north/south road boxes, road order, four bounded RNG
draws, and the following queue-selection draw. The biome query remains an
injected predicate, and this initial geometry pass does not implement the
biome source, block placement, or runtime population. The detached expansion
slice below now covers four queued roads on this controlled graph; it is not
complete recursive Village generation.

The first queued-road expansion is now a separate detached slice. For the same
seed/source, Rust selects the east road, places the `ahl`, `ahe`, `ahj`, and
`ahc` component boxes, adds the north continuation road, and leaves the RNG at
the next queue selection (`nextInt(4) = 3`), matching the preserved full Java
start trace. The pinned fixture also covers the constructors' hidden
`nextBoolean` draw and exact component order. Remaining unimplemented building
factories return explicit unsupported errors; the operation stages its state
so those errors cannot partially consume RNG or mutate the graph. The
continuation's biome query center/radius follows the original bytecode; its
accepted result is injected and is implied by the road present in the captured
trace. This is one controlled vector, not a complete recursive graph or a
runtime change.

The same vector now covers the next queued north road. Its accepted children
are `ahe`, the `ahf` fallback, `ahi`, and `ahj`; both hidden `nextBoolean`
draws and the following `nextInt(3)=1` queue selection match the full Java
trace. The road branch attempted by that expansion shortens against the
`ahi` component and is rejected before biome lookup.

The third queued-road step consumes the saved `BOUND 52` selection, accepts
`ahi`, `ahe`, `ahi`, and `ahj`, and matches the next queue selection at
`BOUND 71`. The fourth step consumes that selection and accepts `ahi` and
`ahd`, including the four constructor draws. It reaches one biome query at
`(-652, 850)` with radius `17`; the callback is injected as false because the
captured completed graph contains no branch road there. That callback result
is inferred from the graph, not directly captured from Java's biome manager.
The fifth queue entry (`BOUND 90 = nextInt(1)=0`) drains the last road without
adding a piece or making a biome query. Its 13 offset draws match through
`BOUND 103`. Bytecode identifies `BOUND 104..117` as `aha.<init>` selecting
from `ahm.i` after the road list `ahm.j` is empty; the list sizes descend from
14 to 1. This is a second pending-component queue, not the height-alignment
draw.

The shared `StructureStart` height transform is implemented as a detached
operation over a completed set of piece boxes. For the pinned graph, Java's
pre-ground bounds are Y=64..82 and the aligned bounds are Y=15..33. The exact
bytecode and these observed bounds imply `nextInt(33)=13` and a common Y shift
of -49 for `verticalOffset=10`. The host fixture applies that draw to all 20
boxes. It uses a controlled Rust JavaRandom seed that produces 13; it does not
claim to replay the original start RNG state. The original trace records only
`nextInt(bound)`: bounded-only replay first diverges at BOUND 24 because a
`nextBoolean` between BOUND 23 and 24 is omitted. Full RNG continuity and
runtime integration remain incomplete. Other Village classes and seeds,
direct biome-source results, terrain placement, and runtime population also
remain incomplete.

## Evidence

- Private pinned-server mapping, bytecode, and oracle records are kept under
  `.agent-private/oracle/1.5.2/worldgen-population/`.
- Host fixtures: `crates/game-core/tests/fixtures/mc152-population-seeds-v1.tsv`,
  `mc152-tree-feature-v1.tsv`, `mc152-lake-feature-v1.tsv`,
  `mc152-lake-stage-v1.tsv`, `mc152-dungeon-feature-v1.tsv`, and
  `mc152-enchanted-book-enchantments-v1.tsv`,
  `mc152-mapgen-source-seeds-v1.tsv`, and
  `mc152-mineshaft-candidates-v1.tsv`,
  `mc152-mineshaft-source-windows-v1.tsv`,
  `mc152-mineshaft-rooms-v1.tsv`, `mc152-mineshaft-corridors-v1.tsv`,
  `mc152-mineshaft-stairs-v1.tsv`, `mc152-mineshaft-crossings-v1.tsv`,
  `mc152-mineshaft-corridor-entities-v1.tsv`, and
  `mc152-mineshaft-feature-place-v1.tsv`,
  `mc152-village-candidates-v1.tsv`, and
  `mc152-village-weighted-tickets-v1.tsv`,
  `mc152-village-start-bootstrap-v1.tsv`, and
  `mc152-village-start-root-roads-v1.tsv`, and
  `mc152-village-first-road-expansion-v1.tsv`,
  `mc152-village-second-road-expansion-v1.tsv`,
  `mc152-village-third-road-expansion-v1.tsv`,
  `mc152-village-fourth-road-expansion-v1.tsv`, and
  `mc152-village-fifth-road-expansion-v1.tsv`, and
  `mc152-village-start-alignment-v1.tsv`.
- The six complete mineshaft start traces are in
  `crates/game-core/tests/fixtures/mc152-mineshaft-starts-v1.tsv`.
- Host checks: `cargo test --offline --locked -p rustcraft-core` in debug and
  release, plus strict Clippy and formatting checks.
- The last EBOOT and PPSSPP results describe base terrain only; see the current
  world-generation checkpoint in `STATUS.md`. No physical PSP generation
  performance result is claimed here.

## Next implementation slice

Continue the original 1.5.2 structure lifecycle. Starts are reconstructed by
source-chunk scans; placed blocks and `TerrainPopulated` are stored in Anvil
chunks. The mineshaft source scan, six-vector topology, piece write kernels,
corridor entity effects, scoped placement traces, and the linked-bin Java map
ordering model now have scoped oracle fixtures. The allocation-free 2×2
destination readiness query also exists, but runtime map reconstruction is
still detached; the seed-3 route does not exercise tree bins, and the filesystem
provider was not traced end-to-end. The next missing structure in the original
population call order is Village, followed by Stronghold and Temple. Village
candidate spacing and its Plains/Desert gate now have detached oracle
fixtures; five road expansions match one 20-piece pre-ground Java vector, and
its shared StructureStart height transform is host-tested. Continue by
capturing every Java Random API needed to replay the full start, directly
verifying the inferred branch biome result, and implementing the remaining
component factories and terrain placement path. After the Village lifecycle is verified,
implement the later structures before wiring the full population order into
the shared-RNG transaction. Do not persist `TerrainPopulated=true` until the village,
stronghold, temple, lake, dungeon, biome-decoration, and snow/ice calls and
their persistence effects run in original order. Add the rare golden-apple
loot trace before final compatibility gates.

### Population transactions and save ownership

`PopulationBatch` stages ordinary oak, birch and standard ore writes against
a resident 2×2 square. Later feature reads see earlier staged changes.
Publication checks all four handle generations and block revisions before
one atomic write. Callers must scope batches to a single world and discard
the batch and its working RNG together on cancellation. The four Java ore
stage fixtures also run against resident stone chunks, checking changed
block counts, coordinates, IDs, metadata and the next RNG draw.

Gameplay saves update the existing Anvil document when one is present.
The runtime replaces block data, heights and supplied light arrays while
retaining the original population flag, biome map, entity lists, pending
ticks and extension fields. This preserves data without simulating entities
or ticking the stored entries. New terrain still starts unpopulated.

The PSP generator does not yet invoke the complete ordered population pass.
The transaction tests do not establish stage eligibility, an adequate PSP
frame budget, or crash-safe multi-chunk publication.
