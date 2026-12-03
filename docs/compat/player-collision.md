# Player collision evidence (1.5.2)

This page records a narrow geometry check. It is not a claim of complete player-physics compatibility.

The private Feather Gen2 mapping record resolves the original client entity movement method `mp.d(DDD)V` to `Entity.move`. Bytecode inspection of the hash-verified 1.5.2 client confirms collision clipping in vertical, X, then Z order. Rust uses that axis order in its bounded AABB resolver. No original implementation code is included here.

The headless Java harness initializes the player at entity position `(0.5, 2.62, 0.5)`, with a player-sized box above a full-cube floor. Its wall scenario adds two vertically adjacent full-cube blocks covering X `[0,1]`, Y `[1,3]`, and Z `[3,4]`. A separate fall scenario starts at feet Y=5, injects no movement, and records 20 original-client ticks as the player lands on the known floor. The sanitized CSV fixture under `crates/game-core/tests/fixtures/` contains position, vertical velocity, AABB, and contact flags. Rust matches each sample within `1e-6`; the trace and exact JAR/mapping hashes remain in `.agent-private/` for reproducible regeneration. This verifies one controlled fall only, not general player-physics parity.

Rust's `player_collision` and `chunk_scene` integration tests check that:

- downward motion into the captured floor is clipped to zero and reports ground contact;
- motion toward the wall stops when the player's leading Z face reaches the wall face (center Z `2.7`, tolerance `1e-6`);
- unobstructed movement components remain unchanged; and
- the collision-aware player step returns a wall-collision result;
- vertical position, vertical velocity, AABB, vertical-collision, and grounded state match every captured falling tick; and
- the synthetic chunk query returns the raised block, rejects unloaded/unsupported/query-too-large cases, and drives the player into the raised block without passing through it.

The PSP diagnostic runs the same synthetic chunk query for 30 forward ticks and writes `B03_COLLISION_PASS` only after the probe reaches center Z `6.7` and reports a Z collision. A second 20-tick PPSSPP probe falls onto the ready chunk pad, lands on tick 11, and writes `B03_VERTICAL_PASS` only when it finishes grounded at the expected eye height. PPSSPP 1.20.4 wrote both markers and exited through `sceKernelExitGame`; this does not establish physical PSP behavior or gameplay compatibility.

Run the host checks with `cargo test --locked -p rustcraft-core --test player_collision --test chunk_scene --test player_control`. The vertical path uses the observed 1.5.2 per-tick order for this fixture: move by prior vertical velocity, clip against collision boxes, reset vertical velocity on contact, then apply gravity and drag. Horizontal acceleration parity, jump, sprint, sneak, fluids, ladders, ice, stairs/slabs, entity collisions, world generation, and full PSP gameplay remain unverified.
