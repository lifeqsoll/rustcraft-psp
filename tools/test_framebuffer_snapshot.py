import unittest
from pathlib import Path


REPOSITORY_ROOT = Path(__file__).resolve().parents[1]
GRAPHICS_SOURCE = REPOSITORY_ROOT / "crates/platform-psp/src/graphics.rs"


class FramebufferSnapshotTests(unittest.TestCase):
    def test_snapshot_reads_active_display_before_any_vblank_wait(self):
        source = GRAPHICS_SOURCE.read_text(encoding="utf-8")
        start = source.index("fn save_framebuffer_snapshot(")
        end = source.index("\n    fn initialize_gu(", start)
        snapshot = source[start:end]

        self.assertNotIn("sceDisplayWaitVblankStart", snapshot)
        self.assertIn("sceDisplayGetFrameBuf", snapshot)
        self.assertIn("DisplaySetBufSync::Immediate", snapshot)


if __name__ == "__main__":
    unittest.main()
