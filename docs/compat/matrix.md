# Compatibility evidence matrix

This page reports evidence, not intended features. A07 now exports a sanitized source inventory and explicit unresolved group coverage. Inventory rows do not establish behavior or implementation parity.

| Area | Evidence status | Gate / next work |
|---|---|---|
| Reference artifact identity and extraction | Verified on host; exact archive members and hashes recorded privately | No source archives or extracted proprietary files are committed |
| Local vanilla oracle and baseline saves | Final 1.5.2 client and server ran on the host; both saved seed-1522013 worlds, with Anvil/NBT structure checks recorded privately | Host oracle evidence only; MCP mapping data was excluded after license review; Feather Gen2 CC0 mappings are used for current behavior research |
| Player movement and block collision | Original-client headless traces cover a synthetic full-cube floor and two-block wall; Rust matches all 20 ticks of both the flat forward-walk and fall-to-floor traces for position, velocity, AABB, and contact flags; PPSSPP records vertical-floor and 30-tick wall probes from the ready synthetic `ChunkStore` | Synthetic geometry only; horizontal parity is limited to normal forward movement on a flat stone floor and its one-tick air transition; yaw, sprint/sneak, other movement states, real terrain, and PSP-3000 evidence remain incomplete; see [player collision evidence](player-collision.md) |
| Block targeting and edits | Rust chunk traversal matches 12 original-client `World.rayTrace` cases; six original-client look vectors verify player-ray direction; host tests cover player-facing target, Attack/Use press-edge intents, next-tick retention and survival reach boundary; PPSSPP renders the ready chunk mesh from the player camera in its live loop | Partial only; supported shapes remain air/full-cube stone; PPSSPP did not inject actual button presses; no mining, item use, inventory, placement collision, creative-mode wiring, simultaneous press rule or 200-step boundary fixture; see [block targeting evidence](block-raycast.md) |
| Blocks and items | 158 block IDs/names and 323 item IDs observed on client and server; block states and item variants remain open | [catalog](catalog.json), [coverage](coverage.json), A07; behavior remains unverified |
| Recipes and achievements | Startup counts only: 229 recipes and 27 achievements; no individual records captured | A07 count evidence only; enumerate exact rows and behavior |
| Biomes | 23 server-side registry IDs (0–22) with normalized display-name labels; client registry was not loaded in the main-menu capture | A07 inventory only; no behavior, generation, or client parity evidence; [biome sheet](features/biomes.md) |
| Tile entities, effects, statistics, UI tables | 19 tile entity save identifiers on server; 20 effects and 742 statistic IDs on both sides; 12 creative tabs on both sides; 22 formatting codes and 22 names on client | A07 inventory only; schemas and runtime behavior remain unverified |
| Entities and packets | Seven server-side entity metadata type IDs; 79 packet IDs on both sides | A07 partial metadata / ID inventory only; entity types, packet layouts, and protocol behavior remain unverified |
| Other required catalog groups | Block-state variants, smelting, enchantments, commands, asset families, game rules, world types, structures, dimensions, and options remain unobserved or incomplete | Required groups are unresolved; complete validation must fail |
| World generation, progression, redstone and saves | No implementation or compatibility evidence | B–G task stages |
| Assets, rendering, audio, UI | No product implementation or device evidence | I/J task stages |
| Protocol 61 / local LAN | No codec or device evidence | K task stage |
| PSP platform layer | A03 user-mode diagnostic EBOOT booted in PPSSPP 1.20.4; timer/input polling, callback registration/dispatch, Memory Stick read/write/seek/sync/directory/rename, and separate RAM/VRAM queries completed | Rendering/audio belong to A04; physical PSP-3000 and real suspend/resume remain A05/device gates |

No gameplay compatibility is currently claimed. A host test, emulator run, or source inventory alone cannot satisfy PSP or full-release gates. See `SPEC.md` §§23–24 and the private ledger for dependencies and evidence status.
