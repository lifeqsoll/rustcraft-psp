# Player collision evidence (1.5.2)

This page records a narrow geometry check. It is not a claim of complete player-physics compatibility.

The private Feather Gen2 mapping record resolves the original client entity movement method `mp.d(DDD)V` to `Entity.move`. Bytecode inspection of the hash-verified 1.5.2 client confirms collision clipping in vertical, X, then Z order. Rust uses that axis order in its bounded AABB resolver. No original implementation code is included here.

The headless Java harness initializes the player at entity position `(0.5, 2.62, 0.5)`, with a player-sized box above a full-cube floor. Its wall scenario adds two vertically adjacent full-cube blocks covering X `[0,1]`, Y `[1,3]`, and Z `[3,4]`. The private traces are marked `PRELIMINARY_UNVERIFIED` because the harness uses synthetic world geometry and an explicitly initialized player, and Rust has not yet matched every tick's position and velocity.

Rust's `player_collision` integration tests check that:

- downward motion into the captured floor is clipped to zero and reports ground contact;
- motion toward the wall stops when the player's leading Z face reaches the wall face (center Z `2.7`, tolerance `1e-6`);
- unobstructed movement components remain unchanged; and
- the collision-aware player step returns a wall-collision result.

Run with `cargo test --locked -p rustcraft-core --test player_collision`. This currently verifies full-cube geometry only. Gravity, acceleration parity, jump, sprint, sneak, fluids, ladders, ice, stairs, slabs, chunk-backed collision queries, and PSP gameplay remain unverified.
