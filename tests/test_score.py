"""The score, the moons, the constellations and the skies of the desktop app."""
from __future__ import annotations

import re
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT), str(ROOT / "tests")]
from ui_js_harness import node_available, run_ui_v2_probe  # noqa: E402

SCENE = """
    S = { providers: [
        { name: "claude", commercial: true, installed: true, windows: [] },
        { name: "agy", commercial: true, installed: true, windows: [] },
        { name: "qwen", commercial: false, installed: true }], attempts: [], tasks: [] };
    view = { kind: "chat", project: "Observatory", session: "s" };
    settingsCache.Observatory = { orquestacion: { cadena: ["claude"], ejecutores: ["agy"] }, proveedores: [] };
    let nextId = 0;
    const turn = (attempts, extra = {}) => ({ id: "t" + ++nextId, kind: "ask", status: "completed", created_at: nextId, objective: "q", orq: {},
        attempts: attempts.map(([provider, status]) => ({ id: `${nextId}-${provider}`, provider, status })), ...extra });
"""


@unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
class Score(unittest.TestCase):
    def test_a_turn_is_a_column_and_a_council_is_a_chord(self):
        result = run_ui_v2_probe(SCENE + """
            turns = [turn([["claude", "succeeded"]]), turn([["claude", "succeeded"], ["agy", "running"], ["qwen", "failed"]])];
            const list = voices();
            console.log(JSON.stringify({ names: list.map(v => v.name), states: list.map(v => v.state),
                cols: scoreColumns(list).map(c => c.notes.map(n => [n.voice, n.state])) }));
        """)
        self.assertEqual(result["names"], ["claude", "agy", "qwen"])          # orchestrator, executor, local
        self.assertEqual(result["states"], ["ok", "on", "bad"])
        self.assertEqual(result["cols"], [[[0, "ok"]], [[0, "ok"], [1, "on"], [2, "bad"]]])

    def test_a_duel_is_one_column(self):
        result = run_ui_v2_probe(SCENE + """
            const duel = { orq: { duel: "D-1" }, kind: "agent" };
            turns = [turn([["claude", "succeeded"]], duel), turn([["agy", "succeeded"]], duel), turn([["agy", "succeeded"]])];
            console.log(JSON.stringify(scoreColumns(voices()).map(c => c.notes.map(n => n.name))));
        """)
        self.assertEqual(result, [["claude", "agy"], ["agy"]])

    def test_a_beam_joins_only_consecutive_plan_steps_at_one_height(self):
        result = run_ui_v2_probe(SCENE + """
            const col = (x, y, step) => ({ x, ys: [y], step });
            const place = [col(10, 40, false), col(20, 60, true), col(30, 90, true), col(40, 70, false), col(50, 50, true)];
            const drawn = beams(place);
            console.log(JSON.stringify({ n: drawn.length, tops: place.map(c => c.beam ?? null) }));
        """)
        self.assertEqual(result, {"n": 1, "tops": [None, 35, 35, None, None]})

    def test_voices_never_share_a_line(self):
        result = run_ui_v2_probe("""
            console.log(JSON.stringify([1, 2, 3, 4, 5, 6, 9].map(n => Array.from({ length: n }, (_, i) => staffLine(i, n)))));
        """)
        for lines in result:
            self.assertEqual(len(set(lines)), len(lines), lines)
            self.assertEqual(lines, sorted(lines))

    def test_each_paid_model_keeps_its_color(self):
        result = run_ui_v2_probe(SCENE + """
            console.log(JSON.stringify(["claude", "codex", "agy", "agy-claude", "qwen"].map(voice)));
        """)
        self.assertEqual(result, [f"var(--v{n})" for n in range(1, 6)])

    def test_a_project_keeps_its_constellation(self):
        result = run_ui_v2_probe("""
            const names = ["Observatory", "Garden", "Tesis año 2", "a", ""];
            console.log(JSON.stringify(names.map(n => ({ same: JSON.stringify(constellation(n)) === JSON.stringify(constellation(n)), ...constellation(n) }))));
        """)
        shapes = set()
        for item in result:
            stars = item["stars"]
            self.assertTrue(item["same"])
            self.assertTrue(5 <= len(stars) <= 7)
            self.assertEqual(len(item["links"]), len(stars) - 1)              # every star is joined, without loops
            for star in stars:
                self.assertTrue(0 <= star["x"] <= 24 and 0 <= star["y"] <= 24)
            shapes.add(str(stars))
        self.assertEqual(len(shapes), len(result))

    def test_the_moon_shows_what_is_left(self):
        result = run_ui_v2_probe("""
            const shape = v => { const kids = [...moonSvg(v).children]; return { classes: kids.map(k => k.getAttribute("class")),
                d: kids.find(k => k.getAttribute("class") === "lit")?.getAttribute("d") ?? null }; };
            console.log(JSON.stringify([null, 0, 25, 50, 75, 100, 140].map(shape)));
        """)
        unknown, empty, quarter, half, most, full, over = result
        self.assertEqual(unknown["classes"], ["none"])
        self.assertIsNone(empty["d"])
        self.assertIn("A8.50 17 0 0 1", quarter["d"])       # less than half: the shadow bulges into the lit side
        self.assertIn("A0.00 17", half["d"])
        self.assertIn("A8.50 17 0 0 0", most["d"])
        self.assertIn("A17.00 17 0 0 0", full["d"])
        self.assertEqual(over, full)

    def test_only_a_known_sky_is_accepted(self):
        result = run_ui_v2_probe("""
            const picks = [currentSky()];
            chooseSky("daylight"); picks.push(currentSky());
            chooseSky("plaid"); picks.push(currentSky());
            console.log(JSON.stringify(picks));
        """)
        self.assertEqual(result, ["cyanotype", "daylight", "daylight"])


class Skies(unittest.TestCase):
    def test_every_sky_defines_the_same_colors(self):
        html = (ROOT / "chorastra" / "ui_v2.html").read_text(encoding="utf-8")
        blocks = {sky: set(re.findall(r"(--[a-z0-9-]+): #", block))
                  for sky, block in re.findall(r'\[data-sky="(\w+)"\] \{(.*?)\n  \}', html, re.S)}
        self.assertEqual(set(blocks), {"cyanotype", "daylight", "brass"})
        self.assertEqual(blocks["cyanotype"], blocks["daylight"])
        self.assertEqual(blocks["cyanotype"], blocks["brass"])


if __name__ == "__main__":
    unittest.main()
