"""Boundary contract tests protecting SQLite schema, config defaults, report, and UI JSON shapes.

These contracts guard compatibility during future incremental migrations (e.g., native/Rust components)
so any replacement can reuse the same database, CLI JSON outputs, and web interface safely.
"""
from __future__ import annotations

import sqlite3
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

from chorastra import policy, report, ui_agent, ui_routes, ui_state
from chorastra.store import Store


class ContractTests(unittest.TestCase):
    def test_sqlite_schema_contract(self):
        expected_tables = {
            "accounts": ["id", "provider", "label", "fingerprint", "confirmed", "source", "observed_at"],
            "attempts": [
                "id", "task_id", "provider", "model", "simulated", "status", "prompt_sha", "prompt_chars",
                "native_id", "pid", "owner_pid", "superseded_by", "started_at", "ended_at", "duration_s",
                "output", "error_class", "error", "exit_code", "usage",
            ],
            "chat_compaction": ["project", "session", "task_id"],
            "events": ["seq", "ts", "task_id", "attempt_id", "type", "data"],
            "notes": ["id", "kind", "text", "ref", "created_at", "closed_at", "project", "state", "source"],
            "project_model_preferences": ["project", "mode", "selection"],
            "project_templates": ["project", "name_key", "name", "body"],
            "quota_obs": [
                "id", "provider", "scope", "window", "unit", "remaining", "resets_at",
                "state", "source", "observed_at", "raw",
            ],
            "session_fork": ["project", "session", "parent", "upto", "from_task", "include", "created_at"],
            "session_meta": ["project", "session", "title", "pinned", "updated_at", "estado"],
            "session_summary": ["project", "session", "upto", "covered", "text", "source", "updated_at"],
            "tasks": ["id", "kind", "objective", "status", "parent_id", "created_at", "updated_at", "cancel_requested", "meta"],
        }
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            con = sqlite3.connect(store.path)
            try:
                tables = {
                    row[0]: [col[1] for col in con.execute(f"PRAGMA table_info({row[0]})")]
                    for row in con.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
                }
            finally:
                con.close()
            for table, cols in expected_tables.items():
                self.assertIn(table, tables, f"missing table {table}")
                for col in cols:
                    self.assertIn(col, tables[table], f"missing column {table}.{col}")

    def test_default_config_contract_and_safety_booleans(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = policy.load_config(Path(tmp))
            self.assertIs(cfg["allow_commercial"], False)
            self.assertIs(cfg["auto_commercial"], False)
            for key in (
                "allow_commercial", "auto_commercial", "context_char_budget", "local_models",
                "model_defaults", "providers", "quota_reserve_pct", "timeout_s",
            ):
                self.assertIn(key, cfg)

    def test_report_and_ui_state_payload_contracts(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            rep = report.build(store, days=7)
            for key in (
                "aceptadas", "aceptadas_por_100k", "ahorro_contexto", "auditorias_automaticas",
                "calibracion", "completadas_sin_revisar", "cuota_local_pct", "dias",
                "entrada_comercial_por_aceptada", "entrada_comercial_total", "fallos",
                "local_ok", "paid_ok", "por_estado", "por_modo", "por_tipo", "rechazadas",
                "sugerencias", "tareas_reales", "uso", "veredictos_por",
            ):
                self.assertIn(key, rep)
            for key in ("tasks", "full_chars", "sent_chars", "saved_chars", "saved_tokens_est"):
                self.assertIn(key, rep["ahorro_contexto"])

            state = ui_state.state(store, cfg)
            for key in ("attempts", "notes", "policy", "providers", "seq", "tasks", "template_projects", "usage7d"):
                self.assertIn(key, state)

    def test_changes_and_plan_edit_api_contracts(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            work = home / "work" / "copy"
            work.mkdir(parents=True)
            tid, _ = store.create_task(
                "agent", "demo", [],
                meta={"project": "general", "discarded": True,
                      "workcopy": {"work": str(work), "folder": str(home), "rel": ""}},
            )
            changes = ui_agent.get_changes(store, tid)
            for key in (
                "task", "mode", "folder", "dirty", "applied", "undone", "undo_available",
                "discarded", "pruebas", "scope", "scope_violations", "objective", "commit", "files",
            ):
                self.assertIn(key, changes)

            plan_tid, _ = store.create_task(
                "plan", "ship", [],
                meta={"plan": {"pasos": [{"n": 1, "ejecutor": "ollama", "tarea": "old", "valido": True}]}},
            )
            sent = []
            handler = SimpleNamespace(_store=lambda: store, _send=lambda code, data: sent.append((code, data)))
            ui_routes._post_plan_edit(handler, {"task": plan_tid, "step": 1, "text": "new"}, home)
            self.assertEqual(sent[-1][0], 200)
            self.assertEqual(set(sent[-1][1].keys()), {"ok", "task", "step", "text", "type"})

    def test_cli_json_outputs_and_bundle_preferences_roundtrip(self):
        import json
        import os
        import subprocess
        import sys
        from chorastra import bundle, model_preferences

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            tid, [aid] = store.create_task(
                "ask", "hello",
                [{"provider": "claude", "model": "sonnet", "simulated": True, "prompt_sha": None, "prompt_chars": 5}],
                meta={"project": "demo"},
            )
            store.attempt_running(aid, 1)
            store.attempt_finish(aid, "succeeded", output="hi", usage={"input_total": 10, "input_cached": 0, "output": 2})

            env = {**os.environ, "CHORASTRA_HOME": str(home), "PYTHONUTF8": "1"}
            for args, check in [
                (["show", tid, "--json"], lambda d: {"task", "attempts"}.issubset(d.keys())),
                (["report", "--json"], lambda d: {"dias", "tareas_reales", "aceptadas_por_100k", "ahorro_contexto"}.issubset(d.keys())),
            ]:
                proc = subprocess.run(
                    [sys.executable, "-B", "-m", "chorastra", *args],
                    capture_output=True, text=True, encoding="utf-8", env=env, timeout=30,
                )
                self.assertEqual(proc.returncode, 0, f"{args}: {proc.stderr}")
                parsed = json.loads(proc.stdout)
                self.assertTrue(check(parsed), f"{args}: unexpected shape {parsed}")

            model_preferences.update(store, cfg, "demo", "chat", {"providers": ["claude"], "model": "sonnet"})
            prev, raw = bundle.build_bundle_bytes(home, store, "demo", cfg=cfg)
            self.assertEqual(prev["preferences"], 1)
            home2 = Path(tmp) / "home2"
            home2.mkdir()
            store2 = Store(home2 / "chorastra.db")
            res = bundle.import_bundle(home2, store2, raw, "demo2", cfg=cfg)
            self.assertEqual(res["preferences_added"], 1)
            self.assertEqual(model_preferences.get(store2, "demo2")["chat"], {"providers": ["claude"], "model": "sonnet"})

            prev_excl = bundle.preview_export(home, store, "demo", cfg=cfg, exclude={"preferences"})
            self.assertEqual(prev_excl["preferences"], 0)
            self.assertTrue(prev_excl["empty"])

    def test_statusline_and_metrics_api_contracts(self):
        import json
        import os
        import subprocess
        import sys
        from chorastra import ui_state

        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            env = {**os.environ, "CHORASTRA_HOME": str(home), "PYTHONUTF8": "1", "NO_COLOR": "1"}
            payload = json.dumps({
                "model": {"display_name": "Sonnet"},
                "context_window": {"used_percentage": 15},
                "rate_limits": {
                    "five_hour": {"used_percentage": 22, "resets_at": 1900000000},
                    "seven_day": {"used_percentage": 8, "resets_at": 1900500000},
                },
            })
            proc = subprocess.run(
                [sys.executable, "-B", "-m", "chorastra", "statusline", "claude"],
                input=payload, capture_output=True, text=True, encoding="utf-8", env=env, timeout=15,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(len(proc.stdout.strip().splitlines()), 1)
            self.assertIn("Sonnet", proc.stdout)

            store = Store(home / "chorastra.db")
            cfg = policy.load_config(home)
            metrics = ui_state.metrics_payload(store, cfg, 7)
            for key in ("days", "quality", "context_savings", "balance", "providers", "modes", "fixed_costs"):
                self.assertIn(key, metrics)
            for key in ("real_tasks", "accepted", "rejected", "unreviewed", "judged",
                        "accept_rate_pct", "commercial_in_total", "commercial_in_per_accepted",
                        "accepted_per_100k"):
                self.assertIn(key, metrics["quality"])

    def test_every_http_route_is_covered_by_the_black_box_suite(self):
        from blackbox.test_http_routes import ROUTES
        self.assertEqual(set(ui_routes.GET_ROUTES) - set(ROUTES["GET"]), set())
        self.assertEqual(set(ui_routes.POST_ROUTES) - set(ROUTES["POST"]), {"/api/app-restart"},
                         "only the Python app restarts itself, and test_app covers it")


if __name__ == "__main__":
    unittest.main()
