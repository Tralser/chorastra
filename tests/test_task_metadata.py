"""Exercise a backed-up upgrade of pre-existing, synthetic agent tasks."""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

from chorastra.policy import PolicyError
from chorastra.store import Store
from chorastra import task_metadata


class AgentMetadataMigrationTests(unittest.TestCase):
    def setUp(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.database = folder / "chorastra.db"
        self.backup = folder / "chorastra.db.before-task-metadata"
        previous = {"proyecto": "Observatory", "modo": "edicion", "unrelated": [2]}
        store = Store(self.database)
        self.agent, _ = store.create_task("agent", "Prepare a stargazing guide", [], previous)
        self.other, _ = store.create_task("ask", "Check the example", [], previous)
        self.plan, _ = store.create_task("plan", "Make a plan", [], {"plan": {"pasos": [
            {"n": 1, "ejecutor": "fake", "tarea": "Check the example", "valido": True, "motivo": None}]}})
        self.mixed, _ = store.create_task("agent", "Review", [], {
            **previous, "mode": "read", "project": "Current project"})
        with store.conn() as connection:
            connection.execute("PRAGMA user_version=0")

    def test_migration_has_an_independent_backup_and_preserves_other_metadata(self):
        store = Store(self.database)
        agent = json.loads(store.task(self.agent)[0]["meta"])
        self.assertEqual((agent["project"], agent["mode"]), ("Observatory", "edit"))
        self.assertEqual(task_metadata.legacy_agent_mode(agent), "edicion")
        self.assertEqual((agent["proyecto"], agent["modo"], agent["unrelated"]), ("Observatory", "edicion", [2]))

        other = json.loads(store.task(self.other)[0]["meta"])
        self.assertNotIn("project", other)
        self.assertNotIn("mode", other)
        plan = json.loads(store.task(self.plan)[0]["meta"])["plan"]
        self.assertEqual(plan["pasos"][0]["tarea"], "Check the example")
        self.assertEqual(plan["steps"], [
            {"number": 1, "executor": "fake", "task": "Check the example", "valid": True, "reason": None}])
        mixed = json.loads(store.task(self.mixed)[0]["meta"])
        self.assertEqual((mixed["project"], mixed["mode"]), ("Current project", "read"))
        self.assertEqual(task_metadata.legacy_agent_mode(mixed), "edicion")
        self.assertEqual(task_metadata.legacy_agent_mode({"mode": "read"}), "lectura")

        with closing(sqlite3.connect(self.backup)) as backup:
            row = backup.execute("SELECT meta FROM tasks WHERE id = ?", (self.agent,)).fetchone()
            self.assertEqual(json.loads(row[0]), other)
        with patch.object(task_metadata, "_backup_database") as create_backup:
            Store(self.database)
            create_backup.assert_not_called()

    def test_failed_backup_prevents_writes_and_upgrade_can_resume(self):
        with patch.object(task_metadata, "_backup_database", side_effect=OSError("Backup unavailable")):
            with self.assertRaisesRegex(PolicyError, "Backup unavailable"):
                Store(self.database)
        with closing(sqlite3.connect(self.database)) as conn:
            self.assertEqual(conn.execute("PRAGMA user_version").fetchone()[0], 0)
            row = conn.execute("SELECT meta FROM tasks WHERE id = ?", (self.agent,)).fetchone()
            self.assertEqual(json.loads(row[0])["modo"], "edicion")
            self.assertNotIn("mode", json.loads(row[0]))
        self.assertFalse(self.backup.exists())
        self.assertEqual(json.loads(Store(self.database).task(self.agent)[0]["meta"])["mode"], "edit")


if __name__ == "__main__":
    unittest.main()
