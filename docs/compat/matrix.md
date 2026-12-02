# Compatibility evidence matrix

This page reports evidence, not intended features. The version catalog and coverage files are the next A07 deliverable; no counts or feature passes are inferred here.

| Area | Evidence status | Gate / next work |
|---|---|---|
| Reference artifact identity and extraction | Verified on host; exact archive members and hashes recorded privately | No source archives or extracted proprietary files are committed |
| Local vanilla oracle and baseline saves | Final 1.5.2 client and server ran on the host; both saved seed-1522013 worlds, with Anvil/NBT structure checks recorded privately | Host oracle evidence only; MCP mapping data is unavailable under its license and was not used |
| Block/item/entity/recipe catalog | Not inventoried | A07 |
| World generation, simulation, redstone, saves | No implementation or compatibility evidence | B–G task stages |
| Assets, rendering, audio, UI | No product implementation or device evidence | I/J task stages |
| Protocol 61 / local LAN | No codec or device evidence | K task stage |
| PSP-3000 build and runtime | Pinned cross-build, user-mode PRX, and `MEMSIZE=1` EBOOT package verified; no emulator or physical-device run | Runtime, usable memory and allocator budget remain A05/device gates |

No gameplay compatibility is currently claimed. A host test, emulator run, or source inventory alone cannot satisfy PSP or full-release gates. See `SPEC.md` §§23–24 and the private ledger for dependencies and evidence status.
