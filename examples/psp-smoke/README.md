# PSP SDK smoke application

This minimal `no_std` user-mode app checks the pinned Rust PSP toolchain and
EBOOT packaging flow. It is a build-chain test, not a Minecraft gameplay
implementation or content placeholder. Its SFO high-memory metadata is added
by `xtask package-psp` after `cargo psp` builds the PRX; see
[`docs/toolchain.md`](../../docs/toolchain.md).
