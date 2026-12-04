# Creative generated-world flight test

This native Rust PSP EBOOT is built with the `generated-world` profile. It creates a seed-3 3×3 world window and enables the currently verified Creative flight slice. It is a partial playable build, not complete Minecraft gameplay.

## Install and launch

1. Copy the complete `RustCraft-PSP-Creative-Flight-Test` folder to `ms0:/PSP/GAME/`.
2. Prepare the 1.5.2 block atlas from your own verified local client JAR with `python3 tools/texture_atlas.py --jar PATH_TO_CLIENT_JAR`. The output is `.agent-private/staging/texture-atlas/atlas.rgba`; the tool requires the verified JAR hash.
3. Create `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/` and copy the atlas to `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/atlas.rgba`. This generated profile does not need a region file.
4. On the PSP, open **Game → Memory Stick** and launch the EBOOT. The atlas must be present and valid.

## Controls

| Input | Action |
|---|---|
| Analog nub | Move and strafe |
| L / R | Look left / right |
| D-pad Up / Down | Look up / down |
| D-pad Left / Right | Select hotbar slot; the slots do not yet contain items |
| Cross (×) | Use/place a stone block |
| Circle (○) | Attack/break the targeted block |
| Square | Descend while Creative flight is active |
| Triangle | Jump; while airborne, tap twice within seven simulation ticks to toggle flight; hold Triangle to rise |
| Start | Open pause menu; hold for about one second to exit |
| Select | Toggle diagnostics |

The gameplay Cross/Circle swap applies only in the world. Menu button behavior remains unchanged. The default camera rates are 180°/s horizontally and 120°/s vertically.

## Known limits

The generated terrain currently covers only the verified base/surface pass for the seed-3 runtime profile. Flight uses the original 1.5.2 double-tap window, air speed, and vertical momentum damping. Exact sneak eye-height transitions and ordinary ground sneaking remain incomplete. Hotbar/inventory contents, durable world creation and saving, full Java world-generation parity, remaining block shapes, lighting integration, fluids, survival rules, entities, redstone, dimensions, sound, and full Minecraft menus are not included. The native EBOOT cross-build passed; this package has not been tested on a physical PSP-3000. PPSSPP smoke evidence, if recorded, does not count as hardware validation.
