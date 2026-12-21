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
            self.assertEqual(set(sent[-1][1].keys()), {"ok", "task", "step", "text"})


if __name__ == "__main__":
    unittest.main()
