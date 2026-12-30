"""Parity and Form-C refusal tests for CLI argument parsing, Spanish aliases, unusual numbers/dates,
delegate shlex splitting, setup/local-models unreachable servers, and console startup refusals.
Every Rust call runs with `CHORASTRA_PYTHON=no-such-python`."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
import threading
import unittest
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from chorastra.store import Store
from tests.test_rust_parity import ROOT, RUST
from tests.test_rust_refusals import SameSteps


class _BrokenLocal(BaseHTTPRequestHandler):
    """Loopback server whose /api/tags succeeds so `local-models test` exercises POST error handling."""
    mode = "empty"

    def log_message(self, *_):
        pass

    def do_GET(self):
        body = json.dumps({"models": [{"name": "demo"}]}).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length:
            self.rfile.read(length)
        mode = type(self).mode
        if mode == "http500":
            body = b"backend exploded"
            self.send_response(500)
        elif mode == "badjson":
            body = b"{not-json"
            self.send_response(200)
        else:
            body = json.dumps({"message": {"content": "   "}}).encode("utf-8")
            self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCliEdgesParity(SameSteps):
    def test_spanish_aliases_abbreviations_glued_flags_and_weird_numbers_match_python(self):
        cases = [
            {
                "config": {"language": lang},
                "sql": ["UPDATE attempts SET usage='{}' WHERE usage IS NOT NULL AND NOT json_valid(usage)"],
                "steps": [
                    # Spanish aliases & `--`
                    ["ajustes"],
                    ["consumo", "--days", "7"],
                    ["orquestador", "--"],
                    ["aprobar-plan", "--", ""],
                    ["permisos", "--threshold", "1_0"],
                    ["aprobaciones", "--days=-inf"],
                    ["aprobaciones", "--days=inf"],
                    ["aprobaciones", "--days=nan"],
                    ["proyecto", "web"],
                    ["plantilla", "list"],
                    ["ficha", "view"],
                    ["buscar", "hola"],
                    ["nuevo", "@/.", "--approve", "99999999999999999999"],
                    # Unusual numbers & dates (Form A & Form B)
                    ["list", "--since", "1969-12-31"],
                    ["list", "--since", "2099-01-01"],
                    ["list", "-n", "1_0"],
                    ["list", "-n5"],
                    ["report", "--days", "-5"],
                    ["report", "--days", "inf"],
                    ["report", "--days", "nan"],
                    ["report", "--days", "1e6"],
                    ["report", "--days", "1e-5"],
                    ["report", "--since", "2099-01-01"],
                    ["report", "--days", "-5", "--json"],
                    ["report", "--days", "inf", "--json"],
                    ["report", "--days", "nan", "--json"],
                    ["report", "--js"],
                    ["usage", "--days", "-5"],
                    ["usage", "--days", "inf"],
                    ["usage", "--days", "nan"],
                    ["usage", "--days", "1e2"],
                    ["usage", "--by", " model "],
                    ["context", "hello", "--budget", "-5", "--repo", "@/."],
                    ["memory", "brief", "--budget", "-5"],
                    ["quota", "set", "claude", "--remaining", "50", "--resets", "tomorrow"],
                    # Empty & trimmed arguments
                    ["note", "close", "1_0"],
                    ["note", "close", "+1"],
                    ["approve-plan", ""],
                    ["cancel", ""],
                    ["dismiss", "T-1", "--reason", ""],
                    ["verdict", "T-1", " accepted "],
                    ["orchestrator", "--chain", "nobody"],
                    ["plan", "do it", "--chain", "nobody"],
                    # Delegate glued quotes and unconstrained --effort (reaches file check first, not arg error)
                    ["delegate", "--repo", "@/.", "--file", "missing.py", "--function", "f", "--instruction", "x", "--tests", "python a'b'", "-p", "fake", "--effort", "weird"],
                    ["delegate", "--repo", "@/.", "--file", "missing.py", "--function", "f", "--instruction", "x", "--tests", "python 'a'b", "-p", "fake"],
                ],
            }
            for lang in ("en", "es")
        ]
        self.compare(*cases)

    def test_console_empty_and_refused_startup_match_python(self):
        for lang in ("en", "es"):
            tmp = Path(tempfile.mkdtemp()).resolve()
            self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
            home = tmp / "home"
            home.mkdir()
            (home / "config.json").write_text(json.dumps({"language": lang, "allow_commercial": False, "local_models": []}), encoding="utf-8")
            Store(home / "chorastra.db")
            base_env = {
                **os.environ,
                "CHORASTRA_HOME": str(home),
                "COLUMNS": "80",
                "NO_COLOR": "1",
                "PYTHONUTF8": "1",
                "PYTHONPATH": str(ROOT),
            }
            base_env.pop("FORCE_COLOR", None)
            for args in (
                ["console", "--project", ""],
                ["console", "--project", "bad!"],
                ["console", "--folder", str(tmp / "no-such-folder")],
                ["consola", "--project", ""],
            ):
                with self.subTest(lang=lang, args=args):
                    py, rs = support_expected.both(self, None, lambda is_rust: subprocess.run(
                        [*([str(RUST)] if is_rust else [os.sys.executable, "-B", "-m", "chorastra"]), *args], input=b"", capture_output=True,
                        env=base_env | ({"CHORASTRA_PYTHON": "no-such-python"} if is_rust else {}), cwd=ROOT, timeout=30))
                    self.assertEqual(rs.returncode, py.returncode)
                    self.assertEqual(rs.stdout.replace(b"\r\n", b"\n"), py.stdout.replace(b"\r\n", b"\n"))
                    self.assertEqual(rs.stderr.replace(b"\r\n", b"\n"), py.stderr.replace(b"\r\n", b"\n"))


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCliFormCRefusalsAndLocalErrors(unittest.TestCase):
    def _env(self, home: Path) -> dict[str, str]:
        env = {
            **os.environ,
            "CHORASTRA_HOME": str(home),
            "COLUMNS": "80",
            "NO_COLOR": "1",
            "PYTHONUTF8": "1",
            "CHORASTRA_PYTHON": "no-such-python",
        }
        env.pop("FORCE_COLOR", None)
        return env

    def _run_rust(self, home: Path, args: list[str], cwd: Path = ROOT) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(RUST), *args],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            env=self._env(home), cwd=cwd, timeout=30,
        )

    def test_form_c_refusals_return_catalog_error_without_writing_or_python(self):
        """Cases where Python crashes with an uncaught traceback must refuse cleanly (rc=2) with zero DB writes."""
        for lang, expected_note, expected_thresh, expected_date, expected_field in (
            ("en", "Invalid note", "Threshold must be a whole number", "invalid date", "Invalid "),
            ("es", "Nota no válida", "El umbral debe ser un entero", "fecha inválida", "no válido"),
        ):
            tmp = Path(tempfile.mkdtemp()).resolve()
            self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
            home = tmp / "home"
            home.mkdir()
            (home / "config.json").write_text(json.dumps({"language": lang, "allow_commercial": False, "local_models": []}), encoding="utf-8")
            Store(home / "chorastra.db")

            # Seed a clean tracked repo for delegate --max-attempts 0
            repo = tmp / "repo"
            repo.mkdir()
            (repo / "a.py").write_text("def f():\n    return 1\n", encoding="utf-8")
            for git_args in (
                ["init", "-q"],
                ["config", "user.email", "t@e.invalid"],
                ["config", "user.name", "t"],
                ["add", "a.py"],
                ["commit", "-q", "-m", "init"],
            ):
                subprocess.run(["git", *git_args], cwd=repo, check=True, capture_output=True)

            cases = [
                (["note", "close", "abc"], expected_note),
                (["note", "show", "abc"], expected_note),
                (["note", "close"], expected_note),
                (["memory", "accept", "abc"], expected_note),
                (["memory", "reject", "abc"], expected_note),
                (["permissions", "web", "--threshold", "abc"], expected_thresh),
                (["list", "-n", "99999999999999999999999"], expected_field),
                (["delegate", "--repo", str(repo), "--file", "a.py", "--function", "f", "--instruction", "x", "--tests", "python -c 1", "-p", "fake", "--max-attempts", "0"], expected_field),
            ]
            if os.name == "nt":
                cases += [
                    (["list", "--since", "0999-01-01"], expected_date),
                    (["quota", "set", "claude", "--remaining", "50", "--resets", "0999-01-01T00:00:00Z"], expected_date),
                ]
            # A limit beyond any number of messages is only a search without one.
            self.assertEqual(self._run_rust(home, ["search", "hello", "-n", "99999999999999999999999"]).returncode, 0)
            for args, expected in cases:
                with self.subTest(lang=lang, args=args):
                    res = self._run_rust(home, args)
                    self.assertEqual(res.returncode, 2, f"stdout={res.stdout!r} stderr={res.stderr!r}")
                    self.assertEqual(res.stdout, "")
                    self.assertIn(expected, res.stderr)
                    self.assertNotIn("Python", res.stdout + res.stderr)

            # Verify zero quota rows or tasks were written by refused commands.
            with closing(sqlite3.connect(home / "chorastra.db")) as c:
                self.assertEqual(c.execute("SELECT count(*) FROM quota_obs").fetchone()[0], 0)
                self.assertEqual(c.execute("SELECT count(*) FROM tasks").fetchone()[0], 0)
            self.assertFalse((home / "permisos.json").exists())

    def test_local_models_unreachable_and_test_failures_answered_without_python(self):
        tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        home = tmp / "home"
        home.mkdir()

        # Start broken loopback server for `local-models test` POST failure modes
        srv = ThreadingHTTPServer(("127.0.0.1", 0), _BrokenLocal)
        port = srv.server_address[1]
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(lambda: (srv.shutdown(), srv.server_close()))

        cfg = {
            "language": "en",
            "allow_commercial": False,
            "local_models": [
                {"name": "demo", "url": f"http://127.0.0.1:{port}/api/chat", "model": "demo", "style": "ollama", "vision": False}
            ],
        }
        (home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        Store(home / "chorastra.db")

        # Unreachable URL in `local-models discover`
        res = self._run_rust(home, ["local-models", "discover", "http://127.0.0.1:1"])
        self.assertEqual(res.returncode, 2, res.stderr)
        self.assertIn("127.0.0.1:1", res.stderr)
        self.assertNotIn("Python", res.stdout + res.stderr)

        # POST failure modes in `local-models test`: HTTP 500, broken JSON, empty reply
        for mode, expect in (("http500", "HTTP 500"), ("badjson", "FAIL"), ("empty", "empty response")):
            with self.subTest(mode=mode):
                _BrokenLocal.mode = mode
                res = self._run_rust(home, ["local-models", "test", "demo", "--json"])
                self.assertEqual(res.returncode, 1, res.stderr)
                data = json.loads(res.stdout)
                self.assertTrue(data["reachable"])
                self.assertFalse(data["ok"])
                self.assertTrue(data["error"])
                if expect != "FAIL":
                    self.assertIn(expect, data["error"])


if __name__ == "__main__":
    unittest.main()
