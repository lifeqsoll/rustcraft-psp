# PSP platform diagnostic application

This `no_std` user-mode app exercises the A03 PSP platform backend: monotonic
time, controller sampling, exit and power callback dispatch, Memory Stick
directory/file operations, seek, device sync, and separate user RAM/VRAM
queries. It also renders the A04 triangle/cube and submits the B03 synthetic
world mesh through `PspRenderer`.

The B03 fixture is an 8×4×8 diagnostic volume with opaque full cubes. The app
selects a block with a supplied ray, places an adjacent fixture block, breaks
it, rebuilds the stale mesh, uploads the final mesh, and records its revision
and vertex counts under `ms0:/PSP/SAVEDATA/RUSTCRAFT_A04/`. This is a renderer
and core-contract smoke only. It does not implement Minecraft terrain,
non-cube block shapes, lighting, translucency, historical raycast behavior,
or gameplay. B03 remains incomplete until the full MESH-01 requirements and
their oracle evidence pass. PPSSPP is desktop-emulator evidence; physical
PSP-3000 testing remains a separate A05 gate.

`xtask package-psp` adds the required `MEMSIZE=1` metadata after `cargo psp`
builds the PRX; see [`docs/toolchain.md`](../../docs/toolchain.md).
