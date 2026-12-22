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

        r_run = run_cli(self.home, "plan", "run", plan_tid, "--yes", "--skip-invalid")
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

    def test_two_step_edit_plan_shared_copy_brief_lifecycle_and_undo(self):
        repo = self.root / "plan_repo"
        init_git_repo(repo, {"app.py": "def greet():\n    return 'hi'\n"})

        def reply_fn(prompt: str) -> str:
            if "Return only a work plan." in prompt:
                return (
                    "STEP 1 | bb-local | edit | Update app.py greeting to step1\n"
                    "STEP 2 | bb-local | edit | Update app.py greeting to step2\n"
                    "STEP 3 | bb-local | text | Summarize app.py\n"
                    "RISKS: none"
                )
            if "Update app.py greeting to step1" in prompt:
                return (
                    "<<<PATCH: app.py>>>\n<<<SEARCH>>>\n    return 'hi'\n"
                    "<<<REPLACE>>>\n    return 'step1'\n<<<END>>>\nStep 1 applied."
                )
            if "Update app.py greeting to step2" in prompt:
                return (
                    "<<<PATCH: app.py>>>\n<<<SEARCH>>>\n    return 'step1'\n"
                    "<<<REPLACE>>>\n    return 'step2'\n<<<END>>>\nStep 2 applied."
                )
            if "Summarize app.py" in prompt:
                return "SAW_STEP2: app.py returns step2" if "step2" in prompt else "SAW_OLD"
            return "fallback"

        def done_section(brief_json: dict) -> str:
            text = brief_json.get("texto") or ""
            if "## Hecho" not in text:
                return ""
            return text.split("## Hecho", 1)[1].split("## Pendiente", 1)[0].strip()

        with MockOllamaServer(reply_fn) as ollama:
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
            self.assertEqual(run_cli(self.home, "permissions", "demo", "--mode", "edit").returncode, 0)
            r_plan = run_cli(
                self.home, "plan", "Update greeting twice and summarize",
                "--project", "demo", "--chain", "bb-local", "--executors", "bb-local",
                "--folder", str(repo), "--data", "work",
            )
            self.assertEqual(r_plan.returncode, 0, r_plan.stderr + r_plan.stdout)
            plan_row = db_query(self.home, "SELECT id, meta FROM tasks WHERE kind = 'plan'")[0]
            plan_tid = plan_row["id"]

            r_run = run_cli(self.home, "plan", "run", plan_tid, "--yes", "--folder", str(repo), timeout=60.0)
            self.assertEqual(r_run.returncode, 0, r_run.stderr + r_run.stdout)

            # Before apply: real repo unchanged, objectives clean, text step saw step2, brief Done empty.
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hi'\n")
            plan_meta = json.loads(db_query(self.home, "SELECT meta FROM tasks WHERE id = ?", (plan_tid,))[0]["meta"])
            step_results = plan_meta["step_results"]
            self.assertEqual(len(step_results), 3)
            last_agent_tid = step_results[1]["task_id"]
            text_tid = step_results[2]["task_id"]
            for sr in step_results:
                obj = db_query(self.home, "SELECT objective FROM tasks WHERE id = ?", (sr["task_id"],))[0]["objective"]
                self.assertNotIn("Previous step summary:", obj)
            text_out = db_query(self.home, "SELECT output FROM attempts WHERE task_id = ?", (text_tid,))[0]["output"]
            self.assertIn("SAW_STEP2", text_out)

            run_cli(self.home, "brief", "demo", "update")
            r_b1 = run_cli(self.home, "brief", "demo", "--json")
            self.assertEqual(r_b1.returncode, 0, r_b1.stderr)
            self.assertEqual(done_section(json.loads(r_b1.stdout)), "")

            # After apply: real repo has step2, brief Done lists both original plan steps.
            r_ap = run_cli(self.home, "apply", last_agent_tid, "--yes")
            self.assertEqual(r_ap.returncode, 0, r_ap.stderr + r_ap.stdout)
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'step2'\n")

            run_cli(self.home, "brief", "demo", "update")
            r_b2 = run_cli(self.home, "brief", "demo", "--json")
            self.assertEqual(r_b2.returncode, 0, r_b2.stderr)
            done_after_apply = done_section(json.loads(r_b2.stdout))
            self.assertIn("- plan: Update app.py greeting to step1", done_after_apply)
            self.assertIn("- plan: Update app.py greeting to step2", done_after_apply)
            self.assertNotIn("Previous step summary:", done_after_apply)
            self.assertNotIn("- agente:", done_after_apply)

            # After undo: real repo restored and brief Done cleared.
            r_un = run_cli(self.home, "undo", last_agent_tid, "--yes")
            self.assertEqual(r_un.returncode, 0, r_un.stderr + r_un.stdout)
            self.assertEqual((repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hi'\n")

            r_b3 = run_cli(self.home, "brief", "demo", "--json")
            self.assertEqual(r_b3.returncode, 0, r_b3.stderr)
            self.assertEqual(done_section(json.loads(r_b3.stdout)), "")

    def test_plan_spend_threshold_stops_without_confirm_spend(self):
        import sqlite3, time
        _write_config(
            self.home,
            allow_commercial=True,
            providers={"claude": {"enabled": True, "data": ["personal"]}},
        )
        self.assertEqual(run_cli(self.home, "permissions", "spendproj", "--threshold", "50").returncode, 0)
        plan_tid = "T-20261222-000001-spend1"
        plan_meta = {
            "data": "personal", "project": "spendproj", "session": None,
            "plan": {
                "pasos": [
                    {"n": 1, "ejecutor": "claude", "tipo": "text", "tarea": "Explain spend guard", "valido": True, "motivo": None},
                ],
                "riesgos": None,
            },
        }
        now = time.time()
        conn = sqlite3.connect(self.home / "chorastra.db")
        try:
            conn.execute(
                "INSERT INTO tasks (id, kind, objective, status, meta, created_at, updated_at) VALUES (?, 'plan', ?, 'completed', ?, ?, ?)",
                (plan_tid, "Spend test plan", json.dumps(plan_meta), now, now),
            )
            conn.commit()
        finally:
            conn.close()

        r_dry = run_cli(self.home, "plan", "run", plan_tid)
        self.assertEqual(r_dry.returncode, 3, r_dry.stderr + r_dry.stdout)
        self.assertIn("--confirm-spend", r_dry.stdout + r_dry.stderr)

        r_stop = run_cli(self.home, "plan", "run", plan_tid, "--yes")
        self.assertEqual(r_stop.returncode, 2, r_stop.stderr + r_stop.stdout)
        self.assertIn("--confirm-spend", r_stop.stderr + r_stop.stdout)
        children = db_query(self.home, "SELECT id FROM tasks WHERE id != ?", (plan_tid,))
        self.assertEqual(children, [])


if __name__ == "__main__":
    unittest.main()
