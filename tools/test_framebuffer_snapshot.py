import unittest
from pathlib import Path


REPOSITORY_ROOT = Path(__file__).resolve().parents[1]
GRAPHICS_SOURCE = REPOSITORY_ROOT / "crates/platform-psp/src/graphics.rs"
INTERACTIVE_SOURCE = REPOSITORY_ROOT / "examples/psp-smoke/src/interactive.rs"


class FramebufferSnapshotTests(unittest.TestCase):
    def test_snapshot_reads_active_display_before_any_vblank_wait(self):
        source = GRAPHICS_SOURCE.read_text(encoding="utf-8")
        start = source.index("fn save_framebuffer_snapshot(")
        end = source.index("\n    fn initialize_gu(", start)
        snapshot = source[start:end]

        self.assertNotIn("sceDisplayWaitVblankStart", snapshot)
        self.assertIn("sceDisplayGetFrameBuf", snapshot)
        self.assertIn("DisplaySetBufSync::Immediate", snapshot)

    def test_snapshot_path_comes_from_the_active_save_profile(self):
        graphics = GRAPHICS_SOURCE.read_text(encoding="utf-8")
        interactive = INTERACTIVE_SOURCE.read_text(encoding="utf-8")

        self.assertIn("save_framebuffer_snapshot(path)", graphics)
        self.assertNotIn("SNAPSHOT_PATH", graphics)
        self.assertIn('env!("RUSTCRAFT_SAVE_PROFILE")', interactive)
        self.assertRegex(
            interactive,
            r'capture_current_framebuffer_snapshot\(\s*savedata_path!\("FRAMEBUFFER\.RAW"\)\s*\)',
        )
        self.assertNotIn('concat!("ms0:/PSP/SAVEDATA/RCPSF019/"', interactive)


if __name__ == "__main__":
    unittest.main()
