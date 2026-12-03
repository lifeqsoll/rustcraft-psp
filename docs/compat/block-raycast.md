# Block targeting and edits

**Overall status: partial; full 1.5.2 compatibility is not established.** This slice adds a bounded voxel traversal over `Ready` chunk data and compares the supported geometry against the original 1.5.2 client.

The sanitized client-oracle fixture in [`mc152-world-ray-trace.json`](../../crates/game-core/tests/fixtures/mc152-world-ray-trace.json) records 12 cases. They cover six axis directions, nearest-block selection, a ray beginning inside a block, a miss, a diagonal corner, and equal voxel crossings on all three axis pairs. Rust tests compare the selected coordinates, face, hit point and ray parameter to the original client's results.

The implemented shape profile treats legacy block ID 0 as empty and legacy block ID 1 as a full cube. Queries use world-ready `ChunkStore` data. Missing chunks, out-of-height coordinates, storage errors and unsupported block IDs remain explicit errors. Break/place operations carry a chunk-revision token, reject stale selections, and invalidate the corresponding section mesh through its source revision.

The PSP diagnostic runs a chunk-backed selection, place, break and mesh-refresh sequence and writes `B03_INTERACTION_PASS` only after those assertions succeed. This is automated emulator evidence; it is not a playable world or PSP-3000 hardware evidence.

The implementation does not yet establish compatibility for partial block shapes, fluids and their raytrace flags, metadata-dependent shapes, entity-overlap placement rejection, item use, mining hardness/tool rules, controller click semantics, or player reach calculations. The original `World.rayTrace` 200-step limit was confirmed by bytecode inspection but does not yet have a boundary fixture. Those cases remain open for later gates.

The oracle used Feather Gen2 1.5.2 mappings (CC0-1.0) to resolve original class and method descriptors. MCP 7.51 mapping data was not used. No original Java source, binary, or asset is part of the repository.
