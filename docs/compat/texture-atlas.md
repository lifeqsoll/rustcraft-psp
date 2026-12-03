# Original 1.5.2 texture atlas slice

This is a partial asset/rendering slice for the fixed saved-world view. It does not satisfy MESH-01 or the full texture and block compatibility requirements in `SPEC.md`.

## Source and preparation

- Source: the locally verified Minecraft Java Edition 1.5.2 client JAR, SHA-256 `dc0fa48951f61c12eafede5e46e248aa86ab86d1e4c28cd880c1d9c348ec44d6`.
- Source resources are `textures/blocks/*.png`; the atlas builder requires the exact JAR hash, exact 16×16 non-interlaced RGBA inputs, and all names in [`assets/texture-atlas/manifest.tsv`](../../assets/texture-atlas/manifest.tsv).
- Run `python3 -m unittest tools/test_texture_atlas.py`, then `python3 tools/texture_atlas.py --jar .agent-private/original/1.5.2/client.jar`.
- Output is private: `.agent-private/staging/texture-atlas/atlas.rgba`, 128×64 RGBA8888 (32,768 bytes). The observed output SHA-256 is `8bf76afb76c2729af393c4a1b2be9b18c6b781777a55fc6e15ffdceebe3b0a59`.
- Copy the generated file separately to `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/atlas.rgba`. It is intentionally absent from Git and the EBOOT. No PNG, JAR, extracted asset or atlas binary is redistributed.

The two grass entries are local preprocessing recipes. `grass_top_tinted` applies one fixed plains-like tint (`7cbd6b`); `grass_side_composite` composites the original side and overlay PNGs with that tint. Vanilla biome colors vary by temperature, rainfall and saved biome data, so these fixed colors are temporary alpha behavior, not exact 1.5.2 rendering.

## Engine integration and evidence

Each chunk-mesh vertex carries a tile ID. The PSP adapter converts its face-local UV to normalized atlas UV at the centers of the tile's outer texels, with clamping, so nearest sampling cannot enter an adjacent tile. Missing source PNGs, unsupported block textures and an atlas file with an unexpected byte count fail explicitly.

Host coverage checks deterministic pack output, missing resources, invalid dimensions, manifest/index agreement, UV bounds, observed saved-world block materials, and face-specific grass/sandstone materials. The original JAR's collision oracle covers which observed IDs are full cubes; it does not by itself prove the exact icon mapping. Slab/stair icon assignments and UV orientation still need a dedicated mapped Java icon oracle. Water/lava, cutout/translucent passes, mipmaps, lighting, animation, and the full 1.5.2 block set remain incomplete.

PPSSPP 1.20.4 loaded the separately staged atlas with the four-chunk saved-world fixture. The run stayed active for 15 seconds and reported 4 chunks, 18 sections, 65,160 vertices, 59 FPS and 19 TPS. A captured frame showed textured stone and dirt faces. This is emulator-only evidence; no PSP-3000 hardware measurement is claimed. Exact run files are under `.agent-private/runs/ppsspp/interactive-hardware-20261203-texture-atlas-20261204-r1/`.
