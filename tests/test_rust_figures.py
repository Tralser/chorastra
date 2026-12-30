"""The figures of plans, accounts and use must come out of the Rust program as they do from the Python engine."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import random
import subprocess
import tempfile
import time
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

from chorastra.store import Store
from tests.test_rust_parity import ROOT, RUST, Comparing

PROVIDERS = ("claude", "codex", "agy", "agy-claude", "mine", "other", "gone")
KINDS = ("ask", "ask", "ask", "council", "delegate", "critique", "synthesize", "compaction", "agent", "plan")
FIELDS = ("input_total", "input_cached", "input_uncached", "output", "reasoning")
LOOKS = ({}, {"COLUMNS": "40", "FORCE_COLOR": "1"}, {"COLUMNS": "93", "FORCE_COLOR": "1", "COLORTERM": "truecolor"}, {"COLUMNS": "200"})


def reported(pick):
    """What a client says about a call: everything, a part of it, or nothing."""
    return pick.choice(("{}", "{}", *[json.dumps({name: pick.choice((0, 7, 1234, 98_765, 2_345_678)) for name in FIELDS if pick.random() < share})
                                          for share in (1, 1, .8, .4)]))


def fill(home: Path, seed: int, tasks: int) -> None:
    pick, now = random.Random(seed), time.time()
    with Store(home / "chorastra.db").tx() as c:
        for n in range(tasks):
            at, answers = now - pick.random() ** 2 * 80 * 86_400 - 60, [f"A{n}-{k}" for k in range(pick.choice((0, 1, 1, 1, 2, 3)))]
            meta, opinion = {}, lambda: pick.choice(("aceptada", "aceptada", "aceptada", "rechazada"))
            if pick.random() < .4:
                meta |= {"verdict": opinion()} | pick.choice(({}, {"verdict_by": "claude"}, {"verdict_by": ""}, {"verdict_humano": "aceptada", "verdict_claude": opinion()}))
            elif pick.random() < .3:
                meta["attempt_verdicts"] = {answer: {"value": opinion(), "by": pick.choice(("humano", "claude"))} for answer in answers}
            for name, value, share in (("session", "one", .2), ("automatic_audit", True, .1), ("images", ["x"], .1),
                                       ("session_history", pick.choice(({}, {"chars": 900, "completo_chars": 5000}, {"chars": 10.5, "completo_chars": 7})), .3)):
                if pick.random() < share:
                    meta[name] = value
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,'x',?,?,?,?)",
                      (f"T{n}", pick.choice(KINDS), pick.choice(("completed", "completed", "completed", "failed", "partial")), at, at, json.dumps(meta) if meta else "{}"))
            for answer in answers:
                status = pick.choice(("succeeded", "succeeded", "succeeded", "failed", "timeout"))
                c.execute("INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_chars,started_at,ended_at,duration_s,usage,error_class) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                          (answer, f"T{n}", pick.choice(PROVIDERS), pick.choice((None, "", "opus", "a", "é")), pick.random() < .1, status, pick.choice((None, 0, 9, 4001)),
                           pick.choice((at, at, at, None)), at, pick.choice((None, 0, 0.04, 2.5, 12.25, 3.5, 700.0)), reported(pick), pick.choice((None, "auth", "quota")) if status != "succeeded" else None))
        for name, label, sure, source in (("agy", "personal", 1, "declarada por el usuario"), ("codex", None, 0, "ventana semanal renovada"), ("codex", "otra", seed % 2, "de otra forma")):
            c.execute("INSERT INTO accounts(provider,label,confirmed,source,observed_at) VALUES(?,?,?,?,?)", (name, label, sure, source, now - 900_000))
        ends = [(datetime.now(timezone.utc) + timedelta(hours=hours)).isoformat() for hours in (2, 30, 100)]
        for n, (name, window, left, resets) in enumerate((
                ("claude", "semanal", 40, ends[2]), ("claude", "Claude / Weekly Opus Limit Remaining", 90, ends[1]), ("claude", "5 horas", 4, ends[0]), ("codex", "semanal", 95.5, ends[1]),
                ("codex", "month", 0, None), ("agy", "Gemini Models / Five Hour Limit Remaining", 100, ends[0]), ("agy", "Gemini Models / Weekly Limit Remaining", 61, ends[1]))):
            if pick.random() < .8:
                c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,'%',?,?,'available','test',?)", (name, window, left, resets, now - n * 60))


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestFigures(Comparing):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        mine, two = ({"name": name, "model": f"m-{name}", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"} for name in ("mine", "other"))
        all_data = {"enabled": True, "data": ["personal"]}
        settings = ({"language": "en", "local_models": [mine]},
                    {"language": "es", "allow_commercial": True, "quota_reserve_pct": 12.5, "local_models": [mine, two],
                     "providers": {"claude": all_data | {"auto": False}, "codex": all_data | {"enabled": False}, "mine": all_data},
                     "model_defaults": {"agy": {"*": "neon"}, "claude": {"ask": "opus"}, "mine": {"*": "small"}}},
                    {"language": "es", "allow_commercial": True, "local_models": [mine], "model_defaults": {}},
                    {"language": "en", "allow_commercial": True, "model_defaults": {"agy-claude": {"*": "opus"}, "codex": {"*": "gpt"}}})
        cls.figures = [cls.home(f"figures{n}", config, n, 160) for n, config in enumerate(settings)]

    @classmethod
    def home(cls, name, config, seed=0, tasks=0):
        home = Path(cls.tmp.name) / name
        home.mkdir()
        (home / "config.json").write_text(json.dumps(config), encoding="utf-8")
        if tasks:
            fill(home, seed, tasks)
        else:
            Store(home / "chorastra.db")
        return home

    def alone(self, homes, commands, looks=({},)):
        self.assert_same([(home, list(args), {**look}) for home in homes for look in looks for args in commands])

    def test_figures_are_the_same_without_the_engine(self):
        self.alone(self.figures, (["models"], ["account"], ["account", "show"], ["usage"], ["usage", "--by", "mode"], ["usage", "--por", "modelo", "--dias", "3.5"], ["report"], ["report", "--days", "60"]), LOOKS)

    def test_other_periods_and_forms(self):
        self.alone(self.figures, (["usage", "--json"], ["usage", "--json", "--by", "model"], ["usage", "--days", "0", "--plain"], ["usage", "--days", "0.001"], ["report", "--json"],
                                  ["report", "--json", "--dias", "33.25"], ["report", "--days", "0"], ["report", "--days", "0.0005", "--plain"], ["report", "--days", "1234.5678"],
                                  ["report", "--since", "2001-01-01"]))

    def test_figures_at_their_limits(self):
        """The fastest good provider, a field nobody reported, a history that grew, and tables that just fit."""
        home, now = self.home("limits", {"language": "en"}), time.time()
        with Store(home / "chorastra.db").tx() as c:
            c.execute("INSERT INTO accounts(provider,label,confirmed,source,observed_at) VALUES('codex','x',0,'ventana semanal renovada',1)")
            for provider, good, seconds in (("mine", 4, 9.0), ("claude", 5, 40.0), ("agy", 4, 3.0), ("codex", 5, None)):
                for n in range(5):
                    meta = {"verdict": "aceptada" if n < good else "rechazada", "session_history": {"chars": 90, "completo_chars": 7}}
                    c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,'x','completed',?,?,?)",
                              (f"T{provider}{n}", "ask", now - 60, now, json.dumps(meta)))
                    c.execute("INSERT INTO attempts(id,task_id,provider,status,prompt_chars,started_at,duration_s,usage) VALUES(?,?,?,'succeeded',9,?,?,?)",
                              (f"A{provider}{n}", f"T{provider}{n}", provider, now - 60, seconds, json.dumps({"output": 5} | ({"input_total": 8} if n else {}))))
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T','plan','x','completed',?,?,'{\"verdict\": \"dudosa\"}')", (now - 60, now))
            c.execute("INSERT INTO attempts(id,task_id,provider,status,started_at) VALUES('A','T','other','failed',?)", (now - 60,))
        self.alone([home], (["account"], ["report", "--json"]))
        self.alone([home], (["report"], ["usage"]), [{"COLUMNS": str(width)} for width in range(60, 116)])

    def test_an_empty_installation(self):
        self.alone([self.home(language, {"language": language}) for language in ("en", "es")], (["models"], ["account"], ["usage"], ["usage", "--json"], ["report"], ["report", "--json"]), LOOKS[:2])

    def test_what_is_unusual(self):
        odd = self.home("odd", {"language": "en"}, 5, 20)
        with Store(odd / "chorastra.db").tx() as c:
            c.execute("UPDATE attempts SET usage='{\"input_total\": 1.5, \"output\": 2}' WHERE usage IS NOT NULL")
        cases = [(self.figures[0], args) for args in (
            ["usage", "--days", "-1"], ["usage", "--by", "x"], ["report", "--since", "2999-01-01"], ["report", "--since", "2001-1-5"],
            ["report", "--days", "1e3"], ["report", "--days", "12345678"], ["account", "set"], ["models", "--help"],
        )]
        self.assert_same([(home, args, {}) for home, args in cases] + [(odd, ["models"], {})])
        for args in (["usage"], ["report", "--days", "90"], ["report", "--days", "90", "--json"]):      # whole tokens, although a client counted halves
            with self.subTest(args=args):
                done = subprocess.run([str(RUST), *args], capture_output=True, cwd=ROOT, env=os.environ | {"CHORASTRA_HOME": str(odd)}, timeout=60)
                self.assertEqual((done.returncode, done.stderr), (0, b""))
                self.assertNotIn(b"1.5", done.stdout)
        done = subprocess.run([str(RUST), "usage", "--json"], capture_output=True, cwd=ROOT, env=os.environ | {"CHORASTRA_HOME": str(odd)}, timeout=60)
        self.assertEqual({row["input_median"] for row in json.loads(done.stdout) if row["n"]}, {2})


if __name__ == "__main__":
    unittest.main()
