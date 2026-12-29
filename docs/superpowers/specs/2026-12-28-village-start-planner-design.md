# Village start planner design

## Intent

Compose the existing Minecraft Java 1.5.2 Village bootstrap, root/initial-road, queued-road expansion, second pending-component drain, and vertical-alignment kernels into one deterministic host-testable start planner. The planner provides a reusable structure graph and final Java RNG state for the later runtime placement path.

## Approaches

1. Keep composition only in a test. This would verify the fixture but leave runtime code without a reusable planner.
2. Add a detached planner in `crates/game-core/src/worldgen/village.rs` (chosen). It composes the existing exact kernels, takes the original biome-query callback, and returns all graph pieces, aligned bounds, and the final RNG state. This is the smallest production API that can later be called by runtime population.
3. Connect the planner to runtime block placement now. This is premature because the complete ordered population transaction, later structures, and placement/persistence effects are still open.

## Scope

- Match the pinned 1.5.2 seed `1522013`, source chunk `(-42, 51)`, Village size `0` full 20-piece start, pending queue, and alignment against the saved original-server trace.
- Verify every biome gate callback used by that vector against the verified server JAR.
- Preserve the shared structure RNG through the alignment draw and expose its resulting state.
- Keep unsupported component factories as explicit errors; do not publish partial plans.

## Non-goals

- No block placement, terrain mutation, population ordering, `TerrainPopulated` update, Anvil writes, Stronghold/Temple implementation, or claim that E04 is complete.
- No new dependency and no source, binary, or proprietary asset redistribution.

## API direction

Add a `generate_village_start_plan` function with explicit world seed, source chunk, size, and `FnMut(x, z, radius) -> bool` biome callback inputs. Return ordered root/road/expanded pieces, aligned aggregate bounds, the alignment result, and the final `JavaRandom` state. Build the result locally and return an error if an existing expansion kernel rejects a factory.

## Validation

One host integration test reads a public numeric fixture derived from the verified original 1.5.2 server trace and the six direct biome results. It checks query order, all 20 class/direction/depth/bounds rows, aggregate alignment, and the next `nextLong()` value. Existing per-kernel tests remain in place.
