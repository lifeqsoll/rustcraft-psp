# Village start planner Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build one host-tested, Java 1.5.2-compatible Village start planner from the existing detached kernels.

**Architecture:** Keep bootstrap, root roads, queued road expansions, and StructureStart alignment in the existing `worldgen::village` module. The new planner returns an ordered graph and final RNG state, accepts biome-query results through a callback, and does not perform world writes.

**Tech Stack:** Rust 2024 workspace, existing `rustcraft-core` and `JavaRandom`; no new crates.

**Spec:** `SPEC.md`, E04 population and compatibility requirements. Design: `docs/superpowers/specs/2026-12-28-village-start-planner-design.md`.

## Global Constraints

- Preserve the complete SPEC.md scope and all release gates.
- Target PSP-3000 with 64 MiB physical RAM; this detached planner adds no runtime allocation path to the PSP loop.
- Use native Rust with no JVM or emulation in the shipped engine.
- Do not mark full E04, world population, or Village runtime placement as PASS.
- Keep original Minecraft JARs, decompiled source, private notes, and proprietary assets out of the public repository.
- Keep biome callbacks and Java RNG behavior explicit; do not guess missing oracle results.

## Review Focus

- Negative source-chunk coordinates: the fixed `(-42, 51)` fixture exercises Java-compatible coordinate arithmetic.
- Biome gates: the full callback sequence and six result values must match the pinned original-server query fixture.
- Empty road queue: the planner must terminate without an extra RNG draw after the queue drains.
- Unsupported factory or invalid expansion: return an error without exposing a partial result.
- StructureStart alignment: every graph piece and aggregate bound must shift by the Java draw, and the next RNG value must match the oracle.

---

### Task 1: Full Village start graph kernel

**Files:**
- Create: `crates/game-core/tests/worldgen_village_complete_start.rs`
- Create: `crates/game-core/tests/fixtures/mc152-village-complete-start-v1.tsv`
- Modify: `crates/game-core/src/worldgen/village.rs`
- Modify: `docs/compat/world-generation.md`
- Modify: `.agent-private/tasks.json`, `.agent-private/STATE.md`, and `.agent-private/NEXT.md`

**Interfaces:**
- Consumes: `village_start_bootstrap`, `village_start_geometry`, `expand_village_road_once`, and `align_village_start_bounds`.
- Produces: `generate_village_start_plan(world_seed: i64, source_chunk: ChunkPos, size: i32, biome_allowed: impl FnMut(i32, i32, i32) -> bool) -> Result<VillageStartPlan, VillageStartPlanError>`.
- `VillageStartPlan` carries ordered pieces, aligned aggregate bounds, alignment details, and the final `JavaRandom` state.

- [x] **Step 1: Add a public sanitized Java trace fixture and the complete planner test.** Pin the 20 class/direction/depth/bounds rows, six biome callbacks, aligned bounds, and next Java `nextLong()` value.
- [x] **Step 2: Run the focused test and confirm it fails because `generate_village_start_plan` is not implemented.**
- [x] **Step 3: Implement the planner in `village.rs`.** Compose the existing exact kernels locally, preserve graph insertion order, drain the pending `ahm.i` RNG queue after `ahm.j`, align every piece, and return no partial plan on error.
- [x] **Step 4: Run the focused test and verify all callback, graph, bounds, and RNG assertions pass.**
- [x] **Step 5: Run the workspace tests, strict Clippy, formatting and diff checks; run a PSP-target core check.**
- [x] **Step 6: Update the E04 ledger, compatibility notes, and private checkpoint with exact evidence and the next missing population dependency.** Keep E04 and runtime Village placement incomplete.
- [x] **Step 7: Commit only the verified planner code, fixture, test, design/plan docs, and compatibility documentation.** Keep `.agent-private` local.
