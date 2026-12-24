"""The delegation of one function keeps the rest of the file as it was and never sends what is private."""
from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from chorastra import adapters, delegate
from chorastra.policy import PolicyError
from chorastra.store import Store

SHOP = b'NOTE = "a\x0cb"\r\n\r\n\r\ndef total(items):\r\n    return 0\r\n\r\n\r\nLAST = 1\r\n'
KEY = b"def total():\n    password = 'hunter2hunter2'\n"
CHECK = "python -c \"import shop; assert shop.total([1, 2]) == 3 and shop.LAST == 1\""


class TestDelegate(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.home, self.repo = Path(folder.name) / "home", Path(folder.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-q")
        for name, content in {"shop.py": SHOP, "key.py": KEY, ".env": KEY, ".gitattributes": b"* -text\n"}.items():
            (self.repo / name).write_bytes(content)
        self.git("add", "-Af")
        self.git("-c", "user.name=me", "-c", "user.email=me@example.org", "commit", "-qm", "Start")
        self.store = Store(self.home / "chorastra.db")

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True).stdout

    def ask(self, *answers, file="shop.py", commercial=False, **more):
        """Delegate `total` to somebody that gives these answers. The task, its details and what was asked."""
        asked, left = [], iter(answers)

        def answer(store, task, attempt, adapter, prompt, *_, **__):
            asked.append(prompt)
            store.attempt_running(attempt, 0)
            store.attempt_finish(attempt, "succeeded", output=next(left))
        with mock.patch.object(delegate, "run_attempt", answer):
            task = delegate.delegate(self.store, adapters.Fake(commercial=commercial), self.repo, file, "total", "Add them", CHECK, self.home / "runs", **more)
        return self.store.task(task)[0], asked

    def test_the_rest_of_the_file_stays_as_it_was(self):
        task, _ = self.ask("```python\ndef total(items):\n    return sum(items)\n```")
        self.assertEqual(task["status"], "completed")
        changed = (self.home / "worktrees" / task["id"] / "shop.py").read_bytes()
        self.assertEqual(changed, SHOP.replace(b"return 0", b"return sum(items)"))
        self.assertEqual((self.repo / "shop.py").read_bytes(), SHOP)

    def test_each_attempt_is_told_what_was_wrong_with_the_last_one(self):
        task, asked = self.ask("def total(items):\n    return 9", "def total(:", "x = 1", max_attempts=3)
        self.assertEqual(task["status"], "needs_review")
        self.assertIn("AssertionError", asked[1])
        self.assertIn("SyntaxError", asked[2])
        self.assertNotIn("AssertionError", asked[2])
        self.assertEqual((self.home / "worktrees" / task["id"] / "shop.py").read_bytes(), SHOP)

    def test_what_is_private_is_not_sent(self):
        for case in ({"file": ".env"}, {"file": "key.py", "commercial": True}, {"commercial": True, "test_hint": KEY.decode()}):
            with self.subTest(case), self.assertRaises(PolicyError):
                self.ask("", **case)
        self.assertEqual(self.store.query("SELECT id FROM tasks"), [])


if __name__ == "__main__":
    unittest.main()
