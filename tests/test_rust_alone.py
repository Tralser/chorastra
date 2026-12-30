"""The program works by itself: one file, without the source tree and without Python."""
from __future__ import annotations

from tests import support_expected, support_pages  # first, because it settles the clock

from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import threading
import time
import tomllib
import unittest
from urllib.parse import urlsplit

from tests.example_data import ROOT, RUST, Store
from tests.test_rust_server import IGNORED, NO_PYTHON, http_json, http_request

BIN_NAME = "chorastra.exe" if os.name == "nt" else "chorastra"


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


def _isolated_env(sandbox: Path, *, home: Path | None = None, python: str = NO_PYTHON, extra: dict[str, str] | None = None) -> dict[str, str]:
    """Build an isolated environment with no repo path, no Python, and temporary user data folders."""
    drop_exact = {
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
    env["CHORASTRA_PYTHON"] = python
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

    def test_every_asset_is_in_the_program(self) -> None:
        pkg = ROOT / "rust" / "assets"
        on_disk = sorted(
            p.name
            for p in pkg.iterdir()
            if p.is_file() and p.suffix in {".html", ".js", ".json", ".svg"}
        )
        assets_rs = (ROOT / "rust" / "src" / "assets.rs").read_text(encoding="utf-8")
        bundle_block = re.search(r"bundle!\((.*?)\);", assets_rs, re.S)
        self.assertIsNotNone(bundle_block, "bundle!(...) block missing in rust/src/assets.rs")
        bundled = sorted(re.findall(r'"([A-Za-z0-9_.-]+\.(?:html|js|json|svg))"', bundle_block.group(1)))
        self.assertEqual(on_disk, bundled, "Every file of rust/assets must be listed in rust/src/assets.rs")

    def test_cli_commands_and_all_helps(self) -> None:
        real_user_before = _dir_snapshot(_real_user_state_dir())
        repo_state_before = _dir_snapshot(ROOT / ".state")

        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe = _copy_standalone(base)
            canary, marker = _make_canary_python(base)
            work = base / "work espacio ñ"
            work.mkdir()

            with (ROOT / "rust" / "Cargo.toml").open("rb") as fh:
                expected_version = tomllib.load(fh)["package"]["version"]
            cli_spec = json.loads((ROOT / "rust" / "assets" / "cli_commands.json").read_text(encoding="utf-8"))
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
                env = _isolated_env(sandbox, home=None, python=str(canary))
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
                env = _isolated_env(base / f"sb_{lang}", home=home, python=NO_PYTHON)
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

    def test_the_pages_are_the_ones_of_the_repository_and_python_is_never_started(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe = _copy_standalone(base)
            canary, marker = _make_canary_python(base)
            work = base / "work"
            work.mkdir()

            with (ROOT / "rust" / "Cargo.toml").open("rb") as fh:
                expected_version = tomllib.load(fh)["package"]["version"]

            for lang in ("en", "es"):
                home = base / f"home_{lang}"
                home.mkdir()
                (home / "config.json").write_text(json.dumps({"language": lang, "quota_auto_s": 0}), encoding="utf-8")

                env = _isolated_env(base / f"sb_{lang}", home=home, python=str(canary))
                proc, url, tok = _start_standalone_ui(exe, env, work)
                self.addCleanup(_stop_proc, proc)

                def clean_headers(hdrs: dict[str, str]) -> dict[str, str]:
                    return {k: v for k, v in hdrs.items() if k not in IGNORED}

                # Every public page and static asset must match the files of the repository byte for byte.
                for route in support_pages.ROUTES:
                    with self.subTest(lang=lang, route=route):
                        status, body, headers = http_request(url, route, timeout=15)
                        status, body, headers = support_pages.without_the_files(route, lang, (status, body, clean_headers(headers)))
                        self.assertEqual(status, 200)
                        self.assertIn("no-store", headers["cache-control"])
                        self.assertTrue(body.startswith("globalThis.") if route == "/messages.js" else body == "<the file>", body[:300])

                # Internal files must NEVER be served.
                for forbidden in ("/messages_en.json", "/messages_es.json", "/commands.json", "/cli_commands.json", "/__init__.py"):
                    st, _, _ = http_request(url, forbidden, token=tok, timeout=10)
                    self.assertEqual(st, 404, f"{forbidden} must not be served")

                # Authenticated API routes work without Python.
                self.assertEqual(http_json(url, "/api/state", token=tok)[0], 200)
                self.assertEqual(http_json(url, "/api/today", token=tok)[0], 200)
                self.assertEqual(http_json(url, "/api/commands", token=tok)[0], 200)
                st_cfg, cfg_payload = http_json(url, "/api/settings?project=general", token=tok)
                self.assertEqual((st_cfg, cfg_payload["version"]), (200, expected_version))

                # Repo-optional checks work without a checkout.
                st_chk, chk_payload = http_json(url, "/api/checks", method="POST", token=tok, body={"project": "general"})
                self.assertEqual((st_chk, chk_payload["configured"]), (200, False))

                # A mention that cannot be read is told in the answer.
                st_fw, fw_payload = http_json(url, "/api/context", method="POST", token=tok, body={"project": "web", "mode": "plan", "prompt": "@diff"})
                self.assertEqual(st_fw, 200, fw_payload)

                # Server-launched commands (e.g. /api/memory) work with a valid working directory outside the repo.
                st_mem, mem_payload = http_json(
                    url, "/api/memory", method="POST", token=tok,
                    body={"action": "add", "project": "demo", "kind": "decision", "text": "Saved via standalone app"},
                )
                self.assertEqual(st_mem, 200, mem_payload)

                _stop_proc(proc)

            self.assertFalse(marker.exists(), "Standalone app server must never spawn Python")


    def test_two_standalone_copies_concurrently_sharing_same_data_folder(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            exe_a = _copy_standalone(base, "copy one á")
            exe_b = _copy_standalone(base, "copy two é")
            shared_home = base / "shared home ñ"
            work = base / "work"
            work.mkdir()
            env = _isolated_env(base / "sb_conc", home=shared_home, python=NO_PYTHON)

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
