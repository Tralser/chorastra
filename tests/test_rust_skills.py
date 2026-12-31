"""Skills: only the ones that a message names go with it, and they come from the program, the user and the project."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import unittest

from tests.test_rust_commands import RUST
from tests.test_rust_understand import KEY, Model, TestUnderstand as Understand

SKILL = "---\nname: {name}\ndescription: {about}\n---\n\n{body}\n"


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestSkills(unittest.TestCase):
    setUp, settle, run_it = Understand.setUp, Understand.settle, Understand.run_it

    def write(self, place, name, body, about="What it does"):
        folder = place / name
        folder.mkdir(parents=True)
        (folder / "SKILL.md").write_text(SKILL.format(name=name, about=about, body=body), encoding="utf-8")

    def test_the_nearest_one_wins_and_keys_never_go(self):
        self.write(self.folder / ".agents/skills", "review", "Look at the valves first.")
        self.write(self.folder / ".claude/skills", "leaky", f"Use {KEY} to enter.")
        found = {one["name"]: one for one in json.loads(self.run_it("skills", "--folder", str(self.folder), "--json"))}
        self.assertEqual((found["review"]["origin"], found["teach"]["origin"]), ("project", "program"))
        self.assertEqual(found["review"]["about"], "What it does")
        self.assertNotIn(KEY, self.run_it("skills", "leaky", "--folder", str(self.folder)))

    def test_one_is_sent_only_when_it_is_named(self):
        Model.answers = ["Plain", "Skilled"]
        self.run_it("ask", "Look at this", "-p", "mine")
        said = self.run_it("ask", "@skill:review Look at this", "-p", "mine")
        self.assertIn("Skilled", said)
        plain, skilled = Model.asked
        body = self.run_it("skills", "review").strip()
        self.assertNotIn(body, plain)
        self.assertIn(body, skilled)
        self.assertNotIn("@skill:", skilled)
        self.assertLess(skilled.index(body), skilled.index("Look at this"))

    def test_an_unknown_one_spends_nothing(self):
        self.assertIn("nothing-like-it", self.run_it("ask", "@skill:nothing-like-it x", "-p", "mine", code=2))
        self.assertEqual(Model.asked, [])

    def test_the_user_writes_and_removes_one(self):
        file = self.home / "text.md"
        file.write_text("Water at dawn.", encoding="utf-8")
        self.run_it("skills", "watering", "--save", str(file), "--about", "How to water")
        self.assertEqual(self.run_it("skills", "watering").strip(), "Water at dawn.")
        self.run_it("skills", "watering", "--remove")
        self.run_it("skills", "watering", code=2)
        self.run_it("skills", "../out", "--save", str(file), code=2)


if __name__ == "__main__":
    unittest.main()
