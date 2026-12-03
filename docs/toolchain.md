# Toolchain and PSP build

## Host bootstrap

- Host: `x86_64-unknown-linux-gnu`.
- Project Rust pin: `nightly-2026-04-13`; `rust-src` is required by the PSP `-Z build-std` path. Clippy and rustfmt are installed for the host workspace.
- Verified compiler: `rustc 1.97.0-nightly (14196dbfa 2026-04-12)`; Cargo: `1.97.0-nightly (eb94155a9 2026-04-09)`.
- The host-only `tools/xtask` dependency `serde_json` is exactly pinned in the root `Cargo.lock`.

## PSP SDK and packer

- SDK: [`AndrewAltimit/rust-psp` commit `e4cc06f6fa50fa45dc3ae8b332e8a2b67625f588`](https://github.com/AndrewAltimit/rust-psp/tree/e4cc06f6fa50fa45dc3ae8b332e8a2b67625f588). The SDK's `psp` crate is MIT licensed; its license file also retains the PSPSDK reference code's BSD-3-Clause notice.
- The pinned README and CI image both specify `nightly-2026-04-13` with `rust-src`. The target build uses the crate's built-in `mipsel-sony-psp` target and `-Z build-std`.
- The app uses `#![no_std]`, `#![no_main]`, `psp::module!` (the SDK documents this as user mode; `module_kernel!` is a separate kernel-mode macro and is not enabled), and `psp_main`.
- The host packer is built from the same commit using the observed stable host compiler: `cargo +1.98.1 install --git https://github.com/AndrewAltimit/rust-psp --rev e4cc06f6fa50fa45dc3ae8b332e8a2b67625f588 --locked --root "$REPO_ROOT/.agent-private/sdk/install" cargo-psp`. Its `cargo-psp` wrapper invokes `prxgen`, `mksfo`, and `pack-pbp`; all five installed binaries are `cargo-psp`, `prxgen`, `mksfo`, `pack-pbp`, and `prxmin`. The pinned CLI reports version `0.1` for the four packaging tools; Cargo install reports `cargo-psp v1.0.0`.
- Inspection found that this SDK's `Psp.toml` and `mksfo` do not expose `MEMSIZE`. A default SDK PBP was parsed and contained no `MEMSIZE`. Per SPEC §3, `xtask package-psp` writes a deterministic PARAM.SFO containing `MEMSIZE=1`, then calls the pinned `pack-pbp`; it verifies the packaged SFO and DATA.PSP bytes before publishing, and refuses to overwrite an existing output.

## Reproduce the smoke EBOOT

The tracked [`examples/psp-smoke`](../examples/psp-smoke/) crate is only an SDK/build-chain check, not gameplay content. Its `Cargo.toml` pins the SDK Git revision and its `Cargo.lock` pins transitive dependencies.

```sh
REPO_ROOT="$(git rev-parse --show-toplevel)"
export PATH="$REPO_ROOT/.agent-private/sdk/install/bin:$PATH"
export CARGO_TARGET_DIR="$REPO_ROOT/target/psp-smoke"

cargo clean --manifest-path "$REPO_ROOT/examples/psp-smoke/Cargo.toml" \
  --target-dir "$CARGO_TARGET_DIR"
(cd "$REPO_ROOT/examples/psp-smoke" && cargo psp --locked --release)
cargo run --locked -p xtask -- package-psp \
  --prx "$CARGO_TARGET_DIR/mipsel-sony-psp/release/rustcraft-psp-smoke.prx" \
  --output "$CARGO_TARGET_DIR/mipsel-sony-psp/release/RustCraft-PSP-MEMSIZE1.PBP" \
  --title "RustCraft PSP SDK Smoke Test" \
  --disc-id RCPS00001 \
  --pack-pbp "$REPO_ROOT/.agent-private/sdk/install/bin/pack-pbp"
```

Run the clean/build/package sequence twice and compare the SHA-256 output for the PRX and final PBP to check reproducibility. Keep `.agent-private/` out of Git; tool installation and generated EBOOTs are local artifacts.

## Verified A02 output

- The clean optimized build produced a 32-bit little-endian MIPS R3000 executable (ELF `e_machine=8`) and PRX. The module info came from `psp::module!`, whose SDK expansion sets the module attribute to zero (user mode).
- The final PBP is 246,568 bytes, with a 336-byte PARAM.SFO; independent parsing found `MEMSIZE=1` and confirmed DATA.PSP is byte-identical to the built PRX.
- Two clean builds produced identical SHA-256 values: final PBP `4b4ca48dfd9d0f0116f873e293938c99d3fc356de9dd5045f2ef46abb0cce05b`, PRX `661a01ab852f37b984a4dc62178bd5698d07d225c354f48cfb10df4d697b0d1d`, ELF `a5f6f6ccdbf36d7c8e445c697d97382313632bc6f05b7acf019f5998cf7f7671`.
- No physical PSP or emulator run was performed. `MEMSIZE=1` is verified in the packaged metadata; available user memory, firmware behavior and allocator budget still require real PSP-3000 diagnostics under A05.

## A03 platform diagnostic

`examples/psp-smoke` now uses the portable `rustcraft-platform-api` and the
separate `rustcraft-platform-psp` backend. The user-mode diagnostic samples
monotonic time and controller state, registers exit/power callbacks, queries
free RAM/largest RAM block/eDRAM, creates and lists a Memory Stick directory,
checks file write/read/seek, renames the file, synchronizes `ms0:`, and writes
an explicit pass marker. Its PPSSPP run and log are recorded privately in
`.agent-private/runs/2026-12-03-a03-platform.json`; the emulator does not satisfy
the physical-device gate in A05.

The A03 run built a MIPS R3000 user-mode PRX and packaged it with
`MEMSIZE=1`. Host mock tests cover partial and failing I/O, lifecycle flags,
input transitions, clock regression, checked heap quotas, and separate memory
metrics. The `tracked_heap_bytes` field reports RustCraft-managed quota usage;
it does not claim to include SDK/runtime allocations.
