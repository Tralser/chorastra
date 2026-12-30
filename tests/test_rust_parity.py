"""The Rust program must be indistinguishable from the Python engine: same bytes, same exit code, same stored data.

Build it with `cargo build --release` in `rust/`, or point CHORASTRA_RUST to another build. Without it, this is skipped.
"""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import random
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from datetime import datetime, timedelta, timezone
from pathlib import Path

from chorastra.projects import migrate as add_chat_table
from chorastra.store import Store

ROOT = Path(__file__).resolve().parents[1]
BUILT = ROOT / "rust" / "target" / "release" / ("chorastra.exe" if os.name == "nt" else "chorastra")
RUST = Path(os.environ.get("CHORASTRA_RUST") or BUILT)
PYTHON = [sys.executable, "-B", "-m", "chorastra"]
WORDS = ("garden", "año", "e\u0301clair", "星の光", "🎵", "«quoted»", "a-very-long-hyphenated-word", "x" * 95, "tab\there", "two  spaces",
         "line\nbreak", "\n\n", "- item", "## Title", "it’s", "…", "zero\u200bwidth", "nbsp\xa0here", "null", "50%", "{braces}")
STATES = ("completed", "failed", "partial", "running", "queued", "waiting_quota", "cancelled", "strange")
ANSWERS = ("succeeded", "failed", "rate_limited", "timeout", "interrupted", "cancelled", "running")


def expected(python: list, rust: list) -> list:
    """What the Rust program must answer to each command, given the answers of both, which end in code, output and errors. The same
    as the engine, except where the engine breaks with a trace: there, a refusal in one line that gives a reason."""
    def is_refusal(code, out, err):
        text = err.decode("utf-8") if isinstance(err, bytes) else err
        return code == 2 and not out and re.fullmatch(r"\s*\S+ (rejected|rechazado)  \S[^{}]*", text) is not None

    def has_broken(code, _, err):
        return code == 1 and (b"Traceback (most recent call last)" if isinstance(err, bytes) else "Traceback (most recent call last)") in err
    return [theirs if has_broken(*one[-3:]) and is_refusal(*theirs[-3:]) else one for one, theirs in zip(python, rust, strict=True)]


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


PIECES = ("# Title", "## Part two ##", "### `code` in a title", "#hashtag", "# #", "plain text with **bold words**, `code` and [a link](https://example.org/a) in it",
          "- item", "  * nested **item**", "+ plus", "12) twelve", "   - a **long bold item** with `code` " + "that wraps " * 20, "1. " + "número " * 40, "٣. digits", "-   ", "- ", "> quoted text " + "long " * 30, ">", "---", "* * *", "--", "```python", "```", "~~~~",
          "# comment", "    x = 1  // y", "\ttabbed", "", "\n\n\n", "text\n\n\n\nafter a gap", "| a | b |", "|---|:-:|", "| **uno** | `dos` \\| tres | extra |", "| " + "wide cell " * 20 + "| 星の光 |", "||", "|x|",
          "MEMORIA (rule): never shown", "- **MEMORIA(decision): x**", "palabra " * 40, "星の光" * 30, "e\u0301" * 60, "**open", "`", "[x](ftp://no)", "a ** b ** c", "x" * 200,
          "\x1b[31mred\x1b[0m", "[label](http://a b)", "**a*b**")
ERRORS = (("auth", "x"), ("no_plan", ""), ("rate_limited", "429"), ("unavailable", "no server"), ("network", "getaddrinfo ENOTFOUND x"), ("exit", "it broke\n\ntwice"),
          (None, None), ("", " "))
USAGES = ("{}", "", '{"input_total": 1234567, "input_cached": 1200, "output": 0, "reasoning": 15}', '{"input_total": 12, "input_cached": 0, "models_used": ["a", "b"]}',
          '{"output": 999, "models_used": "one"}', '{"other": 1}')
NOTES = ("Usar siempre árboles A15 para el jardín", "Garden rule about water", "x" * 300, "palabra larga " * 30, "line one\nline two", "agy 429 después")


def fill_details(home: Path, seed: int) -> list[str]:
    """Answers, notes, quotas and chats of these days, always the same for one seed."""
    pick, now = random.Random(seed), time.time()
    store, ids = Store(home / "chorastra.db"), []
    with store.tx() as c:
        add_chat_table(c)
        for n in range(60):
            tid, at = f"D-{n:03d}", now - n * 27_000 - 5000
            kind = pick.choice(("ask", "ask", "plan", "agent", "council"))
            meta = {"project": pick.choice(("web", "jardín", "星")), "session": pick.choice(("one", "two", "three", "hidden", "trash"))}
            if kind == "plan":
                meta["plan"] = {"pasos": [{"valido": pick.random() < .7} for _ in range(pick.randint(0, 3))]}
            if kind == "agent":
                meta |= pick.choice(({"workcopy": {"work": "Z:/no/such/folder"}}, {"duel": f"duel{n // 12}"}, {"duel": f"duel{n // 12}", "verdict": "aceptada"}, {"applied": {"x": 1}}))
            if pick.random() < .15:
                meta["dismissed"] = "today"
            ids.append(tid)
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
                      (tid, kind, " ".join(pick.choices(WORDS, k=pick.randint(1, 9))), pick.choice(STATES), at, at + 60, json.dumps(meta)))
            for k in range(pick.randint(0, 3)):
                status, error = pick.choice(ANSWERS), pick.choice(ERRORS)
                output = "\n".join(pick.choices(PIECES, k=pick.randint(1, 25))) if status == "succeeded" else None
                c.execute("INSERT INTO attempts(id,task_id,provider,model,simulated,status,native_id,started_at,ended_at,duration_s,output,error_class,error,usage) "
                          "VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                          (f"DA-{n}-{k}", tid, pick.choice(("claude", "codex", "agy", "agy-claude", "ollama", "mine", "other")), pick.choice((None, "opus", "")), pick.random() < .2, status,
                           pick.choice((None, "native-1")), at, at + k, pick.choice((None, 0.05, 12.25, 1e-05, 3600.0)), output, *(error if output is None else (None, None)), pick.choice(USAGES)))
        for days in (6.9, 7.1, 13.9, 14.1):       # what is recent enough to be shown
            for kind, status in (("ask", "failed"), ("plan", "completed")):
                meta = {"project": "limits", "session": f"{kind} {days}", "plan": {"pasos": [{"valido": True}]}}
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,'x',?,?,?,?)",
                          (f"L-{kind}-{days}", kind, status, now - days * 86400, now - days * 86400, json.dumps(meta)))
        for project, session, title, state in (("web", "one", "Árbol de Navidad", None), ("jardín", "hidden", None, "archivado"), ("web", "trash", "garden", "eliminado")):
            c.execute("INSERT INTO session_meta(project,session,title,pinned,updated_at,estado) VALUES(?,?,?,0,?,?)", (project, session, title, now, state))
        for n in range(40):
            c.execute("INSERT INTO notes(kind,text,ref,created_at,closed_at,project,state,source) VALUES(?,?,?,?,?,?,?,?)",
                      (pick.choice(("objective", "rule", "blocker", "next", "decision", "decision", "evidence", "odd")), pick.choice(NOTES), pick.choice((None, "", *ids[:20])), now,
                       now if pick.random() < .1 else None, pick.choice(("chorastra", "global", "web")), pick.choice(("active", "active", "proposed", "rejected")), pick.choice((None, "claude"))))
        for n, state in enumerate(("waiting", "failed", "sent", "waiting")):
            c.execute("INSERT INTO scheduled(project,session,kind,body,objective,provider,due_at,first_due_at,created_at,state) VALUES('web','one','ask','{}',?,?,?,?,?,?)",
                      (f"later {n} " + "words " * 20, pick.choice((None, "claude")), now + n * 90_000, now, now, state))
        soon, far = datetime.now(timezone.utc) + timedelta(hours=5), datetime.now(timezone.utc) + timedelta(days=5)
        for n, (provider, window, unit, left, resets, state) in enumerate((
                ("claude", "5 horas", "%", 4.4, soon.isoformat(), "available"), ("claude", "semanal", "%", 55.5, far.strftime("%Y-%m-%dT%H:%M:%SZ"), "available"),
                ("agy", "Gemini Models / Weekly Limit Remaining", "%", 0.45, far.isoformat(timespec="seconds"), "available"), ("agy", "Gemini Models / Five Hour Limit Remaining", None, 100, None, "available"),
                ("codex", None, "%", 15, soon.strftime("%Y-%m-%d %H:%M"), "limited"), ("codex", "semanal", "%", 0, "", "available"),
                ("mine", "month", " requests", 12.5, far.isoformat(), "available"), ("mine", "", None, None, None, "limited"), ("mine", "x / y", "%", None, None, "odd"))):
            c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,?,?,?,?,'test',?)", (provider, window, unit, left, resets, state, now + n))
    return ids


class Comparing(unittest.TestCase):
    """Runs the same command with both programs."""
    HERE = ROOT

    def run_both(self, home, args, stdin=b"", key=None, **env):
        base = {k: v for k, v in os.environ.items() if k not in ("NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")}
        base |= {"CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": sys.executable, **env}
        broken = base | {"CHORASTRA_PYTHON": "no-such-python"}
        return support_expected.both(self, key or f"{home.name} {args} {env} {stdin.decode('utf-8', 'replace')}",
                    lambda is_rust: subprocess.run([*([str(RUST)] if is_rust else PYTHON), *args], input=stdin, capture_output=True, env=broken if is_rust else base, cwd=self.HERE, timeout=60))

    def same(self, case):
        home, args, kw = case
        python, rust = self.run_both(home, args, **kw)
        return (args, kw, python.returncode, python.stdout, python.stderr) == (args, kw, rust.returncode, rust.stdout, rust.stderr) or \
            f"{home.name} {args} {kw}\n{python.returncode} {python.stdout!r}\n{rust.returncode} {rust.stdout!r} {rust.stderr!r}"

    def assert_same(self, cases):
        with ThreadPoolExecutor(8) as pool:
            for case, result in zip(cases, pool.map(self.same, cases)):
                with self.subTest(args=case[1], env=case[2]):
                    if result is not True:             # a figure that depends on the time may change between one and the other, but not twice
                        result = self.same(case)
                    self.assertIs(result, True, result)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestParity(Comparing):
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
        cls.rich = {}
        for language in ("en", "es"):
            home = Path(cls.tmp.name) / f"{language}rich"
            home.mkdir()
            mine = {"name": "mine", "model": "m", "style": "ollama", "vision": False, "url": "http://127.0.0.1:11434/api/chat"}
            (home / "config.json").write_text(json.dumps({"language": language, "quota_reserve_pct": 7.5, "local_models": [mine]}), encoding="utf-8")
            cls.rich[home] = fill_details(home, 7)

    def test_ported_commands_give_the_same_bytes_without_the_engine(self):
        looks = ({}, {"COLUMNS": "40"}, {"COLUMNS": "57", "FORCE_COLOR": "1"}, {"COLUMNS": "150", "FORCE_COLOR": "1", "COLORTERM": "truecolor"},
                 {"COLUMNS": "400"}, {"FORCE_COLOR": "1", "NO_COLOR": "1"})
        cases = [(home, args, {**look}) for home in self.homes.values() for look in looks
                 for args in (["list", "-n", "40"], ["sessions"])]
        big = self.homes["en", 30]
        cases += [(big, args, {}) for args in (["list"], ["list", "--pending"], ["list", "--pendientes", "-n", "2"], ["--plain", "list"],
                  ["list", "--plain"], ["list", "--since", "2025-10-15"], ["list", "--desde", "2025-10-15", "-n", "0"], ["sessions", "--plain"])]
        self.assert_same(cases)

    def test_everything_else_is_answered_by_the_engine(self):
        home = self.homes["en", 1]
        self.assert_same([(home, args, {}) for args in (
            ["--version"], [], ["list", "--help"], ["list", "-n", "x"], ["list", "--since", "2025-02-30"],
            ["show", "missing"], ["nonsense"], ["buscar", "año"], ["list", "--pend"],
            ["search", "a"], ["search", "--", "año"], ["search", "año", "--project", "a/b"],
            ["memory", "brief", "--budget", "-1"],
        )])
        _, rust_bad = self.run_both(home, ["note", "show", "x"])
        self.assertEqual((rust_bad.returncode, rust_bad.stdout), (2, b""))
        self.assertIn(b"Invalid note", rust_bad.stderr)

    def test_consulting_gives_the_same_bytes_without_the_engine(self):
        looks = ({}, {"COLUMNS": "40", "FORCE_COLOR": "1"}, {"COLUMNS": "93", "FORCE_COLOR": "1", "COLORTERM": "truecolor"}, {"COLUMNS": "200"})
        fixed = (["today"], ["quota"], ["quota", "show"], ["note", "list"], ["note", "list", "--project", "web"], ["note", "show", "999"], ["memory", "pending"], ["memory", "brief"],
                 ["memory", "brief", "garden A15 árboles", "--budget", "600"], ["memory", "brief", "429 para", "--project", "web"], ["memory", "brief", "--project", "nobody", "--budget", "0"])
        found = (["search", "garden"], ["search", "ANO luz", "-n", "3"], ["search", '"two spaces" X'], ["search", "星の"], ["search", "arbol"], ["search", "éclair", "--project", "web"],
                 ["search", "nothing like this"], ["search", "palabra", "-n", "100"], ["search", "가 zero"], ["today", "--json"])
        cases = [(home, list(args), {**look}) for home in self.rich for look in looks for args in fixed]
        cases += [(home, args, {"COLUMNS": "70"}) for home in self.rich for args in found]
        cases += [(self.homes["en", size], args, {}) for size in (0, 30) for args in fixed]
        cases += [(home, ["note", "show", str(n)], {}) for home in self.rich for n in range(1, 13)]
        self.assert_same(cases)

    def test_every_answer_is_drawn_the_same(self):
        looks = ({}, {"COLUMNS": "40", "FORCE_COLOR": "1"}, {"COLUMNS": "77", "FORCE_COLOR": "1", "COLORTERM": "truecolor"}, {"COLUMNS": "160", "FORCE_COLOR": "1"})
        cases = [(home, ["show", tid], {**looks[n % len(looks)]}) for home, ids in self.rich.items() for n, tid in enumerate(ids)]
        cases += [(home, ["show", tid, "--json"], {}) for home, ids in self.rich.items() for tid in ids[:6]]
        self.assert_same(cases)

    def test_changes_of_an_agent_are_compared_by_the_engine(self):
        home = Path(self.tmp.name) / "agent"
        home.mkdir()
        (home / "config.json").write_text('{"language": "en"}', encoding="utf-8")
        with Store(home / "chorastra.db").tx() as c:
            meta = {"project": "web", "session": "one", "workcopy": {"work": str(home), "source": str(home)}}
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-1','agent','x','completed',?,?,?)", (time.time(), time.time(), json.dumps(meta)))
        python, rust = self.run_both(home, ["today"])
        self.assertEqual((python.returncode, rust.returncode), (1, 0), "a task without its first commit has nothing to compare")
        self.assertIn(b"Nothing is waiting for you", rust.stdout)

    def test_settings_and_databases_it_does_not_know_go_to_the_engine(self):
        def home(name, config):
            path = Path(self.tmp.name) / name
            path.mkdir()
            path.joinpath("config.json").write_text(config, encoding="utf-8")
            return path
        cases = [home("list", "[]"), home("types", '{"language": "en", "allow_commercial": "yes"}'),
                 home("port", '{"language": "en", "local_models": [{"name": "a", "model": "m", "style": "ollama", "vision": false, "url": "http://127.0.0.1:8080/x"}]}')]
        old = home("old", '{"language": "en"}')
        with closing(sqlite3.connect(old / "chorastra.db")) as c:
            c.execute("CREATE TABLE tasks(id TEXT PRIMARY KEY)")
        self.assert_same([(h, ["sessions"], {}) for h in (*cases, old, home("fresh", '{"language": "en"}'))])
        py_broken, rust_broken = self.run_both(home("broken", "{"), ["sessions"])
        self.assertEqual((rust_broken.returncode, rust_broken.stdout), (2, b""))
        self.assertEqual((py_broken.returncode, py_broken.stdout), (2, b""))
        self.assertIn(b"config.json", rust_broken.stderr)
        self.assertNotIn(b"panicked", rust_broken.stderr)
        rust = self.run_both(old, ["sessions"])[1]
        self.assertEqual(rust.returncode, 2, rust.stderr)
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
        self.assert_same([(home, ["list", "-n", "500", "--since", day], {}) for day in days])

    def test_the_status_line_is_the_same(self):
        def status(five, week, context, model="Opus 5.6", resets=1_798_761_599):
            return json.dumps({"model": {"display_name": model}, "context_window": {"used_percentage": context},
                               "rate_limits": {"five_hour": {"used_percentage": five, "resets_at": resets}, "seven_day": {"used_percentage": week, "resets_at": resets * 1000}}})
        inputs = [status(12, 40.25, 7), status(99, 85.04, 95.96), status(-4, 250, 0, "星\x1b[31m " + "m" * 60), status(None, True, "9", ""),
                  "", "{", "[]", '"x"', '{"model": "plain name"}', '{"model": {"display_name": "", "id": "from-id"}}',
                  '{"rate_limits": {"five_hour": {"used_percentage": 50.05}}}']
        looks = ([], {}), (["--plain"], {}), ([], {"NO_COLOR": "1"}), ([], {"COLORTERM": "truecolor"})
        homes = [self.homes[language, 1] for language in ("en", "es")]
        self.assert_same([(home, ["statusline", "claude", *flags], {"stdin": text.encode(), **env})
                          for home in homes for text in inputs for flags, env in looks])

    def test_the_status_line_keeps_the_same_readings(self):
        text = json.dumps({"rate_limits": {"five_hour": {"used_percentage": 12.34, "resets_at": 1_798_761_599}, "seven_day": {"used_percentage": 100}}}).encode()
        rows = support_expected.Sides(self)
        for command in rows.of(PYTHON, [str(RUST)]):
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
