# PSP-3000 A04 graphics and audio checklist

This checklist is for the later physical-device pass. PPSSPP smoke evidence does not complete it; record each result only after running the diagnostic on an actual PSP-3000.

## Before launch

- [ ] Record PSP model, firmware, and existing user-mode CFW/runtime configuration. Do not change firmware or install kernel modules for this test.
- [ ] Install the A04 diagnostic EBOOT on Memory Stick and launch it from the XMB.
- [ ] Record startup free user RAM, largest free block, and VRAM separately. Do not treat physical RAM as available heap.
- [ ] Confirm the packaged EBOOT reports high-memory `MEMSIZE=1` in its SFO.

## Graphics and audio

- [ ] Confirm 480×272 output with no blank, clipped, or corrupted regions.
- [ ] Confirm the colored triangle and all visible checker-textured cube faces render while the cube rotates.
- [ ] Confirm the display remains stable over the full diagnostic run and there is no tearing or stale frame reuse.
- [ ] Confirm the synthetic tone is audible at a safe volume and ends without a stuck channel.
- [ ] Record the A04 framebuffer offsets, total surface bytes, remaining VRAM, frame count, average frame interval, and worst frame interval from the saved diagnostic record.

## Storage and exit

- [ ] Confirm `platform-probe.bin` is created, flushed, readable, and contains both the A04 render record and pass marker.
- [ ] Confirm the diagnostic exits cleanly and can be launched again without stale GU/audio state.
- [ ] If available, repeat once after HOME exit and once after suspend/resume; record unsupported or unavailable triggers explicitly.
- [ ] Compare Memory Stick contents before and after; no unrelated files should change.

## Results

No physical PSP-3000 result has been recorded yet. Enter device details, date, observed results, and diagnostic SHA-256 in a separate private run record when this checklist is executed.
