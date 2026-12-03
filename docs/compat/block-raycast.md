# Block targeting and edits

**Overall status: partial; full 1.5.2 compatibility is not established.** The bounded voxel traversal reads `Ready` chunk data and compares supported hit shapes with the original 1.5.2 client.

The full-cube fixture [`mc152-world-ray-trace.json`](../../crates/game-core/tests/fixtures/mc152-world-ray-trace.json) records 12 original-client cases covering axis directions, nearest-block selection, a ray beginning inside a block, a miss, a diagonal corner, and equal voxel crossings. The partial-shape fixture [`mc152-partial-block-ray-trace.json`](../../crates/game-core/tests/fixtures/mc152-partial-block-ray-trace.json) records 20 direct `World.rayTrace` cases for lower/upper stone slabs, all four stair orientations, upper stairs, and inner/outer stair corners. Both compare block position, metadata, face, and hit point against the verified 1.5.2 client.

The current shape profile supports air, legacy full cubes (including double stone slabs), half stone slabs, and the ten registered 1.5.2 stair IDs. Stair selection uses the original metadata-oriented straight mask: the original ray trace does not apply the contextual inner/outer corner cutout used by visual and collision shapes. Stair collision queries use the separately modeled corner-aware geometry. Other non-air shapes still fail explicitly. Missing chunks, out-of-height coordinates, and storage errors remain distinct.

Break/place operations carry the selected source chunk revision and reject stale selections. Placement is still the diagnostic stone-only path; inventory consumption, player overlap checks, block-specific placement orientation, mining progress, tools, drops, and game-mode rules are not implemented here.

The PSP diagnostic runs chunk-backed selection, place, break, and mesh refresh in its synthetic arena. It is automated test-profile evidence, not a generated world, full gameplay, or PSP-3000 evidence. The player look path follows Feather-mapped 1.5.2 `MobEntity.getLookVector(float)` (`ng.i(F)Larc;`) and `MathHelper.sin/cos` (`kx.a(F)F` / `kx.b(F)F`); six sanitized vectors are tested. `ClientPlayerInteractionManager.getReach()` (`bdr.d()F`) returns 4.5 blocks in survival and 5.0 in creative, exposed as constants while game-mode wiring remains outstanding.

Attack and Use press edges resolve into explicit target intents. This layer does not mine blocks or use held items. The original `World.rayTrace` 200-step limit is confirmed by bytecode but lacks a boundary fixture. Interpolated render angles and bit-exact lookup-table equality remain unverified.

The private oracle uses Feather Gen2 1.5.2 mappings (CC0-1.0), checked against the exact original client. MCP 7.51 mapping data was not used. No original Java source, binary, or asset is part of the repository.
