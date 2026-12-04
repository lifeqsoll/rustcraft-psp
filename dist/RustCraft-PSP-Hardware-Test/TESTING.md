# Interactive PSP hardware-test build

This temporary build exercises RustCraft's chunk storage, renderer, fixed-tick player controller, collision, block targeting and edit path on a PSP-3000. It reads four adjacent chunks from a real Minecraft Java Edition 1.5.2 Anvil region and renders their populated sections. This is a bounded saved-world slice, not complete Minecraft gameplay. The source engine also has bounded slab/stair collision and targeting with host tests against original 1.5.2 behavior.

## Install and launch

The build is a user-mode `MEMSIZE=1` EBOOT. Homebrew launch requires a PSP-3000 already configured to run homebrew.

1. Copy the complete `RustCraft-PSP-Hardware-Test` folder into `ms0:/PSP/GAME/` without renaming `EBOOT.PBP`.
2. Prepare the 1.5.2 block atlas, hotbar, Creative inventory panel, and tab sprites from your own verified local client JAR with `python3 tools/texture_atlas.py --jar PATH_TO_CLIENT_JAR`. The outputs are `.agent-private/staging/texture-atlas/atlas.rgba`, `hotbar.rgba`, `creative-inventory.rgba`, and `creative-tabs.rgba`; the program requires the exact verified JAR hash and writes only inside `.agent-private/`.
3. Create `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/region/` on the Memory Stick and copy all four extracted asset files separately to `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/`.
4. Copy a 1.5.2 `r.-1.-1.mca` region file into the `region/` directory. This build reads chunks `(-25,-22)`, `(-24,-22)`, `(-25,-21)`, and `(-24,-21)`. Keep the original Minecraft save intact; copy its region file into this RustCraft folder.
5. On the PSP, open **Game → Memory Stick**, select **RustCraft PSP Hardware Test**, and launch it.
6. The game should remain open until you hold Start for about one second or use the PSP HOME exit flow. The profile cannot start if an extracted asset or required region file is missing, has the wrong size, or is malformed.

## Controls

| Input | Action |
|---|---|
| Analog nub | Move forward/back and strafe; it is reserved for movement during gameplay |
| L trigger / R trigger | Turn camera right / left; rotation begins after the short chord-recognition window |
| D-pad Up / Down | Look up / down |
| D-pad Left / Right | Select previous / next hotbar slot, wrapping across nine populated stacks |
| Cross (×) | Place the selected block on the targeted face (gameplay right-click) |
| Circle (○) | Attack the selected block (gameplay left-click; one action per press in this test build) |
| Square | Sneak input; ground sneak movement is not implemented in this saved-world build |
| Triangle | Jump; the separate generated-world build also supports double-tap flight |
| Double forward on the analog nub | Emit a sprint request after returning below the release threshold and pushing forward again within the provisional 350 ms window; sprint acceleration/cancellation are not implemented, so the request is logged only |
| L + R | Open or close the basic Creative inventory |
| Inventory: D-pad / analog nub | Move through the 3×3 block catalog; move down from the bottom row to the hotbar row, then left/right across its nine slots |
| Inventory: Cross (×) | Pick up or deposit one item; incompatible hotbar stacks are left unchanged |
| Inventory: L trigger | Pick up/deposit a full stack; compatible stacks merge, valid full-stack swaps are allowed, and any remainder stays carried |
| Inventory: R trigger | Pick up half a stack or deposit one item |
| Inventory: Square + Cross | Quick-transfer a catalog stack or hotbar stack |
| L + R + Triangle | Request dropping one item; world-item drops are not implemented |
| L + R + Square | Request dropping a stack; world-item drops are not implemented |
| Select | Open Quick Actions; Cross toggles the debug overlay, Circle or Select closes the menu |
| Start | Open the pause overlay; Start or Circle resumes |
| Hold Start for about one second | Exit to XMB; HOME also uses the PSP system exit flow |
| HOME | Use the PSP system exit flow |

The default camera rates are 180°/s horizontally and 120°/s vertically at the
20 TPS simulation rate. The camera orientation is rebuilt from the absolute
YAW and PITCH values each frame. The diagnostics HUD and CSV include both angle
values. These settings are configurable in code and do not change the control
layout.

### PPSSPP on a computer

The default PPSSPP keyboard mapping sends the arrow keys to the D-pad. Bind movement to the analog stick in **Settings → Controls → Control Mapping** (for example, W/S/A/D to Analog Stick Up/Down/Left/Right); bind L/R, Cross, Circle, Square, Triangle, Start and Select as needed. The game itself only receives PSP buttons and analog-stick input. The L/R chord window is 80 ms; a single trigger held longer than that turns the camera, while a recognized L+R chord suppresses camera rotation for the chord cycle.

Block edits exist only for this run and are not saved back to Anvil. The Creative inventory uses the original panel/tab sprites and displays 62 texture-backed block states in a four-tab, nine-column, five-row scrolling grid. Host tests cover catalog selection and hotbar stack transactions; PPSSPP interaction is verified only in the separate preview EBOOT, where one item was transferred to hotbar slot 0. Normal L+R open/reopen and physical PSP input remain unverified. Carried items are not saved and remain in memory if the inventory is closed.

The gameplay-only Cross/Circle swap supports **Square + Cross** to sneak while placing/using and **Triangle + Circle** to jump while attacking. It does not change interface controls: Cross remains confirm/pick up in menus and inventory, while Circle remains back/cancel. This inventory is still a partial Creative interface; player inventory persistence, containers, close-with-cursor compatibility, and exact 1.5.2 split behavior are not verified.

Short jump, attack, and use presses are retained in order until the next 20 TPS simulation step, even when the controller press and release arrive between ticks. Opening a menu or resuming after PSP sleep discards pending gameplay input so a held menu button cannot trigger a later world action.

## Expected view and diagnostics

The current view uses four adjacent saved chunks and face-specific tiles from a locally prepared 1.5.2 atlas for the supported block set. The atlas is not bundled into the EBOOT or repository. Grass tint is a fixed plains-like approximation until saved biome colors are integrated. Water/lava rendering and unsupported block families are still omitted. A crosshair stays at screen center; a yellow outline marks the selected block. The diagnostics overlay starts hidden. Select opens Quick Actions, where Cross toggles the overlay; CSV diagnostics continue recording in the background.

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
- Move with both the analog nub and D-pad; turn and look up/down with the listed buttons.
- Check that Square + Cross still sneaks while placing/using, and Triangle + Circle still jumps while attacking.
- Walk, jump, land, and approach the walls and raised obstacles from more than one direction.
- Cross the visible chunk seams in both the X and Z directions; look for gaps, disappearing faces or collision discontinuities.
- Read available RAM, largest free block, eDRAM and TPS values from the overlay.
- Let the test run for 10–15 minutes and watch for freezes, falling TPS, corruption or unexpected exit.
- If supported by the PSP setup, suspend and resume once; confirm the game continues and the clock recovers.
- Exit with Start or HOME and confirm return to XMB.
- Copy the CSV and confirm it contains a `session`, periodic `sample`, and clean `final` row after normal exit.

## Known limits and issue reports

Only the four preloaded saved chunks are present; this build does not dynamically stream regions or load the saved player record. The nine hotbar slots start with 64-item stacks for stone, grass, dirt, bedrock, sand, gravel, gold ore, iron ore and coal ore; placement does not decrement the count. The catalog supports 62 textured states, but the complete historical Creative catalog, saved inventory and world persistence remain incomplete. Quick Actions exposes only the working debug-overlay toggle; the pause overlay exposes only resume and safe exit. The sprint gesture is deterministic and covered on the host, but its timing remains provisional and the interactive build logs requests without changing movement speed. Ground sneak physics, exact flight sneak-height transitions, sprint acceleration/cancellation, terrain generation/streaming, persistence, remaining vanilla block shapes and materials, lighting, fluids, survival rules, entities, redstone, dimensions, sound and full Minecraft menus are not implemented by this build. Stair/slab collision fixtures are host-only; the saved view may contain only the currently verified cube shapes. Exact icon mapping for every metadata state, biome-specific grass tint, and complete atlas coverage are not verified. Creative double-tap flight is available only in the separate generated-world profile. The player movement path is still a bounded compatibility slice. Physical button behavior, long-run stability, suspend/resume and visual quality have not been verified on the owner's PSP-3000.

If it crashes or the picture is corrupt, report the PSP-3000 firmware, the step immediately before the problem, the button/input used, whether it reproduces, and whether the issue happened at a chunk boundary. Include the CSV if it was written and the EBOOT hash. Do not overwrite or delete any Minecraft save data; this test creates no Minecraft world saves.

The recorded PPSSPP run established that the EBOOT stayed active for 15 seconds and reported 4 loaded chunks, 18 resident sections, and 65,160 world vertices from the staged saved region. It does not establish physical PSP compatibility or visual quality on the owner's PSP-3000.
