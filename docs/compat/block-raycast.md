# Block targeting and edits

**Overall status: partial; full 1.5.2 compatibility is not established.** This slice adds a bounded voxel traversal over `Ready` chunk data and compares the supported geometry against the original 1.5.2 client.

The sanitized client-oracle fixture in [`mc152-world-ray-trace.json`](../../crates/game-core/tests/fixtures/mc152-world-ray-trace.json) records 12 cases. They cover six axis directions, nearest-block selection, a ray beginning inside a block, a miss, a diagonal corner, and equal voxel crossings on all three axis pairs. Rust tests compare the selected coordinates, face, hit point and ray parameter to the original client's results.

The implemented shape profile treats legacy block ID 0 as empty and legacy block ID 1 as a full cube. Queries use world-ready `ChunkStore` data. Missing chunks, out-of-height coordinates, storage errors and unsupported block IDs remain explicit errors. Break/place operations carry a chunk-revision token, reject stale selections, and invalidate the corresponding section mesh through its source revision.

The PSP diagnostic runs a chunk-backed selection, place, break and mesh-refresh sequence and writes `B03_INTERACTION_PASS` only after those assertions succeed. This is automated emulator evidence; it is not a playable world or PSP-3000 hardware evidence.

The player look path now feeds the same chunk query. Its direction follows the Feather-mapped `MobEntity.getLookVector(float)` method (`ng.i(F)Larc;`) and `MathHelper.sin/cos` (`kx.a(F)F` / `kx.b(F)F`). Six sanitized vectors captured from the original client are compared by host tests. The target starts at the player's eye position. `ClientPlayerInteractionManager.getReach()` (`bdr.d()F`) returns 4.5 blocks in survival and 5.0 in creative; these constants are exposed, while selection remains caller-supplied so game-mode wiring is still outstanding.

Attack and Use press edges now resolve into explicit target intents. This layer does not mine blocks or place held items. Mining progress, tool speed, block activation, inventory consumption, placement collision, simultaneous press semantics and held-button repeat timing still need their own 1.5.2 behavior systems. The current fixtures do not cover interpolated render angles or prove bit-for-bit equality for the lookup-table implementation. The original `World.rayTrace` 200-step limit was confirmed by bytecode inspection but does not yet have a boundary fixture.

The oracle used Feather Gen2 1.5.2 mappings (CC0-1.0) to resolve original class and method descriptors. MCP 7.51 mapping data was not used. No original Java source, binary, or asset is part of the repository.
