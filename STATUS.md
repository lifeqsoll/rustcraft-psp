# RustCraft PSP status

**Project stage:** bootstrap, PSP build-chain qualification, and reference-oracle preparation are complete. **A01/A02/A03/A06:** passed their host/build/emulator acceptance evidence. A03 now has portable no-std contracts, a user-mode PSP backend, host fault-injection tests, and a diagnostic EBOOT run in PPSSPP. **A07:** deterministic catalog export, strict group coverage validation, and initial feature sheets are implemented locally; source inventory is partial and behavior coverage is not complete. **Specification:** revision 2.0.

The repository is being prepared for a clean-room, native Rust implementation targeting PSP-3000. A small host-only `xtask` workspace, task-ledger/bootstrap validator, and high-memory PSP packaging step are implemented. The SDK smoke EBOOT is build-chain evidence only. No gameplay subsystem has been implemented and no Minecraft compatibility claim is made.

The supplied final-release client and server reference artifacts, Java runtime, declared libraries/assets, and generated baseline worlds are stored privately. The client and dedicated server each created and saved a seed-1522013 world and exited cleanly; validation covered `level.dat`, Anvil region tables/chunks, and client player data. MCP mappings were not acquired or used because the candidate license requires explicit written permission. The previous NTFS-only filename mapping was removed after exact-name verification on ext4. No original binaries, assets, saves, decompiled source, or private notes belong in public repository history.

## Current evidence

- Host extraction/provenance check: passed for all 2,534 client and 1,160 server archive members; original archive hashes unchanged.
- Repository object integrity: `git fsck --full` passed after migration.
- Rust workspace and bootstrap validator: debug/release tests, Clippy, formatting, ledger validation and seven private ignore checks passed on the host (A01 evidence).
- PSP SDK/nightly and reproducible user-mode smoke EBOOT: host build/package verified (A02). The A03 user-mode diagnostic EBOOT booted in PPSSPP 1.20.4 and completed controller polling, callback registration/dispatch, Memory Stick directory creation/listing/rename, file write/read/seek/sync, and memory queries. This does not test rendering/audio or a physical PSP-3000. Vanilla 1.5.2 client/server reference runs completed on the host (A06).
- A07 catalog inventory is generated from hashed, read-only client/server captures. It records 1,404 rows across blocks, items, effects, tile entities, UI tables, statistics, entity metadata types, and packet IDs; recipes and achievements have count-only observations (229 and 27). Block-state variants and several other groups remain unobserved. `verify-catalog --level inventory` passes; strict `complete` mode correctly rejects the current catalog. No gameplay implementation or behavior passes are claimed.

The required work and release gates remain those in [`SPEC.md`](SPEC.md). No gameplay subsystem has been implemented; no Minecraft compatibility claim is made. The private task ledger is authoritative for detailed task states.
