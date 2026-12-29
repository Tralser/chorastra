"""Parity tests for `/api/provider-setup`, interactive `chorastra setup`, `/api/checks`, and `/api/app-restart`.

All official clients and local model servers are simulated on isolated PATH / localhost ports so
nothing real is ever contacted.
"""
from __future__ import annotations

import json
import os
import random
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import messages, permissions, project_tests
from chorastra.store import Store
from tests.blackbox._harness import http_json, http_request
from tests.test_rust_ask import install_program
from tests.test_rust_parity import ROOT, RUST
from tests.test_rust_ready import hide, readings, serve
from tests.test_rust_routes import StepsCase
from tests.test_rust_server import IGNORED, NO_ENGINE, RustServerCase

STATUS_CLIENT = r'''
import os, sys
from pathlib import Path
name, args = os.path.basename(sys.argv[0]).split(".")[0], sys.argv[1:]
if "usage" in args or "/usage" in args or "app-server" in args:
    sys.stderr.write("usage broken\n")
    sys.exit(1)
mode_file = os.environ.get("STUB_MODE_FILE")
mode = Path(mode_file).read_text(encoding="utf-8").strip() if mode_file and Path(mode_file).is_file() else os.environ.get("STUB_MODE", "ok")
if mode == "no-plan":
    print('{"authMethod": "claude.ai", "subscriptionType": null}')
    sys.exit(0)
if mode == "signed-out":
    sys.exit(1)
if mode == "unclear":
    sys.exit(5)
print("someone@example.org")
sys.exit(0)
'''


def _isolated_client_env(clients_dir: Path, home: Path, **extra) -> dict[str, str]:
    """Build an environment that exposes only the simulated clients (never real claude/agy/codex)."""
    system = [p for p in os.environ.get("PATH", "").split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
    user_dir = str(home.parent / "empty_user")
    Path(user_dir).mkdir(exist_ok=True)
    return {
        "PATH": os.pathsep.join([str(clients_dir), *system]),
        "USERPROFILE": user_dir,
        "HOME": user_dir,
        **extra,
    }


def _take_port_turn(case: unittest.TestCase) -> None:
    """Serialize tests that bind the usual local-model ports (11434/1234/8081)."""
    turn, until = socket.socket(), time.monotonic() + 100
    case.addCleanup(turn.close)
    while True:
        try:
            turn.bind(("127.0.0.1", 47_811))
            return
        except OSError:
            case.assertLess(time.monotonic(), until, "another test holds the port lock")
            time.sleep(0.2)


def _normalize_files(home: Path) -> dict[str, object]:
    """Read all non-database files under `home`, comparing backups as sorted raw byte payloads."""
    out: dict[str, object] = {}
    backups = sorted((home / "backups").glob("provider-setup-*.json")) if (home / "backups").is_dir() else []
    out["backups"] = sorted(path.read_bytes() for path in backups)
    for path in sorted(home.rglob("*")):
        if not path.is_file() or "chorastra.db" in path.name or path.parent == home / "backups" or "backups/copies" in path.as_posix():
            continue
        out[path.relative_to(home).as_posix()] = path.read_bytes()
    return out


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestProviderSetupRoutes(RustServerCase):
    """Compare GET and POST `/api/provider-setup` with Rust answering natively (`NO_ENGINE`)."""

    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(cls._tmp.cleanup)
        cls.tmp = Path(cls._tmp.name).resolve()
        cls.clients = cls.tmp / "clients"
        cls.clients.mkdir()
        for name in ("codex", "claude", "agy"):
            if not install_program(cls.clients / name, STATUS_CLIENT):
                raise unittest.SkipTest("No launcher available for simulated clients")
        cls.local_srv = serve({"/api/tags": {"models": [{"name": "local-a:1b"}]}, "/v1/models": {"data": [{"id": "openai-a"}]}})
        cls.assertIsNotNone(cls, cls.local_srv)
        cls.addClassCleanup(cls.local_srv.server_close)
        cls.addClassCleanup(cls.local_srv.shutdown)

    def _run_sequence(self, *, config: dict, steps: list[tuple[str, dict | None]], engine_steps: list[tuple[str, dict | None]], env: dict[str, str], prepare=None):
        """Run identical GET/POST sequences against Python, Rust (`NO_ENGINE`), and (for rejections) Rust+worker."""
        traces, files = [], []
        for is_rust in (False, True):
            home = self.home(quota_auto_s=0, **config)
            Store(home / "chorastra.db")
            if prepare:
                prepare(home)
            isolated = _isolated_client_env(self.clients, home, **env)
            with patch.dict(os.environ, isolated):
                _, url, token = self.start(home, rust=is_rust, engine=NO_ENGINE if is_rust else sys.executable)
            seq = []
            for path, body in (*steps, *engine_steps):
                status, raw, headers = http_request(url, path, body=body, token=token, timeout=30)
                hdrs = {k: v for k, v in headers.items() if k not in IGNORED}
                raw = re.sub(rb'"age_min": [1-9]\b', b'"age_min": 1', raw)      # one program answers later than the other
                seq.append((status, raw, hdrs))
            traces.append(seq)
            files.append(_normalize_files(home))

        for n, ((path, body), py_ans, rs_ans) in enumerate(zip((*steps, *engine_steps), *traces, strict=True)):
            with self.subTest(n=n, path=path, body=body):
                if n < len(steps):
                    self.assertLess(py_ans[0], 300, py_ans)
                    self.assertEqual(rs_ans, py_ans)
                elif isinstance(body, dict) and body.get("action") == "local" and body.get("model") == "not-served:1b" and rs_ans[0] == 503:
                    # When Ollama is unreachable, Rust defers so Python formats `err_ollama_list`.
                    self.assertEqual(py_ans[0], 400, py_ans)
                    self.assertIn(b"Ollama", py_ans[1])
                else:
                    self.assertEqual(py_ans[0], 400, py_ans)
                    self.assertEqual(rs_ans, py_ans)
        self.assertEqual(files[1], files[0])

    def test_get_and_post_paid_language_orchestrator_and_rejections(self) -> None:
        _take_port_turn(self)
        port = self.local_srv.server_address[1]
        local = [
            {"name": "mine", "model": "local-a:1b", "style": "ollama", "vision": False, "url": f"http://127.0.0.1:{port}"},
            {"name": "down", "model": "missing", "style": "ollama", "vision": False, "url": "http://127.0.0.1:9"},
        ]
        base_cfg = {"language": "en", "allow_commercial": False, "auto_commercial": False, "local_models": local, "note": "año"}
        plans = readings(("claude", "Claude / Weekly Limit Remaining", 60, 3), ("agy", "Gemini Models / Weekly Limit Remaining", 15, 2))

        steps = [
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "language", "language": "es"}),
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "mine"}),
            ("/api/provider-setup", {"action": "paid", "enabled": True}),
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "claude"}),
            ("/api/provider-setup", {"action": "paid", "enabled": False}),
            ("/api/provider-setup", {"action": "language", "language": "en"}),
        ]
        rejections = [
            ("/api/provider-setup", {"action": "unknown"}),
            ("/api/provider-setup", {}),
            ("/api/provider-setup", {"action": "paid"}),
            ("/api/provider-setup", {"action": "paid", "enabled": 1}),
            ("/api/provider-setup", {"action": "paid", "enabled": "true"}),
            ("/api/provider-setup", {"action": "paid", "enabled": None}),
            ("/api/provider-setup", {"action": "language", "language": "fr"}),
            ("/api/provider-setup", {"action": "language"}),
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "claude"}),  # paid disabled again
            ("/api/provider-setup", {"action": "orchestrator", "project": "web", "name": "down"}),
            ("/api/provider-setup", {"action": "orchestrator", "project": "../bad", "name": "mine"}),
            ("/api/provider-setup", {"action": "local", "model": ""}),
            ("/api/provider-setup", {"action": "local", "model": "not-served:1b"}),
        ]
        self._run_sequence(config=base_cfg, steps=steps, engine_steps=rejections, env={"STUB_MODE": "ok"}, prepare=plans)

        # Also check signed-out, no-plan, unclear, and missing client states on GET.
        for mode in ("signed-out", "no-plan", "unclear"):
            with self.subTest(mode=mode):
                self._run_sequence(
                    config={"language": "es", "allow_commercial": True, "local_models": []},
                    steps=[("/api/provider-setup", None)],
                    engine_steps=[],
                    env={"STUB_MODE": mode},
                )

    def test_post_local_adds_detected_ollama_model_and_is_idempotent(self) -> None:
        _take_port_turn(self)
        ollama = serve({"/api/tags": {"models": [{"name": "gemma:2b"}, {"name": "Hidden:1b"}]}}, 11434)
        if ollama is None:
            self.skipTest("Port 11434 is already in use")
        self.addCleanup(ollama.server_close)
        self.addCleanup(ollama.shutdown)

        steps = [
            ("/api/provider-setup", None),
            ("/api/provider-setup", {"action": "local", "model": "gemma:2b"}),
            ("/api/provider-setup", {"action": "local", "model": "gemma:2b"}),  # idempotent: no second backup
            ("/api/provider-setup", None),
        ]
        rejections = [
            ("/api/provider-setup", {"action": "local", "model": "Hidden:1b"}),
            ("/api/provider-setup", {"action": "local", "model": "invented:1b"}),
        ]
        self._run_sequence(
            config={"language": "en", "allow_commercial": False, "local_models": []},
            steps=steps,
            engine_steps=rejections,
            env={"STUB_MODE": "signed-out"},
            prepare=hide,
        )

    def test_get_refreshes_client_status_and_language_notifies_worker(self) -> None:
        _take_port_turn(self)
        home = self.home(language="en", quota_auto_s=0, local_models=[])
        Store(home / "chorastra.db")
        mode_file = home.parent / "stub_mode.txt"
        mode_file.write_text("signed-out", encoding="utf-8")

        isolated = _isolated_client_env(self.clients, home, STUB_MODE_FILE=str(mode_file))
        with patch.dict(os.environ, isolated):
            proc, url, token = self.start(home, rust=True, engine=NO_ENGINE)
        st1, body1, _ = http_request(url, "/api/provider-setup", token=token, timeout=30)
        self.assertEqual(st1, 200)
        self.assertTrue(all(c["status"] == "signed_out" for c in json.loads(body1)["clients"]))

        # Sign-in happens while server stays running: next GET must observe fresh "ready" status.
        mode_file.write_text("ok", encoding="utf-8")
        st2, body2, _ = http_request(url, "/api/provider-setup", token=token, timeout=30)
        self.assertEqual(st2, 200)
        self.assertTrue(all(c["status"] == "ready" for c in json.loads(body2)["clients"]))

        # With a real worker attached, language change saves config AND clears cached failed quota errors
        # in the worker so they refresh in the new language (Spanish) well before the 60 s interval.
        home2 = self.home(language="en", quota_auto_s=60, local_models=[])
        Store(home2 / "chorastra.db")
        isolated2 = _isolated_client_env(self.clients, home2, STUB_MODE="ok")
        with patch.dict(os.environ, isolated2):
            srv = self.start(home2, rust=True)
        self.wait_until_ready(srv)
        # Wait for the worker's quota reader to record a failed quota read in English.
        from chorastra import messages as _messages
        en_prefix = _messages.catalog("en")["err_claude_usage"].split("{")[0]
        es_prefix = _messages.catalog("es")["err_claude_usage"].split("{")[0]
        deadline = time.monotonic() + 15
        seen_en = False
        while time.monotonic() < deadline:
            st_s, raw_s, _ = http_request(srv[1], "/api/state", token=srv[2], timeout=15)
            self.assertEqual(st_s, 200)
            lecturas = (json.loads(raw_s).get("cuotas_auto") or {}).get("lecturas") or {}
            if any(en_prefix in str((row or {}).get("error") or "") for row in lecturas.values()):
                seen_en = True
                break
            time.sleep(0.25)
        self.assertTrue(seen_en, "worker did not record initial English quota failure")

        st3, body3, _ = http_request(srv[1], "/api/provider-setup", body={"action": "language", "language": "es"}, token=srv[2], timeout=30)
        self.assertEqual((st3, json.loads(body3)), (200, {"ok": True}))
        self.assertEqual(json.loads((home2 / "config.json").read_text(encoding="utf-8"))["language"], "es")

        # After /api/retry-quotas clears failed readings, the next pass re-populates them in Spanish within seconds.
        deadline = time.monotonic() + 15
        seen_es = False
        while time.monotonic() < deadline:
            st_s, raw_s, _ = http_request(srv[1], "/api/state", token=srv[2], timeout=15)
            self.assertEqual(st_s, 200)
            lecturas = (json.loads(raw_s).get("cuotas_auto") or {}).get("lecturas") or {}
            if any(es_prefix in str((row or {}).get("error") or "") for row in lecturas.values()):
                seen_es = True
                break
            time.sleep(0.25)
        self.assertTrue(seen_es, "worker did not refresh failed quota messages after language change")


def _find_cargo() -> str:
    cargo = shutil.which("cargo")
    if cargo:
        return cargo
    fallback = Path.home() / ".cargo" / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
    return str(fallback) if fallback.is_file() else "cargo"


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestInteractiveSetup(unittest.TestCase):
    """Compare non-TTY `chorastra setup` and 36+ interactive answer sequences in English and Spanish."""

    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(cls._tmp.cleanup)
        cls.tmp = Path(cls._tmp.name).resolve()
        cls.clients = cls.tmp / "clients"
        cls.clients.mkdir()
        for name in ("codex", "claude", "agy"):
            if not install_program(cls.clients / name, STATUS_CLIENT):
                raise unittest.SkipTest("No launcher available for simulated clients")

    def test_bare_setup_on_non_tty_never_prompts_and_matches_python(self) -> None:
        _take_port_turn(self)
        for lang in ("en", "es"):
            for args in (["setup"], ["setup", "--plain"], ["setup", "--check"], ["setup", "--non-interactive"]):
                with self.subTest(lang=lang, args=args):
                    outputs, files = [], []
                    for is_rust, prog in ((False, [sys.executable, "-B", "-m", "chorastra"]), (True, [str(RUST)])):
                        slot = Path(tempfile.mkdtemp(dir=self.tmp))
                        home = slot / "home"
                        home.mkdir()
                        (home / "config.json").write_text(
                            json.dumps({"language": lang, "allow_commercial": False, "auto_commercial": False, "local_models": []}),
                            encoding="utf-8",
                        )
                        Store(home / "chorastra.db")
                        clean_drop = ("NO_COLOR", "FORCE_COLOR", "COLUMNS", "COLORTERM", "WT_SESSION", "TERM", "TERM_PROGRAM")
                        env = {k: v for k, v in os.environ.items() if k not in clean_drop}
                        env |= _isolated_client_env(self.clients, home, STUB_MODE="ok")
                        env |= {
                            "CHORASTRA_HOME": str(home),
                            "PYTHONPATH": str(ROOT),
                            "CHORASTRA_PYTHON": NO_ENGINE if is_rust else sys.executable,
                        }
                        # Piped stdin is not a TTY: neither program may prompt or modify config.json.
                        proc = subprocess.run(
                            [*prog, *args],
                            input=b"2\n1\ns\n",
                            capture_output=True,
                            env=env,
                            cwd=ROOT,
                            timeout=60,
                        )
                        outputs.append((proc.returncode, proc.stdout, proc.stderr))
                        files.append(_normalize_files(home))
                    self.assertEqual(outputs[1], outputs[0])
                    self.assertEqual(outputs[0][0], 0)
                    self.assertEqual(files[1], files[0])

    def test_36_interactive_answer_sequences_match_python_in_en_and_es(self) -> None:
        import contextlib
        import io
        from chorastra import provider_setup, setup_cli
        from chorastra.policy import load_config

        full_data = {
            "clients": [
                {"name": "codex", "status": "ready", "enabled": False},
                {"name": "claude", "status": "ready", "enabled": False},
                {"name": "agy", "status": "ready", "enabled": False},
            ],
            "local": [{"name": "existing", "style": "ollama", "model": "already:1b"}],
            "detected": ["already:1b", "gemma:2b", "qwen3.5:9b"],
            "detected_local": [
                {"engine": "ollama", "label": "Ollama", "style": "ollama", "url": "http://127.0.0.1:11434", "model": "already:1b"},
                {"engine": "ollama", "label": "Ollama", "style": "ollama", "url": "http://127.0.0.1:11434", "model": "gemma:2b"},
                {"engine": "ollama", "label": "Ollama", "style": "ollama", "url": "http://127.0.0.1:11434", "model": "qwen3.5:9b"},
                {"engine": "lmstudio", "label": "LM Studio", "style": "openai", "url": "http://127.0.0.1:1234", "model": "lms-only"},
            ],
            "ready": [],
            "allow_commercial": False,
        }
        no_ollama_data = {
            "clients": [{"name": "agy", "status": "ready", "enabled": False}],
            "local": [],
            "detected": [],
            "detected_local": [{"engine": "lmstudio", "label": "LM Studio", "style": "openai", "url": "http://127.0.0.1:1234", "model": "lms-only"}],
            "ready": [],
            "allow_commercial": False,
        }
        paid_on_data = {**full_data, "allow_commercial": True}
        signed_out_data = {
            **full_data,
            "clients": [{"name": "codex", "status": "signed_out", "enabled": False}],
        }
        fallback_detected_data = {
            "clients": [{"name": "claude", "status": "ready", "enabled": False}],
            "local": [],
            "detected": ["gemma:2b"],
            "ready": [],
            "allow_commercial": False,
        }

        # 36 distinct sequences spanning both languages, all valid synonyms, invalid inputs, edge digits, and EOF.
        scenarios: list[tuple[str, str, dict, list[str | None]]] = [
            ("en_keep_all_empty", "en", full_data, ["", "", ""]),
            ("es_keep_all_empty", "es", full_data, ["", "", ""]),
            ("en_pick_same_1", "en", full_data, ["1", "", ""]),
            ("en_pick_same_en", "en", full_data, ["  EN ", "", ""]),
            ("es_pick_same_2", "es", full_data, ["2", "", ""]),
            ("es_pick_same_espanol", "es", full_data, ["ESPAÑOL", "", ""]),
            ("en_to_es_2_model_1_paid_si", "en", full_data, ["2", "1", "sí"]),
            ("en_to_es_es_model_2_paid_s", "en", full_data, ["es", "2", "s"]),
            ("en_to_es_spanish", "en", full_data, ["Spanish", "", "si"]),
            ("en_to_es_espanol_ascii", "en", full_data, ["espanol", " 1 ", "SÍ"]),
            ("en_to_es_espanol_tilde", "en", full_data, [" español ", "", "no"]),
            ("es_to_en_1_model_1_paid_y", "es", full_data, ["1", "1", "y"]),
            ("es_to_en_en_model_2_paid_yes", "es", full_data, ["en", "2", "YES"]),
            ("es_to_en_english_paid_n", "es", full_data, ["English", "", "n"]),
            ("en_invalid_lang_valid_rest", "en", full_data, ["fr", "1", "y"]),
            ("es_invalid_lang_valid_rest", "es", full_data, ["3", "2", "s"]),
            ("en_invalid_lang_0", "en", full_data, ["0", "", ""]),
            ("es_invalid_lang_12", "es", full_data, ["12", "", ""]),
            ("en_eof_at_q1", "en", full_data, []),
            ("es_eof_at_q1", "es", full_data, []),
            ("en_eof_at_q2_continues_to_q3", "en", full_data, ["", None, "y"]),
            ("es_eof_at_q2_continues_to_q3", "es", full_data, ["1", None, "yes"]),
            ("en_eof_at_q3_keeps_q2", "en", full_data, ["", "1", None]),
            ("es_eof_at_q3_keeps_q1_q2", "es", full_data, ["1", "2", None]),
            ("en_local_0_invalid", "en", full_data, ["", "0", ""]),
            ("es_local_out_of_range", "es", full_data, ["", "3", ""]),
            ("en_local_negative_invalid", "en", full_data, ["", "-1", ""]),
            ("es_local_alpha_invalid", "es", full_data, ["", "1a", ""]),
            ("en_local_arabic_digit_invalid", "en", full_data, ["", "\u0661", ""]),
            ("es_local_plus_one_invalid", "es", full_data, ["", "+1", ""]),
            ("en_local_huge_overflow_invalid", "en", full_data, ["", "9999999999999999999999999", ""]),
            ("en_local_leading_zero_valid", "en", full_data, ["", "01", ""]),
            ("en_paid_random_word_no_warn", "en", full_data, ["", "", "maybe"]),
            ("es_paid_uppercase_no", "es", full_data, ["", "", "NO"]),
            ("en_no_ollama_asks_lang_and_paid", "en", no_ollama_data, ["", "y"]),
            ("es_paid_already_on_skips_q3", "es", paid_on_data, ["1", "1"]),
            ("en_signed_out_skips_q3", "en", signed_out_data, ["2", "2"]),
            ("es_fallback_detected_list", "es", fallback_detected_data, ["", "1", "si"]),
        ]
        self.assertGreaterEqual(len(scenarios), 30)

        py_results = []
        rs_spec_cases = []
        py_homes, rs_homes = [], []

        for label, lang, data, answers in scenarios:
            init_cfg = {"language": lang, "allow_commercial": bool(data.get("allow_commercial")), "auto_commercial": False, "local_models": []}
            py_home = self.tmp / f"py_{label}"
            rs_home = self.tmp / f"rs_{label}"
            for home in (py_home, rs_home):
                shutil.rmtree(home, ignore_errors=True)
                home.mkdir(parents=True)
                (home / "config.json").write_text(json.dumps(init_cfg, indent=2) + "\n", encoding="utf-8")
            py_homes.append(py_home)
            rs_homes.append(rs_home)

            # Run Python `_interactive_steps` directly without touching real Ollama or real clients.
            store = Store(py_home / "chorastra.db")
            cfg = load_config(py_home)
            it = iter(answers)
            py_prompts: list[str] = []

            def fake_input(prompt: str, _it=it, _prompts=py_prompts) -> str:
                _prompts.append(prompt)
                try:
                    val = next(_it)
                except StopIteration:
                    raise EOFError from None
                if val is None:
                    raise EOFError
                return val

            buf = io.StringIO()
            with (
                patch.object(provider_setup, "discover_ollama", return_value=list(data.get("detected", []))),
                patch.object(provider_setup, "inspect", return_value=data),
                contextlib.redirect_stdout(buf),
            ):
                _, _, changed = setup_cli._interactive_steps(py_home, store, cfg, data, input_fn=fake_input)
            py_results.append({"prompts": py_prompts, "lines": buf.getvalue().splitlines(), "changed": changed})
            rs_spec_cases.append({"home": str(rs_home), "data": data, "answers": answers})

        spec_file = self.tmp / "replay_in.json"
        out_file = self.tmp / "replay_out.json"
        spec_file.write_text(json.dumps({"cases": rs_spec_cases, "out": str(out_file)}), encoding="utf-8")

        env = os.environ | {"CHORASTRA_SETUP_REPLAY": str(spec_file)}
        run = subprocess.run(
            [_find_cargo(), "test", "--offline", "--manifest-path", str(ROOT / "rust" / "Cargo.toml"),
             "--", "--exact", "commands::setup_interactive::tests::interactive_steps_replay_from_env"],
            cwd=ROOT,
            env=env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        self.assertEqual(run.returncode, 0, f"Rust replay failed:\n{run.stdout}\n{run.stderr}")
        rs_results = json.loads(out_file.read_text(encoding="utf-8"))

        for (label, *_), py_res, rs_res, py_home, rs_home in zip(scenarios, py_results, rs_results, py_homes, rs_homes, strict=True):
            with self.subTest(case=label):
                self.assertEqual(rs_res, py_res)
                self.assertEqual(_normalize_files(rs_home), _normalize_files(py_home))


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestExtractFailures(unittest.TestCase):
    """Compare Rust `failures::extract` against Python `project_tests.extract_failures` on 50+ outputs."""

    def test_50_failure_outputs_match_python_including_seeded_random(self) -> None:
        cases: list[tuple[str, str, int]] = [
            ("empty", "", 3500),
            ("spaces_only", "   \n\t\n  ", 3500),
            ("single_plain_line", "all green, 12 tests passed", 3500),
            ("plain_under_40", "\n".join(f"log línea {i}" for i in range(15)), 3500),
            ("plain_exact_40", "\n".join(f"log línea {i}" for i in range(40)), 3500),
            ("plain_over_40", "\n".join(f"log línea {i} — revisión" for i in range(95)), 3500),
            ("unittest_fail", "\n".join(f"ok {i}" for i in range(50)) + "\nFAIL: test_suma (t.T)\nTraceback (most recent call last):\n  File \"a.py\", line 9\n    assert False\nAssertionError: 4 != 5\nfin\notra línea", 3500),
            ("unittest_error", "inicio\nERROR: test_red\nTraceback (most recent call last):\n  File \"net.py\", line 1\n    raise RuntimeError('caído')\nRuntimeError: caído\nRan 1 test", 3500),
            ("pytest_short", "collecting ...\ncollected 12 items\ntests/test_api.py::test_ruta FAILED\nE   AssertionError: código 500\n=== 1 failed ===", 3500),
            ("rust_error", "   Compiling app v0.1.0\nerror[E0308]: mismatched types\n  --> src/main.rs:12:5\n   |\n   = note: expected i32\ndone", 3500),
            ("ts_error", "src/ui.ts(10,3): error TS2322: Type 'string' is not assignable\nFound 1 error.", 3500),
            ("go_fail", "=== RUN   TestSuma\n--- FAIL: TestSuma (0.01s)\n    math_test.go:11: got 3\nFAIL\n", 3500),
            ("traceback_indented_error_stays_in_trace", "pre\nTraceback (most recent call last):\n  File \"x.py\", line 2\n    raise ValueError('Error interno')\n    # sigue indentado\nValueError: Error real\ndespués 1\ndespués 2\ndespués 3", 3500),
            ("traceback_unindented_non_error_stays_in_trace", "pre\nTraceback (most recent call last):\n  File \"x.py\", line 2\ncontexto sin sangría\notra línea\nKeyError: 'clave'\npost 1\npost 2", 3500),
            ("traceback_custom_exception_closes", "a\nTraceback (most recent call last):\n  File \"x.py\", line 5\nCustomException: boom\nsiguiente\nno incluida", 3500),
            ("two_tracebacks", "ok 0\nTraceback (most recent call last):\n  File \"a.py\", line 1\nSyntaxError: malo\nok 1\nok 2\nok 3\nTraceback (most recent call last):\n  File \"b.py\", line 2\nImportError: falta\nok 4\nok 5", 3500),
            ("marker_name_error", "l1\nl2\nNameError: 'x' no existe\nl3\nl4\nl5", 3500),
            ("marker_type_error", "l1\nTypeError: esperado str\nl2\nl3", 3500),
            ("marker_module_not_found", "l1\nModuleNotFoundError: No module named 'foo'\nl2\nl3", 3500),
            ("marker_attribute_error", "l1\nAttributeError: 'NoneType'\nl2\nl3", 3500),
            ("marker_exception_colon", "l1\nException: algo falló\nl2\nl3", 3500),
            ("marker_file_only", "l1\n  File \"ruta/con/acento_ñ.py\", line 33\nl2\nl3\nl4", 3500),
            ("crlf_and_unicode_breaks", "l1\r\nFAIL: crlf\rAssertionError: áéíóú\u2028siguiente\r\nfinal", 3500),
            ("exact_3500_chars", "FAIL: " + ("á" * 3494), 3500),
            ("exact_3501_chars", "FAIL: " + ("á" * 3495), 3500),
            ("very_long_accents_and_emoji", "FAILED módulo::test_🚀\n" + ("línea con acentos áéíóúñü y símbolo ⚠️ " * 250), 3500),
            ("truncate_trailing_unicode_space", "FAIL: " + ("a" * 278) + "\u00a0\u2003   " + ("b" * 50), 300),
            ("small_cap_120", "ERROR: fallo largo\n" + ("detalle con ñ " * 40), 120),
            ("no_marker_very_long", "\n".join(f"salida libre {i}: {'ñ' * 140}" for i in range(60)), 3500),
            ("marker_on_first_and_last_line", "FAIL: primero\nok 1\nok 2\nok 3\nok 4\nERROR: último", 3500),
        ]

        # Add 22 deterministic random outputs generated with a fixed seed.
        rng = random.Random(20261228)
        markers = [
            "FAIL: test_azar", "ERROR: caso_ñ", "FAILED tests/a.py::test_x",
            "Traceback (most recent call last):", "AssertionError: distinto",
            "TypeError: malo", "ValueError: fuera", "Exception: corte",
            "error[E0599]: no method", "error TS2304: Cannot find", "--- FAIL: TestGo",
            '  File "módulo.py", line 7',
        ]
        words = ["ok", "paso", "revisión", "código", "árbol", "pingüino", "🚀", "dato", "línea", "   ", "\t"]
        for i in range(22):
            n_lines = rng.randint(1, 140)
            out_lines = []
            for ln in range(n_lines):
                roll = rng.random()
                if roll < 0.08:
                    out_lines.append(rng.choice(markers) + " " + " ".join(rng.choices(words, k=rng.randint(1, 6))))
                elif roll < 0.14:
                    out_lines.append("    " + " ".join(rng.choices(words, k=rng.randint(2, 10))))
                else:
                    out_lines.append(f"{ln}: " + " ".join(rng.choices(words, k=rng.randint(2, 18))))
            cap = rng.choice([200, 500, 1200, 3500, 3500])
            cases.append((f"random_seed_{i}", rng.choice(["\n", "\r\n"]).join(out_lines), cap))

        self.assertGreaterEqual(len(cases), 50)
        py_results = [project_tests.extract_failures(text, max_chars=cap) for _, text, cap in cases]

        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            spec_file = Path(tmp) / "failures_in.json"
            out_file = Path(tmp) / "failures_out.json"
            spec_file.write_text(
                json.dumps({"cases": [{"output": text, "max_chars": cap} for _, text, cap in cases], "out": str(out_file)}),
                encoding="utf-8",
            )
            run = subprocess.run(
                [_find_cargo(), "test", "--offline", "--manifest-path", str(ROOT / "rust" / "Cargo.toml"),
                 "--", "--exact", "failures::tests::extract_failures_replay_from_env"],
                cwd=ROOT,
                env=os.environ | {"CHORASTRA_FAILURES_REPLAY": str(spec_file)},
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(run.returncode, 0, f"Rust failure replay failed:\n{run.stdout}\n{run.stderr}")
            rs_results = json.loads(out_file.read_text(encoding="utf-8"))

        for (label, _, cap), py_out, rs_out in zip(cases, py_results, rs_results, strict=True):
            with self.subTest(case=label, max_chars=cap):
                self.assertEqual(rs_out, py_out)
                self.assertLessEqual(len(rs_out), cap)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestChecksRoute(RustServerCase):
    """Compare `POST /api/checks` natively (`NO_ENGINE`) and with rejections handed to Python."""

    def test_checks_unconfigured_pass_fail_redaction_and_rejections(self) -> None:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            base = Path(tmp).resolve()
            repo = base / "repo"
            repo.mkdir()
            protected_repo = base / "secret_repo"
            protected_repo.mkdir()
            missing_repo = base / "does_not_exist"

            # Helper scripts in repo for unittest, pytest-like, secret+home-path, and long accented failures.
            fake_secret = "ghp_" + "A" * 34
            (repo / "fail_unittest.py").write_text(
                "import os, sys\n"
                "home = os.environ.get('CHORASTRA_HOME', '')\n"
                "for i in range(15): print(f'noise {i}')\n"
                "print('FAIL: test_acento (t.T)')\n"
                "print('Traceback (most recent call last):')\n"
                "print('  File \"módulo.py\", line 7, in test_acento')\n"
                f"print('AssertionError: tok={fake_secret} path=' + home + '/cfg')\n"
                "sys.exit(1)\n",
                encoding="utf-8",
            )
            (repo / "fail_pytest.py").write_text(
                "import sys\n"
                "print('tests/test_x.py::test_uno FAILED')\n"
                "print('AssertionError: esperado 1, recibido 2')\n"
                "sys.exit(2)\n",
                encoding="utf-8",
            )
            (repo / "fail_long.py").write_text(
                "import sys\n"
                "for i in range(45): print(f'ERROR: línea {i}: ' + ('áéíóúñ ' * 20))\n"
                "sys.exit(1)\n",
                encoding="utf-8",
            )

            def prepare(home: Path) -> None:
                Store(home / "chorastra.db")
                (home / "protected_paths.json").write_text(
                    json.dumps({"components": ["secret_repo"]}), encoding="utf-8"
                )
                permissions.set_(home, "pok", pruebas=["python", "-c", "print('all green')"], pruebas_timeout_s=30)
                permissions.set_(home, "punit", pruebas=["python", "fail_unittest.py"], pruebas_timeout_s=30)
                permissions.set_(home, "ppytest", pruebas=["python", "fail_pytest.py"], pruebas_timeout_s=30)
                permissions.set_(home, "plong", pruebas=["python", "fail_long.py"], pruebas_timeout_s=30)
                # Inject invalid raw entries directly to test rejection handover.
                raw = json.loads((home / "permisos.json").read_text(encoding="utf-8"))
                raw["pempty"] = {"modo": "preguntar", "pruebas": [], "pruebas_timeout_s": 30}
                raw["pbadto"] = {"modo": "preguntar", "pruebas": None, "pruebas_timeout_s": 0}
                raw["pboolto"] = {"modo": "preguntar", "pruebas": None, "pruebas_timeout_s": True}
                (home / "permisos.json").write_text(json.dumps(raw, indent=2), encoding="utf-8")

            homes = [self.home(language="en", quota_auto_s=0) for _ in range(3)]
            for h in homes:
                prepare(h)
            py_srv = self.start(homes[0], rust=False)
            rs_srv = self.start(homes[1], rust=True)
            alone_srv = self.start(homes[2], rust=True, engine=NO_ENGINE)
            self.wait_until_ready(rs_srv)

            def norm(code: int, raw: bytes) -> tuple[int, dict]:
                data = json.loads(raw)
                if "duration_s" in data:
                    self.assertIsInstance(data["duration_s"], (int, float))
                    self.assertGreaterEqual(data["duration_s"], 0)
                    data["duration_s"] = "<duration>"
                return code, data

            # Valid requests answered identically by Rust without Python engine (`NO_ENGINE`).
            native_bodies = [
                ("unconfigured_default", {"repo": str(repo)}),
                ("unconfigured_ignores_rogue_command", {"project": "unconf", "repo": str(repo), "command": ["python", "-c", "print('pwn')"], "argv": ["echo", "pwn"]}),
                ("passing", {"project": "pok", "repo": str(repo)}),
                ("failing_unittest_redacted", {"project": "punit", "repo": str(repo)}),
                ("failing_pytest", {"project": "ppytest", "repo": str(repo)}),
                ("failing_long_accents", {"project": "plong", "repo": str(repo)}),
            ]
            for label, body in native_bodies:
                with self.subTest(valid=label):
                    py_code, py_body, _ = http_request(py_srv[1], "/api/checks", body=body, token=py_srv[2], timeout=30)
                    rs_code, rs_body, _ = http_request(rs_srv[1], "/api/checks", body=body, token=rs_srv[2], timeout=30)
                    al_code, al_body, _ = http_request(alone_srv[1], "/api/checks", body=body, token=alone_srv[2], timeout=30)
                    self.assertEqual(norm(al_code, al_body), norm(py_code, py_body))
                    self.assertEqual(norm(rs_code, rs_body), norm(py_code, py_body))
                    parsed = json.loads(al_body)
                    if label == "failing_unittest_redacted":
                        self.assertFalse(parsed["ok"])
                        self.assertIn("[REDACTED]", parsed["summary"])
                        self.assertNotIn(fake_secret, parsed["summary"])
                        self.assertIn("<CHORASTRA_HOME>", parsed["summary"])
                        self.assertNotIn(str(homes[2]), parsed["summary"])
                    elif label == "failing_long_accents":
                        self.assertFalse(parsed["ok"])
                        self.assertLessEqual(len(parsed["summary"]), 3500)
                        self.assertTrue(parsed["summary"].endswith("[truncated]"))

            # Rejections must be handed over to Python (503 on NO_ENGINE, exact matching 400 with worker).
            rejections = [
                ("invalid_project_space", {"project": "bad project", "repo": str(repo)}),
                ("invalid_project_dot", {"project": ".hidden", "repo": str(repo)}),
                ("invalid_project_long", {"project": "x" * 45, "repo": str(repo)}),
                ("missing_repo", {"project": "pok", "repo": str(missing_repo)}),
                ("protected_repo", {"project": "pok", "repo": str(protected_repo)}),
                ("empty_argv", {"project": "pempty", "repo": str(repo)}),
                ("zero_timeout_when_null", {"project": "pbadto", "repo": str(repo)}),
                ("bool_timeout_when_null", {"project": "pboolto", "repo": str(repo)}),
            ]
            for label, body in rejections:
                with self.subTest(rejection=label):
                    py_code, py_body, _ = http_request(py_srv[1], "/api/checks", body=body, token=py_srv[2], timeout=30)
                    rs_code, rs_body, _ = http_request(rs_srv[1], "/api/checks", body=body, token=rs_srv[2], timeout=30)
                    al_code, al_body, _ = http_request(alone_srv[1], "/api/checks", body=body, token=alone_srv[2], timeout=30)
                    self.assertEqual((al_code, json.loads(al_body)), (py_code, json.loads(py_body)), f"expected native refusal for {label}")
                    self.assertEqual((rs_code, json.loads(rs_body)), (py_code, json.loads(py_body)))
                    self.assertEqual(py_code, 400)


SLOW_CLIENT = r'''
import os, sys, time
from pathlib import Path
args = sys.argv[1:]
if "login" in args and "status" in args:
    print("someone@example.org")
    sys.exit(0)
if "usage" in args or "/usage" in args or "app-server" in args:
    sys.stderr.write("usage broken\n")
    sys.exit(1)
ready = Path(__READY__)
release = Path(__RELEASE__)
ready.write_text("started", encoding="utf-8")
deadline = time.monotonic() + 20
while not release.exists() and time.monotonic() < deadline:
    time.sleep(0.05)
print('{"type":"item.completed","item":{"type":"agent_message","text":"done"}}')
print('{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}')
sys.exit(0)
'''


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAppRestartRoute(RustServerCase):
    """Compare `/api/app-restart` natively, verify real worker replacement, and block while commands run."""

    def ready(self, url: str, token: str) -> dict:
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            code, status = http_json(url, "/api/app-status", token=token)
            self.assertEqual(code, 200)
            if status["ready"] or status["error"]:
                return status
            time.sleep(0.05)
        self.fail("the worker did not start")

    @staticmethod
    def workers(home: Path) -> set[int]:
        return {int(p.name) for p in (home / "pids").iterdir()}

    @staticmethod
    def watched(home: Path) -> str:
        (home / "pids").mkdir()
        (home / "sitecustomize.py").write_text(
            f"import os, sys\nif 'app_worker' in ' '.join(sys.orig_argv): open(os.path.join({str(home / 'pids')!r}, str(os.getpid())), 'w').close()\n",
            encoding="utf-8",
        )
        return str(home)

    def _seed_task(self, store: Store, home: Path, *, project: str = "general", folder: Path = ROOT,
                   applied: list[str] | None = None, pruebas: dict | None = None,
                   kind: str = "agent", status: str = "completed", work: Path | None = None) -> str:
        meta: dict = {
            "project": project,
            "workcopy": {"work": str(work or (home / "work" / "copy")), "folder": str(folder), "rel": ""},
        }
        if applied is not None:
            meta["applied"] = {"applied": applied}
        if pruebas is not None:
            meta["pruebas"] = pruebas
        tid, _ = store.create_task(kind, "restart test", [], meta=meta)
        store.set_task_status(tid, status)
        return tid

    def test_restart_non_restarting_paths_native_and_rejections_handed_over(self) -> None:
        home_rs = self.home(language="en", quota_auto_s=0)
        home_alone = self.home(language="en", quota_auto_s=0)
        other_dir = home_rs.parent / "other_repo"
        other_dir.mkdir()

        def populate(home: Path) -> dict[str, str]:
            st = Store(home / "chorastra.db")
            permissions.set_(
                home, "pfail",
                pruebas=["python", "-c", "import sys; print('FAIL: broken check'); sys.exit(1)"],
                pruebas_timeout_s=30,
            )
            tids = {
                "unconf": self._seed_task(st, home, project="general", applied=["chorastra/app.py"]),
                "fail": self._seed_task(st, home, project="pfail", applied=["chorastra/ui.py"]),
                "not_own_file": self._seed_task(st, home, project="general", applied=["tests/test_app.py"]),
                "not_own_ext": self._seed_task(st, home, project="general", applied=["chorastra/ui.js"]),
                "not_own_folder": self._seed_task(st, home, project="general", folder=other_dir, applied=["chorastra/app.py"]),
                "escape_work": self._seed_task(st, home, project="general", applied=["chorastra/app.py"], work=home.parent / "outside"),
                "not_agent": self._seed_task(st, home, project="general", applied=["chorastra/app.py"], kind="ask"),
                "rc_zero": self._seed_task(st, home, project="general", applied=["chorastra/app.py"], pruebas={"real": {"rc": 0}}),
                "no_prior": self._seed_task(st, home, project="general", applied=["chorastra/app.py"]),
            }
            return tids

        tids_rs = populate(home_rs)
        tids_al = populate(home_alone)
        with patch.dict(os.environ, {"PYTHONPATH": self.watched(home_rs)}):
            _, url_rs, tok_rs = self.start(home_rs, rust=True)
        self.ready(url_rs, tok_rs)
        _, url_al, tok_al = self.start(home_alone, rust=True, engine=NO_ENGINE)

        # Native `restart: false` (unconfigured command) answered without Python engine.
        c_al, b_al = http_json(url_al, "/api/app-restart", method="POST", token=tok_al, body={"task": tids_al["unconf"], "confirm": True})
        c_rs, b_rs = http_json(url_rs, "/api/app-restart", method="POST", token=tok_rs, body={"task": tids_rs["unconf"], "confirm": True})
        self.assertEqual((c_al, b_al), (200, {"restart": False, "error": messages.text("err_restart_command", {"language": "en"})}))
        self.assertEqual((c_rs, b_rs), (c_al, b_al))

        # Native `restart: false` with failing real tests answered without Python engine and persisted to SQLite.
        c_al, b_al = http_json(url_al, "/api/app-restart", method="POST", token=tok_al, body={"task": tids_al["fail"], "confirm": True}, timeout=30)
        self.assertEqual(c_al, 200)
        self.assertFalse(b_al["restart"])
        self.assertTrue(b_al["force_allowed"])
        self.assertEqual(b_al["error"], messages.text("err_restart_tests_failed", {"language": "en"}))
        self.assertEqual(b_al["resultado"]["rc"], 1)
        self.assertIn("FAIL: broken check", b_al["resultado"]["salida"])
        # Verify DB recorded pruebas.real and agent.pruebas event.
        st_al = Store(home_alone / "chorastra.db")
        task_row, _ = st_al.task(tids_al["fail"])
        self.assertEqual(json.loads(task_row["meta"])["pruebas"]["real"]["rc"], 1)
        events = st_al.query("SELECT type, data FROM events WHERE task_id=? AND type='agent.pruebas'", (tids_al["fail"],))
        self.assertEqual(len(events), 1)
        self.assertEqual(json.loads(events[0]["data"]), {"alcance": "real", "rc": 1})

        # Rejections must hand over to Python (503 with NO_ENGINE, 400/404 with real worker, worker NEVER restarted).
        rejections = [
            ("missing_confirm", {"task": tids_al["unconf"]}, {"task": tids_rs["unconf"]}, 400),
            ("false_confirm", {"task": tids_al["unconf"], "confirm": False}, {"task": tids_rs["unconf"], "confirm": False}, 400),
            ("missing_task", {"task": "T-does-not-exist", "confirm": True}, {"task": "T-does-not-exist", "confirm": True}, 404),
            ("not_agent", {"task": tids_al["not_agent"], "confirm": True}, {"task": tids_rs["not_agent"], "confirm": True}, 404),
            ("escape_work", {"task": tids_al["escape_work"], "confirm": True}, {"task": tids_rs["escape_work"], "confirm": True}, 404),
            ("not_own_file", {"task": tids_al["not_own_file"], "confirm": True}, {"task": tids_rs["not_own_file"], "confirm": True}, 400),
            ("not_own_ext", {"task": tids_al["not_own_ext"], "confirm": True}, {"task": tids_rs["not_own_ext"], "confirm": True}, 400),
            ("not_own_folder", {"task": tids_al["not_own_folder"], "confirm": True}, {"task": tids_rs["not_own_folder"], "confirm": True}, 400),
            ("force_without_prior", {"task": tids_al["no_prior"], "confirm": True, "force": True}, {"task": tids_rs["no_prior"], "confirm": True, "force": True}, 400),
            ("force_after_pass", {"task": tids_al["rc_zero"], "confirm": True, "force": True}, {"task": tids_rs["rc_zero"], "confirm": True, "force": True}, 400),
        ]
        for label, body_al, body_rs, expected_code in rejections:
            with self.subTest(rejection=label):
                code_al, res_al = http_json(url_al, "/api/app-restart", method="POST", token=tok_al, body=body_al)
                code_rs, res_rs = http_json(url_rs, "/api/app-restart", method="POST", token=tok_rs, body=body_rs)
                self.assertEqual(code_al, expected_code, f"expected native refusal for {label}")
                self.assertEqual(code_rs, expected_code)
                norm = lambda err, home_p, tid_s: err.replace(str(home_p.parent), "<tmp>").replace(tid_s, "<tid>")
                tid_al = str(body_al.get("task") or "")
                tid_rs = str(body_rs.get("task") or "")
                self.assertEqual(norm(res_al["error"], home_alone, tid_al), norm(res_rs["error"], home_rs, tid_rs))

        # Active attempt in DB also rejects natively without starting or restarting any worker.
        for home_x, url_x, tok_x, tids_x in ((home_alone, url_al, tok_al, tids_al), (home_rs, url_rs, tok_rs, tids_rs)):
            st_x = Store(home_x / "chorastra.db")
            _, (aid,) = st_x.create_task("ask", "running", [{"provider": "codex", "model": "m", "simulated": 1, "prompt_sha": "a", "prompt_chars": 1}])
            with st_x.tx() as c:
                c.execute("UPDATE attempts SET status='running' WHERE id=?", (aid,))
            code_x, body_x = http_json(url_x, "/api/app-restart", method="POST", token=tok_x, body={"task": tids_x["unconf"], "confirm": True})
            self.assertEqual(code_x, 400)
            self.assertEqual(body_x["error"], messages.text("err_restart_attempts", {"language": "en"}))
        self.assertEqual(len(self.workers(home_rs)), 0)

    def test_restart_replaces_worker_and_blocks_on_running_rust_or_worker_commands(self) -> None:
        tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(tmp.cleanup)
        tmp_dir = Path(tmp.name).resolve()
        clients = tmp_dir / "clients"
        clients.mkdir()
        ready_rust = tmp_dir / "rust_ready.flag"
        release_rust = tmp_dir / "rust_release.flag"
        client_code = SLOW_CLIENT.replace("__READY__", repr(str(ready_rust))).replace("__RELEASE__", repr(str(release_rust)))
        for name in ("codex", "claude", "agy"):
            if not install_program(clients / name, client_code):
                self.skipTest("No launcher available for simulated clients")

        home = self.home(
            language="en",
            quota_auto_s=0,
            allow_commercial=True,
            auto_commercial=False,
            providers={"codex": {"enabled": True, "data": ["public"], "auto": False}},
            local_models=[],
        )
        st = Store(home / "chorastra.db")
        permissions.set_(home, "ppass", pruebas=["python", "-c", "print('ok')"], pruebas_timeout_s=30)
        permissions.set_(home, "pfail", pruebas=["python", "-c", "import sys; print('FAIL: x'); sys.exit(1)"], pruebas_timeout_s=30)
        tid_pass = self._seed_task(st, home, project="ppass", applied=["chorastra/app.py"])
        tid_fail = self._seed_task(st, home, project="pfail", applied=["chorastra/ui.py"])
        tid_null_rc = self._seed_task(st, home, project="general", applied=["chorastra/app.py"], pruebas={"real": {"rc": None}})

        env = _isolated_client_env(
            clients,
            home,
            PYTHONPATH=self.watched(home),
        )
        # Keep Python's own directory on PATH so `python` in approved `pruebas` resolves cleanly.
        env["PATH"] = os.pathsep.join([str(Path(sys.executable).parent), env["PATH"]])
        with patch.dict(os.environ, env):
            _, url, token = self.start(home, rust=True)
        def _release_slow() -> None:
            if tmp_dir.exists():
                release_rust.write_text("go", encoding="utf-8")
                time.sleep(0.4)
        self.addCleanup(_release_slow)
        self.ready(url, token)
        self.assertEqual(len(self.workers(home)), 0)

        # 1. Passing real tests restarts/starts the worker natively (0 -> 1).
        code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_pass, "confirm": True}, timeout=30)
        self.assertEqual((code, body), (200, {"ready": True, "error": ""}))
        self.assertEqual(len(self.workers(home)), 1)

        # 2. Failing real tests does not restart, then force=True restarts (1 -> 2).
        code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_fail, "confirm": True}, timeout=30)
        self.assertEqual(code, 200)
        self.assertFalse(body["restart"])
        self.assertEqual(len(self.workers(home)), 1)

        code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_fail, "confirm": True, "force": True}, timeout=30)
        self.assertEqual((code, body), (200, {"ready": True, "error": ""}))
        self.assertEqual(len(self.workers(home)), 2)

        # 3. Prior rc=None (timeout/error) also allows force=True restart (2 -> 3).
        code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_null_rc, "confirm": True, "force": True}, timeout=30)
        self.assertEqual((code, body), (200, {"ready": True, "error": ""}))
        self.assertEqual(len(self.workers(home)), 3)

        # 4. Active Rust-launched command (/api/ask) MUST block restart with `err_restart_commands` (not restart!).
        code, body = http_json(
            url, "/api/ask", method="POST", token=token,
            body={"prompt": "wait", "providers": ["codex"], "data": "public", "project": "general", "session": "s1"},
            timeout=30,
        )
        self.assertEqual((code, body), (202, {"started": True}))
        deadline = time.monotonic() + 15
        while not ready_rust.exists():
            self.assertLess(time.monotonic(), deadline, "Rust-launched slow client never started")
            time.sleep(0.05)

        code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_fail, "confirm": True, "force": True}, timeout=30)
        self.assertEqual(code, 400)
        self.assertEqual(body["error"], messages.text("err_restart_commands", {"language": "en"}))
        self.assertEqual(len(self.workers(home)), 3)

        # Release the Rust-launched command and wait for it to finish, then restart succeeds (3 -> 4).
        release_rust.write_text("go", encoding="utf-8")
        deadline = time.monotonic() + 20
        restarted = False
        while time.monotonic() < deadline:
            code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_fail, "confirm": True, "force": True}, timeout=30)
            if code == 200 and body.get("ready") is True:
                restarted = True
                break
            time.sleep(0.15)
        self.assertTrue(restarted, "restart did not succeed after Rust-launched command finished")
        self.assertEqual(len(self.workers(home)), 4)

        # 5. Active Python-worker-launched command (`/api/later` action="now") MUST also block restart with `err_restart_commands`.
        ready_rust.unlink(missing_ok=True)
        release_rust.unlink(missing_ok=True)
        code, added = http_json(
            url, "/api/later", method="POST", token=token,
            body={
                "action": "add",
                "project": "general",
                "session": "s2",
                "kind": "ask",
                "body": {"prompt": "later wait", "providers": ["codex"], "data": "public", "project": "general", "session": "s2"},
                "when": {"at": time.time() + 3600},
            },
            timeout=30,
        )
        self.assertEqual(code, 200, added)
        code, sent = http_json(url, "/api/later", method="POST", token=token, body={"action": "now", "id": added["id"]}, timeout=30)
        self.assertEqual((code, sent), (200, {"ok": True}))
        deadline = time.monotonic() + 15
        while not ready_rust.exists():
            self.assertLess(time.monotonic(), deadline, "Worker-launched slow client never started")
            time.sleep(0.05)

        # Clear any active attempt row so only the worker's live `h.server.children` stands in the way
        # (matching the window before an attempt is recorded, or commands without attempt rows).
        with st.tx() as c:
            c.execute("UPDATE attempts SET status='succeeded' WHERE status IN ('starting', 'running')")

        code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_fail, "confirm": True, "force": True}, timeout=30)
        self.assertEqual(code, 400)
        self.assertEqual(body["error"], messages.text("err_restart_commands", {"language": "en"}))
        self.assertEqual(len(self.workers(home)), 4)

        release_rust.write_text("go", encoding="utf-8")
        deadline = time.monotonic() + 20
        restarted = False
        while time.monotonic() < deadline:
            code, body = http_json(url, "/api/app-restart", method="POST", token=token, body={"task": tid_fail, "confirm": True, "force": True}, timeout=30)
            if code == 200 and body.get("ready") is True:
                restarted = True
                break
            time.sleep(0.15)
        self.assertTrue(restarted, "restart did not succeed after worker-launched command finished")
        self.assertEqual(len(self.workers(home)), 5)


if __name__ == "__main__":
    unittest.main()
