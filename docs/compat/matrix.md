# Compatibility evidence matrix

This page reports evidence, not intended features. A07 now exports a sanitized source inventory and explicit unresolved group coverage. Inventory rows do not establish behavior or implementation parity.

| Area | Evidence status | Gate / next work |
|---|---|---|
| Reference artifact identity and extraction | Verified on host; exact archive members and hashes recorded privately | No source archives or extracted proprietary files are committed |
| Local vanilla oracle and baseline saves | Final 1.5.2 client and server ran on the host; both saved seed-1522013 worlds, with Anvil/NBT structure checks recorded privately | Host oracle evidence only; MCP mapping data is unavailable under its license and was not used |
| Blocks and items | 158 block IDs/names and 323 item IDs observed on client and server; block states and item variants remain open | [catalog](catalog.json), [coverage](coverage.json), A07; behavior remains unverified |
| Recipes and achievements | Startup counts only: 229 recipes and 27 achievements; no individual records captured | A07 count evidence only; enumerate exact rows and behavior |
| Tile entities, effects, statistics, UI tables | 19 tile entity save identifiers on server; 20 effects and 742 statistic IDs on both sides; 12 creative tabs on both sides; 22 formatting codes and 22 names on client | A07 inventory only; schemas and runtime behavior remain unverified |
| Entities and packets | Seven server-side entity metadata type IDs; 79 packet IDs on both sides | A07 partial metadata / ID inventory only; entity types, packet layouts, and protocol behavior remain unverified |
| Other required catalog groups | Block-state variants, smelting, enchantments, commands, asset families, game rules, biomes, world types, structures, dimensions, and options not inventoried | Required groups remain `NOT_STARTED`; complete validation must fail |
| World generation, simulation, redstone, saves | No implementation or compatibility evidence | B–G task stages |
| Assets, rendering, audio, UI | No product implementation or device evidence | I/J task stages |
| Protocol 61 / local LAN | No codec or device evidence | K task stage |
| PSP-3000 build and runtime | Pinned cross-build, user-mode PRX, and `MEMSIZE=1` EBOOT package verified; PPSSPP 1.20.4 booted only the synthetic A02 memory-test PBP; no gameplay EBOOT or physical-device run | Runtime, usable memory and allocator budget remain A05/device gates |

No gameplay compatibility is currently claimed. A host test, emulator run, or source inventory alone cannot satisfy PSP or full-release gates. See `SPEC.md` §§23–24 and the private ledger for dependencies and evidence status.
