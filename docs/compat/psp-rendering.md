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
