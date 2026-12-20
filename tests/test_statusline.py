"""Tests for `chorastra statusline claude`: the Claude Code status line and its quota readings."""
from __future__ import annotations

import contextlib
import io
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import __main__ as entry, adapters, cli, messages, provider_setup, router, statusline, term
from chorastra.store import Store

ROOT = Path(__file__).resolve().parent.parent
ESC = "\x1b"


def _payload(*, five=20.0, week=60.0, context=22.4, model="Opus 4.7 (1M context)", resets=None) -> dict:
    resets = resets or time.time() + 3 * 3600
    return {
        "model": {"display_name": model},
        "context_window": {"used_percentage": context},
        "rate_limits": {
            "five_hour": {"used_percentage": five, "resets_at": int(resets)},
            "seven_day": {"used_percentage": week, "resets_at": int(resets) + 86400},
        },
    }


class _Pipe:
    """Stand-in for a piped stdin or stdout: bytes through `.buffer`, never a terminal."""

    def __init__(self, data: bytes = b"", tty: bool = False):
        self.buffer = io.BytesIO(data)
        self._tty = tty
        self.encoding = "cp1252"        # what a Windows pipe reports; the line must still come out as UTF-8

    def isatty(self) -> bool:
        return self._tty

    def text(self) -> str:
        return self.buffer.getvalue().decode("utf-8")


_opened: list[str] = []
_watching = False


def _audit(event, args):
    if _watching and event == "open" and args and isinstance(args[0], (str, bytes, os.PathLike)):
        _opened.append(os.fsdecode(args[0]))


sys.addaudithook(_audit)


class StatuslineBase(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        env = patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home)})
        env.start()
        self.addCleanup(env.stop)
        for name in ("NO_COLOR", "FORCE_COLOR", "COLORTERM", "WT_SESSION", "TERM_PROGRAM", "TERM"):
            os.environ.pop(name, None)      # a known color mode (16 colors) whatever terminal runs the tests

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def run_line(self, document, *, plain: bool = False, no_color: bool = False, home: Path | None = None) -> tuple[int, str]:
        raw = document if isinstance(document, bytes) else (document if isinstance(document, str) else json.dumps(document)).encode()
        out = _Pipe()
        with patch.dict(os.environ, {"NO_COLOR": "1"} if no_color else {}):
            rc = statusline.run(plain=plain, stdin=_Pipe(raw), stdout=out, home=home or self.home)
        return rc, out.text()

    def rows(self) -> list[sqlite3.Row]:
        return Store(self.home / "chorastra.db").query("SELECT * FROM quota_obs ORDER BY id")


class TestParsing(unittest.TestCase):
    def test_full_payload(self):
        info = statusline.parse_payload(json.dumps(_payload(five=34, week=12.5, context=22.4, resets=1893456000)))
        self.assertEqual(info["model"], "Opus 4.7 (1M context)")
        self.assertEqual(info["context_used"], 22.4)
        self.assertEqual(info["windows"]["five_hour"], {"used": 34.0, "resets_at": "2030-01-01T00:00:00Z"})
        self.assertEqual(info["windows"]["seven_day"]["resets_at"], "2030-01-02T00:00:00Z")

    def test_missing_and_null_windows_are_ignored(self):
        cases = [
            {"model": {"display_name": "Sonnet"}},
            {"rate_limits": None},
            {"rate_limits": {}},
            {"rate_limits": {"five_hour": None, "seven_day": None}},
            {"rate_limits": {"five_hour": {"used_percentage": None, "resets_at": None}}},
            {"rate_limits": {"five_hour": "text", "seven_day": []}},
            {"rate_limits": {"five_hour": {"used_percentage": "34"}}},
            {"rate_limits": {"five_hour": {"used_percentage": True}}},
            {"rate_limits": []},
        ]
        for case in cases:
            with self.subTest(case=case):
                self.assertEqual(statusline.parse_payload(json.dumps(case))["windows"], {})

    def test_one_window_can_arrive_without_the_other(self):
        info = statusline.parse_payload(json.dumps({"rate_limits": {"five_hour": {"used_percentage": 10}, "seven_day": None}}))
        self.assertEqual(list(info["windows"]), ["five_hour"])
        self.assertIsNone(info["windows"]["five_hour"]["resets_at"])

    def test_non_finite_and_out_of_range_numbers(self):
        info = statusline.parse_payload('{"context_window":{"used_percentage":NaN},'
                                        '"rate_limits":{"five_hour":{"used_percentage":Infinity},'
                                        '"seven_day":{"used_percentage":140,"resets_at":1e400}}}')
        self.assertIsNone(info["context_used"])
        self.assertNotIn("five_hour", info["windows"])
        self.assertEqual(info["windows"]["seven_day"], {"used": 100.0, "resets_at": None})

    def test_invalid_documents_yield_nothing(self):
        for raw in ("", "not json{", "[]", "42", '"text"', "null", b"\xff\xfe\x00", None):
            with self.subTest(raw=raw):
                info = statusline.parse_payload(raw)
                self.assertEqual((info["model"], info["context_used"], info["windows"]), (None, None, {}))

    def test_model_name_is_cleaned_and_limited(self):
        info = statusline.parse_payload(json.dumps({"model": {"display_name": "Opus\x1b[31m\x07 4" + "x" * 80}}))
        self.assertNotIn(ESC, info["model"])
        self.assertNotIn("\x07", info["model"])
        self.assertLessEqual(len(info["model"]), statusline.MODEL_MAX_CHARS)
        self.assertEqual(statusline.parse_payload(json.dumps({"model": {"id": "claude-x"}}))["model"], "claude-x")
        self.assertEqual(statusline.parse_payload(json.dumps({"model": "Haiku"}))["model"], "Haiku")


class TestRendering(StatuslineBase):
    def test_full_line_in_both_languages_without_color(self):
        document = _payload(five=34.0, week=12.0, context=22.4)
        rc, line = self.run_line(document, no_color=True)
        self.assertEqual(rc, 0)
        self.assertEqual(line, "◉ Chorastra · Opus 4.7 (1M context) · 5 h 66% left · week 88% left · context 22.4% used\n")
        provider_setup.configure_language(self.home, "es")
        rc, line = self.run_line(document, no_color=True)
        self.assertEqual(line, "◉ Chorastra · Opus 4.7 (1M context) · 5 h 66% libre · semana 88% libre · contexto 22.4% usado\n")

    def test_no_color_and_plain_emit_no_escape_codes(self):
        document = _payload()
        self.assertNotIn(ESC, self.run_line(document, no_color=True)[1])
        plain = self.run_line(document, plain=True)[1]
        self.assertNotIn(ESC, plain)
        self.assertTrue(plain.isascii(), plain)
        self.assertIn("* Chorastra | ", plain)

    def test_color_is_used_by_default_even_through_a_pipe(self):
        line = self.run_line(_payload())[1]
        self.assertIn(ESC + "[", line)
        self.assertEqual(term.strip_ansi(line), "◉˙ Chorastra · Opus 4.7 (1M context) · 5 h 80% left · week 40% left · context 22.4% used\n")

    def test_low_quota_uses_warning_and_error_tones(self):
        warn = self.run_line(_payload(five=85.0, week=10.0, context=10.0))[1]
        error = self.run_line(_payload(five=99.0, week=10.0, context=10.0))[1]
        self.assertIn(f"{ESC}[93m15%", warn)
        self.assertIn(f"{ESC}[91m1%", error)

    def test_missing_pieces_are_omitted(self):
        _, only_model = self.run_line({"model": {"display_name": "Sonnet"}}, no_color=True)
        self.assertEqual(only_model, "◉ Chorastra · Sonnet\n")
        _, no_context = self.run_line({"rate_limits": {"five_hour": {"used_percentage": 50}}}, no_color=True)
        self.assertEqual(no_context, "◉ Chorastra · 5 h 50% left\n")

    def test_every_visible_word_comes_from_the_catalog(self):
        for code in ("en", "es"):
            catalog = messages.catalog(code)
            for key in ("statusline_left", "statusline_used", "statusline_context", "cli_help_statusline",
                        "cli_help_statusline_client", "cli_win_five_short", "cli_win_week_short"):
                self.assertTrue(catalog[key].strip(), (code, key))


class TestMinimalFallbacks(StatuslineBase):
    def test_invalid_input_prints_the_brand_and_exits_zero(self):
        for raw in (b"", b"not json{", b"[]", b"\xff\xfe", b"{"):
            with self.subTest(raw=raw):
                rc, line = self.run_line(raw, no_color=True)
                self.assertEqual((rc, line), (0, "◉ Chorastra\n"))
        self.assertFalse((self.home / "chorastra.db").exists())

    def test_a_terminal_on_stdin_does_not_block(self):
        out = _Pipe()
        rc = statusline.run(stdin=_Pipe(b"ignored", tty=True), stdout=out, home=self.home)
        self.assertEqual(rc, 0)
        self.assertIn("Chorastra", term.strip_ansi(out.text()))

    def test_internal_errors_never_escape(self):
        for target in ("parse_payload", "render", "save_readings"):
            with self.subTest(target=target), patch.object(statusline, target, side_effect=RuntimeError("boom")):
                rc, line = self.run_line(_payload(), no_color=True)
                self.assertEqual(rc, 0)
                self.assertIn("Chorastra", line)

    def test_a_closed_pipe_or_interrupt_still_exits_zero(self):
        class Broken(_Pipe):
            def __init__(self, exc):
                super().__init__()
                self.buffer = self
                self.exc = exc

            def write(self, data):
                raise self.exc

        for exc in (BrokenPipeError(), OSError("closed"), KeyboardInterrupt()):
            with self.subTest(exc=type(exc).__name__):
                self.assertEqual(statusline.run(stdin=_Pipe(b"{}"), stdout=Broken(exc), home=self.home), 0)

    def test_unwritable_state_folder_does_not_fail(self):
        blocker = Path(self.tmp.name) / "file"
        blocker.write_text("x", encoding="utf-8")
        rc, line = self.run_line(_payload(), no_color=True, home=blocker / "inside")
        self.assertEqual(rc, 0)
        self.assertIn("5 h", line)

    def test_a_locked_database_is_skipped_quickly(self):
        Store(self.home / "chorastra.db")
        blocker = sqlite3.connect(self.home / "chorastra.db", isolation_level=None)
        blocker.execute("BEGIN IMMEDIATE")
        try:
            started = time.perf_counter()
            rc, line = self.run_line(_payload(), no_color=True)
            elapsed = time.perf_counter() - started
        finally:
            blocker.execute("ROLLBACK")
            blocker.close()
        self.assertEqual(rc, 0)
        self.assertIn("5 h", line)
        self.assertLess(elapsed, 2.0)
        self.assertEqual(self.rows(), [])


class TestQuotaReadings(StatuslineBase):
    def test_readings_are_stored_like_rate_limit_events(self):
        resets = time.time() + 3600
        rc, _ = self.run_line(_payload(five=34.0, week=12.5, resets=resets))
        self.assertEqual(rc, 0)
        rows = {r["window"]: r for r in self.rows()}
        five = rows["Claude / " + adapters.CLAUDE_WINDOWS["five_hour"]]
        week = rows["Claude / " + adapters.CLAUDE_WINDOWS["seven_day"]]
        for row, remaining in ((five, 66.0), (week, 87.5)):
            self.assertEqual((row["provider"], row["source"], row["unit"], row["state"]), ("claude", "statusline", "%", "available"))
            self.assertEqual(row["remaining"], remaining)
        self.assertEqual(five["resets_at"], time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(int(resets))))

    def test_window_names_and_values_match_the_stream_json_reader(self):
        self.assertEqual(statusline.WINDOWS, {key: "Claude / " + adapters.CLAUDE_WINDOWS[key] for key in statusline.WINDOWS})
        epoch = int(time.time()) + 7200
        event = {"type": "rate_limit_event", "rate_limit_info": {"rateLimitType": "five_hour", "utilization": 0.34, "resetsAt": epoch}}
        expected = adapters.claude_rate_windows([event])[0]
        self.run_line(_payload(five=34.0, week=50.0, resets=epoch))
        stored = next(r for r in self.rows() if r["window"] == expected["window"])
        self.assertEqual((stored["remaining"], stored["resets_at"]), (expected["remaining"], expected["resets_at"]))

    def test_the_router_and_models_see_the_readings(self):
        self.run_line(_payload(five=34.0, week=12.5))
        store = Store(self.home / "chorastra.db")
        seen = {w["window"]: w["remaining"] for w in router.quota_windows(store, "claude", None, time.time())}
        self.assertEqual(sorted(seen.values()), [66.0, 87.5])
        self.assertEqual(router.reserve_state(store, {}, "claude")[0], 66.0)
        self.assertFalse(router.claude_quota_needs_confirmation(store))

    def test_absent_or_null_windows_store_nothing(self):
        for document in ({"model": {"display_name": "Sonnet"}}, {"rate_limits": None},
                         {"rate_limits": {"five_hour": None, "seven_day": {"used_percentage": None, "resets_at": None}}}):
            with self.subTest(document=document):
                self.assertEqual(self.run_line(document)[0], 0)
        self.assertFalse((self.home / "chorastra.db").exists())

    def test_one_window_is_stored_and_a_missing_reset_is_allowed(self):
        self.run_line({"rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": None}, "seven_day": None}})
        rows = self.rows()
        self.assertEqual(len(rows), 1)
        self.assertEqual((rows[0]["remaining"], rows[0]["resets_at"], rows[0]["state"]), (0.0, None, "limited"))

    def test_unchanged_readings_are_not_duplicated_but_refresh_with_time(self):
        windows = statusline.parse_payload(json.dumps(_payload(five=30.0, week=40.0)))["windows"]
        base = time.time()
        self.assertEqual(statusline.save_readings(self.home, windows, now=base), 2)
        self.assertEqual(statusline.save_readings(self.home, windows, now=base + 30), 0)
        self.assertEqual(len(self.rows()), 2)
        self.assertEqual(statusline.save_readings(self.home, windows, now=base + statusline.UNCHANGED_REFRESH_S + 1), 2)
        changed = {**windows, "five_hour": {**windows["five_hour"], "used": 31.0}}
        self.assertEqual(statusline.save_readings(self.home, changed, now=base + statusline.UNCHANGED_REFRESH_S + 2), 1)
        self.assertEqual(len(self.rows()), 5)

    def test_first_run_creates_the_schema(self):
        self.assertFalse((self.home / "chorastra.db").exists())
        self.run_line(_payload())
        self.assertEqual(len(self.rows()), 2)

    def test_claude_files_are_never_opened(self):
        global _watching
        fake_user = Path(self.tmp.name) / "user"
        (fake_user / ".claude").mkdir(parents=True)
        (fake_user / ".claude" / "settings.json").write_text("{}", encoding="utf-8")
        (fake_user / ".claude" / ".credentials.json").write_text("{}", encoding="utf-8")
        _opened.clear()
        _watching = True
        try:
            with patch.dict(os.environ, {"HOME": str(fake_user), "USERPROFILE": str(fake_user)}):
                self.run_line(_payload())
        finally:
            _watching = False
        offenders = [p for p in _opened if ".claude" in p.replace("\\", "/") or "credentials" in p.lower()]
        self.assertEqual(offenders, [])


class TestEntryPoints(StatuslineBase):
    def _main(self, argv, document=None):
        raw = json.dumps(document if document is not None else _payload()).encode()
        out = _Pipe()
        with patch.object(sys, "stdin", _Pipe(raw)), patch.object(sys, "stdout", out), patch.dict(os.environ, {"NO_COLOR": "1"}):
            rc = entry.main(argv)
        return rc, out.text()

    def test_fast_path_matches_the_command_line_interface(self):
        rc, fast = self._main(["statusline", "claude"])
        self.assertEqual(rc, 0)
        piped = _Pipe()
        with (patch.object(sys, "stdin", _Pipe(json.dumps(_payload()).encode())), patch.object(sys, "stdout", piped),
              patch.dict(os.environ, {"NO_COLOR": "1"})):
            self.assertEqual(cli.main(["statusline", "claude"]), 0)
        self.assertEqual(fast, piped.text())

    def test_plain_flag_before_or_after(self):
        for argv in (["--plain", "statusline", "claude"], ["statusline", "claude", "--plain"]):
            with self.subTest(argv=argv):
                rc, line = self._main(argv)
                self.assertEqual(rc, 0)
                self.assertTrue(line.isascii(), line)

    def test_only_the_exact_command_takes_the_fast_path(self):
        self.assertTrue(entry._is_statusline(["statusline", "claude"]))
        self.assertTrue(entry._is_statusline(["--plain", "statusline", "claude"]))
        for argv in ([], ["statusline"], ["statusline", "codex"], ["statusline", "claude", "--json"],
                     ["ask", "statusline", "claude"], ["check"]):
            with self.subTest(argv=argv):
                self.assertFalse(entry._is_statusline(argv))

    def test_the_fast_path_does_not_load_the_full_cli(self):
        code = ("import sys, io\n"
                "sys.argv = ['chorastra', 'statusline', 'claude']\n"
                "sys.stdin = io.TextIOWrapper(io.BytesIO(b'{\"model\": \"X\"}'))\n"
                "from chorastra.__main__ import main\n"
                "main()\n"
                "sys.stderr.write('CLI_LOADED=%s' % ('chorastra.cli' in sys.modules))\n")
        env = {**os.environ, "CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}
        done = subprocess.run([sys.executable, "-B", "-c", code], capture_output=True, cwd=ROOT, env=env, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("Chorastra", done.stdout.decode("utf-8"))
        self.assertIn("CLI_LOADED=False", done.stderr.decode())

    def test_module_runs_as_a_command_and_never_fails_on_garbage(self):
        env = {**os.environ, "CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}
        for stdin in (json.dumps(_payload()).encode(), b"not json", b""):
            done = subprocess.run([sys.executable, "-B", "-m", "chorastra", "statusline", "claude"], input=stdin,
                                  capture_output=True, cwd=ROOT, env=env, timeout=60)
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertTrue(done.stdout.decode("utf-8").startswith("◉ Chorastra"))
            self.assertEqual(done.stderr, b"")

    def test_command_is_listed_in_the_full_help_only(self):
        for argv, expected in ((["--help", "all"], True), (["--help"], False)):
            out = io.StringIO()
            with contextlib.redirect_stdout(out), patch.dict(os.environ, {"NO_COLOR": "1"}), self.assertRaises(SystemExit):
                cli.main(["--plain", *argv])
            self.assertEqual("statusline" in out.getvalue(), expected, argv)

    def test_console_script_points_to_the_light_entry_point(self):
        self.assertIn('chorastra = "chorastra.__main__:main"', (ROOT / "pyproject.toml").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
