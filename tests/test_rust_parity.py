"""The Rust program must be indistinguishable from the Python engine: same bytes, same exit code, same stored data.

Build it with `cargo build --release` in `rust/`, or point CHORASTRA_RUST to another build. Without it, this is skipped.
"""
from __future__ import annotations

import json
import os
import random
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path

from chorastra.store import Store

ROOT = Path(__file__).resolve().parents[1]
BUILT = ROOT / "rust" / "target" / "release" / ("chorastra.exe" if os.name == "nt" else "chorastra")
RUST = Path(os.environ.get("CHORASTRA_RUST") or BUILT)
PYTHON = [sys.executable, "-B", "-m", "chorastra"]
WORDS = ("garden", "año", "e\u0301clair", "星の光", "🎵", "«quoted»", "a-very-long-hyphenated-word", "x" * 95, "tab\there", "two  spaces",
         "line\nbreak", "\n\n", "- item", "## Title", "it’s", "…", "zero\u200bwidth", "nbsp\xa0here", "null", "50%", "{braces}")
STATES = ("completed", "failed", "partial", "running", "queued", "waiting_quota", "cancelled", "strange")
ANSWERS = ("succeeded", "failed", "rate_limited", "timeout", "interrupted", "cancelled", "running")


def fill(home: Path, seed: int, tasks: int) -> None:
    """A database with awkward texts, always the same for one seed."""
    pick = random.Random(seed)
    store = Store(home / "chorastra.db")
    with store.tx() as c:
        for n in range(tasks):
            text = " ".join(pick.choices(WORDS, k=pick.randint(0, 14)))
            meta = {"project": pick.choice(("web", "garden notes", "星")), "session": pick.choice(("one", "two", "a long session name to wrap")),
                    **({"verdict": "aceptada"} if pick.random() < .3 else {})}
            if pick.random() < .1:
                del meta["session"]
            at = 1_760_000_000 + n * 40_000.5
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                      (f"T-{n:06d}", "ask", text, pick.choice(STATES), at, at, json.dumps(meta)))
            for k in range(pick.randint(0, 3)):
                c.execute("INSERT INTO attempts(id,task_id,provider,status) VALUES(?,?,?,?)",
                          (f"A-{n}-{k}", f"T-{n:06d}", pick.choice(("claude", "agy-claude", "local:model")), pick.choice(ANSWERS)))
        for n, name in enumerate(("branch", "one")):
            c.execute("INSERT INTO session_fork(project,session,parent,upto,include,created_at) VALUES('web',?,'one',0,1,?)", (name, n))


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestParity(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.homes = {}
        for language in ("en", "es"):
            for size in (0, 1, 30):
                home = Path(cls.tmp.name) / f"{language}{size}"
                home.mkdir()
                (home / "config.json").write_text(json.dumps({"language": language}), encoding="utf-8")
                fill(home, size, size)
                cls.homes[language, size] = home

    def run_both(self, home, args, stdin=b"", rust_only=False, **env):
        base = {k: v for k, v in os.environ.items() if k not in ("NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")}
        base |= {"CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": sys.executable, **env}
        broken = base | {"CHORASTRA_PYTHON": "no-such-python"} if rust_only else base
        return [subprocess.run([*command, *args], input=stdin, capture_output=True, env=e, cwd=ROOT, timeout=60)
                for command, e in ((PYTHON, base), ([str(RUST)], broken))]

    def same(self, case):
        home, args, kw = case
        python, rust = self.run_both(home, args, **kw)
        return (args, kw, python.returncode, python.stdout, python.stderr) == (args, kw, rust.returncode, rust.stdout, rust.stderr) or \
            f"{home.name} {args} {kw}\n{python.returncode} {python.stdout!r}\n{rust.returncode} {rust.stdout!r} {rust.stderr!r}"

    def assert_same(self, cases):
        with ThreadPoolExecutor(8) as pool:
            for case, result in zip(cases, pool.map(self.same, cases)):
                with self.subTest(args=case[1], env=case[2]):
                    self.assertIs(result, True, result)

    def test_ported_commands_give_the_same_bytes_without_the_engine(self):
        looks = ({}, {"COLUMNS": "40"}, {"COLUMNS": "57", "FORCE_COLOR": "1"}, {"COLUMNS": "150", "FORCE_COLOR": "1", "COLORTERM": "truecolor"},
                 {"COLUMNS": "400"}, {"FORCE_COLOR": "1", "NO_COLOR": "1"})
        cases = [(home, args, {"rust_only": True, **look}) for home in self.homes.values() for look in looks
                 for args in (["list", "-n", "40"], ["sessions"])]
        big = self.homes["en", 30]
        cases += [(big, args, {"rust_only": True}) for args in (["list"], ["list", "--pending"], ["list", "--pendientes", "-n", "2"], ["--plain", "list"],
                  ["list", "--plain"], ["list", "--since", "2025-10-15"], ["list", "--desde", "2025-10-15", "-n", "0"], ["sessions", "--plain"])]
        self.assert_same(cases)

    def test_everything_else_is_answered_by_the_engine(self):
        home = self.homes["en", 1]
        self.assert_same([(home, args, {}) for args in (["--version"], [], ["list", "--help"], ["list", "-n", "x"], ["list", "--since", "2025-02-30"],
                                                        ["show", "T-000000"], ["show", "missing"], ["nonsense"], ["buscar", "año"], ["list", "--pend"])])

    def test_settings_and_databases_it_does_not_know_go_to_the_engine(self):
        def home(name, config):
            path = Path(self.tmp.name) / name
            path.mkdir()
            path.joinpath("config.json").write_text(config, encoding="utf-8")
            return path
        cases = [home("broken", "{"), home("list", "[]"), home("types", '{"language": "en", "allow_commercial": "yes"}'),
                 home("port", '{"language": "en", "local_models": [{"name": "a", "model": "m", "style": "ollama", "vision": false, "url": "http://127.0.0.1:8080/x"}]}')]
        old = home("old", '{"language": "en"}')
        with closing(sqlite3.connect(old / "chorastra.db")) as c:
            c.execute("CREATE TABLE tasks(id TEXT PRIMARY KEY)")
        self.assert_same([(h, ["sessions"], {}) for h in (*cases, home("fresh", '{"language": "en"}'))])
        rust = self.run_both(old, ["sessions"])[1]
        self.assertNotIn(b"panicked", rust.stderr)

    def test_days_start_when_python_says(self):
        """One task per hour around a change of the clock at midnight (Chile, September) and an ordinary day."""
        home = Path(self.tmp.name) / "days"
        home.mkdir()
        (home / "config.json").write_text('{"language": "en"}', encoding="utf-8")
        with Store(home / "chorastra.db").tx() as c:
            for start in (1_757_203_200, 1_743_800_000, 1_765_000_000):
                for hour in range(0, 60):
                    at = start - 86400 + hour * 3600 - 60
                    c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at) VALUES(?,'ask','x','failed',?,?)", (f"T-{at}", at, at))
                    c.execute("INSERT INTO attempts(id,task_id,provider,status) VALUES(?,?,'claude','failed')", (f"A-{at}", f"T-{at}"))
        days = [f"2025-{day}" for day in ("09-05", "09-06", "09-07", "09-08", "04-04", "04-05", "04-06", "12-05", "12-06")]
        self.assert_same([(home, ["list", "-n", "500", "--since", day], {"rust_only": True}) for day in days])

    def test_the_status_line_is_the_same(self):
        def status(five, week, context, model="Opus 5.6", resets=1_798_761_599):
            return json.dumps({"model": {"display_name": model}, "context_window": {"used_percentage": context},
                               "rate_limits": {"five_hour": {"used_percentage": five, "resets_at": resets}, "seven_day": {"used_percentage": week, "resets_at": resets * 1000}}})
        inputs = [status(12, 40.25, 7), status(99, 85.04, 95.96), status(-4, 250, 0, "星\x1b[31m " + "m" * 60), status(None, True, "9", ""),
                  "", "{", "[]", '"x"', '{"model": "plain name"}', '{"model": {"display_name": "", "id": "from-id"}}',
                  '{"rate_limits": {"five_hour": {"used_percentage": 50.05}}}']
        looks = ([], {}), (["--plain"], {}), ([], {"NO_COLOR": "1"}), ([], {"COLORTERM": "truecolor"})
        homes = [self.homes[language, 1] for language in ("en", "es")]
        self.assert_same([(home, ["statusline", "claude", *flags], {"stdin": text.encode(), "rust_only": True, **env})
                          for home in homes for text in inputs for flags, env in looks])

    def test_the_status_line_keeps_the_same_readings(self):
        text = json.dumps({"rate_limits": {"five_hour": {"used_percentage": 12.34, "resets_at": 1_798_761_599}, "seven_day": {"used_percentage": 100}}}).encode()
        rows = []
        for command in (PYTHON, [str(RUST)]):
            with tempfile.TemporaryDirectory() as tmp:
                for _ in range(2):                       # an unchanged reading is not repeated
                    subprocess.run([*command, "statusline", "claude"], input=text, capture_output=True, cwd=ROOT, check=True,
                                   env=os.environ | {"CHORASTRA_HOME": tmp})
                with closing(sqlite3.connect(Path(tmp) / "chorastra.db")) as c:
                    rows.append(c.execute("SELECT provider,scope,window,unit,remaining,resets_at,state,source,raw FROM quota_obs").fetchall())
                Store(Path(tmp) / "chorastra.db")        # the engine completes a database that starts here
        self.assertEqual(len(rows[0]), 2)
        self.assertEqual(rows[0], rows[1])


if __name__ == "__main__":
    unittest.main()
