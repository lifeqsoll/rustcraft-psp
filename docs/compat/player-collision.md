# Player collision evidence (1.5.2)

This page records a narrow geometry check. It is not a claim of complete player-physics compatibility.

The private Feather Gen2 mapping record resolves the original client entity movement method `mp.d(DDD)V` to `Entity.move`, the client input class `bfh` to `Input`, and the living entity class `ng` to `MobEntity`. Bytecode inspection of the hash-verified 1.5.2 client confirms collision clipping in vertical, X, then Z order. It also resolves `bfh.c` as the held jump input and `ng.bl()V` as the jump method. The jump method launches at the version's `0.42f` vertical speed; `ng.c()V` clears motion components whose absolute value is below `0.005` before the next movement step. Rust implements those observations in its bounded movement path. No original implementation code is included here.

The headless Java harness initializes the player at entity position `(0.5, 2.62, 0.5)`, with a player-sized box above a full-cube floor. Its wall scenario adds two vertically adjacent full-cube blocks covering X `[0,1]`, Y `[1,3]`, and Z `[3,4]`. The fall scenario starts at feet Y=5 with no input. The flat-walk scenario starts on the floor and holds forward for 20 ticks. The jump scenario starts grounded, holds the mapped jump input for exactly tick 1, then releases it for 19 ticks. Sanitized CSV fixtures under `crates/game-core/tests/fixtures/` record position, velocity, AABB, input and contact flags. Rust matches every sample in the walk, fall, and one-shot jump traces within `1e-6`; the source traces and exact JAR/mapping hashes remain in `.agent-private/` for reproducible regeneration.

Rust's `player_collision` and `chunk_scene` integration tests check that:

- downward motion into the captured floor is clipped to zero and reports ground contact;
- motion toward the wall stops when the player's leading Z face reaches the wall face (center Z `2.7`, tolerance `1e-6`);
- unobstructed movement components remain unchanged; and
- the collision-aware player step returns a wall-collision result;
- vertical position, vertical velocity, AABB, vertical-collision, and grounded state match every captured falling tick;
- grounded jump launch, low-motion apex handling, landing, position, velocity, AABB, and contact state match every captured one-shot jump tick;
- normal forward movement on a flat stone floor, including its air-to-ground transition, matches position, velocity, AABB, and collision state on every captured tick; and
- the synthetic chunk query returns the raised block, rejects unloaded/unsupported/query-too-large cases, and drives the player into the raised block without passing through it.
- the modeled stair collision query emits the vanilla half-height base and oriented step boxes, including upper placement and same-half inner/outer corner variants; a movement test clips the player at the stair riser.

The PSP diagnostic runs the same synthetic chunk query for 30 forward ticks and writes `B03_COLLISION_PASS` only after the probe reaches center Z `6.7` and reports a Z collision. A second 20-tick PPSSPP probe falls onto the ready chunk pad, lands on tick 11, and writes `B03_VERTICAL_PASS` only when it finishes grounded at the expected eye height. PPSSPP 1.20.4 wrote both markers and exited through `sceKernelExitGame`; this does not establish physical PSP behavior or gameplay compatibility.

Run the host checks with `cargo test --offline --locked -p rustcraft-core --test player_collision --test chunk_scene --test player_control`. The captured flat walk verifies normal movement on a stone floor: input damping, ground acceleration, air speed, and ground/air friction. The vertical path moves by prior velocity, clips against collision boxes, resets velocity on contact, then applies gravity and drag. One-tick grounded jump is covered. Stair/slab shape composition is now tested for a limited set of states, but full player-trajectory parity over steps, held-jump timing, yaw, sprint, sneak, fluids, ladders, ice, entity collisions, world generation, and PSP gameplay remain unverified. The PSP diagnostic checks that its CROSS-button input adapter sets jump intent, but it does not establish physical button behavior.
