"""What a program repeats in its records does not go with a message, and a few lines that are named go as they are."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import sqlite3
import unittest
from contextlib import closing

from tests.test_rust_commands import RUST
from tests.test_rust_understand import Model, TestUnderstand as Understand

LINES = [f"2026-12-30 10:{n // 60:02}:{n % 60:02} INFO request /items/{n} took {10 + n % 7} ms" for n in range(900)]
LINES[700] = "2026-12-30 10:11:40 ERROR the pool is empty"


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestShorter(unittest.TestCase):
    setUp, settle, run_it = Understand.setUp, Understand.settle, Understand.run_it

    def ask(self, *args):
        Model.answers = ["Fine"]
        self.run_it("ask", *args, "-p", "mine")
        return Model.asked.pop()

    def test_a_record_goes_without_what_it_repeats(self):
        file = self.home / "app.log"
        file.write_text("\n".join(LINES), encoding="utf-8")
        sent = self.ask("What failed?", "-f", str(file))
        self.assertIn(LINES[700], sent)
        self.assertIn("899 × INFO request # took # ms", sent)
        self.assertLess(len(sent) * 10, len("\n".join(LINES)))
        self.assertIn("\n".join(LINES[199:300]), self.ask("What failed?", "-f", f"{file}:200-300"))
        self.assertLess(len(self.ask("What failed?\n" + "\n".join(LINES[:300]))) * 4, len("\n".join(LINES[:300])))

    def test_the_question_of_the_chat_stays_whole(self):
        question = "What failed?\n" + "\n".join(LINES[:300])
        self.ask(question, "--project", "web", "--session", "s")
        with closing(sqlite3.connect(self.home / "chorastra.db")) as db:
            self.assertEqual(db.execute("SELECT objective FROM tasks").fetchone()[0], question)

    def test_data_goes_without_its_empty_space(self):
        rows = [{"name": f"a  {n}", "value": n} for n in range(300)]
        (self.home / "a.json").write_text(json.dumps(rows, indent=4), encoding="utf-8")
        self.assertIn(json.dumps(rows, separators=(",", ":")), self.ask("Which?", "-f", str(self.home / "a.json")))


if __name__ == "__main__":
    unittest.main()
