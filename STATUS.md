# RustCraft PSP status

**Project stage:** bootstrap, PSP build-chain qualification, and reference-oracle preparation are complete. **A01:** passed host bootstrap validation and committed as `b580ae7`. **A02:** pinned SDK/nightly, user-mode MIPS build, and reproducible `MEMSIZE=1` EBOOT package verified locally. **A06:** final 1.5.2 client/server baselines and local evidence schema verified. **A07:** catalog and research harness is next. **Specification:** revision 2.0.

The repository is being prepared for a clean-room, native Rust implementation targeting PSP-3000. A small host-only `xtask` workspace, task-ledger/bootstrap validator, and high-memory PSP packaging step are implemented. The SDK smoke EBOOT is build-chain evidence only. No gameplay subsystem has been implemented and no Minecraft compatibility claim is made.

The supplied final-release client and server reference artifacts, Java runtime, declared libraries/assets, and generated baseline worlds are stored privately. The client and dedicated server each created and saved a seed-1522013 world and exited cleanly; validation covered `level.dat`, Anvil region tables/chunks, and client player data. MCP mappings were not acquired or used because the candidate license requires explicit written permission. The previous NTFS-only filename mapping was removed after exact-name verification on ext4. No original binaries, assets, saves, decompiled source, or private notes belong in public repository history.

## Current evidence

- Host extraction/provenance check: passed for all 2,534 client and 1,160 server archive members; original archive hashes unchanged.
- Repository object integrity: `git fsck --full` passed after migration.
- Rust workspace and bootstrap validator: debug/release tests, Clippy, formatting, ledger validation and seven private ignore checks passed on the host (A01 evidence).
- PSP SDK/nightly and reproducible user-mode smoke EBOOT: host build/package verified (A02). Vanilla 1.5.2 client/server reference runs completed on the host (A06). Emulator and physical PSP-3000 checks: not yet verified.

The required work and release gates remain those in [`SPEC.md`](SPEC.md). The private task ledger is authoritative for detailed task states.
