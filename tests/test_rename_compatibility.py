"""Verify the former entry point and data layout with synthetic state."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from chorastra import guard, policy
from chorastra.store import Store


class RenameCompatibilityTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.legacy = self.root / ("Synodia" if os.name == "nt" else "synodia")
        self.current = self.root / ("Chorastra" if os.name == "nt" else "chorastra")
        self.legacy.mkdir()
        (self.legacy / "config.json").write_text('{"language": "en"}', encoding="utf-8")
        self.db = self.legacy / "synodia.db"
        Store(self.db).add_note("objective", "Synthetic pre-rename note")
        self.env = {key: value for key, value in os.environ.items()
                    if key not in ("CHORASTRA_HOME", "SYNODIA_HOME")}
        self.env.update(LOCALAPPDATA=str(self.root), XDG_DATA_HOME=str(self.root), PYTHONUTF8="1")

    def run_cli(self, module, *args, **overrides):
        result = subprocess.run([sys.executable, "-B", "-m", module, *args],
                                env={**self.env, **overrides}, capture_output=True,
                                encoding="utf-8", timeout=10, check=True)
        return result

    def test_reuses_installed_legacy_home_and_database(self):
        with patch.dict(os.environ, self.env, clear=True), patch.object(policy, "checkout_root", return_value=None):
            self.assertEqual(policy.default_state(), self.legacy)
            self.assertEqual(policy.database_path(policy.state_home()), self.db)
        self.assertFalse(self.current.exists())
        self.assertFalse((self.legacy / "chorastra.db").exists())

    def test_old_command_and_home_keep_history(self):
        result = self.run_cli("synodia", "--version", SYNODIA_HOME=str(self.legacy))
        self.assertEqual(result.stdout.split()[0], "chorastra")
        self.assertIn("deprecated", result.stderr)
        result = self.run_cli("chorastra", "memory", "brief", SYNODIA_HOME=str(self.legacy))
        self.assertIn("Synthetic pre-rename note", result.stdout)
        self.assertFalse((self.legacy / "chorastra.db").exists())

    def test_relocated_copy_uses_new_names_and_keeps_history(self):
        shutil.copytree(self.legacy, self.current)
        (self.current / "synodia.db").rename(self.current / "chorastra.db")
        self.run_cli("chorastra", "note", "add", "decision", "This is a synthetic migration",
                     SYNODIA_HOME=str(self.legacy), CHORASTRA_HOME=str(self.current))
        old_notes = Store(self.db).query("SELECT text FROM notes ORDER BY id")
        new_notes = Store(self.current / "chorastra.db").query("SELECT text FROM notes ORDER BY id")
        self.assertEqual([note["text"] for note in old_notes], ["Synthetic pre-rename note"])
        self.assertEqual([note["text"] for note in new_notes],
                         ["Synthetic pre-rename note", "This is a synthetic migration"])

    def test_previous_nesting_marker_remains_blocked(self):
        with patch.dict(os.environ, {**self.env, "SYNODIA_DEPTH": "1"}, clear=True):
            with self.assertRaises(policy.PolicyError):
                guard.check_nesting(Store(self.db))


if __name__ == "__main__":
    unittest.main()
