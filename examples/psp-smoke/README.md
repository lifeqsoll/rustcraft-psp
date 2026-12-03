# PSP platform diagnostic application

This `no_std` user-mode app exercises the A03 PSP platform backend: monotonic
time, controller sampling, exit and power callback dispatch, Memory Stick
directory/file operations, seek, device sync, and separate user RAM/VRAM
queries. It also renders the A04 triangle/cube and submits the B03 synthetic
world mesh through `PspRenderer`. A separate B03 frame draws a bounded
synthetic scene populated in `ChunkStore` and advanced to `Ready`.

The D01 diagnostic replays the first 64 samples of all 12 Java 8 `Random`
branches for six fixed seeds. It also digests Java arithmetic edge cases and
the observed 1.5.2 seed-input rules. The 40-byte `D01MET1` savedata record
stores both little-endian digests and the seed/branch/sample counts; the pass
marker is written only when both digests match the host-verified references.
The host test derives the random digest from the numeric-only JDK 8u514
fixture. The vanilla seed observations come from fresh dedicated-server
worlds. This is a compatibility primitive smoke, not a gameplay test.

The B03 fixture is an 8×4×8 diagnostic volume with opaque full cubes. The app
selects a block with a supplied ray, places an adjacent fixture block, breaks
it, rebuilds the stale mesh, uploads the final mesh, and records its revision
and vertex counts under `ms0:/PSP/SAVEDATA/RUSTCRAFT_A04/`. This is a renderer
and core-contract smoke only. It does not implement Minecraft terrain,
non-cube block shapes, lighting, translucency, historical raycast behavior,
or gameplay. B03 remains incomplete until the full MESH-01 requirements and
their oracle evidence pass. PPSSPP is desktop-emulator evidence; physical
PSP-3000 testing remains a separate A05 gate.

The chunk-backed frames use a separate 3×3 pad with a center column that grows
from one to two blocks, stored and meshed through the bounded resident chunk
API. Its 40-byte `B03CHN1`
savedata record includes chunk coordinates, section, lifecycle, block revision,
occupied-block count, vertex count, and stale status. The pass marker is
written after the frame is submitted. This proves the current renderer path
uses chunk storage; the fixture is not a Minecraft world generator or a
playable world.

The default first-person diagnostic maps the analog nub to movement, L/R to
horizontal look, D-pad Up/Down to vertical look, Cross to use/place, Circle to
attack/mine, and Triangle to jump. The separate
`interactive` profile adds the complete owner-approved button layout, including
hotbar selection, pause/quick actions, trigger chords, and provisional
double-forward sprint-request recognition; the sprint request is logged because
sprint physics and oracle-verified timing are still incomplete. See
[`docs/hardware/interactive-test-build.md`](../../docs/hardware/interactive-test-build.md).
The current interactive profile reads a copied Minecraft 1.5.2 `r.-1.-1.mca`
from `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/region/` and renders four fixed adjacent
chunks around `(-25,-22)`. The verified view contains 18 populated sections.
It loads a 32-tile atlas prepared locally from the verified 1.5.2 client JAR at
`ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/atlas.rgba`; the EBOOT does not bundle the
atlas. Grass tint is currently a fixed default approximation. The profile is a
saved-world vertical slice; it does not stream, write edits back to Anvil, or
load player data.
`TickClock` controls when movement steps occur. The fixed-tick action queue
retains short jump and block-action presses until the next simulation step.
Sneak physics, sprint gesture/physics, historical 1.5.2 movement beyond the
verified trajectories, and the complete inventory/menu systems remain open.

`xtask package-psp` adds the required `MEMSIZE=1` metadata after `cargo psp`
builds the PRX; see [`docs/toolchain.md`](../../docs/toolchain.md).
