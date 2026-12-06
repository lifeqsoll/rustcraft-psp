# PSP renderer status

## Startup color pages

The PSP backend configures two PSM5650 color pages and a shared depth page in
eDRAM. The pinned GU binding's `sceGuDisplay(true)` selects the configured
display page immediately for the next VBlank. The renderer previously enabled
scanout before issuing any clear, leaving the first displayed page dependent on
old eDRAM contents.

Initialization now clears both allocated color pages through the GU command
list, synchronizes completion, restores the front page as the first render
target, and only then enables scanout. The host framebuffer-layout regression
checks that both color-page offsets are valid surfaces. Workspace host tests,
strict Clippy, and the PSP target build pass for this change.

This addresses possible stale pixels during cold startup only. It does not
establish the cause of the moving blue region reported during gameplay. No
physical PSP-3000 validation has yet been made with this change. Continue A05
with an isolated profile and compare a framebuffer capture with the screen
photo while the artifact is visible; PPSSPP is not hardware evidence.

## Current PPSSPP smoke

The exact A05 package from source `f65c4fdc27ee74de40103806c9760df13e2d9c2f` entered a copied seed-3 Anvil world under PPSSPP 1.20.4. The runtime reached `interactive_ready`, loaded the center chunk from Anvil, logged 162 diagnostic rows with no guest or host error markers, and left the copied source region unchanged. The captured world view is private project evidence. This confirms the emulator startup/world path only; it cannot establish whether the PSP-3000 blue-band artifact is fixed.

The 2026-12-07 follow-up fog capture is inconclusive: the forced camera view is dominated by nearby stone walls and provides no distant terrain horizon against which to judge the fog. No fog visual PASS is claimed.

## Existing hardware-path audit

Earlier source review covered framebuffer bounds/stride, PSM5650 surfaces,
display and VBlank ordering, GU list capacity, uploaded vertex cache writeback,
eDRAM texture aliasing, texture cache invalidation, and synchronous resource
reuse. A separate confirmed texture-upload cache issue was fixed in the r18
source; its relationship to the reported in-game artifact remains unverified.

The unresolved hardware questions are physical scanout/cache behavior, display
timing, and whether the observed pattern is present in framebuffer memory or
introduced after scanout. Do not report the visual issue as fixed from host or
PPSSPP results alone.
