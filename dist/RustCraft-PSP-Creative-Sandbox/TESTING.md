# Creative Sandbox prototype

This native Rust PSP EBOOT is built with the `generated-world` profile. It opens an on-device selector for eight isolated world slots before loading the 3×3 generated window. Existing slots keep their saved seed and player state. An empty slot opens a seed editor, initially set to `3`, and creates a world only after a second Cross confirmation. It enables the currently verified Creative flight slice. It is a partial playable build, not complete Minecraft gameplay.

## Install and launch

1. Copy the complete `RustCraft-PSP-Creative-Sandbox` folder to `ms0:/PSP/GAME/`.
2. Prepare the 1.5.2 block atlas and original hotbar GUI strip from your own verified local client JAR with `python3 tools/texture_atlas.py --jar PATH_TO_CLIENT_JAR`. The outputs are `.agent-private/staging/texture-atlas/atlas.rgba` and `hotbar.rgba`; the tool requires the verified JAR hash.
3. Create `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/` and copy both files there as `atlas.rgba` and `hotbar.rgba`. The generated profile keeps its worlds in `CREATIVE/` and `CREATIVE_02/` through `CREATIVE_08/`. The imported `WORLD/` folder remains separate and read-only.
4. On the PSP, open **Game → Memory Stick** and launch the EBOOT. The atlas must be present and valid.

## Controls

| Input | Action |
|---|---|
| Analog nub | Move and strafe |
| L / R | Look left / right |
| D-pad Up / Down | Look up / down |
| D-pad Left / Right | Select previous / next hotbar slot; all nine have a 64-item block stack |
| Cross (×) | Place the selected block; Creative placement does not consume the stack |
| Circle (○) | Attack/break the targeted block |
| L + R | Open or close the Creative inventory |
| L + R + Triangle (△) | Drop one item from the selected hotbar slot |
| L + R + Square (□) | Drop the selected hotbar stack |
| Inventory: D-pad / analog nub | Move through the 3×3 block catalog; move down from the bottom row to the hotbar row, then left/right across its nine slots |
| Inventory: Cross (×) | Pick up or deposit one item; incompatible hotbar stacks are left unchanged |
| Inventory: L trigger | Pick up/deposit a full stack; compatible stacks merge, valid full-stack swaps are allowed, and any remainder stays carried |
| Inventory: R trigger | Pick up half a stack or deposit one item |
| Inventory: Square + Cross | Quick-transfer a catalog stack or hotbar stack |
| Square | Descend while Creative flight is active |
| Triangle | Jump; while airborne, tap twice within seven simulation ticks to toggle flight; hold Triangle to rise |
| Start | Open pause menu; hold for about one second to exit |
| Select | Toggle diagnostics |

### World selector

Use D-pad Up/Down to choose one of the eight slots. Cross opens a saved slot. On an empty slot, Cross opens the seed editor; Up/Down changes the seed by the shown step, Left/Right changes the step from 1 through 10^18, and Cross creates and loads the world. Circle cancels seed editing or exits from the slot list. Existing saves are never replaced when selected. Slot names, deletion, rename, game mode, and world options are not part of this partial screen yet.

The gameplay Cross/Circle swap applies only in the world. Menu button behavior remains unchanged. The default camera rates are 180°/s horizontally and 120°/s vertically. Dropped block stacks wait 40 simulation ticks before pickup and can merge into matching stacks or empty hotbar slots.

## Known limits

The generated terrain currently covers only the verified base/surface pass for the stored seed. The runtime attempts an autosave every 60 seconds and on clean exit: changed generated chunks are journaled to Anvil, and `level.dat` plus a partial `players/RustCraft.dat` record store seed/spawn/last-played metadata, position, motion, view angles, grounded state, the nine supported hotbar slots, and selected slot. A failed autosave is logged and retried at the next interval; it does not stop gameplay. Fall distance is reset to zero; the carried cursor stack, abilities, health, inventory slots beyond the hotbar, dropped item entities, and other player fields are not persisted. A carried stack remains in memory when the inventory closes, but is lost on process exit. Chunks are also saved before leaving the active window; the next launch imports saved chunk records into `ChunkStore`. Regions compact when orphaned sectors grow to match live record space, and interrupted compaction swaps recover before reads. Host filesystem tests edit a generated chunk, save it repeatedly, compact it, recover a simulated interrupted swap, and reload its block arrays through `ChunkStore`. Chunk NBT rebuilds biome, height, and bounded lighting arrays, but entities and tile entities are empty, `TileTicks` is omitted, terrain population remains false, and lighting coverage is incomplete. The interval timer and storage components have host tests, but the timed autosave path has not yet been exercised in PPSSPP or on hardware; save-and-reopen in those environments and vanilla reopen remain unverified. Flight uses the original 1.5.2 double-tap window, air speed, and vertical momentum damping. The nine-slot inventory now has tested single/full-stack drop transactions and a bounded entity pool in source. The current entity slice still lacks original random scatter, fluid behavior, block-specific slipperiness, nearby-entity merging, and NBT persistence; the updated EBOOT has not yet been tested in PPSSPP. Exact inventory close behavior, broader catalog pages, containers, full Java world-generation parity, remaining block shapes, lighting integration, fluids, survival rules, other entities, redstone, dimensions, sound, and full Minecraft menus remain incomplete. PPSSPP 1.20.4 validation loaded seed 3 with the local atlas, showed upright textured blocks and visible terrain, and moved the player from Z=0.5 to Z=11.699 at 59 FPS. The record is `.agent-private/runs/ppsspp/creative-seed3-eye-fix-20261204-r5/validation.json`; the screenshot is kept out of this distribution folder. No physical PSP-3000 test has been run.
