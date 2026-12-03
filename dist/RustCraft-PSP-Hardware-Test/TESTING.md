# Interactive PSP hardware-test build

This temporary build exercises RustCraft's existing chunk storage, renderer, fixed-tick player controller, full-cube collision, block targeting and edit path on a PSP-3000. Its four adjacent chunks contain a synthetic stone arena; it is not a generated Minecraft world and does not represent complete Minecraft gameplay.

## Install and launch

The build is a user-mode `MEMSIZE=1` EBOOT. Homebrew launch requires a PSP-3000 already configured to run homebrew.

1. Copy the complete `RustCraft-PSP-Hardware-Test` folder into `ms0:/PSP/GAME/` without renaming `EBOOT.PBP`.
2. On the PSP, open **Game → Memory Stick**, select **RustCraft PSP Hardware Test**, and launch it.
3. The arena should remain open until you hold Start for about one second or use the PSP HOME exit flow.

## Controls

| Input | Action |
|---|---|
| Analog nub or D-pad | Walk forward/back and strafe |
| Circle / Square | Turn camera left / right |
| Triangle | Look up |
| Select + Triangle | Look down |
| Cross | Jump |
| L trigger | Break the selected synthetic stone block |
| R trigger | Place a synthetic stone block on the selected face |
| Select | Show or hide diagnostics |
| Hold Start for about one second | Exit to XMB |
| HOME | Use the PSP system exit flow |

### PPSSPP on a computer

The default PPSSPP keyboard mapping sends the arrow keys to the D-pad, which moves the player. If you want WASD, open **Settings → Controls → Control Mapping** and bind W/S/A/D to **Analog Stick Up/Down/Left/Right**. Bind other actions there as well, then make sure the PPSSPP window has focus. The game itself only receives PSP buttons and analog-stick input.

Block edits exist only for this run and are not saved. Attack/place use press events; this is a hardware exercise, not survival mining or an inventory system.

## Expected view and diagnostics

The arena uses an independently generated gray masonry texture, a blue sky, flat ground across four neighboring chunks, a broken wall, raised platforms, steps and collision obstacles. The original Minecraft texture atlas is not connected yet. A crosshair stays at screen center; a yellow outline marks the selected block. The diagnostics overlay starts visible and Select toggles it.

The overlay reports FPS, last frame time, measured simulation TPS, current free user RAM, largest contiguous user-memory block, tracked engine-pool usage and peak, framebuffer eDRAM usage/free space, chunk/section counts, vertices/triangles, player coordinates, CPU clock, active input and build ID. The tracked engine-pool number is a partial lower bound: it includes the fixed renderer object and `ChunkStore` section payload, not every small `alloc` allocation. eDRAM values describe the renderer's framebuffer allocation.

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
- Walk, jump, land, and approach the walls and raised obstacles from more than one direction.
- Cross the visible chunk seams in both the X and Z directions; look for gaps, disappearing faces or collision discontinuities.
- Read available RAM, largest free block, eDRAM and TPS values from the overlay.
- Let the test run for 10–15 minutes and watch for freezes, falling TPS, corruption or unexpected exit.
- If supported by the PSP setup, suspend and resume once; confirm the game continues and the clock recovers.
- Exit with Start or HOME and confirm return to XMB.
- Copy the CSV and confirm it contains a `session`, periodic `sample`, and clean `final` row after normal exit.

## Known limits and issue reports

Only the four preloaded synthetic chunks are present. Terrain generation/streaming, persistence, vanilla block shapes and materials, lighting, fluids, stairs/slabs collision, inventory, survival rules, entities, redstone, dimensions, sound and Minecraft menus are not implemented by this build. The player movement path is still a bounded compatibility slice. Physical button behavior, long-run stability, suspend/resume and visual quality have not been verified on the owner's PSP-3000.

If it crashes or the picture is corrupt, report the PSP-3000 firmware, the step immediately before the problem, the button/input used, whether it reproduces, and whether the issue happened at a chunk boundary. Include the CSV if it was written and the EBOOT hash. Do not overwrite or delete any Minecraft save data; this test creates no Minecraft world saves.

The recorded PPSSPP run only establishes that the EBOOT stayed active for 15 seconds and wrote periodic metrics. It injected no live controller input and does not establish physical PSP compatibility.
