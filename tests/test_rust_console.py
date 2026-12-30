"""The interactive console.

Redirected scripts (60+ cases across EN/ES and widths 60/80/120), every command listed by /help, keyboard workflows (including
pickers, mode prep, note review, and plan/change confirmation gates), mid-stream cancellation of slow simulated responses
(verifying zero orphan processes), help without a terminal, and a real terminal on Linux.
"""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import re
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import closing
from pathlib import Path

from tests.example_data import Store
from tests.test_rust_ask import press_ctrl_c, wait_for_attempt
from tests.test_rust_commands import ROOT, RUST
from tests.test_rust_tui import DEBUG_RUST, render_screen, rust_tui, strip_ansi

TASK_ID_RE = re.compile(r"\bT-\d{8}-\d{6}-[0-9a-f]{6}\b")
ATT_ID_RE = re.compile(r"\bA-\d{8}-\d{6}-[0-9a-f]{6}\b")
CHAT_TS_RE = re.compile(r"\bchat-\d{8}-\d{6}\b")
DUR_RE = re.compile(r"\b\d+\.\d s\b")
TIMING_RE = re.compile(r"\b\d+ s\b")


def normalize_output(text: str, home: Path) -> str:
    text = text.replace("\r\n", "\n")
    text = text.replace(str(home), "<HOME>")
    text = TASK_ID_RE.sub("T-ID", text)
    text = ATT_ID_RE.sub("A-ID", text)
    text = CHAT_TS_RE.sub("chat-TS", text)
    text = DUR_RE.sub("0.0 s", text)
    return text


def db_snapshot(home: Path) -> dict:
    db = home / "chorastra.db"
    if not db.is_file():
        return {}
    with closing(sqlite3.connect(db)) as conn:
        tasks = [
            (kind, status, TASK_ID_RE.sub("T-ID", objective or ""), json.loads(meta or "{}").get("project"), json.loads(meta or "{}").get("session"))
            for kind, status, objective, meta in conn.execute(
                "SELECT kind, status, objective, meta FROM tasks ORDER BY rowid"
            ).fetchall()
        ]
        attempts = [
            (provider, status, simulated, output)
            for provider, status, simulated, output in conn.execute(
                "SELECT provider, status, simulated, output FROM attempts ORDER BY rowid"
            ).fetchall()
        ]
        notes = conn.execute("SELECT project, kind, text, state FROM notes ORDER BY id").fetchall()
    return {"tasks": tasks, "attempts": attempts, "notes": notes}


def remembered_snapshot(home: Path) -> dict | None:
    path = home / "console.json"
    if not path.is_file():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    if os.name == "nt":
        import ctypes
        k32 = ctypes.windll.kernel32
        handle = k32.OpenProcess(0x1000, False, pid)
        if not handle:
            return False
        try:
            code = ctypes.c_uint32()
            return bool(k32.GetExitCodeProcess(handle, ctypes.byref(code)) and code.value == 259)
        finally:
            k32.CloseHandle(handle)
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def init_home(home: Path, language: str = "en", extra_cfg: dict | None = None) -> None:
    home.mkdir(parents=True, exist_ok=True)
    cfg = {
        "language": language,
        "allow_commercial": False,
        "auto_commercial": False,
        "local_models": [
            {"name": "big", "url": "http://127.0.0.1:9", "model": "qwen3.5:9b", "style": "ollama", "vision": False},
            {"name": "small", "url": "http://127.0.0.1:9", "model": "qwen3.5:4b", "style": "ollama", "vision": False},
        ],
    }
    if extra_cfg:
        cfg.update(extra_cfg)
    (home / "config.json").write_text(json.dumps(cfg, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    Store(home / "chorastra.db")


@unittest.skipUnless(RUST.is_file(), "Release Rust binary is not built")
class TestRedirected(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(tmp.cleanup)
        cls.tmp = Path(tmp.name).resolve()
        cls.work_dir = cls.tmp / "sample repo"
        cls.work_dir.mkdir()
        (cls.work_dir / "hello.txt").write_text("hi\n", encoding="utf-8")

    def _run_pair(
        self,
        cli_args: list[str],
        stdin_text: str,
        *,
        lang: str = "en",
        width: int = 80,
        seed_remembered: dict | None = None,
        extra_cfg: dict | None = None,
    ) -> tuple[dict, dict]:
        results = support_expected.Sides(self)
        for _ in results.of():
            with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
                home = Path(td).resolve()
                init_home(home, language=lang, extra_cfg=extra_cfg)
                if seed_remembered is not None:
                    (home / "console.json").write_text(json.dumps(seed_remembered, ensure_ascii=False, indent=2), encoding="utf-8")
                env = {
                    **os.environ,
                    "CHORASTRA_HOME": str(home),
                    "COLUMNS": str(width),
                    "NO_COLOR": "1",
                    "PYTHONUTF8": "1",
                    "PYTHONPATH": str(ROOT),
                }
                env.pop("FORCE_COLOR", None)
                env["CHORASTRA_PYTHON"] = "no-such-python"
                cmd = [str(RUST), *cli_args]
                done = subprocess.run(
                    cmd,
                    input=stdin_text.encode("utf-8"),
                    capture_output=True,
                    env=env,
                    cwd=str(ROOT),
                    timeout=60,
                )
                results.append({
                    "rc": done.returncode,
                    "out": normalize_output(done.stdout.decode("utf-8", "replace"), home),
                    "err": normalize_output(done.stderr.decode("utf-8", "replace"), home),
                    "db": db_snapshot(home),
                    "remembered": remembered_snapshot(home),
                })
        return results[0], results[1]

    def test_66_redirected_console_scripts_in_en_es_and_three_widths(self):
        # 11 distinct command/prompt scripts × 2 languages × 3 widths (60, 80, 120) = 66 full comparisons!
        folder = str(self.work_dir)
        scripts: list[tuple[str, list[str], str, bool]] = [
            ("help_and_exit", ["console"], "/help\n/exit\n"),
            ("alias_consola_and_clear", ["consola"], "/clear\n/q\n"),
            ("mode_and_aliases", ["console"], "/mode\n/mode council\n/mode consilio\n/mode auditoría\n/mode agente\n/mode nope\n/exit\n"),
            ("providers_and_typos", ["console"], "/p fake\n/p big, small\n/p auto 2\n/p bgi\n/model sonnet\n/model default\n/auditor small\n/auditor off\n"),
            ("project_session_new", ["console"], "/project demo\n/session s1\n/new my-chat\n/new\n/project bad/name\n/session bad/name\n"),
            ("folder_and_data", ["console"], f'/folder "{folder}"\n/folder\n/folder {Path.home().anchor}no/such/dir\n/folder off\n/data work\n/data invalid\n'),
            ("unknown_and_quotes", ["console"], '/chek\n/zzzz\n/p "unclosed quote\n/?\n/quit\n'),
            ("inspect_commands", ["console"], "/list\n/list 5\n/usage\n/usage 7\n/quota\n/brief\n/memory\n/show\n/changes\n/run\n/apply\n"),
            ("language_switch", ["console"], "/lang es\n/mode\n/lang en\n/lang fr\n/exit\n"),
            ("ask_fake_and_backslash", ["console", "-p", "fake"], "hello \\\nworld ñ 😀\n/show\n/list 3\n"),
            ("council_audit_plan_estimate", ["console", "-p", "fake"], "/estimate check cost\n/audit missing auditor\n/p fake fake:ok\n/council two answers\n/new audit-s\n/p fake\n/auditor fake:ok\n/audit check this\n/p fake:plan\n/plan build it\n"),
        ]
        count = 0
        for lang in ("en", "es"):
            for width in (60, 80, 120):
                for name, cli_args, stdin_text in scripts:
                    count += 1
                    known_res, got_res = self._run_pair(cli_args, stdin_text, lang=lang, width=width)
                    tag = f"{name} lang={lang} width={width}"
                    self.assertEqual(got_res["rc"], known_res["rc"], f"{tag} rc mismatch\nrust err={got_res['err']}\npy err={known_res['err']}")
                    self.assertEqual(got_res["out"], known_res["out"], f"{tag} stdout mismatch")
                    self.assertEqual(got_res["err"], known_res["err"], f"{tag} stderr mismatch")
                    self.assertEqual(got_res["db"], known_res["db"], f"{tag} DB mismatch")
                    self.assertEqual(got_res["remembered"], known_res["remembered"], f"{tag} console.json mismatch")
        self.assertGreaterEqual(count, 60)

    def test_console_flags_remembered_roundtrip_and_bare_non_tty_help(self):
        # Command-line flags, and what console.json remembers.
        folder = str(self.work_dir)
        known_res, got_res = self._run_pair(
            ["console", "--project", "alpha", "--session", "chat1", "--mode", "council", "-p", "fake", "--folder", folder],
            "/mode\n/folder\n/p\n/exit\n",
            lang="en",
            width=80,
            seed_remembered={"project": "old", "mode": "plan", "providers": ["small"], "folder": folder},
        )
        self.assertEqual(got_res["rc"], 0)
        self.assertEqual(got_res["out"], known_res["out"])

        # Remembered values restored when flags omitted.
        known_res2, got_res2 = self._run_pair(
            ["console"],
            "/mode\n/folder\n/p\n/exit\n",
            lang="es",
            width=80,
            seed_remembered={"project": "savedproj", "mode": "audit", "providers": ["big"], "folder": folder},
        )
        self.assertEqual(got_res2["rc"], 0)
        self.assertEqual(got_res2["out"], known_res2["out"])

        # Bare `chorastra` with redirected stdin/stdout prints CLI help, NOT the console.
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
            home = Path(td).resolve()
            init_home(home, language="en")
            env = {**os.environ, "CHORASTRA_HOME": str(home), "NO_COLOR": "1", "PYTHONUTF8": "1", "PYTHONPATH": str(ROOT)}
            known_help, got_help = support_expected.both(self, None, lambda: subprocess.run(
                [str(RUST)], input=b"", capture_output=True, env=env, cwd=str(ROOT), timeout=30))
            self.assertEqual(got_help.returncode, 0)
            self.assertEqual(got_help.stdout.decode("utf-8", "replace").replace("\r\n", "\n"),
                             known_help.stdout.decode("utf-8", "replace").replace("\r\n", "\n"))
            self.assertNotIn(b"Closing Chorastra console", got_help.stdout)

    def test_every_command_listed_in_help_exists_and_responds(self):
        for lang in ("en", "es"):
            known_help, got_help = self._run_pair(["console"], "/help\n/exit\n", lang=lang, width=100)
            self.assertEqual(got_help["out"], known_help["out"])
            listed = sorted(set(re.findall(r"^\s+(/[a-z]+)\b", got_help["out"], re.MULTILINE)))
            self.assertGreaterEqual(len(listed), 25, listed)
            # Run every non-exit command (skip /check, /models, /setup which probe system clients, and /undo whose
            # no-checkpoint refusal is tested separately below).
            probe_cmds = [c for c in listed if c not in ("/exit", "/check", "/models", "/setup", "/clear", "/undo")]
            script = "\n".join(probe_cmds) + "\n/exit\n"
            known_all, got_all = self._run_pair(["console"], script, lang=lang, width=100)
            self.assertEqual(got_all["rc"], 0)
            self.assertEqual(got_all["out"], known_all["out"])
            self.assertNotIn("Unknown command", got_all["out"])
            self.assertNotIn("Comando desconocido", got_all["out"])

    def test_refusals_keep_console_open(self):
        # What cannot be done (/undo with no checkpoint, same-provider /audit) is explained and the console stays open.
        for lang in ("en", "es"):
            results = support_expected.Sides(self)
            for _ in results.of():
                with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
                    home = Path(td).resolve()
                    init_home(home, language=lang)
                    env = {
                        **os.environ,
                        "CHORASTRA_HOME": str(home),
                        "COLUMNS": "80",
                        "NO_COLOR": "1",
                        "PYTHONUTF8": "1",
                        "PYTHONPATH": str(ROOT),
                        "CHORASTRA_PYTHON": sys.executable,
                    }
                    env.pop("FORCE_COLOR", None)
                    cmd = [str(RUST), "console", "-p", "fake"]
                    done = subprocess.run(
                        cmd,
                        input="/undo\n/auditor fake\n/audit same provider\n/mode plan\n/exit\n".encode("utf-8"),
                        capture_output=True,
                        env=env,
                        cwd=str(ROOT),
                        timeout=60,
                    )
                    results.append((
                        done.returncode,
                        normalize_output(done.stdout.decode("utf-8", "replace"), home),
                        normalize_output(done.stderr.decode("utf-8", "replace"), home),
                    ))
            self.assertEqual(results[1], results[0], f"refusal/fallback mismatch for lang={lang}")


@unittest.skipUnless(DEBUG_RUST.is_file(), "Debug Rust binary is not built")
class TestInteractiveLoopAndCancel(unittest.TestCase):
    def test_interactive_loop_pickers_modes_notes_and_remembered_file(self):
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
            home = Path(td).resolve()
            init_home(home, language="en")
            # Seed two proposed notes to test interactive /memory review (accept #1, reject #2).
            store = Store(home / "chorastra.db")
            with store.tx() as c:
                c.execute("INSERT INTO notes(project, kind, text, state, created_at) VALUES('general','next','Keep note A','proposed',1.0)")
                c.execute("INSERT INTO notes(project, kind, text, state, created_at) VALUES('general','next','Drop note B','proposed',2.0)")

            keys = [
                # Shift+Tab cycles chat -> council
                "<backtab>",
                # /mode picker: move down (council -> audit) and press Enter
                *"/mode", "<enter>", "<down>", "<enter>",
                # /data picker: personal -> work
                *"/data", "<enter>", "<down>", "<enter>",
                # /p picker starts at current="big" (index 1 of [auto, big, small]): one Down moves to "small"
                *"/p", "<enter>", "<down>", "<enter>",
                # /memory reviews both proposed notes: accept first (Enter), reject second (Down + Enter)
                *"/memory", "<enter>", "<enter>", "<down>", "<enter>",
                # Ctrl+C on non-empty clears text; Ctrl+C on empty exits cleanly
                *"never sent", "<ctrl-c>", "<ctrl-c>",
            ]
            res = rust_tui({
                "op": "console_run",
                "home": str(home),
                "theme": {"color_mode": "24", "unicode_ok": True, "width": 80},
                "lines": 24,
                "providers": ["big"],
                "keys": keys,
            })
            self.assertEqual(res["exit_code"], 0)
            self.assertEqual(res["state"]["mode"], "audit")
            self.assertEqual(res["state"]["data"], "work")
            self.assertEqual(res["state"]["providers"], ["small"])
            # Remembered console.json keeps its format.
            saved = remembered_snapshot(home)
            self.assertEqual(saved, {"project": "general", "mode": "audit", "providers": ["small"], "folder": None})
            # Note states updated only per explicit choice.
            with closing(sqlite3.connect(home / "chorastra.db")) as conn:
                states = [r[0] for r in conn.execute("SELECT state FROM notes ORDER BY id").fetchall()]
            self.assertEqual(states, ["active", "rejected"])

    def test_interactive_plan_confirmation_does_not_run_without_explicit_yes(self):
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
            home = Path(td).resolve()
            init_home(home, language="en")
            store = Store(home / "chorastra.db")
            tid, _ = store.create_task(
                "plan", "ship it",
                [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": 5}],
                meta={
                    "project": "general",
                    "session": "main",
                    "data": "personal",
                    "plan": {"pasos": [{"n": 1, "ejecutor": "fake", "tarea": "say ok", "valido": True, "motivo": None}]},
                },
            )
            # /run opens offer_plan picker -> Down chooses "Not now" -> Enter -> Ctrl+D exits.
            res = rust_tui({
                "op": "console_run",
                "home": str(home),
                "theme": {"color_mode": "24", "unicode_ok": True, "width": 80},
                "lines": 24,
                "providers": ["fake"],
                "keys": [*f"/run {tid}", "<enter>", "<down>", "<enter>", "<ctrl-d>"],
            })
            self.assertEqual(res["exit_code"], 0)
            screen = render_screen(res["stream"])
            self.assertIn("Plan saved", screen)
            # Confirm no step task was created (still only the original plan task!).
            with closing(sqlite3.connect(home / "chorastra.db")) as conn:
                count = conn.execute("SELECT count(*) FROM tasks").fetchone()[0]
            self.assertEqual(count, 1)

            # /apply gated preview (exit code 3): choosing "Not now" aborts without --yes; choosing "Apply" sends --yes.
            res_abort = rust_tui({
                "op": "console_run",
                "home": str(home),
                "theme": {"color_mode": "24", "unicode_ok": True, "width": 80},
                "lines": 24,
                "cli_code": 3,
                "keys": [*"/apply T-1", "<enter>", "<down>", "<enter>", "<ctrl-d>"],
            })
            self.assertEqual(res_abort["cli_calls"], [["apply", "T-1"]])
            self.assertIn("Aborted", render_screen(res_abort["stream"]))

            res_yes = rust_tui({
                "op": "console_run",
                "home": str(home),
                "theme": {"color_mode": "24", "unicode_ok": True, "width": 80},
                "lines": 24,
                "cli_code": 3,
                "keys": [*"/apply T-1", "<enter>", "<enter>", "<ctrl-d>"],
            })
            self.assertEqual(res_yes["cli_calls"], [["apply", "T-1"], ["apply", "T-1", "--yes"]])

    def test_cancel_mid_stream_kills_slow_child_marks_cancelled_and_keeps_console_open(self):
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
            home = Path(td).resolve()
            init_home(home, language="en")
            env = {
                **os.environ,
                "CHORASTRA_HOME": str(home),
                "CHORASTRA_PYTHON": sys.executable,
                "PYTHONPATH": str(ROOT),
            }
            payload = {
                "op": "console_run",
                "home": str(home),
                "theme": {"color_mode": "24", "unicode_ok": True, "width": 80},
                "lines": 24,
                "providers": ["fake:slow"],
                "keys": [
                    *"please wait", "<enter>",
                    {"cancel_after_ms": 450},
                    # Console must stay open after cancelling and accept another command!
                    *"/mode plan", "<enter>",
                    "<ctrl-d>",
                ],
            }
            t0 = time.monotonic()
            done = subprocess.run(
                [str(DEBUG_RUST), "--tui-test"],
                input=json.dumps(payload, ensure_ascii=False).encode("utf-8"),
                capture_output=True,
                env=env,
                cwd=str(ROOT),
                timeout=20,
            )
            elapsed = time.monotonic() - t0
            self.assertEqual(done.returncode, 0, done.stderr.decode("utf-8", "replace"))
            self.assertLess(elapsed, 15.0, "slow 60s child was not cancelled promptly")
            res = json.loads(done.stdout.decode("utf-8"))
            self.assertEqual(res["exit_code"], 0)
            self.assertEqual(res["state"]["mode"], "plan", "console did not stay open after cancellation")
            screen = render_screen(res["stream"])
            self.assertIn("Cancelled.", screen)

            # Verify DB recorded task + attempt as cancelled and the child PID is no longer alive!
            with closing(sqlite3.connect(home / "chorastra.db")) as conn:
                t_row = conn.execute("SELECT id, status FROM tasks ORDER BY rowid DESC LIMIT 1").fetchone()
                a_row = conn.execute("SELECT status, pid FROM attempts WHERE task_id=?", (t_row[0],)).fetchone()
            self.assertEqual(t_row[1], "cancelled")
            self.assertEqual(a_row[0], "cancelled")
            if a_row[1]:
                time.sleep(0.15)
                self.assertFalse(pid_alive(int(a_row[1])), f"orphan process {a_row[1]} still alive after cancel")


@unittest.skipUnless(RUST.is_file(), "Release Rust binary is not built")
class TestCtrlC(unittest.TestCase):
    """Ctrl+C stops what is running and the console stays; when nothing runs, it leaves."""

    def start(self, home: Path, provider: str, **extra) -> subprocess.Popen:
        env = {**os.environ, "CHORASTRA_HOME": str(home), "PYTHONPATH": str(ROOT), "CHORASTRA_PYTHON": sys.executable,
               "NO_COLOR": "1", **extra}
        own = {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {"start_new_session": True}
        process = subprocess.Popen([str(RUST), "console", "-p", provider], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT, env=env, cwd=str(ROOT), **own)
        self.addCleanup(process.communicate)
        self.addCleanup(process.kill)
        return process

    @staticmethod
    def press(process: subprocess.Popen) -> None:
        """Like a terminal, which interrupts the console and what it runs."""
        if os.name == "nt":
            press_ctrl_c(process)
        else:
            os.killpg(process.pid, signal.SIGINT)

    @staticmethod
    def write(process: subprocess.Popen, text: str) -> None:
        process.stdin.write(text.encode("utf-8"))
        process.stdin.flush()

    def test_it_leaves_when_nothing_runs_even_after_an_answer(self):
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
            home = Path(td).resolve()
            init_home(home, language="en")
            process = self.start(home, "fake")
            self.write(process, "hello\n")
            while "eco:hello" not in (line := process.stdout.readline().decode("utf-8", "replace")):
                self.assertTrue(line, "the console ended before its answer")
            time.sleep(1)                       # what follows the answer is written, and the console waits for a line
            self.press(process)
            self.assertEqual(process.wait(timeout=10), 0)

    def test_it_stops_only_the_answer_that_is_running(self):
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
            home = Path(td).resolve()
            init_home(home, language="en")
            process = self.start(home, "fake:slow")
            self.write(process, "wait\n")
            wait_for_attempt(home)
            self.press(process)
            self.write(process, "/provider fake\nagain\n/exit\n")
            out, _ = process.communicate(timeout=30)
            self.assertEqual(process.returncode, 0)
            self.assertIn("eco:again", out.decode("utf-8", "replace"))
            with closing(sqlite3.connect(home / "chorastra.db")) as conn:
                self.assertEqual([row[0] for row in conn.execute("SELECT status FROM tasks ORDER BY rowid")], ["cancelled", "completed"])

@unittest.skipIf(os.name == "nt", "needs a POSIX pseudo-terminal")
@unittest.skipUnless(RUST.is_file(), "Release Rust binary is not built")
class TestPosixTerminal(unittest.TestCase):
    def _run_pty_session(self, argv: list[str], home: Path) -> tuple[int, str]:
        import pty
        import select

        env = {
            **os.environ,
            "CHORASTRA_HOME": str(home),
            "TERM": "xterm-256color",
            "PYTHONPATH": str(ROOT),
            "PYTHONUTF8": "1",
            "CHORASTRA_PYTHON": sys.executable,
        }
        env.pop("NO_COLOR", None)
        pid, fd = pty.fork()
        if pid == 0:
            os.execve(argv[0], argv, env)
        seen = ""

        def until(needle: str) -> str:
            nonlocal seen
            chunk = ""
            deadline = time.monotonic() + 30
            while needle not in strip_ansi(chunk):
                self.assertLess(time.monotonic(), deadline, f"no {needle!r} in {chunk!r}")
                if select.select([fd], [], [], 0.2)[0]:
                    part = os.read(fd, 65536).decode("utf-8", "replace")
                    chunk += part
                    seen += part
            return chunk

        until("─╯")
        os.write(fd, "hello ñ\r".encode("utf-8"))
        until("eco:hello ñ")
        until("─╯")
        os.write(fd, b"\x1b[Z")
        until("council")
        os.write(fd, b"\x04")
        deadline = time.monotonic() + 30
        while (done := os.waitpid(pid, os.WNOHANG))[0] == 0:
            self.assertLess(time.monotonic(), deadline)
            if select.select([fd], [], [], 0.1)[0]:
                try:
                    seen += os.read(fd, 65536).decode("utf-8", "replace")
                except OSError:
                    pass
        os.close(fd)
        return os.waitstatus_to_exitcode(done[1]), seen

    def test_real_terminal_session(self):
        for label, argv in (
            ("rust", [str(RUST), "console", "-p", "fake"]),
        ):
            with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as td:
                home = Path(td).resolve()
                init_home(home, language="en")
                rc, seen = self._run_pty_session(argv, home)
                self.assertEqual(rc, 0, f"{label} PTY exit code != 0")
                plain = strip_ansi(seen)
                self.assertIn("Chorastra", plain, label)
                self.assertIn("eco:hello ñ", plain, label)
                self.assertEqual(remembered_snapshot(home), {"project": "general", "mode": "council", "providers": ["fake"], "folder": None})


if __name__ == "__main__":
    unittest.main()
