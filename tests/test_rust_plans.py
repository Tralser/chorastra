"""A plan requested or run by the Rust program must do and record the same as with the Python engine. Every case starts twice
from the same folder, once for each program, and at the end the answers, the files and the database are compared."""
from __future__ import annotations

import json
import re
import subprocess
import time
import unittest
from datetime import datetime, timedelta, timezone

from tests import test_rust_agent
from tests.test_rust_agent import CHANGE, LARGE
from tests.test_rust_parity import RUST

# The clients say how much is left, give a plan when they are asked for one, and each of them can fail in its own way.
CLIENT = test_rust_agent.CLIENT.replace('skip = ("CHORASTRA_TASK"', '''\
if "status" in args or "--status" in args:
    sys.exit(name in os.environ.get("STUB_SIGNED_OUT", ""))
if "usage" in args or "/usage" in args:
    if name == "agy":
        print("Gemini Models\\tWeekly Limit Remaining\\t60%\\t2030-01-05T00:00:00Z\\nGemini Models\\tFive Hour Limit Remaining\\t90%\\t2030-01-01T00:00:00Z")
    else:
        used = f"Current session: {os.environ.get('STUB_USED', '12.5')}% used \u00b7 resets {os.environ['STUB_RESET']} (UTC)\\nCurrent week (all models): 30% used"
        print(json.dumps({"result": used, "num_turns": 0, "usage": {"output_tokens": 0}}))
    sys.exit()
skip = ("CHORASTRA_TASK"''', 1).replace('if mode == "limit":', '''\
if "STUB_FAIL_" + name.upper() in os.environ:
    print(os.environ["STUB_FAIL_" + name.upper()], file=sys.stderr); sys.exit(1)
if mode == "limit":''').replace("if works:", '''\
if "Return only a work plan" in " ".join(args) + text:
    answer = os.environ["STUB_PLAN"]
if works:''', 1)
PLAN = """Here is the plan:
- STEP 1 | agy | text | Explain main.py to a new person
**STEP 2 | `ollama` | revisa el resultado**
STEP 3 | codex | edit | Rename Cart
* paso 4 | [agy] | <edit> | Fix total_price in main.py and describe | pipes |
STEP 5 | agy | review | Look at it
STEP 6 | agy
STEP 7 | text | Say goodbye
RISKS: **none**, or few
"""
NEW = "<<<FILE: new.txt>>>\none\n<<<END>>>\nIt is there."
LONG = "\n".join(f"STEP {n} | agy | text | Task {n}" for n in range(1, 11))
ROLES = {"orquestacion.json": json.dumps({"web": {"cadena": ["agy", "claude"], "ejecutores": ["claude", "agy", "mine"]}, "other": {"cadena": ["agy"]}}).encode()}
LIMIT, REFUSED, BROKEN = "HTTP 429: too many requests", "Request refused due to usage policy violation", "Something strange"


def lines(*steps: str) -> str:
    return "\n".join(f"STEP {n} | {step}" for n, step in enumerate(steps, 1))


def plan(*more, objective="Improve the shop", project="web"):
    return ["plan", objective, "--project", project, *more]


def run(*more, task="#0"):
    return ["plan", "run", task, *more]


class Measured(test_rust_agent.Launching):
    """The clients also say who is signed in and how much is left."""
    CLIENT = CLIENT

    def start(self, root, case, key):
        account = f"INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy','main','Gemini Models=2030-01-05T00:00:00Z',{case.get('confirmed', 1)},'test',1)"
        return super().start(root, case | {"sql": [account, *case.get("sql", ())]}, key)

    def environment(self, home, rust, case):
        # Without a buffer, what the Python engine says keeps its place between what each step says.
        reset = (datetime.now(timezone.utc) + timedelta(hours=3)).strftime("%I%p").lstrip("0").lower()
        return super().environment(home, rust, case) | {"PYTHONUNBUFFERED": "1", "STUB_PLAN": PLAN, "STUB_RESET": reset} | case.get("env", {})


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestPlans(Measured):
    ANSWER = {"plan": PLAN, "step": "Done."}

    def left(self, home, repo, said, key):
        found = super().left(home, repo, said, key)
        # The hash of a message with the name of another task is never the same twice. The message itself is compared.
        named = {task for task, *_, meta in found["tasks"] if re.search(r'"prompt": "(?:[^"\\]|\\.)*<T', meta)}
        found["attempts"] = [[*row[:6], "<sha>", *row[7:]] if row[1] in named else row for row in found["attempts"]]
        return found

    def test_who_makes_the_plans(self):
        self.compare(
            {"steps": [["orchestrator"], ["orchestrator", "web"], ["orchestrator", "other"], ["orchestrator", "none", "--plain"]], "home_files": ROLES},
            {"steps": [["orchestrator", "web", "--chain", " agy, mine ,"], ["orchestrator", "web", "--ejecutores=claude"], ["orchestrator", "--cadena", "claude", "--executors", "mine,agy"], ["orchestrator", "web"]]},
            {"steps": [["orchestrator", "other", "--executors", "mine"], ["orchestrator", "other"]], "home_files": ROLES, "config": {"language": "es"}},
            {"steps": [["orchestrator", "web", "--chain", "nobody"], ["orchestrator", "web", "--chain", "agy,agy"], ["orchestrator", "web", "--chain", ","], ["orchestrator", "../x"], ["orchestrator", "a", "b"]],
             "codes": [2] * 5, "engine": True},
            {"steps": [["orchestrator", "web"], ["orchestrator", "web", "--chain", "agy"]], "home_files": {"orquestacion.json": b"[]"}, "codes": [2, 2], "engine": True},
        )

    def test_the_first_of_the_chain_plans(self):
        self.compare(
            {"steps": [plan("--chain", "claude"), plan("--plain", project="general"), ["plan", "Improve", "the", "shop", "--folder", "@/."]], "memory": True},
            {"steps": [plan("--data", "public", "--timeout=30", "--use-reserve")], "home_files": ROLES, "config": {"language": "es"}},
            {"steps": [plan("--chain", "mine", "--executors", "mine,agy", "--folder", "@/src")], "answer": {"plan": PLAN, "step": "x"}},
            {"steps": [plan("--chain", "agy", "--executors", "agy")], "env": {"STUB_PLAN": LONG}},
            {"steps": [plan("--chain", "agy", "--executors", "agy")], "env": {"STUB_PLAN": LONG + "\nRIESGOS: some\nRISKS:\n"}},
            {"steps": [plan("--chain", "agy", "--executors=agy")], "env": {"STUB_PLAN": "I cannot plan that. STEP 1 | agy | text | x"}, "codes": [3]},
            {"steps": [["plan", "--project", "web", "--", "--yes", "run"]]},
            {"steps": [plan("--session", "s", "--chain", "claude"), plan("--session", "s", "--budget", "deep", "--chain", "agy", objective="Continue")], "memory": True},
        )

    def test_the_next_one_takes_over(self):
        off = {"enabled": False, "data": ["personal"]}
        public = {"enabled": True, "data": ["public"]}
        on = {"enabled": True, "data": ["personal"]}
        later = (datetime.now(timezone.utc) + timedelta(hours=3)).strftime("%Y-%m-%dT%H:%M:%SZ")
        low = (f"INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at) "
               f"VALUES('claude',NULL,'5h','%',3,'{later}','available','test',{time.time()})")
        self.compare(
            {"steps": [plan("--chain", "claude,agy,mine")], "env": {"STUB_FAIL_CLAUDE": LIMIT}},
            {"steps": [plan("--chain", "claude,agy,mine")], "env": {"STUB_FAIL_CLAUDE": BROKEN, "STUB_FAIL_AGY": LIMIT}, "config": {"language": "es"}},
            {"steps": [plan("--chain", "claude,agy")], "env": {"STUB_FAIL_CLAUDE": LIMIT, "STUB_FAIL_AGY": BROKEN}, "codes": [2]},
            {"steps": [plan("--chain", "claude,agy")], "env": {"STUB_FAIL_CLAUDE": REFUSED}, "codes": [2]},
            {"steps": [plan("--chain", "claude,nobody,agy", "--executors", "agy,mine")], "config": {"providers": {"claude": off, "agy": on, "mine": on}}},
            {"steps": [plan("--chain", "claude,mine,agy")], "config": {"language": "es", "providers": {"claude": public, "agy": on}}},
            {"steps": [plan("--chain", "claude,agy"), plan("--chain", "claude,agy", "--use-reserve")], "sql": [low]},
            {"steps": [plan("--chain", "claude,mine")], "config": {"allow_commercial": False}},
            {"steps": [plan("--chain", "claude", "--use-reserve")], "env": {"STUB_USED": "97"}},
            {"steps": [plan("--chain", "mine,claude")], "answer": {}, "codes": [2]},
            {"steps": [plan("--chain", "mine,agy,claude", "--use-reserve")], "env": {"STUB_USED": "97"}, "answer": {"plan": None}, "confirmed": 0, "engine": True},
            {"steps": [plan("--chain", "claude,agy,mine", "--timeout", "20", "--plain")], "env": {"STUB_FAIL_CLAUDE": LIMIT}, "confirmed": 0, "engine": True},
            {"steps": [plan("--chain", "claude,agy")], "env": {"STUB_FAIL_CLAUDE": LIMIT}, "confirmed": 0, "engine": True, "codes": [2]},
            {"steps": [plan("--chain", "agy,claude")], "confirmed": 0, "engine": True},
            {"steps": [plan("--chain", "fake:ratelimit,fake:plan", "--executors", "fake"), run("--yes", "--skip-invalid")], "engine": True},
        )

    def test_the_engine_says_what_is_wrong(self):
        self.compare(
            {"steps": [plan("--chain", "nobody"), plan("--chain", ","), plan(objective=" "), plan("--data", "work"), plan("--data", "secret"), plan(project="../x"), plan("--folder", "@/no")],
             "codes": [2, 0, 2, 2, 2, 2, 2], "engine": True},
            {"steps": [["plan"], ["plan", "run"], ["plan", "run", "T-old1"], ["plan", "run", "T-none", "--yes"], ["plan", "run", "a", "b"], ["plan", "x", "--step", "z"], ["plan", "x", "--budget", "huge"]],
             "codes": [2] * 7, "engine": True},
            {"steps": [plan("--chain", "agy"), run("--yes"), run("--step", "9"), run("--step", "3"), run("--folder", "@/no")], "codes": [0, 2, 2, 2, 2], "engine": True},
        )

    def test_the_steps_are_shown_first(self):
        costly = {"umbral_tokens": 1000}
        self.compare(
            {"steps": [plan("--chain", "agy"), run(), run("--step", "1", "--paso=3"), run("--folder", "@/."), run("--plain", "--step", "4")], "codes": [0, 3, 3, 3, 3]},
            {"steps": [plan("--chain", "agy", "--executors", "claude,mine"), run(), run("--confirm-spend")], "codes": [0, 3, 3], "rules": costly, "config": {"language": "es"},
             "env": {"STUB_PLAN": lines("claude | text | Explain it", "mine | text | Explain it", "claude | edit | Fix it")}},
            {"steps": [plan("--chain", "agy", "--executors", "claude,agy"), run()], "codes": [0, 3], "rules": {"umbral_tokens": 12_350}, "env": {"STUB_PLAN": lines("claude | text | Look", f"claude | text | {'Look ' * 9}", "agy | text | Look")}},
        )

    def test_the_steps_are_done(self):
        yes = run("--yes")
        fix = "Fix total_price in main.py"
        change = {"STUB_ANSWER": NEW}
        with_files = plan("--chain", "agy", "--executors", "claude,agy,mine", "--folder", "@/.")
        ask = plan("--chain", "agy", "--executors", "claude,agy,mine")
        self.compare(
            {"steps": [ask, yes, yes], "env": {"STUB_PLAN": lines("agy | text | Explain it", "mine | text | - Sum up", "claude | edit | Fix it")}, "answer": {"plan": "", "step": "Short. " * 200}},
            {"steps": [with_files, yes, ["changes", "#1"]], "env": change | {"STUB_PLAN": lines(f"claude | edit | {fix}", "agy | text | Review main.py", "mine | edit | --yes main.py", "agy | text | Sum up")}, "memory": True, "answer": {"plan": "", "step": CHANGE}},
            {"steps": [with_files, run("--yes", "--step", "1"), run("--yes", "--step", "2", "--step", "3"), yes], "env": change | {"STUB_PLAN": lines(f"agy | edit | {fix}", "claude | text | Explain", f"mine | edit | {fix}")},
             "answer": {"plan": "", "step": CHANGE}, "codes": [0, 0, 0, 1], "config": {"language": "es"}},
            {"steps": [with_files, run("--yes", "--skip-invalid"), run("--yes", "--step", "1")], "env": {"STUB_PLAN": lines("agy | text | Explain it", "nobody | text | x", "claude | text | Explain README.md")}},
            {"steps": [ask, run("--yes", "--repo", "@/."), run()], "env": {"STUB_PLAN": lines("claude | text | Explain it")}, "files": LARGE, "codes": [0, 0, 3]},
            {"steps": [with_files, yes], "env": {"STUB_PLAN": lines("claude | text | Explain it")}, "files": {f"f{n}.txt": b"some text\n" * 590 for n in range(6)} | {"b.txt": b"a\0b", "big.txt": b"x" * 6001}},
            {"steps": [with_files, yes], "env": {"STUB_PLAN": lines("claude | text | Explain it")}, "files": {"b.txt": b"a\0b", "big.txt": b"x" * 6001}},
            {"steps": [plan("--session", "s", "--chain", "agy", "--executors", "agy"), yes, run("--yes", "--step", "2")], "env": {"STUB_PLAN": lines("agy | text | Explain it", "agy | text | Sum up")}},
        )

    def test_the_brief_is_updated_when_there_is_nothing_to_apply(self):
        """Only the engine can do it: here a stand-in tells how many times it was asked."""
        for n, (kind, expected) in enumerate((("text", 1), ("edit", 0))):
            home, repo = self.start(self.tmp / f"brief{n}", {}, f"brief-{n}")
            test_rust_agent.Models.answers[f"brief-{n}"] = {"plan": lines(f"mine | {kind} | Fix total_price in main.py"), "step": CHANGE}
            engine = home.parent / "engine" / "chorastra"
            engine.mkdir(parents=True)
            (engine / "__main__.py").write_text("import os, pathlib, sys\npathlib.Path(os.environ['CHORASTRA_HOME'], 'notes', f'{os.getpid()}.txt').write_text(' '.join(sys.argv[1:]))\n", encoding="utf-8")
            env = self.environment(home, True, {"engine": True, "env": {"CHORASTRA_ENGINE": str(engine.parent), "CHORASTRA_FICHA_AUTO": "1", "PYTHONPATH": ""}})
            say = lambda *args: subprocess.run([str(RUST), *args], capture_output=True, text=True, encoding="utf-8", env=env, cwd=self.tmp, timeout=60, stdin=subprocess.DEVNULL)
            asked = say(*plan("--chain", "mine", "--executors", "mine", "--folder", str(repo)))
            task = re.search(r"T-\d{8}-\d{6}-[0-9a-f]{6}", asked.stdout)
            self.assertIsNotNone(task, asked.stderr)
            done = say(*run("--yes", task=task[0]))
            self.assertEqual(done.returncode, 0, done.stderr)
            until = time.monotonic() + (20 if expected else 1.5)
            told = lambda: [path.read_text() for path in (home / "notes").glob("*.txt")]
            while len(told()) < max(expected, 1) and time.monotonic() < until:
                time.sleep(0.05)
            self.assertEqual(told(), ["brief web update"] * expected)

    def test_the_steps_may_stop(self):
        yes = run("--yes")
        costly = {"umbral_tokens": 1000}
        ask = plan("--chain", "agy", "--executors", "claude,agy", "--folder", "@/.")
        two = {"STUB_ANSWER": NEW, "STUB_PLAN": lines("agy | text | Explain it", "claude | edit | Fix main.py")}
        self.compare(
            {"steps": [ask, [*yes, {"STUB_FAIL_AGY": BROKEN}], yes], "env": two, "codes": [0, 3, 0]},
            {"steps": [ask, run("--yes", "--step", "1"), [*yes, {"STUB_SIGNED_OUT": "agy"}]], "env": two, "codes": [0, 0, 2], "engine": True},
            {"steps": [ask, [*yes, {"STUB_FAIL_CLAUDE": LIMIT}], run("--yes", "--step", "2")], "env": two, "codes": [0, 1, 0]},
            {"steps": [ask, yes, run("--yes", "--confirm-spend"), run("--yes", "--confirm-spend", "--step", "2")], "env": two, "rules": costly, "codes": [0, 2, 0, 1], "config": {"language": "es"}},
            {"steps": [ask, yes], "env": {"STUB_PLAN": lines("agy | text | Explain it", "claude | text | Review")}, "rules": {"umbral_tokens": 12_400}, "answer": {"plan": "", "step": ""}, "codes": [0, 2]},
        )

    def test_a_step_starts_from_the_one_before(self):
        ask = lambda *more: ["ask", "-p", "agy", "--project", "web", *more]
        self.compare(
            {"steps": [ask("--handoff", " It is\nready. ", "--", "- What now?"), ask("--handoff=- a=1", "What now?", "--session", "s"), ask("--handoff", "  ", "What now?")], "memory": True},
            {"steps": [["agent", "-p", "agy", "--project", "web", "--handoff=- done", "--", "@/.", "--full-agent it"]], "env": {"STUB_ANSWER": CHANGE}},
        )


if __name__ == "__main__":
    unittest.main()
