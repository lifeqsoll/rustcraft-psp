# Interactive PSP hardware-test build

This temporary build exercises RustCraft's chunk storage, renderer, fixed-tick player controller, collision, block targeting and edit path on a PSP-3000. It reads four adjacent chunks from a real Minecraft Java Edition 1.5.2 Anvil region and renders their populated sections. This is a bounded saved-world slice, not complete Minecraft gameplay. The source engine also has bounded slab/stair collision and targeting with host tests against original 1.5.2 behavior.

## Install and launch

The build is a user-mode `MEMSIZE=1` EBOOT. Homebrew launch requires a PSP-3000 already configured to run homebrew.

1. Copy the complete `RustCraft-PSP-Hardware-Test` folder into `ms0:/PSP/GAME/` without renaming `EBOOT.PBP`.
2. From a verified local Minecraft 1.5.2 client JAR, run `python3 tools/texture_atlas.py --jar PATH_TO_CLIENT_JAR`. The packer checks the JAR SHA-256 and writes only to `.agent-private/staging/texture-atlas/atlas.rgba`, `hotbar.rgba`, `creative-inventory.rgba`, and `creative-tabs.rgba`.
3. Create `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/region/` on the Memory Stick and copy all four files to `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/`.
4. Copy a 1.5.2 `r.-1.-1.mca` region file into the `region/` directory. This build reads chunks `(-25,-22)`, `(-24,-22)`, `(-25,-21)`, and `(-24,-21)`. Keep the original Minecraft save intact; copy its region file into this RustCraft folder.
5. On the PSP, open **Game → Memory Stick**, select **RustCraft PSP Hardware Test**, and launch it.
6. The game should remain open until you hold Start for about one second or use the PSP HOME exit flow. The profile cannot start if an extracted asset or required region file is missing, has the wrong size, or is malformed.

## Controls

| Input | Action |
|---|---|
| Analog nub | Move forward/back and strafe; it is reserved for movement during gameplay |
| D-pad Up / Down | Look up / down; holding changes pitch continuously |
| D-pad Left / Right | Turn the camera left / right respectively; diagonal directions are normalized |
| L trigger / R trigger | Select previous / next hotbar slot, wrapping across nine populated stacks; each press changes one slot |
| Cross (×) | Place the selected block on the targeted face (gameplay right-click); Creative placement does not consume the 64-item stack |
| Circle (○) | Attack the selected block (gameplay left-click; one action per press in this test build) |
| Square | Sneak input; descends while Creative flight is enabled in the generated-world profile |
| Triangle | Jump; while airborne in the generated-world profile, tap twice within seven simulation ticks to toggle Creative flight; hold to rise |
| Double forward on the analog nub | Emit a sprint request after returning below the release threshold and pushing forward again within the provisional 350 ms window; sprint acceleration/cancellation are not implemented, so the request is logged only |
| L + R | Open or close the basic Creative block picker |
| Inventory: D-pad / analog nub | Move through the nine-column, five-row block catalog; move up from the top row to the category tabs, left/right to change tabs, and down to return. The selection scrolls the catalog and its thumb. |
| Inventory: Cross (×) | Pick up one catalog item, then deposit it one at a time into the selected hotbar slot |
| Inventory: L trigger | Pick up/deposit a full stack; compatible stacks merge, valid full-stack swaps are allowed, and any remainder stays carried |
| Inventory: R trigger | Pick up half a stack or deposit one item |
| Inventory: Square + Cross | Quick-transfer a catalog stack or hotbar stack |
| L + R + Triangle | Request dropping one item; world-item drops are not implemented |
| L + R + Square | Request dropping a stack; world-item drops are not implemented |
| Select | Open Quick Actions; Cross toggles the debug overlay, Circle or Select closes the menu |
| Start | Open the pause overlay; Start or Circle resumes |
| Hold Start for about one second | Exit to XMB; HOME also uses the PSP system exit flow |
| HOME | Use the PSP system exit flow |

To put a catalog block into the hotbar, open the picker with **L + R**, move
the cursor with the D-pad or analog nub, press **Cross** to pick up one item,
move down from the catalog's last row into the hotbar, choose a slot, then
press **Cross** again to place it. **Square + Cross** performs a quick transfer
without carrying the item manually. The picker now displays these controls
while it is open.

The default camera rates are 180°/s horizontally and 120°/s vertically at the
20 TPS simulation rate. The camera orientation is rebuilt from the absolute
YAW and PITCH values each frame. The diagnostics HUD and CSV include both angle
values. These settings are configurable in code and do not change the control
layout.

Builds with the `framebuffer-snapshot` feature must set
`RUSTCRAFT_SAVE_PROFILE` to a new, isolated Memory Stick save directory. That
single build-time profile is used for the world, staged assets, diagnostics,
and framebuffer snapshot. The build intentionally fails if the profile is
omitted; never point a diagnostic EBOOT at an existing save directory.

### PPSSPP on a computer

The default PPSSPP keyboard mapping sends the arrow keys to the D-pad. Bind movement to the analog stick in **Settings → Controls → Control Mapping** (for example, W/S/A/D to Analog Stick Up/Down/Left/Right); bind L/R, Cross, Circle, Square, Triangle, Start and Select as needed. The game itself only receives PSP buttons and analog-stick input. The L/R chord window is 80 ms; a quick single-trigger tap changes one slot on release, while a held trigger changes one slot after the chord window. Holding a trigger never repeats. A recognized L+R chord suppresses both slot actions for that chord.

In the saved-world Hardware-Test profile, block edits exist only for this run and are not saved back to Anvil. The generated-world Creative profile attempts a save every 60 seconds and on clean exit: it journals dirty chunks and writes the nine supported hotbar slots, selected slot, player position, and view. Failed periodic saves are logged and retried at the next interval. The timed path has host build coverage but still needs PPSSPP and PSP-3000 validation. The carried cursor stack remains transient. Item drops and the remaining Creative catalog are incomplete.

The gameplay-only Cross/Circle swap supports **Square + Cross** to sneak while placing/using and **Triangle + Circle** to jump while attacking. It does not change interface controls: Cross remains confirm/pick up in menus and inventory, while Circle remains back/cancel. This inventory is still a partial Creative interface; slots beyond the nine-slot hotbar, containers, carried-cursor close behavior, vanilla reopen, and exact 1.5.2 split behavior are not verified.

Short jump, attack, and use presses are retained in order until the next 20 TPS simulation step, even when the controller press and release arrive between ticks. Opening a menu or resuming after PSP sleep discards pending gameplay input so a held menu button cannot trigger a later world action.

## Expected view and diagnostics

The current view uses four adjacent saved chunks, with a blue sky and face-specific tiles from the local 1.5.2 texture atlas for the supported saved-world block set. The atlas is loaded from the Memory Stick and is not bundled into the EBOOT or repository. Grass uses a fixed plains-like tint until saved biome colors are integrated. Water/lava rendering and unsupported block families are still omitted. A crosshair stays at screen center; a yellow outline marks the selected block. The diagnostics overlay starts hidden. Select opens Quick Actions, where Cross toggles the overlay; CSV diagnostics continue recording in the background.

The overlay reports FPS, last frame time, measured simulation TPS, current free user RAM, largest contiguous user-memory block, tracked engine-pool usage and peak, framebuffer eDRAM usage/free space, chunk/section counts, vertices/triangles, player coordinates, YAW, PITCH, CPU clock, active input and build ID. The tracked engine-pool number is a partial lower bound: it includes the fixed renderer object and `ChunkStore` section payload, not every small `alloc` allocation. eDRAM values describe the renderer's framebuffer allocation.

The game appends a compact CSV report at:

```text
ms0:/PSP/SAVEDATA/RUSTCFT1/DIAG.CSV
```

It flushes periodically, on suspend, and on shutdown. The report is capped at 256 KiB; copy or remove it before another long run after it reaches that limit. To return it, connect the PSP to a computer over USB or remove the Memory Stick, then copy `PSP/SAVEDATA/RUSTCFT1/DIAG.CSV` and send the file with the EBOOT SHA-256 shown in `SHA256SUMS`.

## Hardware checklist

Please record what actually happens; emulator results do not count as PSP results.

- Launch from the XMB and confirm the test remains open.
- Check the blocks, sky, crosshair, selection outline and diagnostics for corruption or missing parts.
- Move with the analog nub while turning and looking up/down with D-pad; also check L/R slot cycling during movement.
- Check that Square + Cross still sneaks while placing/using, and Triangle + Circle still jumps while attacking.
- In the generated-world flight build, jump once, tap Triangle again within seven simulation ticks, then confirm Triangle rises and Square descends. Tap twice again to turn flight off.
- Walk, jump, land, and approach the walls and raised obstacles from more than one direction.
- Cross the visible chunk seams in both the X and Z directions; look for gaps, disappearing faces or collision discontinuities.
- Read available RAM, largest free block, eDRAM and TPS values from the overlay.
- Let the test run for 10–15 minutes and watch for freezes, falling TPS, corruption or unexpected exit.
- If supported by the PSP setup, suspend and resume once; confirm the game continues and the clock recovers.
- Exit with Start or HOME and confirm return to XMB.
- Copy the CSV and confirm it contains a `session`, periodic `sample`, and clean `final` row after normal exit.

## Known limits and issue reports

Only the four preloaded saved chunks are present in the default build; it does not dynamically stream regions or load the saved player record. The separate generated-world profile creates a seed-3 3×3 region and enables reference-checked Creative flight. The nine hotbar slots start with 64-item stacks for stone, grass, dirt, cobblestone, oak planks, sand, gravel, iron ore and coal ore. The partial Creative inventory now models one-item/full-stack transfers, splitting, compatible merges, valid swaps and quick-transfer for this nine-block catalog. Placement does not decrement the Creative stack. Generated-world slot serialization includes the nine hotbar stacks and selection, with HostStorage roundtrip coverage; timed PPSSPP save/reopen and vanilla reopen remain unverified. Exact 1.5.2 split/close behavior and the complete catalog remain unverified. Quick Actions exposes only the working debug-overlay toggle; the pause overlay exposes only resume and safe exit. The sprint gesture is deterministic and covered on the host, but its timing remains provisional and the interactive build logs requests without changing movement speed. Ground sneak movement, sprint acceleration/cancellation, exact sneak-height transition, complete terrain generation/streaming, persistence, remaining vanilla block shapes and materials, lighting, fluids, survival rules, entities, redstone, dimensions, sound and full Minecraft menus are not implemented by this build. Stair/slab collision fixtures are host-only; the saved view may contain only the currently verified cube shapes. Grass tint is not biome-compatible, and the slab/stair tile assignments have not yet been compared against the complete mapped Java icon oracle. The player movement path is still a bounded compatibility slice. Physical button behavior, long-run stability, suspend/resume and visual quality have not been verified on the owner's PSP-3000.

If it crashes or the picture is corrupt, report the PSP-3000 firmware, the step immediately before the problem, the button/input used, whether it reproduces, and whether the issue happened at a chunk boundary. Include the CSV if it was written and the EBOOT hash. Do not overwrite or delete any Minecraft save data; this test creates no Minecraft world saves.

The recorded PPSSPP run established that the EBOOT stayed active for 15 seconds and reported 4 loaded chunks, 18 resident sections, and 65,160 world vertices from the staged saved region. It does not establish physical PSP compatibility or visual quality on the owner's PSP-3000.
