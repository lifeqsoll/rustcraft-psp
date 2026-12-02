# RustCraft PSP status

**Project stage:** bootstrap. **Active task:** A01, in progress. **Specification:** revision 2.0.

The repository is being prepared for a clean-room, native Rust implementation targeting PSP-3000. A small host-only `xtask` workspace and task-ledger/bootstrap validator are implemented. No gameplay subsystem has been implemented, no Minecraft compatibility claim is made, and no EBOOT or hardware result exists.

The supplied final-release client and server reference artifacts are stored privately and their extraction/provenance is documented outside Git. The previous NTFS-only filename mapping was removed after exact-name verification on ext4. No original binaries, assets, decompiled source, or private notes belong in public repository history.

## Current evidence

- Host extraction/provenance check: passed for all 2,534 client and 1,160 server archive members; original archive hashes unchanged.
- Repository object integrity: `git fsck --full` passed after migration.
- Rust workspace and bootstrap validator: debug/release tests, Clippy, formatting, ledger validation and seven private ignore checks passed on the host (A01 evidence).
- PSP SDK/nightly, EBOOT, emulator, vanilla oracle execution, and physical PSP-3000 checks: not yet verified.

The required work and release gates remain those in [`SPEC.md`](SPEC.md). The private task ledger is authoritative for detailed task states.
