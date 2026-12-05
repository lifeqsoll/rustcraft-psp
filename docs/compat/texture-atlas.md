# Original 1.5.2 block atlas and GUI slices

This is a partial asset/rendering slice for the current bounded 5×5 world window. It does not satisfy MESH-01 or the full texture and block compatibility requirements in `SPEC.md`.

## Source and preparation

- Source: the locally verified Minecraft Java Edition 1.5.2 client JAR, SHA-256 `dc0fa48951f61c12eafede5e46e248aa86ab86d1e4c28cd880c1d9c348ec44d6`.
- Source resources are `textures/blocks/*.png`, `gui/gui.png`, `gui/creative_inv/list_items.png`, and `gui/allitems.png`; the atlas builder requires the exact JAR hash, exact 16×16 non-interlaced RGBA block inputs, and all names in [`assets/texture-atlas/manifest.tsv`](../../assets/texture-atlas/manifest.tsv).
- Run `python3 -m unittest tools/test_texture_atlas.py`, then `python3 tools/texture_atlas.py --jar .agent-private/original/1.5.2/client.jar`.
- Output is private: `.agent-private/staging/texture-atlas/atlas.rgba`, 256×128 RGBA8888 (131,072 bytes, 76 original block tiles). Current SHA-256: `b80926ffc2832dc49bee4226c5895a7f5f22af6a55db6c4143fd8bfec4e238c1`.
- The same command writes `.agent-private/staging/texture-atlas/hotbar.rgba`, an exact top-left 256×64 RGBA8888 crop of `gui/gui.png` (65,536 bytes; current SHA-256 `8ed564b403a74ba17cba61ce0884635b426823b34ca78de01c245be5d6464396`). The vanilla hotbar background uses source rectangle `(0,0,182,22)` and its selected-slot frame uses `(0,22,24,22)`; slots are spaced 20 pixels apart.
- The same command writes `creative-inventory.rgba`, an exact top-left 195×136 RGBA8888 crop of `gui/creative_inv/list_items.png` (106,080 bytes; SHA-256 `ab4188c271fad5059dcb6a022459dee9298e11c6f60d180350e52920f45b04a0`). This is the original nine-column, five-row catalog panel with its nine-slot hotbar and scrollbar track.
- It also writes `creative-tabs.rgba` (128×64 RGBA8888, 32,768 bytes; SHA-256 `47fa919053ef7e84acb1779adf4b20304929a5b799ead308b458a5367d58c7ac`), cropped from the original `gui/allitems.png`. It contains four normal/selected top-tab frames and the original 12×15 scrollbar thumb.
- Copy all four generated files separately to `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/atlas.rgba`, `hotbar.rgba`, `creative-inventory.rgba`, and `creative-tabs.rgba`. They are intentionally absent from Git and the EBOOT. No PNG, JAR, extracted asset or atlas binary is redistributed.

The two grass entries are local preprocessing recipes. `grass_top_tinted` applies one fixed plains-like tint (`7cbd6b`); `grass_side_composite` composites the original side and overlay PNGs with that tint. Vanilla biome colors vary by temperature, rainfall and saved biome data, so these fixed colors are temporary alpha behavior, not exact 1.5.2 rendering.

## Engine integration and evidence

Each chunk-mesh vertex carries a tile ID. The PSP adapter converts its face-local UV to normalized atlas UV at the centers of the tile's outer texels, with clamping, so nearest sampling cannot enter an adjacent tile. Missing source PNGs, unsupported block textures and an atlas file with an unexpected byte count fail explicitly.

Host coverage checks deterministic pack output, missing resources, invalid dimensions, manifest/index agreement, UV bounds, observed saved-world block materials, face-specific grass/sandstone materials, and cutout geometry for oak/spruce/birch/jungle saplings, dead bush, tall grass, fern, yellow flower, red flower and reeds. Brown/red mushroom block IDs 39/40 are covered as full cubes with original directional face materials for all 16 metadata values; the four original mushroom tiles are entries 72–75. Feather Gen2 1.5.2+build.2 maps the flower path to `BlockRenderer.tesselateCross`; the `(Lapa;IDDDF)V` bytecode and host fixtures verify its two diagonal planes. The separate `(Lapa;IDDD)V` overload is `tesselatePlant` and is not the flower geometry. PSP GU has a partial alpha-tested cutout pass. Slab/stair icon assignments and UV orientation still need a dedicated mapped Java icon oracle; biome tint remains fixed. Plant pixels were not in the current PPSSPP camera view, and plant target boxes are missing. Water/lava, other cutout/translucent blocks, mipmaps, lighting, animation and the full 1.5.2 block set remain incomplete.

Earlier PPSSPP 1.20.4 evidence used the fixed 3×3 saved-world fixture: 9 chunks, 42 sections and 109,248 vertices at 59 FPS / 19 TPS. That screenshot did not include plants, and it predates the current 5×5 view; it is not evidence for the new window's visual quality or PSP-3000 performance. Exact historical run files are under `.agent-private/runs/ppsspp/interactive-hardware-20261203-plants-cutout-20261204-r1/`.
