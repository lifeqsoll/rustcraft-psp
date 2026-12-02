# Toolchain record

## Bootstrap host

- Host target: `x86_64-unknown-linux-gnu`.
- Observed compiler: `rustc 1.98.1 (48a229cea 2026-09-01)`.
- Observed Cargo: `cargo 1.98.1 (797e8a9bc 2026-08-05)`.
- `rust-toolchain.toml` pins the bootstrap host to Rust 1.98.1 and requests the installed `clippy` and `rustfmt` components.
- `tools/xtask` is host-only. `serde_json` is pinned exactly to 1.0.154 and recorded in `Cargo.lock`.

## PSP target

The final PSP SDK commit, required nightly, host packer tools, user-mode flags, memory metadata and clean EBOOT build are not yet verified. A02 must inspect the selected SDK source, license, API and command help, then replace the bootstrap toolchain pin with the verified project toolchain and record reproducible build inputs. No PSP target build is claimed by this document.
