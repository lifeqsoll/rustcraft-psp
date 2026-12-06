import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
INTERACTIVE = ROOT / "examples/psp-smoke/src/interactive.rs"


class InventoryDiagnosticRoutingTests(unittest.TestCase):
    def test_diagnostics_are_separate_from_the_world_save_profile(self):
        source = INTERACTIVE.read_text(encoding="utf-8")

        self.assertIn(
            'const WORLD_PROFILE_DIRECTORY: &str = concat!("ms0:/PSP/SAVEDATA/", env!("RUSTCRAFT_SAVE_PROFILE"));',
            source,
        )
        self.assertIn(
            'const DIAGNOSTIC_DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RCPSF032";',
            source,
        )
        log_path_start = source.index("const LOG_PATH: &str = concat!(")
        log_path_end = source.index(";", log_path_start)
        log_path = source[log_path_start:log_path_end]
        self.assertIn("ms0:/PSP/SAVEDATA/RCPSF032/DIAG-", log_path)
        self.assertIn('env!("RUSTCRAFT_BUILD_ID")', log_path)
        self.assertIn('".CSV"', log_path)
        self.assertIn("CreativeWorldCatalog::new(WORLD_PROFILE_DIRECTORY)", source)

    def test_inventory_action_is_flushed_before_mesh_refresh(self):
        source = INTERACTIVE.read_text(encoding="utf-8")
        start = source.index("fn log_inventory_action(")
        end = source.index("\nfn make_hud(", start)
        action_logger = source[start:end]

        self.assertTrue(action_logger.rstrip().endswith("log.flush(storage);\n}"))

    def test_each_inventory_action_requests_one_frame_of_stage_tracing(self):
        source = INTERACTIVE.read_text(encoding="utf-8")
        actions = [
            "inventory_pick_one",
            "inventory_pick_stack",
            "inventory_split_stack",
            "inventory_quick_transfer",
        ]

        for action in actions:
            start = source.index(f"if mapped.{action} {{")
            later_actions = [
                source.find(f"if mapped.{candidate} {{", start + 1)
                for candidate in actions
                if candidate != action
            ]
            next_action = min((index for index in later_actions if index >= 0), default=-1)
            block = source[start:next_action] if next_action >= 0 else source[start:]
            self.assertIn(f"if mapped.{action} {{", block)
            self.assertIn("inventory_trace_pending = true;", block)


if __name__ == "__main__":
    unittest.main()
