"""Keeps the window origin and session alive while a child server is replaced."""
from __future__ import annotations

import http.client
import json
import queue
import secrets
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from urllib.parse import urlsplit

from . import messages
from .ui import FORBIDDEN_PORTS, ROOT, Handler, LoopbackServer, consume_boot_code, issue_boot_code


class Incarnation:
    def __init__(self, home: Path):
        self.home = home
        self.token = secrets.token_urlsafe(24)
        self.lock = threading.Lock()
        self.proc = None
        self.port = None
        self.error = ""

    def stop(self):
        self.port = None
        proc, self.proc = self.proc, None
        if proc:
            if proc.poll() is None:
                proc.terminate()
            proc.wait()

    def start(self):
        with self.lock:
            self.stop()
            self.error = ""
            with tempfile.TemporaryFile() as errors:
                try:
                    self.proc = proc = subprocess.Popen(
                        [sys.executable, "-B", "-m", "chorastra.app_worker"], cwd=ROOT,
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors,
                        text=True, encoding="utf-8",
                        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
                    with proc.stdin:
                        proc.stdin.write(json.dumps({"home": str(self.home), "token": self.token}) + "\n")
                    ready = queue.Queue(maxsize=1)

                    def read_ready():
                        with proc.stdout:
                            ready.put(proc.stdout.readline())

                    threading.Thread(target=read_ready, daemon=True).start()
                    port = json.loads(ready.get(timeout=15))["port"]
                    if type(port) is not int or not 1 <= port <= 65535 or port in FORBIDDEN_PORTS:
                        raise ValueError(messages.text("err_app_port"))
                    self.port = port
                except (OSError, ValueError, KeyError, queue.Empty) as exc:
                    self.stop()
                    size = errors.seek(0, 2)
                    errors.seek(max(0, size - 4096))
                    lines = errors.read().decode("utf-8", "replace").splitlines()
                    self.error = (lines[-1] if lines else str(exc) or messages.text("err_app_timeout"))[:400]


class Proxy(Handler):
    def do_GET(self):
        if not self._host_ok():
            return self._send(421, {"error": messages.text("err_host")})
        if not self._origin_ok():
            return self._send(403, {"error": messages.text("err_origin")})
        self.forward()

    def do_POST(self):
        if not self._host_ok():
            return self._send(421, {"error": messages.text("err_host")})
        if not self._origin_ok():
            self.close_connection = True
            return self._send(403, {"error": messages.text("err_origin")})
        path = urlsplit(self.path).path
        if path == "/api/auth/exchange":
            return self._exchange_auth_code()
        if not self._token_ok():
            self.close_connection = True
            return self._send(403, {"error": messages.text("err_app_session")})
        try:
            size = int(self.headers.get("Content-Length", 0))
        except ValueError:
            size = -1
        if not 0 <= size <= 20 * 1024 * 1024:
            self.close_connection = True
            return self._send(413, {"error": messages.text("err_body_size")})
        self.forward(self.rfile.read(size))

    def forward(self, body=None):
        worker = self.server.worker
        if not self._host_ok():
            return self._send(421, {"error": messages.text("err_host")})
        path = urlsplit(self.path).path
        if (path.startswith("/api/") or body is not None) and not self._token_ok():
            return self._send(403, {"error": messages.text("err_app_session")})
        if path == "/api/app-status" and self.command == "GET":
            return self._send(200, {"ready": worker.port is not None, "error": worker.error})
        if path == "/api/app-retry" and self.command == "POST":
            if worker.error and worker.port is None:
                worker.start()
            return self._send(200, {"ready": worker.port is not None, "error": worker.error})
        if worker.port is None:
            return self._send(503, {"error": worker.error or messages.text("err_app_restarting")})
        connection = http.client.HTTPConnection("127.0.0.1", worker.port, timeout=3620)
        allowed_headers = ("X-Chorastra-Token", "Content-Type", "X-Nombre") if path == "/api/attach" else (
            "X-Chorastra-Token", "Content-Type")
        headers = {key: self.headers[key] for key in allowed_headers if key in self.headers}
        try:
            connection.request(self.command, self.path, body, headers)
            response = connection.getresponse()
            payload = response.read()
        except (OSError, http.client.HTTPException):
            if worker.proc and worker.proc.poll() is not None:
                worker.port = None
                worker.error = messages.text("err_app_closed")
            return self._send(503, {"error": worker.error or messages.text("err_server_down")})
        finally:
            connection.close()
        if path == "/api/app-restart" and response.status == 200 and json.loads(payload).get("restart") is True:
            worker.start()
            return self._send(200, {"ready": worker.port is not None, "error": worker.error})
        self.send_response(response.status)
        for key in (
            "Content-Type", "Cache-Control", "Content-Security-Policy",
            "X-Content-Type-Options", "Content-Disposition",
            "Cross-Origin-Resource-Policy", "Referrer-Policy",
        ):
            if value := response.getheader(key):
                self.send_header(key, value)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def spawn(port: int, home: Path):
    if port in FORBIDDEN_PORTS:
        raise SystemExit(messages.text("err_port", port=port))
    server = LoopbackServer(("127.0.0.1", port), Proxy)
    worker = Incarnation(home)
    server.worker = worker
    try:
        worker.start()
        if worker.port is None:
            raise OSError(worker.error)
        port = server.server_address[1]
        server.allowed_hosts = {f"127.0.0.1:{port}", f"localhost:{port}"}
        server.home = home
        server.token = worker.token
        server.boot_codes = {}
        server.boot_lock = threading.Lock()
        return server, f"http://127.0.0.1:{port}/#code={issue_boot_code(server)}"
    except BaseException:
        worker.stop()
        server.server_close()
        raise
