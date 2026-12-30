"""Stdlib-only harness for black-box tests (never imports chorastra)."""
from __future__ import annotations

import json
import os
import re
import shlex
import socket
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

BOOT_URL_RE = re.compile(r"(http://127\.0\.0\.1:\d+)/#code=([\w-]+)")
TASK_ID_RE = re.compile(r"\b(T-\d{8}-\d{6}-[0-9a-f]{6})\b")


def command_prefix() -> list[str]:
    """The program that is tested: the one that CHORASTRA_BIN names, or the one built from this folder."""
    raw = (os.environ.get("CHORASTRA_BIN") or "").strip()
    if not raw:
        built = Path(__file__).resolve().parents[2] / "rust" / "target" / "release" / "chorastra"
        return [str(built.with_suffix(".exe") if os.name == "nt" else built)]
    if os.path.exists(raw):
        return [raw]
    return shlex.split(raw, posix=(os.name != "nt"))


def free_port() -> int:
    for _ in range(20):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind(("127.0.0.1", 0))
            port = int(sock.getsockname()[1])
            if port != 8080:
                return port
    raise RuntimeError("Could not allocate a free loopback port")


def base_env(home: Path) -> dict[str, str]:
    env = dict(os.environ)
    env["CHORASTRA_HOME"] = str(home)
    env["CHORASTRA_FICHA_AUTO"] = "0"
    env["NO_COLOR"] = "1"
    env["PYTHONUNBUFFERED"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    return env


def run_cli(home: Path, *args: str, timeout: float = 30.0) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [*command_prefix(), *args],
        env=base_env(home),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdin=subprocess.DEVNULL,
        timeout=timeout,
    )


def init_git_repo(path: Path, files: dict[str, str]) -> None:
    path.mkdir(parents=True, exist_ok=True)
    for rel, content in files.items():
        dst = path / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(content, encoding="utf-8", newline="\n")
    subprocess.run(["git", "init", "-q"], cwd=path, check=True)
    subprocess.run(
        ["git", "-c", "user.name=bb", "-c", "user.email=bb@localhost", "add", "-A"],
        cwd=path, check=True,
    )
    subprocess.run(
        ["git", "-c", "user.name=bb", "-c", "user.email=bb@localhost",
         "-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"],
        cwd=path, check=True,
    )


def db_query(home: Path, sql: str, params: tuple = ()) -> list[dict]:
    db = home / "chorastra.db"
    conn = sqlite3.connect(db)
    conn.row_factory = sqlite3.Row
    try:
        return [dict(row) for row in conn.execute(sql, params).fetchall()]
    finally:
        conn.close()


def http_request(
    base_url: str,
    path: str,
    *,
    method: str | None = None,
    token: str | None = None,
    body: dict | bytes | None = None,
    headers: dict[str, str] | None = None,
    timeout: float = 10.0,
) -> tuple[int, bytes, dict[str, str]]:
    hdrs: dict[str, str] = {}
    if token is not None:
        hdrs["X-Chorastra-Token"] = token
    data: bytes | None = None
    if isinstance(body, dict):
        data = json.dumps(body).encode("utf-8")
        hdrs["Content-Type"] = "application/json"
    elif body is not None:
        data = body
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(
        base_url + path,
        data=data,
        headers=hdrs,
        method=method or ("POST" if data is not None else "GET"),
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, resp.read(), {k.lower(): v for k, v in resp.headers.items()}
    except urllib.error.HTTPError as err:
        return err.code, err.read(), {k.lower(): v for k, v in err.headers.items()}


def http_json(
    base_url: str,
    path: str,
    *,
    method: str | None = None,
    token: str | None = None,
    body: dict | None = None,
    headers: dict[str, str] | None = None,
    timeout: float = 10.0,
) -> tuple[int, dict | list | None]:
    code, raw, _ = http_request(
        base_url, path, method=method, token=token, body=body, headers=headers, timeout=timeout,
    )
    try:
        return code, json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return code, None


def start_ui_server(home: Path, *, timeout: float = 15.0) -> tuple[subprocess.Popen[str], str, str, str]:
    """Start `chorastra ui` on a free loopback port and exchange its one-time code."""
    port = free_port()
    proc = subprocess.Popen(
        [*command_prefix(), "ui", "--port", str(port)],
        env=base_env(home),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdin=subprocess.DEVNULL,
    )
    deadline = time.monotonic() + timeout
    base_url = ""
    boot_code = ""
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            err = proc.stderr.read() if proc.stderr else ""
            raise RuntimeError(f"ui server exited early ({proc.returncode}): {err}")
        line = proc.stdout.readline() if proc.stdout else ""
        match = BOOT_URL_RE.search(line)
        if match:
            base_url, boot_code = match.group(1), match.group(2)
            break
    if not base_url:
        proc.terminate()
        proc.wait(timeout=5)
        raise RuntimeError("Timed out waiting for ui server startup URL")
    code, payload = http_json(base_url, "/api/auth/exchange", method="POST", body={"code": boot_code})
    if code != 200 or not isinstance(payload, dict) or not payload.get("token"):
        proc.terminate()
        proc.wait(timeout=5)
        raise RuntimeError(f"Auth exchange failed: {code} {payload}")
    return proc, base_url, boot_code, str(payload["token"])


class MockOllamaServer:
    """Minimal loopback Ollama stub for black-box local agent testing."""

    def __init__(self, reply_text: str | object):
        self.reply_text = reply_text
        self.server: ThreadingHTTPServer | None = None
        self.thread: threading.Thread | None = None
        self.url = ""

    def __enter__(self) -> "MockOllamaServer":
        reply_spec = self.reply_text

        class _Handler(BaseHTTPRequestHandler):
            def log_message(self, _fmt, *_args):
                return

            def do_GET(self):
                if self.path == "/api/tags":
                    body = json.dumps({"models": [{"name": "bb-model:1b"}]}).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                self.send_response(404)
                self.end_headers()

            def do_POST(self):
                length = int(self.headers.get("Content-Length") or "0")
                raw = self.rfile.read(length) if length else b"{}"
                req = json.loads(raw.decode("utf-8") or "{}")
                msgs = req.get("messages") or []
                prompt = str((msgs[-1] or {}).get("content") or "") if msgs else ""
                reply_text = reply_spec(prompt) if callable(reply_spec) else str(reply_spec)
                if req.get("stream"):
                    chunk = json.dumps({"message": {"role": "assistant", "content": reply_text}, "done": False}) + "\n"
                    final = json.dumps({
                        "message": {"role": "assistant", "content": ""},
                        "done": True,
                        "prompt_eval_count": 10,
                        "eval_count": 12,
                    }) + "\n"
                    payload = (chunk + final).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/x-ndjson")
                else:
                    payload = json.dumps({
                        "message": {"role": "assistant", "content": reply_text},
                        "done": True,
                        "prompt_eval_count": 10,
                        "eval_count": 12,
                    }).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        port = free_port()
        self.server = ThreadingHTTPServer(("127.0.0.1", port), _Handler)
        self.url = f"http://127.0.0.1:{port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        if self.server:
            self.server.shutdown()
            self.server.server_close()


def clean_up(folder, patience: float = 15) -> None:
    """Delete a temporary folder. The helper of a server that was stopped may still be ending what it was writing."""
    until = time.monotonic() + patience
    while True:
        try:
            return folder.cleanup()
        except OSError:
            if time.monotonic() > until:
                raise
            time.sleep(0.1)
