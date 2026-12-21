"""Black-box CLI and SQLite tests covering the five modes, apply, undo, bundles, and permissions."""
from __future__ import annotations

import json
import tempfile
import unittest
import zipfile
from pathlib import Path

from ._harness import (
    MockOllamaServer,
    TASK_ID_RE,
    db_query,
    init_git_repo,
    run_cli,
)


def _write_config(home: Path, **extra) -> None:
    cfg = {
        "language": "en",
        "allow_commercial": False,
        "auto_commercial": False,
        **extra,
    }
    (home / "config.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")


class BlackBoxCliAndModesTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        _write_config(self.home)

    def tearDown(self):
        self.tmp.cleanup()

    def test_chat_council_audit_and_plan_modes(self):
        # Chat mode
        r_chat = run_cli(self.home, "ask", "Hello chat", "-p", "fake-a", "--project", "demo", "--session", "s-chat")
        self.assertEqual(r_chat.returncode, 0, r_chat.stderr + r_chat.stdout)
        chat_tasks = db_query(self.home, "SELECT id, kind, status FROM tasks")
        self.assertTrue(any(t["kind"] == "ask" and t["status"] == "completed" for t in chat_tasks))

        # Council mode (multiple providers in parallel)
        r_council = run_cli(
            self.home, "ask", "Compare options", "-p", "fake-a", "-p", "fake-b",
            "--project", "demo", "--session", "s-council",
        )
        self.assertEqual(r_council.returncode, 0, r_council.stderr + r_council.stdout)
        council_tid = db_query(self.home, "SELECT id FROM tasks WHERE objective = ?", ("Compare options",))[0]["id"]
        council_atts = db_query(self.home, "SELECT provider, status, simulated FROM attempts WHERE task_id = ?", (council_tid,))
        self.assertEqual({a["provider"] for a in council_atts}, {"fake-a", "fake-b"})
        self.assertTrue(all(a["status"] == "succeeded" and a["simulated"] == 1 for a in council_atts))

        # Audit mode (solver + auditor)
        r_audit = run_cli(
            self.home, "ask", "Audit this design", "-p", "fake-a", "--auditor", "fake-b",
            "--project", "demo", "--session", "s-audit",
        )
        self.assertEqual(r_audit.returncode, 0, r_audit.stderr + r_audit.stdout)
        all_tasks = db_query(self.home, "SELECT id, kind, objective, meta FROM tasks ORDER BY created_at")
        self.assertTrue(any(t["objective"] == "Audit this design" for t in all_tasks))
        audit_atts = db_query(self.home, "SELECT provider, status FROM attempts")
        self.assertTrue(any(a["provider"] == "fake-b" and a["status"] == "succeeded" for a in audit_atts))

        # Plan mode + dry-run + execute
        r_plan = run_cli(
            self.home, "plan", "Write tests for demo", "--project", "demo",
            "--chain", "fake:plan", "--executors", "fake",
        )
        self.assertEqual(r_plan.returncode, 0, r_plan.stderr + r_plan.stdout)
        plan_row = db_query(self.home, "SELECT id, kind, meta FROM tasks WHERE kind = 'plan'")[0]
        plan_tid = plan_row["id"]
        plan_meta = json.loads(plan_row["meta"])
        self.assertTrue(plan_meta["plan"]["pasos"])

        r_dry = run_cli(self.home, "plan", "run", plan_tid)
        self.assertEqual(r_dry.returncode, 3, r_dry.stderr + r_dry.stdout)
        self.assertIn("text", (r_dry.stdout + r_dry.stderr).lower())

        r_run = run_cli(self.home, "plan", "run", plan_tid, "--yes")
        self.assertEqual(r_run.returncode, 0, r_run.stderr + r_run.stdout)
        plan_meta_after = json.loads(db_query(self.home, "SELECT meta FROM tasks WHERE id = ?", (plan_tid,))[0]["meta"])
        self.assertTrue(plan_meta_after.get("ejecutado"))

    def test_agent_apply_and_undo_with_loopback_mock_ollama(self):
        repo = self.root / "repo"
        init_git_repo(repo, {"app.py": "def greet():\n    return 'hi'\n"})
        reply = (
            "<<<PATCH: app.py>>>\n"
            "<<<SEARCH>>>\n"
            "    return 'hi'\n"
            "<<<REPLACE>>>\n"
            "    return 'updated'\n"
            "<<<END>>>\n"
            "Updated greet."
        )
        with MockOllamaServer(reply) as ollama:
            _write_config(
                self.home,
                local_models=[{
                    "name": "bb-local",
                    "model": "bb-model:1b",
                    "url": ollama.url,
                    "style": "ollama",
                    "vision": False,
                }],
            )
            r_perm = run_cli(self.home, "permissions", "demo", "--mode", "edit")
            self.assertEqual(r_perm.returncode, 0, r_perm.stderr + r_perm.stdout)

            r_agent = run_cli(
                self.home, "agent", str(repo), "Update greet in app.py",
                "-p", "bb-local", "--project", "demo", "--mode", "edit", "--data", "work",
            )
            self.assertEqual(r_agent.returncode, 0, r_agent.stderr + r_agent.stdout)
            match = TASK_ID_RE.search(r_agent.stdout)
            self.assertIsNotNone(match, r_agent.stdout)
            tid = match.group(1)

            # Working copy is isolated: real repo is untouched before apply.
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hi'\n")

            r_changes = run_cli(self.home, "changes", tid, "--json")
            self.assertEqual(r_changes.returncode, 0, r_changes.stderr + r_changes.stdout)
            changes = json.loads(r_changes.stdout)
            self.assertEqual([c["path"] for c in changes], ["app.py"])

            r_preview = run_cli(self.home, "apply", tid)
            self.assertEqual(r_preview.returncode, 3, r_preview.stderr + r_preview.stdout)
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hi'\n")

            r_apply = run_cli(self.home, "apply", tid, "--yes")
            self.assertEqual(r_apply.returncode, 0, r_apply.stderr + r_apply.stdout)
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'updated'\n")

            r_undo_prev = run_cli(self.home, "undo", tid, "--json")
            self.assertEqual(r_undo_prev.returncode, 3, r_undo_prev.stderr + r_undo_prev.stdout)
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'updated'\n")

            r_undo = run_cli(self.home, "undo", tid, "--yes", "--json")
            self.assertEqual(r_undo.returncode, 0, r_undo.stderr + r_undo.stdout)
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hi'\n")

            agent_meta = json.loads(db_query(self.home, "SELECT meta FROM tasks WHERE id = ?", (tid,))[0]["meta"])
            self.assertTrue(agent_meta["undone"]["undone"])

    def test_permissions_and_bundle_export_import(self):
        # Permissions: default ask, update to edit/read, and disabled paid provider rejected.
        r_default = run_cli(self.home, "permissions", "secproj")
        self.assertEqual(r_default.returncode, 0, r_default.stderr + r_default.stdout)
        r_edit = run_cli(self.home, "permissions", "secproj", "--mode", "edit", "--threshold", "2500")
        self.assertEqual(r_edit.returncode, 0, r_edit.stderr + r_edit.stdout)
        self.assertIn("2500", r_edit.stdout)
        r_blocked = run_cli(self.home, "ask", "secret", "-p", "claude", "--data", "work")
        self.assertEqual(r_blocked.returncode, 2, r_blocked.stderr + r_blocked.stdout)

        # Populate project instructions, knowledge, and chat turn, then export/import bundle.
        inst_file = self.root / "instructions.md"
        inst_file.write_text("Keep responses short.\n", encoding="utf-8")
        know_file = self.root / "notes.md"
        know_file.write_text("Black-box knowledge marker.\n", encoding="utf-8")
        self.assertEqual(
            run_cli(self.home, "project", "demo", "--instructions", str(inst_file), "--add", str(know_file)).returncode,
            0,
        )
        self.assertEqual(
            run_cli(self.home, "ask", "Saved turn question", "-p", "fake-a", "--project", "demo", "--session", "s1").returncode,
            0,
        )
        bundle_zip = self.root / "demo.zip"
        r_prev = run_cli(self.home, "project", "demo", "--export-bundle", str(bundle_zip))
        self.assertEqual(r_prev.returncode, 0, r_prev.stderr + r_prev.stdout)
        self.assertFalse(bundle_zip.exists())

        r_exp = run_cli(self.home, "project", "demo", "--export-bundle", str(bundle_zip), "--yes")
        self.assertEqual(r_exp.returncode, 0, r_exp.stderr + r_exp.stdout)
        self.assertTrue(bundle_zip.is_file())
        with zipfile.ZipFile(bundle_zip) as zf:
            names = set(zf.namelist())
        self.assertIn("manifest.json", names)

        # Import into a fresh CHORASTRA_HOME.
        home2 = self.root / "home2"
        home2.mkdir()
        _write_config(home2)
        r_imp = run_cli(home2, "project", "restored", "--import-bundle", str(bundle_zip))
        self.assertEqual(r_imp.returncode, 0, r_imp.stderr + r_imp.stdout)
        imported_tasks = db_query(home2, "SELECT objective FROM tasks")
        self.assertTrue(any(t["objective"] == "Saved turn question" for t in imported_tasks))
        self.assertIn("Keep responses short.", (home2 / "proyectos" / "restored" / "instrucciones.md").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
