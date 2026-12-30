"""Local web interface. Loopback only, no external dependencies. Actions invoke the same CLI, so
policy (admission, account, reserve, effort) is identical to the terminal.

Security: listens on 127.0.0.1 and rejects foreign Host (DNS rebinding), foreign Origin, and cross-site
Sec-Fetch-Site headers. Every /api route requires the random session token; startup URLs carry only a
short-lived, single-use bootstrap code (`#code=`) exchanged once via `POST /api/auth/exchange`. Another
local user or process reaching the port cannot read tasks or spend quota without that token.
"""
from __future__ import annotations

import json
import os
import re
import secrets
import socket
import sqlite3
import stat
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlparse, urlsplit

from .policy import database_path
from . import adapters as ad
from . import later, messages, ui_cmds, ui_routes
from .keeper import Keeper
from .policy import PolicyError, clock_shift, load_config, state_home
from .store import Store
from .ui_actions import (
    IMAGE_EXT,
    PROVIDER_RE,
    ask_argv,
    image_paths,
    save_attachment,
    save_image,
    settings_get,
    settings_post,
)
from .ui_state import (
    LocalReadiness,
    STREAM_MAX,
    apply_project_init,
    ask_stream,
    estimate_context_providers,
    metrics_payload,
    project_init_payload,
    state,
)

ROOT = Path(__file__).resolve().parent.parent
PAGE = Path(__file__).with_name("ui_v2.html")           # the desktop layout
CORE_JS = Path(__file__).with_name("ui_core.js")
SKY_JS = Path(__file__).with_name("ui_sky.js")          # chosen colors, applied before the first paint
SCORE_JS = Path(__file__).with_name("ui_score.js")
CHAT_JS = Path(__file__).with_name("ui_chat.js")
MODES_JS = Path(__file__).with_name("ui_modes.js")
PANELS_JS = Path(__file__).with_name("ui_panels.js")
PROJECT_JS = Path(__file__).with_name("ui_project.js")
SETTINGS_JS = Path(__file__).with_name("ui_settings.js")
TEMPLATES_JS = Path(__file__).with_name("ui_templates.js")
MODEL_PREFERENCES_JS = Path(__file__).with_name("ui_model_preferences.js")
COMPACTION_JS = Path(__file__).with_name("ui_compaction.js")
DUEL_JS = Path(__file__).with_name("ui_duel.js")
LATER_JS = Path(__file__).with_name("ui_later.js")
DRAFTS_JS = Path(__file__).with_name("ui_drafts.js")
TODAY_JS = Path(__file__).with_name("ui_today.js")
V2_JS = Path(__file__).with_name("ui_v2.js")
V2_SCRIPTS = (SKY_JS, CORE_JS, SCORE_JS, CHAT_JS, MODES_JS, PANELS_JS, PROJECT_JS, SETTINGS_JS, TEMPLATES_JS, MODEL_PREFERENCES_JS, COMPACTION_JS,
              DUEL_JS, LATER_JS, DRAFTS_JS, TODAY_JS, V2_JS)
CLASSIC = Path(__file__).with_name("ui_page.html")      # classic "Console" layout, kept at /clasica as fallback
FAVICON = Path(__file__).with_name("ui_favicon.svg")   # "Orbit" logo, static and data-free
REVIEW_JS = Path(__file__).with_name("ui_review.js")
PALETTE_JS = Path(__file__).with_name("ui_palette.js")   # action palette (Ctrl+K)
MD_JS = Path(__file__).with_name("ui_md.js")              # safe markdown rendering (no innerHTML)
DEFAULT_PORT = 18800
FORBIDDEN_PORTS = {8080}                 # reserved by the user

STATIC_ASSETS = {
    "/ui_core.js": (CORE_JS, "text/javascript; charset=utf-8"),
    "/ui_sky.js": (SKY_JS, "text/javascript; charset=utf-8"),
    "/ui_score.js": (SCORE_JS, "text/javascript; charset=utf-8"),
    "/ui_chat.js": (CHAT_JS, "text/javascript; charset=utf-8"),
    "/ui_modes.js": (MODES_JS, "text/javascript; charset=utf-8"),
    "/ui_panels.js": (PANELS_JS, "text/javascript; charset=utf-8"),
    "/ui_project.js": (PROJECT_JS, "text/javascript; charset=utf-8"),
    "/ui_settings.js": (SETTINGS_JS, "text/javascript; charset=utf-8"),
    "/ui_templates.js": (TEMPLATES_JS, "text/javascript; charset=utf-8"),
    "/ui_model_preferences.js": (MODEL_PREFERENCES_JS, "text/javascript; charset=utf-8"),
    "/ui_compaction.js": (COMPACTION_JS, "text/javascript; charset=utf-8"),
    "/ui_duel.js": (DUEL_JS, "text/javascript; charset=utf-8"),
    "/ui_later.js": (LATER_JS, "text/javascript; charset=utf-8"),
    "/ui_drafts.js": (DRAFTS_JS, "text/javascript; charset=utf-8"),
    "/ui_today.js": (TODAY_JS, "text/javascript; charset=utf-8"),
    "/v2.js": (V2_JS, "text/javascript; charset=utf-8"),
    "/favicon.svg": (FAVICON, "image/svg+xml"),
    "/review.js": (REVIEW_JS, "text/javascript; charset=utf-8"),
    "/palette.js": (PALETTE_JS, "text/javascript; charset=utf-8"),
    "/md.js": (MD_JS, "text/javascript; charset=utf-8"),
}

__all__ = [
    "ROOT", "PAGE", "SKY_JS", "CORE_JS", "SCORE_JS", "CHAT_JS", "PANELS_JS", "PROJECT_JS", "SETTINGS_JS",
    "V2_JS", "V2_SCRIPTS", "CLASSIC", "FAVICON", "REVIEW_JS", "PALETTE_JS", "MD_JS",
    "DEFAULT_PORT", "FORBIDDEN_PORTS", "PROVIDER_RE", "STREAM_MAX", "IMAGE_EXT",
    "state", "ask_argv", "settings_get", "settings_post", "save_attachment", "ask_stream",
    "save_image", "image_paths", "project_init_payload", "apply_project_init",
    "estimate_context_providers", "metrics_payload",
    "Handler", "LoopbackServer", "issue_boot_code", "consume_boot_code",
    "make_server", "start_quota_reader", "serve",
]


def child_env(server) -> dict:
    return {**os.environ, "CHORASTRA_HOME": str(server.home)}       # same state directory as the web view


def _refused(server, child, asking: bool) -> int | None:
    """The exit code of a command that ended at once. A question that is already recorded will not be refused."""
    recorded = "SELECT 1 FROM attempts WHERE owner_pid=? AND started_at>?"
    store, started = Store(database_path(server.home)) if asking else None, time.time() - 1
    for _ in range(50):
        try:
            return child.wait(timeout=0.05)
        except subprocess.TimeoutExpired:
            if store and store.query(recorded, (child.pid, started)):
                break
    return None


_OWN_LOG_RE = re.compile(r"^ui-ask-[0-9a-f]{16}\.log$")
_LOG_MAX = 262_144
_LOG_KEPT = 65_536
_STALE_LOG_S = 86_400
_COMMON_LOG_LOCK = threading.Lock()


def _create_own_log(home: Path) -> tuple[Path, int]:
    """Create a fresh private stderr log file for one command without reusing an existing name."""
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    if hasattr(os, "O_BINARY"):
        flags |= os.O_BINARY
    for _ in range(32):
        path = home / f"ui-ask-{secrets.token_hex(8)}.log"
        try:
            return path, os.open(path, flags, 0o600)
        except FileExistsError:
            continue
    raise FileExistsError(home / "ui-ask.log")


def _read_reason(own: Path, rc: int, home: Path) -> str:
    """Extract the refusal reason solely from the command's own stderr log."""
    try:
        tail = own.read_bytes().decode("utf-8", "replace")
    except OSError:
        tail = ""
    lines = [x for x in tail.splitlines() if x.strip() and not x.startswith("warning")]
    return (lines[-1] if lines else messages.text("err_command_code", home=home, code=rc))[:500]


def _append_common_log(home: Path, data: bytes) -> None:
    """Trim `ui-ask.log` when over limit and append `data` in a single write."""
    with _COMMON_LOG_LOCK:
        common = home / "ui-ask.log"
        try:
            if common.exists() and common.stat().st_size > _LOG_MAX:
                common.write_bytes(common.read_bytes()[-_LOG_KEPT:])
        except OSError:
            pass
        if not data:
            return
        flags = os.O_WRONLY | os.O_APPEND | os.O_CREAT
        if hasattr(os, "O_BINARY"):
            flags |= os.O_BINARY
        fd = os.open(common, flags, 0o600)
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)


def _remove_own_log(own: Path) -> None:
    pauses = (0.01, 0.03, 0.1, 0.3) if os.name == "nt" else ()
    for pause in pauses:
        try:
            own.unlink()
            return
        except FileNotFoundError:
            return
        except PermissionError:
            time.sleep(pause)
        except OSError:
            return
    try:
        own.unlink()
    except OSError:
        pass


def _collect_log(home: Path, own: Path) -> None:
    """Fold a finished command's stderr log into `ui-ask.log`, removing it only if appending succeeded."""
    try:
        data = own.read_bytes()
    except OSError:
        return
    try:
        _append_common_log(home, data)
    except OSError:
        return
    _remove_own_log(own)


def sweep_stale_logs(home: Path) -> None:
    """On server startup, fold leftover per-command logs older than one day into `ui-ask.log` and remove them."""
    try:
        entries = list(os.scandir(home))
    except OSError:
        return
    cutoff = time.time() - clock_shift() - _STALE_LOG_S
    for entry in entries:
        if not _OWN_LOG_RE.match(entry.name):
            continue
        try:
            st = entry.stat(follow_symlinks=False)
        except OSError:
            continue
        if not stat.S_ISREG(st.st_mode):
            continue
        if st.st_mtime < cutoff:
            _collect_log(home, Path(entry.path))


def _reap_children(server) -> None:
    """Drop finished commands from `server.children` and fold their own stderr logs into `ui-ask.log`."""
    lock = getattr(server, "_children_lock", None)
    to_collect: list[Path] = []
    if lock is not None:
        lock.acquire()
    try:
        children = list(getattr(server, "children", []))
        alive, finished = [], []
        for child in children:
            if child.poll() is None:
                alive.append(child)
            else:
                finished.append(child)
        server.children = alive
        logs = getattr(server, "_child_logs", None)
        if logs is not None:
            for child in finished:
                own = logs.pop(child, None)
                if own is not None:
                    to_collect.append(own)
            alive_set = set(alive)
            for child in list(logs):
                if child not in alive_set and child.poll() is not None:
                    own = logs.pop(child, None)
                    if own is not None:
                        to_collect.append(own)
    finally:
        if lock is not None:
            lock.release()
    for own in to_collect:
        _collect_log(server.home, own)


def launch(server, argv: list[str], *, recorded_failure: bool = False) -> str | None:
    """Start a command that outlives the request. Returns the reason when it is refused right away."""
    asking = argv[1:5] == ["-B", "-m", "chorastra", "ask"]
    argv = ui_cmds.through(server, argv)
    own, fd = _create_own_log(server.home)
    try:
        with os.fdopen(fd, "wb") as fh:     # independent process: survives page reloads; log stderr only
            child = subprocess.Popen(
                argv, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=fh, env=child_env(server),
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except BaseException:
        _remove_own_log(own)
        raise
    lock = getattr(server, "_children_lock", None)
    if lock is not None:
        with lock:
            server.children.append(child)
    else:
        server.children.append(child)
    rc = _refused(server, child, asking)            # a policy rejection exits in ~1 s: surface it on the page
    if rc is None:
        if lock is not None:
            with lock:
                if child.poll() is None:
                    server._child_logs[child] = own
                    return None
        _collect_log(server.home, own)
        return None
    if rc == 0 or (recorded_failure and rc == 3):
        _collect_log(server.home, own)
        return None
    reason = _read_reason(own, rc, server.home)
    _collect_log(server.home, own)
    return reason


class Handler(BaseHTTPRequestHandler):
    server_version = "chorastra-ui"

    def log_message(self, fmt, *args):      # silent: real logging lives in the database
        pass

    # --- helpers ---
    def _host_ok(self):
        host = (self.headers.get("Host") or "").lower()
        return host in self.server.allowed_hosts

    def _origin_ok(self):
        sfs = (self.headers.get("Sec-Fetch-Site") or "").strip().lower()
        if sfs and sfs not in ("same-origin", "none"):
            return False
        origin = (self.headers.get("Origin") or "").strip()
        if origin:
            if origin.lower() == "null":
                return False
            parsed = urlsplit(origin)
            host = (parsed.netloc or "").lower()
            if parsed.scheme not in ("http", "https") or host not in self.server.allowed_hosts:
                return False
        return True

    def _exchange_auth_code(self):
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            n = -1
        if not 0 < n <= 4096:
            self.close_connection = True
            return self._send(400, {"error": messages.text("sec_auth_code_invalid", home=self.server.home)})
        try:
            body = json.loads(self.rfile.read(n).decode("utf-8"))
        except (ValueError, UnicodeDecodeError):
            return self._send(400, {"error": messages.text("sec_auth_code_invalid", home=self.server.home)})
        code = body.get("code") if isinstance(body, dict) else None
        if not isinstance(code, str) or not consume_boot_code(self.server, code):
            return self._send(403, {"error": messages.text("sec_auth_code_invalid", home=self.server.home)})
        return self._send(200, {"token": self.server.token})

    def _token_ok(self):
        return secrets.compare_digest(self.headers.get("X-Chorastra-Token", ""), self.server.token)

    def _child_env(self):
        return child_env(self.server)

    def _reap(self):
        _reap_children(self.server)

    def _send(self, code, body, ctype="application/json; charset=utf-8", headers=None, *, csp_nonce: str | None = None):
        data = body if isinstance(body, bytes) else json.dumps(body, ensure_ascii=False, default=str).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Referrer-Policy", "no-referrer")
        script_src = f"script-src 'self' 'nonce-{csp_nonce}'" if csp_nonce else "script-src 'self'"
        self.send_header("Content-Security-Policy",
                         f"default-src 'self'; style-src 'self' 'unsafe-inline'; {script_src}; "
                         "connect-src 'self'; frame-ancestors 'none'")
        if headers:
            for k, v in headers.items():
                self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    def _store(self):
        return Store(database_path(self.server.home))

    # --- read ---
    def do_GET(self):
        if not self._host_ok():
            return self._send(421, {"error": messages.text("err_host")})
        if not self._origin_ok():
            return self._send(403, {"error": messages.text("sec_origin_rejected", home=self.server.home)})
        u = urlparse(self.path)
        if ui_routes.serve_public(self, u.path, page_path=PAGE, classic_path=CLASSIC, assets=STATIC_ASSETS):
            return
        if not self._token_ok():
            return self._send(403, {"error": messages.text("err_token_open")})
        self._reap()
        if getattr(self.server, "cuotas", None):   # the page polls every 1-4 s while visible (app open)
            self.server.cuotas.latir()
        try:
            return ui_routes.dispatch_get(self, self._store(), u, ROOT)
        except PolicyError as e:                   # the reason, instead of a connection that just closes
            return self._send(400, {"error": str(e)})
        except ConnectionError:                    # the window went away
            raise
        except (OSError, RuntimeError, sqlite3.Error) as e:
            return self._send(500, {"error": messages.text("err_unexpected", detail=e)})

    def _launch(self, argv: list[str], *, recorded_failure: bool = False):
        error = launch(self.server, argv, recorded_failure=recorded_failure)
        return self._send(400, {"error": error}) if error else self._send(202, {"started": True})

    def _start(self, argv: list[str]) -> str | None:
        return launch(self.server, argv)

    def _run(self, body: dict):
        cfg = load_config(self.server.home)
        lang = messages.language(cfg)
        tr = messages.catalog(lang)
        provs = set(ad.registry(cfg))
        cid, args, confirmed = body.get("id"), body.get("args") or {}, body.get("confirm") is True
        cmd = ui_cmds.BY_ID.get(cid) if isinstance(cid, str) else None
        if not cmd:
            raise ValueError(tr["cmd_err_unknown_action"])
        argv = ui_cmds.build(cid, args, provs, confirmed, lang=lang)
        delegate_test_argv = None
        if cid == "delegate" and args.get("tests"):
            from . import delegate as delegate_mod
            delegate_test_argv = delegate_mod.parse_test_command(args["tests"])
        env, timeout = self._child_env(), cmd.get("timeout", 60)
        if ui_cmds.needs_confirm(cmd, args) and not confirmed:
            if cmd["preview"] == "dry":            # CLI dry run: without --si it only prints what it would do
                prev = ui_cmds.run_sync(ui_cmds.through(self.server, argv), env, ROOT, timeout)["out"]
            elif cmd["preview"] == "estimar":      # ask --estimate: 0 tokens
                estimate = ui_cmds.build(cid, args, provs, extra=["--estimate"], lang=lang)
                prev = ui_cmds.run_sync(ui_cmds.through(self.server, estimate), env, ROOT, timeout)["out"]
            elif cmd["preview"] == "estimate":
                prev = ui_cmds.estimate_text(self._store(), cfg, self.server.home, cmd, args)
                if delegate_test_argv is not None:
                    prev += "\n" + tr["sec_delegate_test_preview"].format(argv=json.dumps(delegate_test_argv, ensure_ascii=False))
            else:
                prev = tr["cmd_preview_spends_quota"]
            confirm_spend_required = False
            skip_invalid_required = False
            if cid == "plan-run" and isinstance(args.get("tarea"), str):
                from . import orchestrator as orq_mod
                steps_raw = args.get("paso")
                steps = [int(x) for x in steps_raw if str(x).isdigit()] if isinstance(steps_raw, list) else None
                warnings = orq_mod.plan_spend_warnings(
                    self._store(), cfg, self.server.home, args["tarea"], steps or None, args.get("folder"),
                )
                confirm_spend_required = bool(warnings)
                skip_invalid_required = bool(orq_mod.plan_invalid_steps(self._store(), args["tarea"], steps or None))
            payload = {"confirm": True, "risk": cmd["risk"], "title": tr.get(cmd["title"], cmd["title"]), "preview": prev}
            if confirm_spend_required:
                payload["confirm_spend_required"] = True
            if skip_invalid_required:
                payload["skip_invalid_required"] = True
            return self._send(200, payload)
        if cmd["run"] == "launch":
            return self._launch(argv)
        return self._send(200, ui_cmds.run_sync(ui_cmds.through(self.server, argv), env, ROOT, timeout))

    # --- write: token required ---
    def _refuse(self, error: str):
        """Read a small body before refusing it: Windows drops the answer when part of the request is left unread."""
        size = self.headers.get("Content-Length") or ""
        if size.isascii() and size.isdigit() and int(size) <= 65_536:
            self.connection.settimeout(2)
            try:
                self.rfile.read(int(size))
            except OSError:
                pass
        self.close_connection = True
        return self._send(403, {"error": error})

    def do_POST(self):
        if not self._host_ok():
            return self._send(421, {"error": messages.text("err_host")})
        if not self._origin_ok():
            return self._refuse(messages.text("sec_origin_rejected", home=self.server.home))
        u = urlparse(self.path).path
        if u == "/api/auth/exchange":
            return self._exchange_auth_code()
        if not self._token_ok():
            return self._refuse(messages.text("err_token"))
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            n = -1
        limit = ui_routes.post_body_limit(u)
        if not 0 <= n <= limit:
            if 0 < n <= limit + 262_144:
                self.rfile.read(n)   # drain small oversized bodies so Windows does not RST before client reads 413
            self.close_connection = True
            return self._send(413 if n > limit else 400, {"error": messages.text("err_length")})
        raw = self.rfile.read(n)
        if ui_routes.handle_raw_post(self, u, self.path, raw):
            return
        if not (self.headers.get("Content-Type") or "").startswith("application/json"):
            return self._send(415, {"error": messages.text("err_expect_json")})
        try:
            body = json.loads(raw or b"{}")
        except (json.JSONDecodeError, UnicodeDecodeError):
            return self._send(400, {"error": messages.text("err_json")})
        if not isinstance(body, dict):
            return self._send(400, {"error": messages.text("err_expect_object")})
        self._reap()
        try:
            return ui_routes.dispatch_post(self, u, body, ROOT)
        except LookupError as e:
            return self._send(404, {"error": str(e)})
        except (PolicyError, ValueError) as e:
            return self._send(400, {"error": str(e)})
        except subprocess.TimeoutExpired:
            return self._send(504, {"error": messages.text("err_command_slow")})
        except ConnectionError:
            raise
        except (OSError, RuntimeError, sqlite3.Error) as e:
            return self._send(500, {"error": messages.text("err_unexpected", detail=e)})


class LoopbackServer(ThreadingHTTPServer):
    """On Windows, SO_REUSEADDR (HTTPServer's default) lets another process bind the same port and steal
    requests; use SO_EXCLUSIVEADDRUSE so a second `ui`/`app` instance fails instead of sharing it."""
    allow_reuse_address = os.name != "nt"

    def server_bind(self):
        if os.name == "nt" and hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        super().server_bind()


def issue_boot_code(srv, ttl_s: float = 30.0) -> str:
    """Create a short-lived, single-use bootstrap code exchanged once for the session token."""
    code = secrets.token_urlsafe(24)
    now = time.monotonic()
    with srv.boot_lock:
        srv.boot_codes = {k: exp for k, exp in srv.boot_codes.items() if exp > now}
        srv.boot_codes[code] = now + ttl_s
    return code


def consume_boot_code(srv, code: str) -> bool:
    """Verify and immediately invalidate a bootstrap code."""
    now = time.monotonic()
    with srv.boot_lock:
        srv.boot_codes = {k: exp for k, exp in srv.boot_codes.items() if exp > now}
        matched = next((k for k in srv.boot_codes if secrets.compare_digest(k, code)), None)
        if matched is None:
            return False
        srv.boot_codes.pop(matched, None)
        return True


def make_server(
    port: int = DEFAULT_PORT,
    home: Path | None = None,
    *,
    token: str | None = None,
    sweep_logs: bool = True,
) -> tuple[ThreadingHTTPServer, str]:
    """Ready loopback server (not yet serving) and its startup URL with a one-time bootstrap code."""
    if port in FORBIDDEN_PORTS:
        raise SystemExit(messages.text("err_port", port=port))
    srv = LoopbackServer(("127.0.0.1", port), Handler)
    srv.daemon_threads = True
    srv.home = home or state_home()
    srv.token = token or secrets.token_urlsafe(24)
    srv.boot_codes = {}
    srv.boot_lock = threading.Lock()
    port = srv.server_address[1]                     # with port=0 (tests), the OS picks a free port
    srv.allowed_hosts = {f"127.0.0.1:{port}", f"localhost:{port}"}
    srv.children = []
    srv._children_lock = threading.Lock()
    srv._child_logs = {}
    if sweep_logs:
        sweep_stale_logs(srv.home)
    from .chat_compaction import Compaction
    srv.local_readiness = LocalReadiness()
    srv.compaction = Compaction()
    return srv, f"http://127.0.0.1:{port}/#code={issue_boot_code(srv)}"


def start_quota_reader(srv, keeps_house: bool = True, read_quotas: bool = True, send_later: bool = True):
    """What the app does by itself while open: send the messages scheduled for later, close work that was cut short, make
    the daily safety copy (unless the program in front of this one does those), and read quotas without tokens,
    Claude every minute, Codex and agy every config.quota_auto_s seconds (300 by default; 0 turns the reading off)."""
    from .quota_refresh import LectorCuotas, lectores
    cfg = load_config(srv.home)
    if send_later:
        srv.later = later.Sender(lambda: Store(database_path(srv.home)), srv.home, lambda argv: launch(srv, argv))
        srv.later.start()
    srv.keeper = Keeper(lambda: Store(database_path(srv.home)), srv.home)
    if keeps_house:
        srv.keeper.start()
    intervalo = cfg.get("quota_auto_s", 300)
    if not read_quotas or not intervalo:
        return None
    db = database_path(srv.home)
    srv.cuotas = LectorCuotas(lambda: Store(db), lectores(ad.registry(cfg)), intervalo=intervalo)
    srv.cuotas.start()
    return srv.cuotas


def serve(port: int = DEFAULT_PORT, home: Path | None = None, open_browser: bool = False):
    srv, url = make_server(port, home)
    start_quota_reader(srv)
    print(messages.text("ui_server_listening", home=srv.home, url=url), flush=True)
    if open_browser:
        import webbrowser
        webbrowser.open(url)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        if getattr(srv, "cuotas", None):
            srv.cuotas.parar.set()
        srv.server_close()
