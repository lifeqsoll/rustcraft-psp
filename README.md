# RUSTCRAFT PSP

### A classic block world. Rebuilt in Rust. Designed for PSP.

[![Rust](https://img.shields.io/badge/Rust-native-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-PSP--3000-blue)](#target-platform)
[![Status](https://img.shields.io/badge/Development-Experimental-orange)](#project-status)
[![Engine](https://img.shields.io/badge/Engine-Voxel%20%2F%203D-6c8cff)](#architecture)

**RustCraft PSP** is an independent, native Rust voxel engine targeting the PlayStation Portable (PSP-3000), using Minecraft: Java Edition 1.5.2 as its behavioral reference.

The goal is ambitious: bring a classic block-based sandbox experience to a handheld with limited memory and processing power — without a JVM, desktop runtime, or remote services.

---

## Navigation

- [Overview](#overview)
- [Project Status](#project-status)
- [Features](#features)
- [Architecture](#architecture)
- [Target Platform](#target-platform)
- [Controls](#controls)
- [Building](#building)
- [Performance](#performance)
- [Roadmap](#roadmap)
- [Assets & Licensing](#assets--licensing)

---

## Overview

RustCraft is being built as a clean, independent implementation rather than a direct Java-to-Rust translation.

Minecraft 1.5.2 serves as a behavioral reference for:

- World generation and terrain algorithms.
- Player movement and physics.
- Block properties and interactions.
- Lighting calculations.
- Legacy NBT and Anvil world formats.
- Historical gameplay behavior.

The engine is designed around a shared Rust simulation core, explicit memory limits, deterministic updates, and a native PSP rendering backend.

The long-term vision is a self-contained, offline sandbox featuring procedural worlds, Creative and Survival modes, persistent saves, and a familiar block-building experience.

## Project Status

<badge>Experimental · Active Development</badge>

RustCraft is currently an experimental engine, not a complete Minecraft port.

| Subsystem | Status |
|---|---|
| Native Rust runtime | Implemented |
| PSP EBOOT build pipeline | Implemented |
| PSP GU/GUM rendering backend | Early implementation |
| Diagnostic 3D rendering | Working |
| Chunk and section storage | Implemented foundations |
| Opaque and cutout mesh generation | Partial |
| Runtime chunk streaming | Partial |
| Biome generation | Reference-tested |
| Terrain density generation | Partial |
| Player movement and camera | Partial |
| Creative flight | Implemented in experimental profile |
| Hotbar and block selection | Early implementation |
| NBT and Anvil support | Implemented foundations |
| Lighting algorithms | Partial |
| Complete world persistence | In progress |
| Full Survival gameplay | Not implemented |
| Physical PSP-3000 validation | Pending |

**Important:** PPSSPP smoke tests have been performed, but successful compilation or emulator startup does not imply complete gameplay compatibility. Visual validation of the actual generated-world renderer is still ongoing.

## Features

### World Engine

- Signed world, chunk, section, and region coordinates.
- Bounded chunk storage.
- Chunk lifecycle and readiness management.
- Legacy 1.5.2 block-state representation.
- Anvil region parsing foundations.
- NBT serialization and compression.
- Seed-based biome generation.
- Terrain density calculations.
- HeightMap and lighting primitives.

### Rendering

- Native PSP GU/GUM backend.
- Perspective-based 3D rendering.
- Textured geometry support.
- Opaque block mesh generation.
- Cutout rendering for plants.
- Partial support for non-cubic block geometry.
- Bounded vertex and mesh allocation.

### Player & Gameplay

- Fixed-tick simulation.
- Analog movement.
- Camera rotation.
- Jumping and sneaking.
- Block placement and mining.
- Nine-slot hotbar.
- Experimental Creative flight.
- Early block-selection interface.

### Persistence

- Legacy NBT data structures.
- Anvil region reading.
- Chunk serialization foundations.
- Region-writing primitives.
- Transaction and recovery mechanisms.
- Separate generated-world storage.

End-to-end gameplay saving and complete world roundtrips remain under development.

## Architecture

RustCraft separates platform-specific functionality from the shared game simulation.

```text
                 RUSTCRAFT PSP
                       |
              Shared Rust Core
                       |
        +--------------+--------------+
        |              |              |
      World          Player         Input
      Engine         Physics        System
        |              |              |
        +--------------+--------------+
                       |
                   ChunkStore
                       |
          +------------+------------+
          |                         |
       Rendering                 Persistence
          |                         |
       PSP GU/GUM                 NBT / Anvil
          |
       Native EBOOT
          |
        PSP-3000
```

### Design Principles

- `no_std + alloc` simulation core.
- Native execution on PSP hardware.
- Explicit memory budgeting.
- Deterministic fixed-tick simulation.
- Version-specific behavioral compatibility.
- Reproducible builds.
- Differential testing against the original 1.5.2 implementation.

## Target Platform

The primary hardware target is the **Sony PlayStation Portable 3000**.

Development also uses PPSSPP for rapid iteration and automated smoke testing.

| Platform | Purpose |
|---|---|
| Linux x86-64 | Development and host testing |
| PPSSPP | Emulator validation |
| PSP-3000 | Final hardware target |

The PSP build uses a dedicated SDK toolchain and a high-memory EBOOT configuration.

## Controls

Current experimental controller layout:

| PSP Button | Action |
|---|---|
| Analog nub | Player movement |
| L | Rotate camera left |
| R | Rotate camera right |
| D-pad Up / Down | Camera vertical movement |
| D-pad Left / Right | Hotbar selection |
| CROSS (×) | Use / place block |
| CIRCLE (○) | Attack / mine block |
| SQUARE (□) | Sneak |
| TRIANGLE (△) | Jump |
| Double TRIANGLE | Toggle Creative flight |
| L + R | Open / close block selection |

Some inventory operations and controller combinations are still being implemented.

## Building

### Requirements

- Linux development environment.
- Rust toolchain pinned by the repository.
- Cargo.
- PSP SDK.
- Pinned PSP packaging tools.
- PPSSPP for emulator testing.

### Clone

```bash
git clone https://github.com/lifeqsoll/rustcraft-psp.git
cd rustcraft-psp
```

### Host Validation

```bash
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace -- -D warnings
```

The project is regularly tested in both debug and optimized configurations.

### PSP Build

The PSP target requires the pinned nightly toolchain and the project's SDK configuration.

Use the repository's `xtask` packaging workflow to generate the final EBOOT.

**Important:** The final PBP must include the required `MEMSIZE=1` setting. A raw PRX or an incorrectly packaged PBP is not an equivalent test build.

Refer to `docs/` and the project instructions for the exact build and packaging procedure.

## Performance

A recorded PPSSPP smoke-test run reported:

| Metric | Result |
|---|---:|
| Loaded chunks | 9 |
| Loaded sections | 42 |
| Generated vertices | 109,248 |
| Frame rate | ~59 FPS |
| Simulation rate | ~19 TPS |
| Free memory | ~39.8 MiB |

These figures describe one specific emulator run, not a guaranteed performance target.

They do not establish final rendering correctness or performance on physical PSP hardware.

## Roadmap

RustCraft is being developed in incremental, independently verified stages.

### Engine Foundations

- [x] Native Rust workspace.
- [x] PSP EBOOT packaging.
- [x] Fixed-tick simulation.
- [x] Chunk storage foundations.
- [x] Legacy NBT parsing foundations.
- [x] Initial rendering backend.
- [x] Player movement foundations.
- [x] Initial biome generation.
- [x] Experimental Creative flight.
- [x] Basic hotbar and block selection.

### Current Development

- [ ] Complete terrain density-to-block generation.
- [ ] Correct full-world rendering and camera integration.
- [ ] Reliable dynamic chunk streaming.
- [ ] Multiple Creative worlds and seed selection.
- [ ] Complete world creation and persistence.
- [ ] Full original texture coverage.
- [ ] Complete inventory interactions.
- [ ] Lighting integration across the world.

### Future Goals

- [ ] Fully playable Creative mode.
- [ ] Survival mode and progression.
- [ ] Complete block and item interactions.
- [ ] Entities and mobs.
- [ ] Fluids and environmental simulation.
- [ ] Sound and music.
- [ ] Expanded world generation.
- [ ] Physical PSP-3000 performance validation.

The roadmap represents intended functionality, not completed features.

## Documentation

| File | Description |
|---|---|
| `SPEC.md` | Master implementation specification |
| `STATUS.md` | Current development status |
| `AGENTS.md` | Repository-specific development instructions |
| `docs/` | Engineering documentation and compatibility research |
| `examples/` | Runtime and PSP examples |

## Assets & Licensing

RustCraft does not distribute original Minecraft client/server binaries, proprietary game assets, or decompiled game source.

Original reference archives and research materials are maintained separately from the public source repository.

The public project contains the independent Rust implementation and its own development infrastructure.

The project is not affiliated with, endorsed by, or sponsored by Mojang Studios or Microsoft.

Minecraft is a trademark of Mojang Studios and Microsoft.

See [LICENSE](LICENSE) for the license governing this repository's source code. Third-party assets and trademarks remain subject to their respective rights.

---

<div align="center">

**RUSTCRAFT PSP**

*Small hardware. Big worlds. Native Rust.*

Built with Rust for the PSP-3000.

</div>
