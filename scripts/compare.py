"""Do the same jobs with Codex alone and with Codex inside Chorastra, and compare what they spend and whether they are right.

The project is made of modules of the Python that runs this, copied to a temporary folder, with two faults put in them. No job says
which file to look at. Each one starts from its own clean copy, and is checked by running code that no model has seen.

    python scripts/compare.py --chorastra rust/target/release/chorastra.exe

It spends the plan of the Codex account that is signed in on this computer: some 25 calls.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from pathlib import Path

MODULES = """argparse bisect calendar cmd colorsys configparser csv difflib fnmatch fractions getopt gettext glob graphlib heapq imaplib
ipaddress locale mimetypes netrc optparse pickletools plistlib poplib pprint quopri random reprlib sched shlex smtplib statistics
tabnanny tarfile textwrap timeit uuid zipapp""".split()

# The module, what it said, and what it says with the fault.
FAULTS = [
    ("configparser", "'yes': True, 'true': True, 'on': True,", "'yes': True, 'true': True,"),
    ("statistics", "        return data[n // 2 - 1]\n", "        return data[n // 2]\n"),
]

# What is asked, and the code that is right only when it was done.
JOBS = {
    "Fault: a word that is not understood": (
        "A setting that is written as `on` is refused as not being a boolean. It has to be read as true, in the same way that `off` is read as false.",
        """
from toolbox import configparser
one = configparser.ConfigParser()
one.read_string("[a]\\nb = on\\nc = off\\nd = On\\ne = yes")
assert [one.getboolean("a", key) for key in "bcde"] == [True, False, True, True]
"""),
    "Fault: a wrong value in one case": (
        "With an even number of values, the lower of the two medians is not the one that is given: the upper one is.",
        """
from toolbox import statistics as s
assert (s.median_low([4, 1, 3, 2]), s.median_low([1, 2, 3]), s.median_high([1, 2, 3, 4]), s.median([1, 2, 3, 4])) == (2, 2, 3, 2.5)
"""),
    "A small option": (
        "The function that joins the words of a command into one line needs an option `sep`, which is a space when it is not given, and goes between the words.",
        """
from toolbox import shlex
assert shlex.join(["a b", "c"]) == "'a b' c" and shlex.join(["a b", "c", "d"], sep=" \\\\\\n  ") == "'a b' \\\\\\n  c \\\\\\n  d"
"""),
    "A new behaviour": (
        "Shortening a text to a width keeps its first words. Add an option `keep_end`, false by default, that keeps as many of its last words as fit instead, with the placeholder before them.",
        """
from toolbox import textwrap as t
assert t.shorten("one two  three four", 100, keep_end=True) == "one two three four"
assert t.shorten("one two three four", 16, keep_end=True) == "[...] three four"
assert t.shorten("one two three four", 15, keep_end=True) == "[...] four"
assert t.shorten("one two three four", 13, keep_end=True, placeholder="... ") == "... four"
assert t.shorten("one two three four", 13) == "one two [...]"
"""),
    "The same change in two files": (
        "There are two parsers of command-line options, an older one and a newer one. In their help and their errors one writes `Usage: ` and the other `usage: `. Make both of them write `Usage: `.",
        """
from toolbox import argparse, optparse
new = argparse.ArgumentParser(prog="x")
assert new.format_help().startswith("Usage: x") and new.format_usage().startswith("Usage: x")
assert optparse.OptionParser(prog="x").format_help().startswith("Usage: x")
new.add_subparsers().add_parser("y")
assert "usage: " not in new.format_help()
"""),
    "Work with care": (
        "When an action of the event scheduler fails, the ones after it are not run. Add an option `keep_going`, false by default, to the method that runs them: with it every action is run, and the first error is raised at the end.",
        """
from toolbox import sched
def run(**how):
    done, one = [], sched.scheduler(lambda: 10, lambda _: None)
    def fail(kind): done.append(kind.__name__); raise kind()
    for at, (action, given) in enumerate([(done.append, "a"), (fail, KeyError), (done.append, "b"), (fail, ValueError), (done.append, "c")]):
        one.enterabs(at, 1, action, (given,))
    try: one.run(**how)
    except Exception as error: return done, type(error)
    return done, None
assert run() == (["a", "KeyError"], KeyError)
assert run(keep_going=True) == (["a", "KeyError", "b", "ValueError", "c"], KeyError)
one = sched.scheduler(); one.enter(0, 1, int); assert one.run(keep_going=True) is None and one.empty()
"""),
}
WHOLE = "import importlib\nfor name in {!r}: importlib.import_module('toolbox.' + name)\n".format(MODULES)


def make(folder: Path) -> None:
    """A clean copy of the project, kept in Git."""
    (folder / "toolbox").mkdir(parents=True)
    for name in MODULES:
        text = (Path(os.__file__).parent / f"{name}.py").read_text(encoding="utf-8")
        for place, right, wrong in FAULTS:
            if place == name:
                assert text.count(right) == 1, f"{name}.py of this Python is different"
                text = text.replace(right, wrong)
        (folder / "toolbox" / f"{name}.py").write_text(text, encoding="utf-8", newline="\n")
    (folder / "toolbox/__init__.py").write_text("", encoding="utf-8")
    (folder / "README.md").write_text("# Toolbox\n\nSmall tools for Python programs.\n", encoding="utf-8")
    git = ["git", "-c", "user.name=x", "-c", "user.email=x@x", "-c", "core.autocrlf=false"]
    for step in (["init", "-q"], ["add", "."], ["commit", "-qm", "Start"]):
        subprocess.run([*git, *step], cwd=folder, check=True, capture_output=True)


def is_right(folder: Path, check: str) -> str:
    """Nothing when it is, or what failed."""
    code = f"import sys; sys.path.insert(0, {str(folder)!r})\n{check}\n{WHOLE}"
    env = os.environ | {"NO_COLOR": "1", "PYTHONDONTWRITEBYTECODE": "1"}
    done = subprocess.run([sys.executable, "-I", "-c", code], capture_output=True, text=True, timeout=60, env=env)
    return "" if done.returncode == 0 else (done.stderr.strip().splitlines() or ["?"])[-1][:120]


def alone(folder: Path, job: str) -> dict:
    client = shutil.which("codex.cmd") or shutil.which("codex")
    done = subprocess.run([client, "exec", "--json", "-s", "workspace-write", "-C", str(folder), job], capture_output=True, text=True,
                          encoding="utf-8", stdin=subprocess.DEVNULL, timeout=600)
    used = [json.loads(line).get("usage") for line in done.stdout.splitlines() if '"turn.completed"' in line]
    used = used[-1] if used else {}
    return {"read": used.get("input_tokens", 0), "cached": used.get("cached_input_tokens", 0), "written": used.get("output_tokens", 0)}


def inside(program: str, home: Path, folder: Path, job: str) -> dict:
    env = {key: value for key, value in os.environ.items() if key != "CHORASTRA_HOME"} | {"CHORASTRA_HOME": str(home)}
    run = lambda *args: subprocess.run([program, "--plain", *args], capture_output=True, text=True, encoding="utf-8",
                                       stdin=subprocess.DEVNULL, timeout=600, env=env)
    said = run("agent", str(folder), job, "-p", "codex", "--mode", "edit", "--project", folder.name, "--data", "public", "--confirm-spend")
    with sqlite3.connect(home / "chorastra.db") as db:
        row = db.execute("SELECT t.id, a.usage FROM tasks t JOIN attempts a ON a.task_id = t.id WHERE t.objective = ?", (job,)).fetchone()
    if not row:
        raise SystemExit(said.stderr)
    task, usage = row
    run("apply", task, "--yes")
    used = json.loads(usage or "{}")
    return {"read": used.get("input_total") or 0, "cached": used.get("input_cached") or 0, "written": used.get("output") or 0}


def main() -> None:
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("--chorastra", required=True, help="the program to compare")
    options.add_argument("--only", type=int, nargs="*", help="the numbers of some jobs")
    options.add_argument("--keep", type=Path, help="write what was found in this file")
    options.add_argument("--dry", action="store_true", help="only see that every job fails before it is done, without spending")
    given = options.parse_args()
    jobs = [job for at, job in enumerate(JOBS.items(), 1) if not given.only or at in given.only]
    place = Path(tempfile.mkdtemp(prefix="chorastra-compare-"))
    home = place / "home"
    home.mkdir()
    settings = {"language": "en", "allow_commercial": True, "providers": {"codex": {"enabled": True, "data": ["public"]}}}
    (home / "config.json").write_text(json.dumps(settings), encoding="utf-8")

    def go(what: tuple) -> dict:
        at, who, (name, (job, check)) = what
        folder = place / f"{who}{at}"
        make(folder)
        if given.dry:
            return {"job": name, "who": who, "wrong": is_right(folder, check)}
        since = time.time()
        used = alone(folder, job) if who == "alone" else inside(str(Path(given.chorastra).resolve()), home, folder, job)
        return {"job": name, "who": who, "seconds": round(time.time() - since), **used, "wrong": is_right(folder, check)}

    todo = [(at, who, job) for at, job in enumerate(jobs) for who in ("alone", "chorastra")]
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        found = list(pool.map(go, todo))
    if given.dry:
        print(*(f"{one['job']}: {one['wrong'] or 'ALREADY RIGHT'}" for one in found if one["who"] == "alone"), sep="\n")
        return
    for one in found:
        # What was read before costs a tenth.
        one["cost"] = round(one["read"] - one["cached"] * 0.9)
        print(f"{one['job']:38} {one['who']:10} read {one['read']:>8,}  as new {one['cost']:>7,}  written {one['written']:>6,}  {one['seconds']:>4} s  {one['wrong'] or 'right'}")
    for who in ("alone", "chorastra"):
        own = [one for one in found if one["who"] == who]
        total = {key: sum(one[key] for one in own) for key in ("read", "cost", "written", "seconds")}
        print(f"{'All of them':38} {who:10} read {total['read']:>8,}  as new {total['cost']:>7,}  written {total['written']:>6,}  {total['seconds']:>4} s  {sum(not one['wrong'] for one in own)} of {len(own)} right")
    if given.keep:
        given.keep.write_text(json.dumps(found, indent=2), encoding="utf-8")
    print(place)


if __name__ == "__main__":
    main()
