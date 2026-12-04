# PSP renderer diagnostic scene

This opt-in PSP build is a separate diagnostic harness for GU transforms,
depth, culling, viewport orientation, and chunk-relative translations. It draws
nine chunk-sized floor tiles, colored world-axis rails, and three cubes. It does
not replace the interactive or generated-world EBOOT distributed under `dist/`.

Build it into its own private target directory:

```sh
cd examples/psp-smoke
CARGO_TARGET_DIR="../../.agent-private/build/render-diagnostic" \
  cargo +nightly-2026-04-13 psp --locked --release --features render-diagnostic
```

The EBOOT appears under
`.agent-private/build/render-diagnostic/mipsel-sony-psp/release/EBOOT.PBP`.
Keep it separate from `dist/RustCraft-PSP-Creative-Flight-Test/`; that folder
must contain the normal generated-world game build. The December 4, 2026
PPSSPP capture and validation record are kept in `.agent-private/runs/`.
