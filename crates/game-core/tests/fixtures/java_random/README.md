# Java Random compatibility vectors

`jdk8u514.bin` is a numeric-only sample corpus generated with the standard
`java.util.Random` API from Eclipse Temurin JDK 8u514. It contains six seeds,
12 method cases per seed, and 10,000 samples per case. Cases cover unbounded
`nextInt`, power-of-two and rejection-bounded `nextInt`, `nextLong`,
`nextBoolean`, variable-length `nextBytes`, `nextFloat`, `nextDouble`,
`nextGaussian`, and Gaussian-cache invalidation after `setSeed`.

The corpus contains no Java implementation code, Minecraft data, or assets.
Its private generator is `.agent-private/oracle/1.5.2/d01/RandomOracle.java`.
The binary format starts with `JCRNG001`, then a big-endian seed count. Each
seed is followed by its signed 64-bit value and 12 records. A record stores a
mode byte, signed 32-bit argument, sample count, payload length, and raw
big-endian output bytes. Floating point values are compared by raw IEEE bits.
`crates/game-core/tests/java_random.rs` consumes every sample directly.

To regenerate with the pinned private JDK, compile and run the helper to a
temporary output, then replace this fixture only after comparing its SHA-256
with the private run evidence. See `.agent-private/runs/2026-12-03-d01-jdk-vectors.json`.
