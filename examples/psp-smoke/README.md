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

The default first-person diagnostic maps the analog nub to movement, L to turn
right and R to turn left, D-pad Up/Down to vertical look, Cross to use/place,
Circle to attack/mine, and Triangle to jump. The separate
`interactive` profile adds the complete owner-approved button layout, including
hotbar selection, pause/quick actions, trigger chords, and provisional
double-forward sprint-request recognition; the sprint request is logged because
sprint physics and oracle-verified timing are still incomplete. See
[`docs/hardware/interactive-test-build.md`](../../docs/hardware/interactive-test-build.md).
The default `interactive` profile reads a copied Minecraft 1.5.2
`r.-1.-1.mca` from `ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/region/` and loads a
player-centered 3×3 window around chunk `(-24,-21)`. The current staged view
contains 42 populated sections. It loads a 66-tile atlas prepared locally from
the verified 1.5.2 client JAR at
`ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/atlas.rgba`; the EBOOT does not bundle the
atlas. Grass tint is currently a fixed default approximation. The Anvil path
streams clean records as the window moves, but movement-driven transitions,
durable edits, and player-data loading remain unverified or incomplete.

### Seeded generated-world profile

For a separate first generated-world slice, build the same interactive app with
the `generated-world` feature. It selects seed `3`, creates nine chunks around
the origin with the current 1.5.2 base/surface generator, finds a safe spawn,
and uses the existing renderer and player-centered window. Missing chunks in
this mode are generated only from the stored seed. The default build continues
to load the Anvil save above.

```sh
cd examples/psp-smoke
cargo +nightly-2026-04-13 psp --locked --release --features generated-world
```

This is a development profile, not a Creative alpha: the selector and numeric
seed entry are present, and the runtime attempts a timed save every 60 seconds
plus a clean-exit save. PPSSPP/device save-and-reopen evidence, caves,
structures, lighting, complete biome stages, and the unchanged 256-block height
release requirement are still open. It also requires the same separately
staged atlas file.
`TickClock` controls when movement steps occur. The fixed-tick action queue
retains short jump and block-action presses until the next simulation step.
Sneak physics, sprint gesture/physics, historical 1.5.2 movement beyond the
verified trajectories, and the complete inventory/menu systems remain open.

`xtask package-psp` adds the required `MEMSIZE=1` metadata after `cargo psp`
builds the PRX; see [`docs/toolchain.md`](../../docs/toolchain.md).
