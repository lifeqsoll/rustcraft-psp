# PSP platform diagnostic application

This `no_std` user-mode app exercises A03's PSP platform backend: monotonic
time, analog/digital controller sampling, exit and power callback dispatch,
Memory Stick directory/file operations, seek, device sync, and separate user
RAM/VRAM queries. It writes a diagnostic record under
`ms0:/PSP/SAVEDATA/RUSTCRAFT_A03/` and exits after a short run. It is not a
Minecraft gameplay implementation or content placeholder. `xtask package-psp`
adds the required `MEMSIZE=1` metadata after `cargo psp` builds the PRX; see
[`docs/toolchain.md`](../../docs/toolchain.md).
