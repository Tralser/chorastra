"""Verify the single-file Rust binary runs standalone without Python and without the source tree."""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import contextlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import unittest
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from chorastra import cli, messages, policy, ui
from chorastra.store import Store
from tests.test_rust_server import IGNORED, NO_ENGINE, http_json, http_request

BIN_NAME = "chorastra.exe" if os.name == "nt" else "chorastra"
BUILT = ROOT / "rust" / "target" / "release" / BIN_NAME
RUST = Path(os.environ.get("CHORASTRA_RUST") or BUILT)


def _real_user_state_dir() -> Path:
    """Resolve the real user's installed Chorastra data directory without ever creating or touching it."""
    if os.name == "nt":
        local = Path(os.environ.get("LOCALAPPDATA", ""))
        base = local if local.is_absolute() else Path.home() / "AppData" / "Local"
        return base / "Chorastra"
    xdg = Path(os.environ.get("XDG_DATA_HOME", ""))
    base = xdg if xdg.is_absolute() else Path.home() / ".local" / "share"
    return base / "chorastra"


def _dir_snapshot(folder: Path) -> list[tuple[str, int, int]] | None:
    if not folder.exists():
        return None
    items = []
    for entry in sorted(folder.iterdir(), key=lambda p: p.name):
        try:
            st = entry.stat()
            items.append((entry.name, st.st_size, st.st_mtime_ns))
        except OSError:
            items.append((entry.name, -1, -1))
    return items


def _isolated_env(sandbox: Path, *, home: Path | None = None, python_cmd: str = NO_ENGINE, extra: dict[str, str] | None = None) -> dict[str, str]:
    """Build an isolated environment with no repo path, no Python engine, and temporary user data folders."""
    drop_exact = {
        "CHORASTRA_ENGINE",
        "CHORASTRA_HOME",
        "CHORASTRA_BIN",
        "PYTHONPATH",
        "NO_COLOR",
        "FORCE_COLOR",
        "COLUMNS",
    }
    drop_prefix = ("CLAUDE", "CODEX", "AGY", "ANTIGRAVITY")
    env = {
        k: v
        for k, v in os.environ.items()
        if k not in drop_exact and not k.upper().startswith(drop_prefix)
    }
    user_root = sandbox / "user root áé"
    local_app = user_root / "AppData" / "Local"
    roaming = user_root / "AppData" / "Roaming"
    xdg_data = user_root / "xdg data"
    xdg_cfg = user_root / "xdg config"
    xdg_cache = user_root / "xdg cache"
    for d in (user_root, local_app, roaming, xdg_data, xdg_cfg, xdg_cache):
        d.mkdir(parents=True, exist_ok=True)
    env["LOCALAPPDATA"] = str(local_app)
    env["APPDATA"] = str(roaming)
    env["USERPROFILE"] = str(user_root)
    env["HOME"] = str(user_root)
    env["XDG_DATA_HOME"] = str(xdg_data)
    env["XDG_CONFIG_HOME"] = str(xdg_cfg)
    env["XDG_CACHE_HOME"] = str(xdg_cache)
    env["CHORASTRA_PYTHON"] = python_cmd
    if home is not None:
        env["CHORASTRA_HOME"] = str(home)
    if extra:
        env.update(extra)
    return env


def _expected_default_state(env: dict[str, str]) -> Path:
    if os.name == "nt":
        return Path(env["LOCALAPPDATA"]) / "Chorastra"
    return Path(env["XDG_DATA_HOME"]) / "chorastra"


def _make_canary_python(folder: Path) -> tuple[Path, Path]:
    """Create a fake Python command that records a marker file if anyone ever spawns it."""
    marker = folder / "python-was-spawned.txt"
    if os.name == "nt":
        script = folder / "canary_python.cmd"
        script.write_text(f'@echo spawned>"%s"\r\n@exit /b 99\r\n' % marker, encoding="utf-8")
    else:
        script = folder / "canary_python.sh"
        script.write_text(f"#!/bin/sh\necho spawned > '{marker}'\nexit 99\n", encoding="utf-8")
        script.chmod(0o755)
    return script, marker


def _copy_standalone(base: Path, name: str = "Chorastra solo con espacios y acentos áéíóú") -> Path:
    folder = base / name
    folder.mkdir(parents=True, exist_ok=True)
    dst = folder / BIN_NAME
    shutil.copy2(RUST, dst)
    if os.name != "nt":
        dst.chmod(0o755)
    return dst


def _start_standalone_ui(exe: Path, env: dict[str, str], cwd: Path) -> tuple[subprocess.Popen, str, str]:
    proc = subprocess.Popen(
        [str(exe), "ui", "--port", "0"],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    line = ""
    assert proc.stdout is not None
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if line:
            break
        if proc.poll() is not None:
            break
    m = re.search(r"(http://127\.0\.0\.1:\d+)(/#code=([^\s]+))?", line)
    if not m:
        err = proc.stderr.read() if proc.stderr else ""
        proc.kill()
        proc.wait(timeout=5)
        raise AssertionError(f"Standalone UI failed to print address: out={line!r} err={err!r}")
    base = m.group(1)
    code = m.group(3)
    assert code, f"Missing bootstrap code in {line!r}"
    status, payload = http_json(base, "/api/auth/exchange", method="POST", body={"code": code}, timeout=10)
    assert status == 200, (status, payload)
    return proc, base, payload["token"]


def _stop_proc(proc: subprocess.Popen) -> None:
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    for stream in (proc.stdout, proc.stderr):
        if stream is not None:
            try:
                stream.close()
            except OSError:
                pass


class _MockOllamaHandler(BaseHTTPRequestHandler):
    seen: list[dict] = []

    def do_GET(self) -> None:
        if self.path == "/api/tags":
            payload = json.dumps({"models": [{"name": "mock:1b"}]}).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
            return
        self.send_response(404)
        self.end_headers()

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(length).decode("utf-8"))
        self.__class__.seen.append(body)
        reply = "Standalone mock reply ok."
        if body.get("stream", True):
            lines = [
                json.dumps({"message": {"role": "assistant", "content": reply}, "done": False}) + "\n",
                json.dumps({"message": {"role": "assistant", "content": ""}, "done": True, "prompt_eval_count": 12, "eval_count": 5}) + "\n",
            ]
            raw = "".join(lines).encode("utf-8")
            ctype = "application/x-ndjson"
        else:
            raw = json.dumps({"message": {"role": "assistant", "content": reply}, "done": True, "prompt_eval_count": 12, "eval_count": 5}).encode("utf-8")
            ctype = "application/json"
        self.send_response(200)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, format: str, *args) -> None:  # noqa: A002
        pass


@unittest.skipUnless(RUST.is_file(), "Release chorastra binary not built")
class TestRustStandalone(unittest.TestCase):
    """Run ONLY the copied executable in an empty folder with spaces & accents, no repo and no Python."""

    def test_bundle_list_and_cargo_version_match_source(self) -> None:
        pkg = ROOT / "chorastra"
        on_disk = sorted(
            p.name
            for p in pkg.iterdir()
            if p.is_file() and p.suffix in {".html", ".js", ".json", ".svg"}
        )
        assets_rs = (ROOT / "rust" / "src" / "assets.rs").read_text(encoding="utf-8")
        bundle_block = re.search(r"bundle!\((.*?)\);", assets_rs, re.S)
        self.assertIsNotNone(bundle_block, "bundle!(...) block missing in rust/src/assets.rs")
        bundled = sorted(re.findall(r'"([A-Za-z0-9_.-]+\.(?:html|js|json|svg))"', bundle_block.group(1)))
        self.assertEqual(on_disk, bundled, "Every chorastra/*.{html,js,json,svg} file must be listed in rust/src/assets.rs")

        with (ROOT / "pyproject.toml").open("rb") as fh:
            py_ver = tomllib.load(fh)["project"]["version"]
        with (ROOT / "rust" / "Cargo.toml").open("rb") as fh:
            rs_ver = tomllib.load(fh)["package"]["version"]
        self.assertEqual(rs_ver, py_ver)

    def test_cli_commands_all_helps_and_missing_python_refusal(self) -> None:
        real_user_before = _dir_snapshot(_real_user_state_dir())
        repo_state_before = _dir_snapshot(ROOT / ".state")

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe = _copy_standalone(base)
            canary, marker = _make_canary_python(base)
            work = base / "work espacio ñ"
            work.mkdir()

            with (ROOT / "pyproject.toml").open("rb") as fh:
                expected_version = tomllib.load(fh)["project"]["version"]
            cli_spec = json.loads((ROOT / "chorastra" / "cli_commands.json").read_text(encoding="utf-8"))
            top_commands = [
                sub["name"]
                for act in cli_spec["root"]["actions"]
                if act["kind"] == "subparsers"
                for sub in act["subcommands"]
            ]

            for lang in ("en", "es"):
                sandbox = base / f"sb_{lang}"
                sandbox.mkdir()
                # Deliberately omit CHORASTRA_HOME so installed default state dir resolution is tested end-to-end.
                env = _isolated_env(sandbox, home=None, python_cmd=str(canary))
                expected_home = _expected_default_state(env)

                def run(*args: str) -> subprocess.CompletedProcess[str]:
                    return subprocess.run(
                        [str(exe), *args],
                        cwd=work,
                        env=env,
                        stdin=subprocess.DEVNULL,
                        capture_output=True,
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                        timeout=30,
                    )

                r = run("--version")
                self.assertEqual((r.returncode, r.stdout.strip(), r.stderr), (0, f"chorastra {expected_version}", ""))
                self.assertFalse(expected_home.exists(), "--version must not create the data directory")

                for help_args in (("--help",), ("--help", "all")):
                    r = run(*help_args)
                    self.assertEqual((r.returncode, r.stderr), (0, ""), help_args)
                    self.assertIn("chorastra", r.stdout)
                for cmd_name in top_commands:
                    r = run(cmd_name, "--help")
                    self.assertEqual((r.returncode, r.stderr), (0, ""), f"{cmd_name} --help")
                    self.assertIn(f"chorastra {cmd_name}", r.stdout)

                # Configure language (first command that bootstraps expected_home cleanly).
                r = run("settings", "language", lang)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertTrue((expected_home / "config.json").is_file())
                self.assertTrue((expected_home / "chorastra.db").is_file())

                r = run("settings")
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn(lang, r.stdout)

                note_file = work / "guide.md"
                note_file.write_text("Standalone project knowledge note.\n", encoding="utf-8")
                r = run("project", "demo", "--add", str(note_file))
                self.assertEqual(r.returncode, 0, r.stderr)

                r = run("note", "add", "decision", "Standalone binary stores notes cleanly", "--project", "demo")
                self.assertEqual(r.returncode, 0, r.stderr)
                r = run("note", "list", "--project", "demo")
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("Standalone binary stores notes cleanly", r.stdout)

                r = run("search", "Standalone")
                self.assertEqual(r.returncode, 0, r.stderr)

                r = run("today")
                self.assertEqual(r.returncode, 0, r.stderr)

                r = run("backup", "now")
                self.assertEqual(r.returncode, 0, r.stderr)
                r = run("backup")
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn(".zip", r.stdout)

                r = run("check")
                self.assertEqual(r.returncode, 0, r.stderr)

                # An option that still requires Python returns exit code 2 with the catalog message and zero OS errors.
                r = run("--plain", "ui", "--open")
                expected_msg = messages.catalog(lang)["err_python_engine_missing"]
                self.assertEqual(r.returncode, 2, (lang, r.stdout, r.stderr))
                self.assertIn(expected_msg, " ".join(r.stderr.split()))
                for leak in ("os error", "Python could not start", "No such file", "cannot find"):
                    self.assertNotIn(leak, r.stderr)

            self.assertFalse(marker.exists(), "Standalone binary must never spawn Python")

        self.assertEqual(_dir_snapshot(_real_user_state_dir()), real_user_before, "Real user data directory was modified!")
        self.assertEqual(_dir_snapshot(ROOT / ".state"), repo_state_before, "Repo .state directory was modified!")

    def test_ask_against_fake_local_server_standalone(self) -> None:
        _MockOllamaHandler.seen = []
        mock_srv = ThreadingHTTPServer(("127.0.0.1", 0), _MockOllamaHandler)
        mock_thread = threading.Thread(target=mock_srv.serve_forever, daemon=True)
        mock_thread.start()
        self.addCleanup(lambda: (mock_srv.shutdown(), mock_srv.server_close(), mock_thread.join(timeout=5)))
        mock_url = f"http://127.0.0.1:{mock_srv.server_address[1]}"

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe = _copy_standalone(base)
            work = base / "work"
            work.mkdir()

            for lang in ("en", "es"):
                home = base / f"home_{lang}"
                env = _isolated_env(base / f"sb_{lang}", home=home, python_cmd=NO_ENGINE)
                r = subprocess.run([str(exe), "settings", "language", lang], cwd=work, env=env, capture_output=True, text=True, timeout=20)
                self.assertEqual(r.returncode, 0, r.stderr)

                r = subprocess.run(
                    [str(exe), "local-models", "add", "mock:1b", "--url", mock_url, "--style", "ollama", "--name", "mock"],
                    cwd=work,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=20,
                )
                self.assertEqual(r.returncode, 0, r.stderr)

                before_calls = len(_MockOllamaHandler.seen)
                r = subprocess.run(
                    [str(exe), "ask", "Say hello from standalone", "-p", "mock", "--project", "demo", "--session", "s1"],
                    cwd=work,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                self.assertEqual(r.returncode, 0, (lang, r.stdout, r.stderr))
                self.assertIn("Standalone mock reply ok.", r.stdout)
                self.assertEqual(len(_MockOllamaHandler.seen), before_calls + 1)

                r_list = subprocess.run([str(exe), "list"], cwd=work, env=env, capture_output=True, text=True, timeout=20)
                self.assertEqual(r_list.returncode, 0, r_list.stderr)
                self.assertIn("Say hello from standalone", r_list.stdout)

    def test_standalone_app_assets_match_repository_byte_for_byte_and_no_python(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe = _copy_standalone(base)
            canary, marker = _make_canary_python(base)
            work = base / "work"
            work.mkdir()

            with (ROOT / "pyproject.toml").open("rb") as fh:
                expected_version = tomllib.load(fh)["project"]["version"]

            for lang in ("en", "es"):
                home_rs = base / f"rs_{lang}"
                home_py = base / f"py_{lang}"
                for h in (home_rs, home_py):
                    h.mkdir()
                    (h / "config.json").write_text(json.dumps({"language": lang, "quota_auto_s": 0}), encoding="utf-8")

                env_rs = _isolated_env(base / f"sb_{lang}", home=home_rs, python_cmd=str(canary))
                proc_rs, url_rs, tok_rs = _start_standalone_ui(exe, env_rs, work)
                self.addCleanup(_stop_proc, proc_rs)

                py_srv, py_url = ui.make_server(0, home_py)
                py_base = py_url.split("/#")[0]
                py_thread = threading.Thread(target=py_srv.serve_forever, daemon=True)
                py_thread.start()
                self.addCleanup(lambda s=py_srv, t=py_thread: (s.shutdown(), s.server_close(), t.join(timeout=5)))

                def clean_headers(hdrs: dict[str, str]) -> dict[str, str]:
                    return {k: v for k, v in hdrs.items() if k not in IGNORED}

                # Every public page and static asset must match repository Python byte-for-byte with identical headers.
                for route in ("/", "/messages.js", *ui.STATIC_ASSETS):
                    with self.subTest(lang=lang, route=route):
                        st_py, body_py, hdr_py = http_request(py_base, route, timeout=15)
                        st_rs, body_rs, hdr_rs = http_request(url_rs, route, timeout=15)
                        self.assertEqual((st_rs, body_rs, clean_headers(hdr_rs)), (st_py, body_py, clean_headers(hdr_py)))

                # Classic page matches byte-for-byte once the random per-request CSP nonce is normalized.
                st_py, body_py, hdr_py = http_request(py_base, "/clasica", timeout=15)
                st_rs, body_rs, hdr_rs = http_request(url_rs, "/clasica", timeout=15)
                self.assertEqual((st_rs, st_py), (200, 200))
                nonce_py = hdr_py["content-security-policy"].split("'nonce-")[1].split("'")[0]
                nonce_rs = hdr_rs["content-security-policy"].split("'nonce-")[1].split("'")[0]
                self.assertEqual(body_rs.replace(nonce_rs.encode(), b"NONCE"), body_py.replace(nonce_py.encode(), b"NONCE"))
                self.assertEqual(
                    clean_headers(hdr_rs)["content-security-policy"].replace(nonce_rs, "NONCE"),
                    clean_headers(hdr_py)["content-security-policy"].replace(nonce_py, "NONCE"),
                )

                # Non-served internal JSON/Python files must NEVER be served.
                for forbidden in ("/messages_en.json", "/messages_es.json", "/commands.json", "/cli_commands.json", "/__init__.py"):
                    st, _, _ = http_request(url_rs, forbidden, token=tok_rs, timeout=10)
                    self.assertEqual(st, 404, f"{forbidden} must not be served")

                # Authenticated API routes work natively without Python.
                self.assertEqual(http_json(url_rs, "/api/app-status", token=tok_rs), (200, {"ready": True, "error": ""}))
                self.assertEqual(http_json(url_rs, "/api/state", token=tok_rs)[0], 200)
                self.assertEqual(http_json(url_rs, "/api/today", token=tok_rs)[0], 200)
                self.assertEqual(http_json(url_rs, "/api/commands", token=tok_rs)[0], 200)
                st_cfg, cfg_payload = http_json(url_rs, "/api/settings?project=general", token=tok_rs)
                self.assertEqual((st_cfg, cfg_payload["version"]), (200, expected_version))

                # Repo-optional checks work natively without a checkout.
                st_chk, chk_payload = http_json(url_rs, "/api/checks", method="POST", token=tok_rs, body={"project": "general"})
                self.assertEqual((st_chk, chk_payload["configured"]), (200, False))

                # A request that still needs Python returns 503 with the catalog message and NEVER spawns Python.
                st_fw, fw_payload = http_json(url_rs, "/api/context", method="POST", token=tok_rs, body={"project": "web", "mode": "plan", "prompt": "@diff"})
                self.assertEqual(st_fw, 503)
                self.assertEqual(fw_payload["error"], messages.catalog(lang)["err_python_engine_missing"])
                self.assertEqual(http_json(url_rs, "/api/app-status", token=tok_rs), (200, {"ready": True, "error": ""}))

                # Server-launched commands (e.g. /api/memory) work with a valid working directory outside the repo.
                st_mem, mem_payload = http_json(
                    url_rs, "/api/memory", method="POST", token=tok_rs,
                    body={"action": "add", "project": "demo", "kind": "decision", "text": "Saved via standalone app"},
                )
                self.assertEqual(st_mem, 200, mem_payload)

                _stop_proc(proc_rs)

            self.assertFalse(marker.exists(), "Standalone app server must never spawn Python")

            # Disk override check: when CHORASTRA_ENGINE points to a package folder, edits on disk show immediately.
            override_root = base / "dev_override"
            shutil.copytree(ROOT / "chorastra", override_root / "chorastra", ignore=shutil.ignore_patterns("__pycache__"))
            custom_js = b"// live disk edit check\n"
            (override_root / "chorastra" / "ui_sky.js").write_bytes(custom_js)
            home_dev = base / "dev_home"
            home_dev.mkdir()
            (home_dev / "config.json").write_text(json.dumps({"language": "en", "quota_auto_s": 0}), encoding="utf-8")
            env_dev = _isolated_env(base / "sb_dev", home=home_dev, python_cmd=NO_ENGINE, extra={"CHORASTRA_ENGINE": str(override_root)})
            proc_dev, url_dev, _ = _start_standalone_ui(exe, env_dev, work)
            self.addCleanup(_stop_proc, proc_dev)
            st_dev, body_dev, _ = http_request(url_dev, "/ui_sky.js", timeout=10)
            self.assertEqual((st_dev, body_dev), (200, custom_js))
            _stop_proc(proc_dev)

    def test_python_and_standalone_rust_share_data_folders_both_ways(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe = _copy_standalone(base)
            work = base / "work"
            work.mkdir()

            # Direction 1: data folder created by Python -> opened & extended by standalone Rust.
            py_home = base / "from_python"
            py_home.mkdir()
            policy.load_config(py_home)
            py_store = Store(py_home / "chorastra.db")
            py_store.add_note("decision", "Created by Python store", project="demo")
            tid, [aid] = py_store.create_task("ask", "Python question", [{"provider": "fake", "simulated": True}], meta={"project": "demo", "session": "s1"})
            py_store.claim(aid)
            py_store.attempt_finish(aid, "succeeded", output="Python answer")

            env_rs = _isolated_env(base / "sb1", home=py_home, python_cmd=NO_ENGINE)
            for argv, expected in (
                (["show", tid], "Python answer"),
                (["note", "list", "--project", "demo"], "Created by Python store"),
                (["search", "Python"], "Python"),
                (["today"], ""),
            ):
                r = subprocess.run([str(exe), *argv], cwd=work, env=env_rs, capture_output=True, text=True, timeout=20)
                self.assertEqual(r.returncode, 0, (argv, r.stderr))
                if expected:
                    self.assertIn(expected, r.stdout)
            r = subprocess.run([str(exe), "note", "add", "next", "Added by standalone Rust", "--project", "demo"], cwd=work, env=env_rs, capture_output=True, text=True, timeout=20)
            self.assertEqual(r.returncode, 0, r.stderr)
            py_notes = [row["text"] for row in Store(py_home / "chorastra.db").query("SELECT text FROM notes ORDER BY id")]
            self.assertEqual(py_notes, ["Created by Python store", "Added by standalone Rust"])

            # Direction 2: data folder created from scratch by standalone Rust -> opened cleanly by Python.
            rs_home = base / "from_rust"
            env_rs2 = _isolated_env(base / "sb2", home=rs_home, python_cmd=NO_ENGINE)
            for argv in (
                ["settings", "language", "es"],
                ["note", "add", "rule", "Created by standalone Rust", "--project", "demo"],
                ["template", "add", "Greet", "Hello {{name}}", "--project", "demo"],
                ["backup", "now"],
            ):
                r = subprocess.run([str(exe), *argv], cwd=work, env=env_rs2, capture_output=True, text=True, timeout=20)
                self.assertEqual(r.returncode, 0, (argv, r.stderr))

            cfg = policy.load_config(rs_home)
            self.assertEqual(cfg["language"], "es")
            store2 = Store(rs_home / "chorastra.db")
            self.assertEqual([row["text"] for row in store2.query("SELECT text FROM notes")], ["Created by standalone Rust"])
            self.assertEqual([row["name"] for row in store2.query("SELECT name FROM project_templates")], ["Greet"])
            old_home = os.environ.get("CHORASTRA_HOME")
            os.environ["CHORASTRA_HOME"] = str(rs_home)
            try:
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(cli.main(["today"]), 0)
            finally:
                if old_home is None:
                    os.environ.pop("CHORASTRA_HOME", None)
                else:
                    os.environ["CHORASTRA_HOME"] = old_home

    def test_two_standalone_copies_concurrently_sharing_same_data_folder(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe_a = _copy_standalone(base, "copy one á")
            exe_b = _copy_standalone(base, "copy two é")
            shared_home = base / "shared home ñ"
            work = base / "work"
            work.mkdir()
            env = _isolated_env(base / "sb_conc", home=shared_home, python_cmd=NO_ENGINE)

            # Initialize once so both copies hit the same SQLite WAL database simultaneously.
            r0 = subprocess.run([str(exe_a), "settings", "language", "en"], cwd=work, env=env, capture_output=True, text=True, timeout=20)
            self.assertEqual(r0.returncode, 0, r0.stderr)

            def write_note(idx: int) -> subprocess.CompletedProcess[str]:
                prog = exe_a if idx % 2 == 0 else exe_b
                return subprocess.run(
                    [str(prog), "note", "add", "evidence", f"Concurrent note {idx}", "--project", "demo"],
                    cwd=work,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=30,
                )

            with ThreadPoolExecutor(6) as pool:
                results = list(pool.map(write_note, range(12)))
            for idx, res in enumerate(results):
                self.assertEqual(res.returncode, 0, (idx, res.stderr))

            notes = [row["text"] for row in Store(shared_home / "chorastra.db").query("SELECT text FROM notes")]
            self.assertEqual(set(notes), {f"Concurrent note {i}" for i in range(12)})

            # Also run two standalone app servers concurrently against the same data folder.
            proc_a, url_a, tok_a = _start_standalone_ui(exe_a, env, work)
            try:
                proc_b, url_b, tok_b = _start_standalone_ui(exe_b, env, work)
                try:
                    self.assertNotEqual(urlsplit(url_a).port, urlsplit(url_b).port)
                    st_a, _ = http_json(url_a, "/api/memory", method="POST", token=tok_a, body={"action": "add", "project": "demo", "kind": "next", "text": "From server A"})
                    self.assertEqual(st_a, 200)
                    st_b, state_b = http_json(url_b, "/api/state", token=tok_b)
                    self.assertEqual(st_b, 200)
                    self.assertIn("From server A", [n["text"] for n in state_b["notes"]])
                finally:
                    _stop_proc(proc_b)
            finally:
                _stop_proc(proc_a)


if __name__ == "__main__":
    unittest.main()
