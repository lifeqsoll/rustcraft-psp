# RustCraft PSP implementation design

**Status:** execution direction is supplied by the owner’s `/goal`, `SPEC.md` revision 2.0, and `AGENTS.md`. This note records that direction for implementation; it does not amend or reduce the specification.

## Intent

Build a complete, independent Rust implementation of Minecraft Java Edition 1.5.2 for PSP-3000. A player must be able to start and continue a legitimate offline world, use the historical content and progression, save worlds that interoperate with unmodified 1.5.2, and use protocol 61 on a trusted local network. Completion means `FULL_152_VERIFIED` with the evidence required by SPEC §24.

## Goals and non-goals

Goals include the full versioned block/item/entity catalog; 16×16×256 chunks and all three dimensions; historically ordered world simulation and redstone; procedural generation; lighting, collision and interaction; survival/creative/adventure/hardcore; crafting, progression and bosses; legacy Anvil/NBT import/export; local asset import; controller-only PSP UI, audio and rendering; offline play; and late-stage LAN interoperability. A shared headless runner must use the same authoritative simulation as PSP.

The release does not target PSP-1000, Java runtime execution on PSP, PC emulation, Forge/Bukkit, later Minecraft versions, modern external services, public-server authentication, or exact PC pixel output. PSP-specific display, controller and visual-quality adaptations are permitted only where the spec allows and are documented. No gameplay family may be omitted or represented by a placeholder.

## Constraints

- Implement new gameplay code in Rust. Keep the core `no_std + alloc`; host-only tools may use `std`.
- Target a normal user-mode PSP EBOOT and measure usable memory; 64 MiB physical RAM is not a 64 MiB heap.
- Pin the Rust toolchain, SDK commit and dependencies. Verify the exact SDK interface and packer before relying on them.
- Use the final 1.5.2 behavior as the compatibility reference. Preserve source provenance and distinguish observed facts from hypotheses.
- Do not copy or publish decompiled Mojang source, original game assets, the supplied archives, private research notes or local oracle traces.
- Keep the simulation deterministic and shared across headless, desktop and PSP. An unloaded chunk is not air; an unknown legacy ID is not silently rewritten.
- Preserve all user data; use copied fixtures and distinct output paths. Do not push, publish or change firmware.
- Run all mandatory task-DAG work and release gates. Host or emulator evidence cannot substitute for physical PSP evidence.

## Approaches considered

1. **Run the Java client/server or emulate the original runtime.** This might reuse more original behavior, but the spec forbids JVMs and emulation in the product and the PSP resource budget is unsuitable for this path.
2. **Translate decompiled client/server code.** This might shorten some mechanics work, but it conflicts with the independent-source requirement and the prohibition on publishing decompiled source.
3. **Build a clean-room native engine from observable behavior.** This is the only approach that satisfies the language, platform, provenance and compatibility constraints. Use the task DAG, version-specific behavior sheets, controlled reference observations, independent tests and one authoritative simulation core. This is the selected approach.

## Architecture and execution choices

Start with a small workspace whose crates have real responsibilities, then grow toward the spec’s `engine-core`, `platform-api`, PSP/desktop apps, version profile, Anvil codec and host tools. The engine core owns all mutable gameplay state and has no platform APIs; renderers consume snapshots, and host tools own files, asset import, oracle runs and packaging. Add crates only when a working slice establishes their boundary.

Use the §23 task DAG as the controlling order: bootstrap/toolchain and reference preparation first, then portable core and platform proof, streaming and persistence, version data/world generation, gameplay and redstone, entities/progression, assets/UI/audio, protocol 61, then integrated release validation. The project spec supplies the detailed acceptance matrix; each subsystem plan will cover one stage rather than duplicate it.

Use only user-supplied official client/server artifacts and permitted sources. Mojang’s manifest identifies the supplied JARs exactly. The external legacy asset index is recorded, but its payloads remain local-only and are acquired only if an oracle or importer task requires them. MCP 7.51 was identified as a candidate, but its archive license restricts use of MCP data files without written permission; do not download or use that mapping data absent permission. The build can proceed using direct observations and other permitted historical sources.

## Decisions left to implementation

The exact PSP SDK commit, nightly and package flags must be confirmed from the SDK source and command help before pinning. Memory quotas must follow measured high-memory availability. Historical timing, catalog counts, world-generation order and network packet details require reference evidence rather than assumptions. Physical PSP tests are owner-device evidence and remain pending until available.
