# Creative Sandbox prototype

This native Rust PSP EBOOT is built with the `generated-world` profile. It opens an on-device selector for eight isolated world slots before loading the 5×5 generated window. Existing slots keep their saved seed and player state. An empty slot opens a seed editor, initially set to `3`, and creates a world only after a second Cross confirmation. It enables the currently verified Creative flight slice. It is a partial playable build, not complete Minecraft gameplay.

## Install and launch

1. Copy the complete `RustCraft-PSP-Creative-Sandbox` folder to `ms0:/PSP/GAME/`.
2. Prepare the 1.5.2 block atlas, hotbar, Creative inventory panel, and tab sprites from your own verified local client JAR with `python3 tools/texture_atlas.py --jar PATH_TO_CLIENT_JAR`. The outputs are `.agent-private/staging/texture-atlas/atlas.rgba`, `hotbar.rgba`, `creative-inventory.rgba`, and `creative-tabs.rgba`; the tool checks the verified JAR hash.
3. Create `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/` and copy all four files there with the same names. The generated profile keeps its worlds in `CREATIVE/` and `CREATIVE_02/` through `CREATIVE_08/`. The imported `WORLD/` folder remains separate and read-only.
4. On the PSP, open **Game → Memory Stick** and launch the EBOOT. All four extracted assets must be present with their expected sizes.

## Startup diagnostics

The EBOOT appends and flushes `startup,stage=...` checkpoints to `ms0:/PSP/SAVEDATA/RUSTCFT1/DIAG.CSV`, from `run_enter` through `interactive_ready`. If startup stops, the last checkpoint narrows down the stage. After the game exits, reconnect the PSP in USB mode and copy `DIAG.CSV` to the PC before launching again. The file is append-only and capped at 256 KiB; archive or clear it before a new capture when it approaches that size. USB mass-storage mode does not stream the running game's log live. The PSPLink host tools are not installed in this workspace.

The stack-safe build was launched on a physical PSP-3000 and remained active for a 215-second run. Its telemetry was 54–58 FPS and 19 TPS between block edits, but each edit briefly dropped to 3 FPS and 1 TPS. This build refreshes only mesh sections near an edited block and starts with the coordinate/debug overlay hidden. The new mesh and control changes still need a physical retest. Flight was reported working and was left unchanged.

## Controls

| Input | Action |
|---|---|
| Analog nub | Move and strafe |
| L / R | Look right / left |
| D-pad Up / Down | Look up / down; holding changes pitch continuously |
| D-pad Left / Right | Turn camera left / right; diagonal directions are normalized |
| L trigger / R trigger | Select previous / next hotbar slot; all nine have a 64-item block stack and each press changes one slot |
| Cross (×) | Place the selected block; Creative placement does not consume the stack |
| Circle (○) | Attack/break the targeted block |
| L + R | Open the Creative inventory |
| L + R + Triangle (△) | Drop one item from the selected hotbar slot |
| L + R + Square (□) | Drop the selected hotbar stack |
| Inventory: D-pad / analog nub | Move through the nine-column, five-row block catalog; from the top row move up to the category tabs, left/right to change tab, then down to return to the catalog. Moving down keeps the selection visible and scrolls the thumb through the catalog. |
| Inventory: Circle (○) | Close the inventory; gameplay Circle remains attack/break |
| Inventory: Cross (×) | Pick up or deposit one item; incompatible hotbar stacks are left unchanged |
| Inventory: L trigger | Pick up/deposit a full stack; compatible stacks merge, valid full-stack swaps are allowed, and any remainder stays carried |
| Inventory: R trigger | Pick up half a stack or deposit one item |
| Inventory: Square + Cross | Quick-transfer a catalog stack or hotbar stack |
| Square | Descend while Creative flight is active |
| Triangle | Jump; while airborne, tap twice within seven simulation ticks to toggle flight; hold Triangle to rise |
| Start | Open pause menu; hold for about one second to exit |
| Select | Open Quick Actions; Cross toggles diagnostics |

### World selector

Use D-pad Up/Down to choose one of the eight slots. Cross opens a saved slot. On an empty slot, Cross opens the seed editor; Up/Down changes the seed by the shown step, Left/Right changes the step from 1 through 10^18, and Cross creates and loads the world. Circle cancels seed editing or exits from the slot list. Existing saves are never replaced when selected. Slot names, deletion, rename, game mode, and world options are not part of this partial screen yet.

The gameplay Cross/Circle swap applies only in the world. Menu button behavior remains unchanged. The default camera rates are 180°/s horizontally and 120°/s vertically. Dropped block stacks wait 40 simulation ticks before pickup and can merge into matching stacks or empty hotbar slots.

The debug overlay starts hidden so coordinates do not cover gameplay. CSV logging remains active. After a block edit, only the edited section and nearby sections within the two-block mesh dependency radius are rebuilt; edits along chunk edges also refresh affected neighboring sections. This runtime change has host coverage, but its performance still needs confirmation on the physical PSP.

## Known limits

The generated terrain currently covers only the verified base/surface pass for the stored seed. The runtime attempts an autosave every 60 seconds and on clean exit: changed generated chunks are journaled to Anvil, and `level.dat` plus a partial `players/RustCraft.dat` record store seed/spawn/last-played metadata, position, motion, view angles, grounded state, the nine supported hotbar slots, and selected slot. A failed autosave is logged and retried at the next interval; it does not stop gameplay. Fall distance is reset to zero; the carried cursor stack, abilities, health, inventory slots beyond the hotbar, dropped item entities, and other player fields are not persisted. The inventory model stays allocated when the screen closes, but the carried cursor stack is lost on process exit. Chunks are also saved before leaving the active window; the next launch imports saved chunk records into `ChunkStore`. Regions compact when orphaned sectors grow to match live record space, and interrupted compaction swaps recover before reads. Host filesystem tests edit a generated chunk, save it repeatedly, compact it, recover a simulated interrupted swap, and reload its block arrays through `ChunkStore`. Chunk NBT rebuilds biome, height, and bounded lighting arrays, but entities and tile entities are empty, `TileTicks` is omitted, terrain population remains false, and lighting coverage is incomplete. The interval timer and storage components have host tests, but the timed autosave path has not yet been exercised in PPSSPP or on hardware; save-and-reopen in those environments and vanilla reopen remain unverified. Flight uses the original 1.5.2 double-tap window, air speed, and vertical momentum damping. The Creative inventory uses original 1.5.2 panel, tab, scrollbar, hotbar, and block sprites, with four filters and 62 textured block states in a nine-column, five-row scrolling grid. Host tests cover selection of all 62 catalog states and full-stack placement in all nine hotbar slots. In PPSSPP 1.20.4, the r10 inventory-preview EBOOT showed the 480×272 panel, tab navigation, full-catalog scrolling, one-item pickup and transfer into hotbar slot 0, and Circle close; the capture is `.agent-private/runs/ppsspp/creative-inventory-finish-20261204-r10/creative-inventory-after-transfer.png`. The run had no runtime error markers, but reports `IMPLEMENTED_UNVERIFIED` because the second open-and-state-retention check did not complete. The separate production-build attempt recorded no L/R input edges in PPSSPP, so normal gameplay opening and full-stack transfer in the emulator remain unverified. No inventory action has been checked on physical PSP-3000 hardware. The current entity slice still lacks original random scatter, fluid behavior, block-specific slipperiness, nearby-entity merging, and NBT persistence. The full Creative catalog, containers, full Java world-generation parity, remaining block shapes, lighting integration, fluids, survival rules, other entities, redstone, dimensions, sound, and full Minecraft menus remain incomplete. PPSSPP 1.20.4 validation loaded seed 3 with the local atlas, showed upright textured blocks and visible terrain, and moved the player from Z=0.5 to Z=11.699 at 59 FPS. The record is `.agent-private/runs/ppsspp/creative-seed3-eye-fix-20261204-r5/validation.json`; the screenshot is kept out of this distribution folder. A physical PSP-3000 run is recorded for startup and performance baseline; the currently installed post-fix EBOOT still needs hardware interaction verification.
