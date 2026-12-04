# Player camera orientation evidence

This note records the bounded camera correction for the current interactive
saved-world slice. It does not establish complete player-physics compatibility
or physical PSP-3000 behavior.

## Camera basis

Yaw and pitch remain separate fixed-angle player values. Each rendered frame
derives the camera forward and up vectors from those absolute values; no prior
view matrix is incrementally rotated. The forward vector continues to use the
verified Java 1.5.2 look-vector fixture. The camera up vector uses the matching
pitch sign so that `forward × up` produces the yaw-only right direction. The
resulting basis is unit length and mutually orthogonal, including at pitch
limits of -90° and +90°.

The defect was the Z component of the camera-up vector using the opposite pitch
sign. At yaw 0° and pitch 30°, the old basis had `forward · up = -0.8659455`;
the renderer's look-at cross product therefore introduced roll and approached a
singularity at larger pitches. Correcting that sign preserves the existing
Java look vector, aligns the rendered direction with movement and block ray
selection, and removes the roll.

`Camera::view_matrix` normalizes its forward/right/up basis and emits the
platform API's column-major `Matrix4`. The PSP backend copies its four vectors
in that same order to `ScePspFMatrix4` and loads it in GUM view mode once per
frame. The frame does not accumulate camera transforms. At the vertical limits
the forward vector remains perpendicular to a nonzero yaw-derived right axis,
so the view matrix remains nonsingular.

## Controls and diagnostics

The owner-approved button layout is unchanged. L turns right and R turns left
after the 80 ms chord-recognition window, and D-pad Up/Down still look up/down. The
default controller settings now apply 2,304 angle units per simulation tick
(9° at 20 TPS, 180°/s) horizontally and 1,536 units per tick (6° at 20 TPS,
120°/s) vertically. These are configurable controller defaults, not Java
gameplay constants. The diagnostics HUD and CSV samples report YAW and PITCH.

## Evidence and limits

- `crates/game-core/tests/player_control.rs` checks basis normalization and
  orthogonality over multiple yaws and pitches, agreement among look direction,
  block ray and horizontal movement, and restoration after an exact 360° yaw.
- `crates/platform-api/tests/camera_view.rs` checks that verified Java look
  vectors map to the camera's forward/right/up axes without roll and that both
  pitch poles produce nonsingular view matrices.
- `crates/platform-api/tests/input_mapper.rs` checks the 180°/s and 120°/s
  defaults while retaining the current button mapping.
- PPSSPP 1.20.4 visual run `camera-orientation-20261204-r4` waited for the
  saved-world telemetry and focused the emulator window before capturing. HUD
  values show yaw 0°, 270°, 180°, 90°, then 0° after four right-turn segments;
  pitch changed from 0° to -48° and back to 0°, followed by the -90° and +90°
  limits. The rendered quarter-turn and pitch views visibly change. Comparing
  the PPSSPP window's full RGB image, the baseline and post-360° frames differ
  in 152 of 624,840 pixels (0.024%; cursor/UI noise), while the 0° and 270°
  frames differ in 80,381 pixels. The restored pitch frame differs from its
  pre-pitch view in 90 pixels. Both pitch poles continue rendering the world.
  The run recorded four chunks, 18 sections, 65,160 vertices, 59 FPS and 19
  TPS and exited cleanly without process error markers. This is emulator-only
  evidence.

Reproduce the host checks with:

```sh
cargo test --offline --locked -p rustcraft-core --test player_control
cargo test --offline --locked -p rustcraft-platform-api --test camera_view
cargo test --offline --locked -p rustcraft-platform-api --test input_mapper
```

The PPSSPP screenshots are private test artifacts and the run is emulator
evidence only. No physical PSP-3000 measurement is claimed. Other camera
behavior, including all movement modes and remaining historical player edge
cases, stays within the open B03 compatibility work.
