# RustCraft PSP Bootstrap Implementation Plan

> **Execution policy:** implement inline as the single primary agent required by `AGENTS.md`; do not delegate or spawn agents. Steps use checkbox tracking.

**Goal:** establish a small, buildable Rust workspace and a real bootstrap validator without adding gameplay placeholders.

**Architecture:** Begin with one host-only `xtask` crate, because no engine code exists yet and empty gameplay crates are prohibited. Its ledger validator parses the private task registry, checks schema and DAG integrity, and its bootstrap command checks required project files, private ignore rules, and tracked-file leaks. Future engine/platform crates are added only when their task-DAG slice has real behavior.

**Tech Stack:** Rust 1.98.1 stable for this bootstrap host workspace; Rust 2021; host-only `serde_json = 1.0.154` pinned exactly and in `Cargo.lock`. The final PSP nightly and SDK remain A02 work and are not inferred from this bootstrap pin.

**Spec:** `SPEC.md` §§0, 3, 4, 23 and 24; existing design: `docs/superpowers/specs/2026-12-03-rustcraft-psp-design.md`.

## Global Constraints

- Target PSP-3000 with 64 MiB physical RAM; do not treat physical RAM as heap.
- Gameplay core will be `no_std + alloc`; this first `xtask` is host-only.
- Do not add a JVM, emulator, original game code/assets, or private notes to public Git.
- Do not fabricate test evidence or mark unimplemented systems complete.
- Preserve the current dirty `.gitignore`, `AGENTS.md`, and design note; never push changes.
- Keep the single-primary-agent policy and execute tasks in SPEC §23 dependency order.

## Review Focus

- Duplicate IDs or dependencies can make a ledger look complete while omitting work; reject duplicates and dangling edges.
- A cyclic task graph can deadlock readiness; reject cycles and self-dependencies.
- Unknown task states can bypass release checks; accept only the SPEC-defined states.
- A `PASS` without evidence is false completion; reject it.
- Ignored private paths may already be tracked; check Git's index separately from `.gitignore`.

---

### Task 1: Ledger validation library

**Files:**
- Create: `tools/xtask/Cargo.toml`
- Create: `tools/xtask/src/lib.rs`

**Interfaces:**
- `pub fn validate_ledger(value: &serde_json::Value) -> Result<LedgerSummary, Vec<String>>`
- `LedgerSummary` reports task count, readiness count by state, and dependency edge count.

- [x] Write unit tests for a valid acyclic ledger, duplicate IDs, unknown state, dangling dependency, self-dependency, dependency cycle, `PASS` without evidence, `PASS` with an incomplete dependency, `PASS` without a source fingerprint, and missing acceptance ID.
- [x] Run `cargo test -p xtask`; confirm the tests fail because the API is not implemented.
- [x] Implement typed validation with exact accepted states: `NOT_STARTED`, `READY`, `IN_PROGRESS`, `IMPLEMENTED_UNVERIFIED`, `PASS`, `STALE`, `BLOCKED`, `FAILED`. Check schema/revision, unique nonempty IDs, nonempty acceptance and next action, dependency existence, no self-edge, acyclicity, dependency readiness for active/PASS states, evidence and a nonempty source fingerprint for `PASS`.
- [x] Rerun the focused tests and the full crate test suite; all cases must pass without warnings.

### Task 2: CLI and repository bootstrap checks

**Files:**
- Create: `tools/xtask/src/main.rs`
- Modify: root `Cargo.toml`
- Create: root `Cargo.lock` through Cargo resolution
- Create: root `rust-toolchain.toml` for the observed bootstrap compiler

**Interfaces:**
- `xtask verify-ledger [--path PATH]` validates JSON and exits nonzero on any issue.
- `xtask verify-bootstrap [--repo PATH]` validates required root documents, ledger, seven private ignore probes, and confirms no `.agent-private` files are tracked.

- [x] Write CLI integration tests for successful validation and rejection of an invalid ledger; verify exit codes and actionable diagnostics.
- [x] Run the tests and confirm the missing subcommands fail as expected.
- [x] Create a resolver-2 workspace containing only `tools/xtask`; pin `serde_json` exactly to 1.0.154. Do not create empty engine or application crates.
- [x] Implement root discovery and both commands using only local files and `git check-ignore` / `git ls-files`; do not download or execute reference artifacts.
- [x] Run `cargo test -p xtask` and `cargo run -p xtask -- verify-bootstrap`.

### Task 3: Bootstrap status and repeatable evidence

**Files:**
- Create: `STATUS.md`
- Create: `docs/compat/matrix.md`
- Create: `docs/toolchain.md`
- Modify: `.agent-private/STATE.md`, `NEXT.md`, `tasks.json`, `CHANGELOG.md`

- [x] Write public status that names A01 as in progress, says no gameplay compatibility is claimed, and distinguishes ext4/reference provenance from product implementation.
- [x] Write a compatibility matrix that records no feature PASS until A07 produces the actual version catalog and evidence; do not invent catalog counts.
- [x] Record the observed host compiler and Cargo versions; state that PSP SDK/nightly selection is pending A02.
- [x] Run `cargo fmt --all -- --check`, `cargo test -p xtask`, `cargo run -p xtask -- verify-bootstrap`, JSON parsing, `git check-ignore`, and `git ls-files` leak checks. Record exact command results in `.agent-private/`.
- [x] Reconcile A01 evidence and next action. Keep A01 `IN_PROGRESS` until these validations pass; do not mark any downstream task PASS.
