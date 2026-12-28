"""Parity tests for `/api/provider-setup`, interactive `chorastra setup`, `/api/checks`, and `/api/app-restart`.

All official clients and local model servers are simulated on isolated PATH / localhost ports so
nothing real is ever contacted.
"""
from __future__ import annotations

import json
import os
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

from chorastra.store import Store
from tests.blackbox._harness import http_request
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
                seq.append((status, raw, hdrs))
            traces.append(seq)
            files.append(_normalize_files(home))

        for n, ((path, body), py_ans, rs_ans) in enumerate(zip((*steps, *engine_steps), *traces, strict=True)):
            with self.subTest(n=n, path=path, body=body):
                if n < len(steps):
                    self.assertLess(py_ans[0], 300, py_ans)
                    self.assertEqual(rs_ans, py_ans)
                else:
                    self.assertEqual(py_ans[0], 400, py_ans)
                    self.assertEqual(rs_ans[0], 503, rs_ans)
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


if __name__ == "__main__":
    unittest.main()
