"""What the Python version answered, kept in `tests/expected`, so that the Rust program is still compared without it.

`CHORASTRA_EXPECTED` says where the answers of Python come from:
  (empty)   the kept ones. One that is missing is a failure: it is never skipped nor written down.
  record    Python answers, and what it says is kept.
  live      Python answers, and nothing is read or kept.

Every program of a test that uses kept answers believes that it is noon of the same Wednesday, in the same time zone and in the same
folder of any computer. What still changes every time gets a fixed name in both answers.
"""
from __future__ import annotations

import atexit
import base64
import contextlib
import copy
import ctypes
import functools
import gc
import hashlib
import itertools
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import zlib
from collections import Counter
from pathlib import Path
from time import sleep as _sleep

ROOT = Path(__file__).resolve().parents[1]
SYSTEM = "windows" if os.name == "nt" else "linux"           # what they say about paths, links and programs is not the same
FOLDER = Path(os.environ.get("CHORASTRA_EXPECTED_FOLDER") or ROOT / "tests" / "expected") / SYSTEM
STILL = ROOT / "tests" / "still"
MODE = os.environ.get("CHORASTRA_EXPECTED", "").strip()
KEPT = MODE != "live"
ANSWERS = MODE in ("live", "record")       # whether the Python version is asked
ZONE = "EST5EDT"                    # a zone with summer time that both Windows and Linux know without its files
NOON = 1_797_440_400                # Wednesday, 16 December 2026, 12:00 there
PORTS = 20_000 + os.getpid() % 10_000     # how far from their usual ports the local models are looked for: the ones of this computer do not take part
USUAL = """PATH PATHEXT SYSTEMROOT SYSTEMDRIVE WINDIR COMSPEC TEMP TMP USERPROFILE HOMEDRIVE HOMEPATH APPDATA LOCALAPPDATA PROGRAMDATA
    PROGRAMFILES USERNAME OS NUMBER_OF_PROCESSORS PROCESSOR_ARCHITECTURE""".split() if os.name == "nt" else ["PATH", "HOME", "LANG", "USER"]
WHOLE = dict(os.environ)            # what a compiler needs of this computer
BASE = Path(r"C:\ProgramData\chorastra-tests" if os.name == "nt" else "/tmp/chorastra-tests")
_lock, _written = threading.Lock(), {}
_held = None                        # the folder of this class of tests


# --- The same moment ---------------------------------------------------------------------------------------------------------------

def set_clock(at: float | None) -> None:
    """The time for the programs that start from now on. For the test itself it does not even advance: what it writes is always the same."""
    os.environ["CHORASTRA_CLOCK_SHIFT"] = repr(at - _still()._real["time"]()) if at else "0.0"
    _still().stopped = at


@functools.cache
def _still():
    started = sys.modules.get("sitecustomize")
    if hasattr(started, "_real"):               # a test program started by another one that moved its clock
        return started
    import importlib.util
    spec = importlib.util.spec_from_file_location("chorastra_still", STILL / "sitecustomize.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def usual_port(port: int) -> int:
    """Where a test has to serve local models so that the programs find them at one of the usual ports."""
    return port + PORTS if KEPT else port


def link(path: Path, target: Path) -> bool:
    """Make a symbolic link. Not every Windows allows it, so the kept answers of Windows never have one."""
    if KEPT and os.name == "nt":
        return False
    try:
        path.symlink_to(target)
    except OSError:
        return False
    return True


def _same_place() -> None:
    """The variables that any computer has, a folder of the user with nothing in it, and only the programs that every test needs:
    what a client receives and which clients are installed are part of the answers."""
    for name in set(os.environ) - set(USUAL):
        if not name.startswith("CHORASTRA_"):
            del os.environ[name]
    needed = [sys.executable, *filter(None, map(shutil.which, ("git", "node")))]
    system = [part for part in os.environ["PATH"].split(os.pathsep) if part.lower().startswith((os.environ.get("SYSTEMROOT") or "/usr/bin").lower()) or part == "/bin"]
    os.environ["PATH"] = os.pathsep.join(dict.fromkeys([*(str(Path(program).parent) for program in needed), *system]))
    _own_folders(BASE)
    os.environ["GIT_CONFIG_NOSYSTEM"] = "1"
    os.environ["PYTHONDONTWRITEBYTECODE"] = "1"
    os.environ["CHORASTRA_HOME"] = str(BASE / "nobody")         # never the data of whoever runs the tests
    os.environ["GIT_TEMPLATE_DIR"] = str(STILL / "git")
    os.environ["CHORASTRA_LOCAL_PORT_SHIFT"] = str(PORTS)
    os.environ["CHORASTRA_SYSTEM_LANGUAGE" if os.name == "nt" else "LANG"] = "en-US" if os.name == "nt" else "C.UTF-8"


def _own_folders(place: Path) -> None:
    """The folder of the user and the one of temporary files. Some titles are cut in the middle of a path, so its length matters too."""
    home, temporary = place / "user", str(place)
    if os.name == "nt":
        os.environ |= {"USERNAME": "someone", "USERPROFILE": str(home), "HOMEDRIVE": home.drive, "HOMEPATH": str(home)[2:], "APPDATA": str(home / "AppData" / "Roaming"),
                       "LOCALAPPDATA": str(home / "AppData" / "Local"), "TEMP": temporary, "TMP": temporary}
    else:
        os.environ |= {"HOME": str(home), "USER": "someone", "TMPDIR": temporary}


def _same_moment() -> None:
    """Move the clock of this process and of every program that it starts."""
    os.environ["TZ"] = ZONE
    if os.name == "nt":
        ctypes.cdll.ucrtbase._tzset()
    else:
        import time
        time.tzset()
    os.environ["CHORASTRA_CLOCK_SHIFT"] = "0.0"
    _still()
    set_clock(NOON)
    start = subprocess.Popen.__init__

    @functools.wraps(start)
    def moved(self, *args, env=None, **more):
        env = dict(os.environ if env is None else env)
        if Path(str(args[0][0])).stem == "cargo":
            env |= {name: value for name, value in WHOLE.items() if not name.startswith("CHORASTRA_")}
        env |= {name: os.environ[name] for name in ("CHORASTRA_CLOCK_SHIFT", "CHORASTRA_LOCAL_PORT_SHIFT", "TZ", "CHORASTRA_SYSTEM_LANGUAGE" if os.name == "nt" else "LANG")}
        for who in ("AUTHOR", "COMMITTER"):         # the name of a commit depends on its date
            env.setdefault(f"GIT_{who}_DATE", f"{NOON} -0500")
        env["PYTHONPATH"] = os.pathsep.join([str(STILL), *filter(None, [env.get("PYTHONPATH")])])
        start(self, *args, env=env, **more)
    subprocess.Popen.__init__ = moved

    run, set_up = unittest.TestCase.run, unittest.TestSuite._handleClassSetUp

    def is_compared(test) -> bool:
        return ".test_rust_" in f".{type(test).__module__}"

    def run_at_the_same_time(self, result=None):
        set_clock(NOON + 60 if is_compared(self) else None)
        if is_compared(self):
            _same_folder(f"{type(self).__module__}.{type(self).__qualname__}")
            _name_folders(self.id())
        return run(self, result)

    def set_up_at_the_same_time(self, test, result):
        if getattr(result, "_previousTestClass", None) is not test.__class__:
            set_clock(NOON if is_compared(test) else None)
            if is_compared(test):
                _same_folder(f"{type(test).__module__}.{type(test).__qualname__}")
        return set_up(self, test, result)
    unittest.TestCase.run, unittest.TestSuite._handleClassSetUp = run_at_the_same_time, set_up_at_the_same_time


class _Names:
    """The names of the temporary folders of a test, in the order in which it asks for them."""
    def __init__(self, name: str):
        self.start, self.count = f"{zlib.crc32(name.encode()) & 0xffff:04x}", itertools.count()

    def __iter__(self):
        return self

    def __next__(self) -> str:
        return f"{self.start}{next(self.count):04d}"


def _name_folders(name: str) -> None:
    tempfile._name_sequence = _Names(name)


def _remove(folder: Path) -> None:
    """Everything in a folder, with what Git leaves protected against writing."""
    def insist(remove, path, _error) -> None:
        with contextlib.suppress(OSError):
            os.chmod(path, 0o700)
            remove(path)
    shutil.rmtree(folder, onexc=insist)


def _leave_folder(held) -> None:
    gc.collect()                    # a database that a test forgot is still open
    _remove(Path(tempfile.tempdir))
    held.close()
    with contextlib.suppress(OSError):           # another process may be waiting for it, or be in another one
        os.unlink(held.name)
        BASE.rmdir()


@atexit.register
def _leave_the_last_folder() -> None:
    if _held:
        _leave_folder(_held[1])


def _same_folder(group: str) -> None:
    """A folder for a class of tests. Another process with the same tests waits for its turn."""
    global _held
    if _held:
        name, held = _held
        _held = None
        if name == group:
            _held = name, held
            return
        _leave_folder(held)
    folder = BASE / f"{zlib.crc32(group.encode()):08x}"
    while True:
        try:                            # another process may be removing the common folder
            folder.mkdir(parents=True, exist_ok=True)
            mine = open(folder.with_suffix(".lock"), "w")
            break
        except OSError:
            _sleep(0.05)
    while True:
        try:
            if os.name == "nt":
                import msvcrt
                msvcrt.locking(mine.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(mine, fcntl.LOCK_EX | fcntl.LOCK_NB)
            break
        except OSError:
            _sleep(0.2)
    folder.mkdir(parents=True, exist_ok=True)
    for left in folder.iterdir():
        _remove(left)
    shutil.copytree(STILL / SYSTEM, folder / "user", dirs_exist_ok=True)
    _held = group, mine
    tempfile.tempdir = str(folder)
    _own_folders(folder)
    _name_folders(group)


# --- What changes every time ---------------------------------------------------------------------------------------------------------

def _spelled(path: str) -> list[str]:
    return [path.replace("\\", "\\\\\\\\"), path.replace("\\", "\\\\"), path, path.replace("\\", "/"), f"/{path[0]}{path[2:]}".replace("\\", "/")] if "\\" in path else [path]


@functools.cache
def _places() -> list[tuple[re.Pattern, str]]:
    found = []
    rust = os.environ.get("CHORASTRA_RUST") or str(ROOT / "rust" / "target" / "release" / ("chorastra.exe" if os.name == "nt" else "chorastra"))
    for path, name in ((rust, "<rust>"), (str(BASE), "<tmp>"), (str(ROOT), "<root>"), (sys.executable, "<python>"), (str(Path(sys.executable).parent), "<pythons>"),
                       (shutil.which("git") or "", "<git>"), (WHOLE.get("USERPROFILE") or WHOLE.get("HOME") or "", "<user>")):
        found += [(re.compile(re.escape(one), re.I if os.name == "nt" else 0), name) for one in _spelled(path) if one]
    return found


PATTERNS = [(re.compile(pattern), to) for pattern, to in (
    (r"(?i)<tmp>[\\/]+[0-9a-f]{8}[\\/]+user\b", "<user>"),
    (r"(<tmp>[\\/]+)[0-9a-f]{8}([\\/]+)tmp[0-9a-f]{4}\d{4}", r"\1\2<dir>"),
    (r"\b17974(?:40|41|42)\d{3}(?:\.\d+)?\b", f"{NOON}"),            # still a number: some tests read the answer
    (r"(pid\": )\d{2,}", r"\g<1>1"),
    (r"\b2026-12-16([T ])1[27]:[01]\d(?::\d\d)?(?:\.\d+)?", r"<day>\1<now>"),
    (r"\bWed, 16 Dec 2026 17:[01]\d:\d\d GMT", "<now>"),
    (r"(127\.0\.0\.1:)(?!11434\b)\d{5}\b", r"\1<port>"),
)]
SYSTEM_ERROR = re.compile(r"(?:WinError |os error )(\d+)")
# The keys of the tests are made up, but nothing that looks like one may be in a public file.
SECRET = re.compile(r"gh[opsu]_\w{20,}|sk-[\w-]{20,}|AIza[\w-]{30,}|xox[abprs]-[\w-]{10,}|AKIA[A-Z0-9]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----")
IDS = re.compile(r"\b([ATD])-20261216-1[27]\d{4}-[0-9a-f]{6}\b|\b(D)-[0-9a-f]{10}\b")


def steady(value, ids: dict | None = None):
    """The same value, with one name for everything that is never the same twice."""
    ids = {} if ids is None else ids
    if isinstance(value, bytes):
        try:
            return steady(value.decode("utf-8"), ids).encode("utf-8")
        except UnicodeDecodeError:
            return value
    if isinstance(value, str):
        for pattern, name in _places():
            value = pattern.sub(lambda _, name=name: name, value)
        for pattern, name in PATTERNS:
            value = pattern.sub(name, value)
        if os.name == "nt":                     # Windows explains its errors in the language of the computer
            for number in set(SYSTEM_ERROR.findall(value)):
                value = value.replace(ctypes.FormatError(int(number)).strip().rstrip("."), f"<error {number}>")
        return IDS.sub(lambda m: ids.setdefault(m[0], f"<{m[1] or m[2]}{len(ids)}>"), value)
    if value == os.getpid() and not isinstance(value, bool):
        return 1
    if isinstance(value, float) and NOON - 60 < value < NOON + 1800:
        return float(NOON)
    if isinstance(value, dict):
        return {steady(name, ids): steady(item, ids) for name, item in value.items()}
    if isinstance(value, (list, tuple, set, frozenset, Counter)):
        return type(value)(steady(item, ids) for item in value)
    if isinstance(value, Path):
        return steady(str(value), ids)
    if isinstance(value, subprocess.CompletedProcess):
        return subprocess.CompletedProcess(steady(value.args, ids), value.returncode, steady(value.stdout, ids), steady(value.stderr, ids))
    return value


# --- What is kept ------------------------------------------------------------------------------------------------------------------

LONG, MANY = 1_200, 2_000            # characters of a text, and of all the rows of a table


def _short(text: str) -> str:
    """The beginning, the end and a summary of what is too long to be kept."""
    return text if len(text) <= LONG else f"{text[:300]}<{len(text)} characters, {_print(text)}>{text[-300:]}"


def _few(rows: list) -> list:
    """The first row and a summary of a table that is too long to be kept."""
    if len(rows) < 4 or not all(isinstance(row, (list, tuple)) and len(row) == len(rows[0]) > 4 for row in rows):
        return [_pack(row) for row in rows]
    text = _dumped([_pack(row, is_whole=True) for row in rows])
    return [_pack(row) for row in rows] if len(text) <= MANY else [_pack(rows[0]), f"<{len(rows)} rows, {_print(text)}>"]


def _print(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8", "surrogatepass")).hexdigest()[:12]


def _pack(value, is_whole: bool = False):
    """The value as it is written, with a summary in the place of what is too long, unless it has to be whole."""
    pack = functools.partial(_pack, is_whole=is_whole)
    if isinstance(value, bytes):
        try:
            return {"$b": pack(value.decode("utf-8"))}
        except UnicodeDecodeError:
            return {"$x": pack(base64.b64encode(value).decode())}
    if isinstance(value, dict):
        if all(isinstance(name, str) and not name.startswith("$") for name in value):
            return {name: pack(item) for name, item in sorted(value.items())}       # their order says nothing
        return {"$p": [[pack(name), pack(item)] for name, item in value.items()]}
    if isinstance(value, tuple):
        return {"$t": [pack(item) for item in value]}
    if isinstance(value, (set, frozenset)):
        return {"$s": sorted((pack(item) for item in value), key=lambda item: json.dumps(item, sort_keys=True))}
    if isinstance(value, list):
        return [pack(item) for item in value] if is_whole else _few(value)
    if isinstance(value, subprocess.CompletedProcess):
        return {"$e": [value.returncode, pack(value.stdout), pack(value.stderr)]}
    if isinstance(value, str):
        return value if is_whole else _short(SECRET.sub(lambda found: f"<secret {_print(found[0])}>", value))
    if value is None or isinstance(value, (int, float)):
        return value
    raise TypeError(f"{type(value).__name__} cannot be kept")


def _unpack(value):
    if isinstance(value, list):
        return [_unpack(item) for item in value]
    if not isinstance(value, dict):
        return value
    if len(value) == 1:
        (kind, inside), = value.items()
        match kind:
            case "$b":
                return inside.encode("utf-8")
            case "$x":
                return base64.b64decode(inside)
            case "$p":
                return {_unpack(name): _unpack(item) for name, item in inside}
            case "$t":
                return tuple(_unpack(item) for item in inside)
            case "$s":
                return {_unpack(item) for item in inside}
            case "$e":
                return subprocess.CompletedProcess([], inside[0], _unpack(inside[1]), _unpack(inside[2]))
    return {name: _unpack(item) for name, item in value.items()}


def _filled(kept, value):
    """What was kept. Where the Rust program says the same, its answer, which has the whole of what is only a summary there."""
    if _pack(value) == kept:
        return copy.deepcopy(value)         # tests change what they compare
    if isinstance(value, dict) and isinstance(kept, dict) and value.keys() == kept.keys():
        return {name: _filled(item, value[name]) for name, item in kept.items()}
    if isinstance(value, tuple) and isinstance(kept, dict) and len(kept.get("$t", ())) == len(value):
        return tuple(map(_filled, kept["$t"], value))
    if isinstance(value, list) and isinstance(kept, list) and len(kept) == len(value):
        return list(map(_filled, kept, value))
    return _unpack(kept)


def _dumped(value) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def _share(entries: dict) -> dict:
    """Write once what is repeated: most cases of a test leave behind the same tasks, files and settings."""
    times, names = Counter(), {}

    def count(value) -> None:
        if isinstance(value, (dict, list, str)):
            text = _dumped(value)
            if len(text) < 40:
                return
            times[text] += 1
            if times[text] == 1 and not isinstance(value, str):
                for item in value.values() if isinstance(value, dict) else value:
                    count(item)

    def shorten(value, is_top=False):
        if not isinstance(value, (dict, list, str)):
            return value
        text = _dumped(value)
        if times[text] > 1 and not is_top:
            if text not in names:
                names[text] = len(names)
                shared.append(None)
                shared[names[text]] = shorten(value, True)
            return {"$": names[text]}
        if isinstance(value, dict):
            return {name: shorten(item) for name, item in value.items()}
        return [shorten(item) for item in value] if isinstance(value, list) else value
    shared: list = []
    count(entries)
    return {"answers": {name: shorten(entry) for name, entry in entries.items()}, "shared": shared}


def _lines(found: dict) -> str:
    """One answer, or one shared part, on each line."""
    answers = ",\n".join(f"{_dumped(name)}:{_dumped(entry)}" for name, entry in found["answers"].items())
    return f'{{"answers":{{\n{answers}\n}},"shared":[\n{",\n".join(map(_dumped, found["shared"]))}\n]}}\n'


def _join(found: dict) -> dict:
    @functools.cache
    def whole(at: int):
        return join(found["shared"][at])

    def join(value):
        if isinstance(value, dict):
            return whole(value["$"]) if value.keys() == {"$"} else {name: join(item) for name, item in value.items()}
        return [join(item) for item in value] if isinstance(value, list) else value
    return {name: join(entry) for name, entry in found["answers"].items()}


def _file(test: unittest.TestCase) -> Path:
    _, module, group, name = f".{test.id()}".rsplit(".", 3)
    return FOLDER / module / f"{group}.{name}.json"


@functools.lru_cache(maxsize=8)
def _read(path: Path) -> dict:
    return _join(json.loads(path.read_text(encoding="utf-8"))) if path.is_file() else {}


def _named(test: unittest.TestCase, key) -> str:
    """The name of a question. One without a name gets its number in the test, which only makes sense out of its threads."""
    if key is None:
        if threading.current_thread() is not threading.main_thread():
            raise AssertionError("a question asked from a thread needs a name")
        test._unnamed = test.__dict__.get("_unnamed", 0) + 1
        return f"#{test._unnamed}"
    return steady(str(key))


def numbered(test: unittest.TestCase, cases) -> list:
    """The cases with a number that no other case of the same test has."""
    first = test.__dict__.get("_numbered", 0)
    test._numbered = first + len(cases)
    return list(enumerate(cases, first))


def _keep(path: Path, key: str, entry: dict) -> None:
    with _lock:
        if _written.setdefault((path, key), entry["python"]) != entry["python"]:
            raise AssertionError(f"Two questions of {path.stem} are called {key!r}")
        _read.cache_clear()
        found = _read(path) | {key: entry}
        path.parent.mkdir(parents=True, exist_ok=True)
        text = _lines(_share(dict(sorted(found.items()))))
        for left in range(100, -1, -1):
            try:
                path.with_suffix(".new").write_text(text, encoding="utf-8", newline="\n")
                path.with_suffix(".new").replace(path)
                break
            except OSError:                 # an editor or Git may be looking at it
                if not left:
                    raise
                _sleep(0.05)
        _read.cache_clear()


class Sides(list):
    """The answers of Python and Rust to the same question: what a test puts here for each program that it is told to run.

        sides = Sides(self, "name of the question")
        for program in sides.of(PYTHON, [str(RUST)]):
            sides.append(what the program did)
        python, rust = sides
    """
    def __init__(self, test: unittest.TestCase, key=None):
        self.test, self.key = test, _named(test, key)

    def of(self, python, rust):
        if MODE in ("live", "record"):
            yield python
            assert len(self) == 1, "each program gives one answer"
        if MODE == "live":
            yield rust
            return
        path = _file(self.test)
        if MODE == "record":
            self[0] = steady(self[0])
            yield rust
            self[1] = steady(self[1])
            entry = {"python": _pack(self[0])}
            if _pack(self[1]) != entry["python"]:       # a difference that the test accepts is kept too, and has to stay the same
                entry["rust"] = _pack(self[1])
            _keep(path, self.key, entry)
            return
        kept = _read(path).get(self.key)
        if kept is None:
            raise AssertionError(f"There is no kept answer {self.key!r} in {path}. Record it with CHORASTRA_EXPECTED=record")
        self.append(None)
        yield rust
        self[1] = steady(self[1])
        self[0] = _filled(kept["python"], self[1])
        if "rust" in kept:
            self.test.assertEqual(_pack(self[1]), kept["rust"], "not what this program answered when it was recorded")


def both(test: unittest.TestCase, key, ask) -> Sides:
    """`ask(is_rust)` for each program."""
    sides = Sides(test, key)
    for is_rust in sides.of(False, True):
        sides.append(ask(is_rust))
    return sides


def python_says(test: unittest.TestCase, key, ask):
    """What `ask()` obtains from the Python version, without anything of the Rust program."""
    key = _named(test, key)
    if MODE == "live":
        return ask()
    if MODE == "record":
        said = steady(ask())
        _keep(_file(test), key, {"python": _pack(said, is_whole=True)})
        return said
    kept = _read(_file(test)).get(key)
    if kept is None:
        raise AssertionError(f"There is no kept answer {key!r} in {_file(test)}. Record it with CHORASTRA_EXPECTED=record")
    return _unpack(kept["python"])


def asked_the_same(test: unittest.TestCase, asked: list) -> list:
    """What a server of the test was asked, once for each question. When both programs ask, each question arrives twice."""
    asked = sorted(json.dumps(each) for each in asked)
    if ANSWERS:
        test.assertEqual(asked[::2], asked[1::2])
        asked = asked[::2]
    test.assertEqual(steady(asked), python_says(test, "asked", lambda: steady(asked)))
    return asked


def same_many(test: unittest.TestCase, key, rust: list, ask, about: list) -> None:
    """Compare a long list of answers with the ones of `ask()`. Only a summary of each is kept: whole, they would take many megabytes.

    `about` says what each one answers to. To see what Python says to one that fails, run the test with CHORASTRA_EXPECTED=live."""
    if MODE == "live":
        python = ask()
    else:
        rust = steady(rust)
        python = python_says(test, key, lambda: [_summary(answer) for answer in steady(ask())])
    test.assertEqual(len(rust), len(python))
    for case, one, other in zip(about, rust, python, strict=True):
        if (one if MODE == "live" else _summary(one)) != other:
            with test.subTest(case=str(case)[:300]):
                test.assertEqual(one, other)


def _summary(value) -> str:
    return _print(_dumped(_pack(value, is_whole=True)))


only_with_python = unittest.skipUnless(ANSWERS, "It tests the Python version itself")


def only_live(reason: str):
    """For a test that asks Python something new each time, so that there is no answer to keep."""
    return unittest.skipIf(KEPT, f"Only with CHORASTRA_EXPECTED=live: {reason}")


if MODE not in ("", "live", "record"):
    raise SystemExit(f"CHORASTRA_EXPECTED is {MODE!r}: it can be empty, record or live")
if KEPT:
    _same_place()
    _same_moment()
