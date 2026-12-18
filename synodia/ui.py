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
import secrets
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse, urlsplit

from . import adapters as ad
from . import ficha, messages, proyectos, sessions, ui_agent, ui_cmds
from .handoff import usage_by_provider
from .policy import PolicyError, load_config, state_home
from .store import Store

ROOT = Path(__file__).resolve().parent.parent
PAGE = Path(__file__).with_name("ui_v2.html")           # "Planetarium" layout
V2_JS = Path(__file__).with_name("ui_v2.js")
CLASSIC = Path(__file__).with_name("ui_page.html")      # classic "Console" layout, kept at /clasica as fallback
FAVICON = Path(__file__).with_name("ui_favicon.svg")   # "Orbit" logo, static and data-free
REVIEW_JS = Path(__file__).with_name("ui_review.js")
PALETTE_JS = Path(__file__).with_name("ui_palette.js")   # action palette (Ctrl+K)
MD_JS = Path(__file__).with_name("ui_md.js")              # safe markdown rendering (no innerHTML)
DEFAULT_PORT = 18800
FORBIDDEN_PORTS = {8080}                 # reserved by the user
PROVIDER_RE = r"^[a-z0-9-]{1,20}$"


def state(store: Store, cfg: dict) -> dict:
    from .router import claude_quota_needs_confirmation, reserve_state
    tasks = store.query("SELECT id, kind, status, objective, parent_id, created_at, updated_at, "
                        "json_extract(meta,'$.project') project, json_extract(meta,'$.session') session FROM tasks "
                        "ORDER BY created_at DESC LIMIT 40")
    ids = [t["id"] for t in tasks]
    atts = store.query("SELECT id, task_id, provider, status, simulated, duration_s, usage, started_at, ended_at "
                       f"FROM attempts WHERE task_id IN ({','.join('?' * len(ids))})", ids) if ids else []
    for a in atts:
        u = json.loads(a.pop("usage") or "{}")
        a["usage"] = {k: u.get(k) for k in ("input_total", "input_cached", "output", "reasoning")}
    providers = []
    for name, x in ad.registry(cfg).items():
        acc = store.account(x.account_key)
        rem, win = reserve_state(store, cfg, x) if x.commercial else (None, None)
        from .models import windows
        providers.append({"name": name, "commercial": x.commercial, "installed": x.available(),
                          "windows": windows(store, x.account_key, x.family) if x.commercial else [],
                          "fixed": __import__("synodia.models", fromlist=["x"]).fixed_cost(store, name) if x.commercial else None,
                          "default_model": ((cfg.get("model_defaults") or {}).get(name) or {}).get("*"),
                          "models": ad.model_options(x),
                          "remaining": rem, "window": win,
                          "quota_needs_confirmation": name == "claude" and claude_quota_needs_confirmation(store),
                          "account": acc["label"] if acc else None,
                          "confirmed": bool(acc["confirmed"]) if acc else None,
                          "reserve": rem is not None and rem <= cfg.get("quota_reserve_pct", 5)})
    notes = store.query("SELECT id, kind, text FROM notes WHERE closed_at IS NULL ORDER BY kind, id")
    seq = store.query("SELECT max(seq) s FROM events")[0]["s"] or 0
    return {"tasks": tasks, "attempts": atts, "providers": providers, "notes": notes, "seq": seq,
            "usage7d": usage_by_provider(store, time.time() - 7 * 86400),
            "policy": {"allow_commercial": cfg.get("allow_commercial"), "auto_commercial": cfg.get("auto_commercial")}}


def ask_argv(body: dict, home: Path | None = None) -> list[str]:
    import re
    prompt = str(body.get("prompt") or "").strip()
    if not prompt:
        raise ValueError(messages.text("ui_err_prompt_empty", home=home))
    if len(prompt) > 20000:
        raise ValueError(messages.text("ui_err_prompt_too_long", home=home, max="20,000"))
    provs = body.get("providers")
    if not isinstance(provs, list) or not provs or len(provs) > 6 or \
            not all(isinstance(p, str) and re.match(PROVIDER_RE, p) for p in provs):
        raise ValueError("proveedores inválidos")
    argv = [sys.executable, "-B", "-m", "synodia", "ask", "--json"]
    for p in provs:
        argv += ["-p", p]
    data = body.get("data") or "personal"
    if data not in ("public", "synthetic", "personal", "work"):
        raise ValueError("clase de datos inválida")
    argv += ["--data", data]
    prefer = body.get("prefer")
    if prefer is not None:           # with -p auto, "local only" ranks local providers first
        if prefer not in ("auto", "local", "commercial") or provs != ["auto"]:
            raise ValueError("prefer inválido (auto, local o commercial, solo con auto)")
        argv += ["--prefer", prefer]
    repo = body.get("repo")
    if body.get("find"):
        argv += ["--find", "auto"]
    if body.get("map"):
        argv += ["--map"]
    if repo:
        if not Path(repo).is_dir():
            raise ValueError("repo inexistente")
        argv += ["--repo", str(Path(repo).resolve())]
    if body.get("effort") in ("none", "low", "medium", "high", "xhigh", "max"):
        argv += ["--effort", body["effort"]]
    model = body.get("model")                    # specific model (the CLI requires a single provider)
    if model:
        if not (isinstance(model, str) and re.match(r"^[A-Za-z0-9][A-Za-z0-9._:/-]{0,59}$", model)):
            raise ValueError("modelo inválido")
        argv += ["--model", model]
    auditor, audit_model = body.get("auditor"), body.get("auditor_model")
    if auditor == "":
        auditor = None
    if audit_model == "":
        audit_model = None
    if auditor is not None:
        if (not isinstance(auditor, str) or not re.fullmatch(PROVIDER_RE, auditor) or auditor == "auto"
                or len(provs) != 1 or provs[0] == "auto"):
            raise ValueError("la auditoría requiere un ejecutor y un auditor explícitos")
        argv += ["--auditor", auditor]
    if audit_model is not None:
        if not auditor or not isinstance(audit_model, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._:/-]{0,59}", audit_model):
            raise ValueError("modelo de auditoría inválido")
        argv += ["--auditor-model", audit_model]
    more = body.get("y") or []                   # extra questions in the same call (single fixed cost)
    if not (isinstance(more, list) and len(more) <= 8 and all(isinstance(q, str) and 0 < len(q.strip()) <= 4000
                                                              and "\x00" not in q for q in more)):
        raise ValueError("preguntas agrupadas inválidas")
    for q in more:
        argv += [f"--and={q.strip()}"]
    if body.get("use_reserve") is True:
        argv += ["--use-reserve"]
    if body.get("session"):                      # project and session (grouped conversation)
        from .sessions import valid
        proj = body.get("project") or "general"
        if not (valid(body["session"]) and valid(proj)):
            raise ValueError("proyecto o sesión inválidos")
        argv += ["--project", proj, "--session", body["session"]]
        if body.get("memory"):
            argv += ["--memory", proj]
        if body.get("presupuesto") in ("economico", "normal", "profundo", "economic", "deep"):      # layered history budget
            argv += ["--history-budget", body["presupuesto"]]
    for path in image_paths(body.get("images"), home):     # uploaded earlier via /api/image
        argv += ["--image", str(path)]
    if body.get("files"):                                  # text dropped in chat, uploaded via /api/attach
        from .adjuntos import rutas
        for path in rutas(home or state_home(), body["files"]):
            argv += ["-f", str(path)]
    return argv + ["--", prompt]          # a prompt starting with "-" must not be parsed as an option


def settings_get(home: Path, cfg: dict, proj: str) -> dict:
    """Project settings editable from the UI (permission mode, spend threshold, and orchestrator chain)
    plus the default session budget. Local read, 0 tokens."""
    from . import orquesta, permisos
    if not isinstance(proj, str) or not proj:
        raise ValueError("proyecto obligatorio")
    return {"project": proj, "permisos": permisos.get(home, proj), "modos": list(permisos.MODES),
            "orquestacion": orquesta.get(home, proj), "proveedores": sorted(ad.registry(cfg)),
            "presupuesto": cfg.get("session_budget", "normal")}


def settings_post(home: Path, cfg: dict, body: dict) -> dict:
    """Writes only the provided fields, each with its module's validation (and atomic write)."""
    from . import orquesta, permisos
    proj = body.get("project")
    if not isinstance(proj, str) or not proj:
        raise ValueError("proyecto obligatorio")
    perm = {k: body[k] for k in ("modo", "umbral_tokens", "pruebas", "pruebas_timeout_s") if k in body}
    if perm:
        permisos.set_(home, proj, **perm)
    if "cadena" in body or "ejecutores" in body:
        orquesta.set_(home, proj, cadena=body.get("cadena"), ejecutores=body.get("ejecutores"),
                      nombres_validos=set(ad.registry(cfg)))
    if not perm and "cadena" not in body and "ejecutores" not in body:
        raise ValueError("nada que cambiar")
    return settings_get(home, cfg, proj)


def save_attachment(raw: bytes, name_q: str, home: Path, proj: str | None) -> dict:
    """Saves a text file dropped in chat. With `proj`, also adds it to the project knowledge base
    (same credential filter as the CLI)."""
    from urllib.parse import unquote
    from .adjuntos import guardar, ruta
    r = guardar(home, unquote(name_q or ""), raw)
    if proj:
        r["conocimiento"] = proyectos.agregar_conocimiento(home, proj, ruta(home, r["sha256_16"]))
    return r


STREAM_MAX = 4_000_000          # bytes of stream.jsonl read per live attempt (claude sends deltas)


def ask_stream(store, home: Path, cfg: dict, tid: str) -> dict:
    """Live text for each attempt of a query. While running, reads the attempt's stream.jsonl parsed
    by its adapter (`partial`); once finished, returns the saved output. 0 tokens: local files only."""
    if not isinstance(tid, str) or not tid.startswith("T-") or len(tid) > 40:
        raise ValueError("tarea inválida")
    task, atts = store.task(tid)
    if not task:
        raise LookupError("no existe")
    reg = ad.registry(cfg)
    out = []
    for a in atts:
        live = a["status"] in ("running", "starting", "queued")
        text = a.get("output") or ""
        streaming = True
        if live:
            adapter = reg.get(a["provider"]) or (ad.Fake(a["provider"]) if a["provider"].startswith("fake") else None)
            streaming = ad.supports_streaming(adapter) if adapter else False
            f = home / "runs" / a["id"] / "stream.jsonl"
            text = ""
            if adapter and f.is_file():
                with open(f, "rb") as fh:
                    size = fh.seek(0, 2)
                    fh.seek(max(0, size - STREAM_MAX))
                    raw = fh.read().decode("utf-8", "replace")
                text = adapter.partial(raw)
        out.append({"id": a["id"], "provider": a["provider"], "status": a["status"], "live": live,
                    "started_at": a.get("started_at"), "text": text, "streaming": streaming})
    return {"task": tid, "status": task["status"], "attempts": out}


IMAGE_EXT = {"image/png": ".png", "image/jpeg": ".jpg", "image/webp": ".webp"}


def save_image(raw: bytes, home: Path) -> dict:
    """The page does not know filesystem paths; uploaded images are stored by hash in .state/adjuntos
    (never in the database), and `ask --imagen` validates and records them just like a CLI path."""
    from .images import MAX_IMAGE_BYTES, sniff
    import hashlib
    mime = sniff(raw)
    if not mime or len(raw) > MAX_IMAGE_BYTES:
        raise ValueError(f"se espera PNG, JPEG o WebP de hasta {MAX_IMAGE_BYTES} bytes")
    sha = hashlib.sha256(raw).hexdigest()[:16]
    d = home / "adjuntos"
    d.mkdir(exist_ok=True)
    f = d / (sha + IMAGE_EXT[mime])
    if not f.exists():
        f.write_bytes(raw)
    return {"sha256_16": sha, "mime": mime, "bytes": len(raw)}


def image_paths(shas, home: Path) -> list[Path]:
    import re
    from .images import MAX_IMAGES
    if not shas:
        return []
    if home is None:
        raise ValueError("sin carpeta de estado para resolver imágenes")
    if not isinstance(shas, list) or len(shas) > MAX_IMAGES or \
            not all(isinstance(x, str) and re.fullmatch(r"[0-9a-f]{16}", x) for x in shas):
        raise ValueError(f"imágenes inválidas (máximo {MAX_IMAGES}, por hash)")
    out = []
    for sha in shas:
        found = [home / "adjuntos" / (sha + ext) for ext in IMAGE_EXT.values()]
        found = [f for f in found if f.is_file()]
        if not found:
            raise ValueError(f"imagen {sha} no adjuntada; súbela de nuevo")
        out.append(found[0])
    return out


def project_init_payload(folder: str, cfg: dict) -> dict:
    """Return a sanitized `synodia init` diagnosis for an existing, non-protected folder (0 tokens)."""
    from . import asistente
    from .policy import is_protected
    if not isinstance(folder, str) or not folder.strip():
        raise ValueError(messages.text("init_err_path", cfg))
    root = Path(folder).expanduser().resolve()
    if not root.is_dir() or is_protected(root):
        raise ValueError(messages.text("init_err_path", cfg))
    diag = asistente.diagnosticar(root, cfg=cfg)
    status = diag["estado"]
    return {
        "folder": diag["carpeta"],
        "status": status,
        "status_label": messages.text(asistente._STATUS_KEYS[status], cfg) if status in asistente._STATUS_KEYS else status,
        "findings": [{"ok": bool(h["ok"]), "text": h["texto"]} for h in diag["hallazgos"]],
        "proposals": [
            {
                "n": p["n"],
                "type": p["tipo"],
                "type_label": messages.text(asistente._TYPE_KEYS[p["tipo"]], cfg) if p["tipo"] in asistente._TYPE_KEYS else p["tipo"],
                "path": p["ruta"],
                "reason": p["motivo"],
            }
            for p in diag["propuestas"]
        ],
    }


def apply_project_init(folder: str, approved, confirm, cfg: dict) -> dict:
    """Apply explicitly confirmed `synodia init` proposals and return results plus fresh diagnosis."""
    from . import asistente
    from .policy import is_protected
    if confirm is not True:
        raise ValueError(messages.text("init_err_confirm", cfg))
    if not isinstance(folder, str) or not folder.strip():
        raise ValueError(messages.text("init_err_path", cfg))
    root = Path(folder).expanduser().resolve()
    if not root.is_dir() or is_protected(root):
        raise ValueError(messages.text("init_err_path", cfg))
    if not isinstance(approved, list) or not approved or not all(type(x) is int and x > 0 for x in approved):
        raise ValueError(messages.text("init_err_approved", cfg))
    diag = asistente.diagnosticar(root, cfg=cfg)
    valid_nums = {p["n"] for p in diag["propuestas"]}
    chosen = set(approved)
    if not chosen.issubset(valid_nums):
        raise ValueError(messages.text("init_err_approved", cfg))
    res = asistente.aplicar(root, diag, chosen, cfg=cfg)
    return {
        "results": [{"n": r["n"], "done": bool(r["hecho"]), "detail": r["detalle"]} for r in res],
        "diagnosis": project_init_payload(str(root), cfg),
    }


def estimate_context_providers(
    st: Store,
    cfg: dict,
    home: Path,
    proj: str,
    mode: str,
    providers,
    total_chars: int,
    images_count: int = 0,
) -> list[dict]:
    """Compute measured fixed + prompt/context input token estimates (0 tokens)."""
    from . import orquesta
    from .consumo import estimate
    from .images import TOKENS_PER_IMAGE_MAX
    reg = ad.registry(cfg)
    chosen: list[str] = []
    if isinstance(providers, list):
        for name in providers:
            if isinstance(name, str) and name in reg and name not in chosen:
                chosen.append(name)
    if not chosen:
        if mode == "plan":
            chain = orquesta.get(home, proj).get("cadena") or []
            chosen = [n for n in chain[:1] if n in reg]
        elif mode == "chat":
            try:
                from .router import route
                routed, _ = route(st, cfg, reg, "personal", n=1, kind="ask", images=images_count)
                chosen = [a.name for a in routed if a.name in reg]
            except PolicyError:
                chosen = []
    img_tokens = max(0, int(images_count)) * TOKENS_PER_IMAGE_MAX
    rows = []
    for name in chosen:
        row = estimate(st, reg[name], total_chars)
        if img_tokens:
            row["prompt"] += img_tokens
            if row["total"] is not None:
                row["total"] += img_tokens
        rows.append(row)
    return rows


def metrics_payload(st: Store, cfg: dict, days: int) -> dict:
    """Local usage and quality metrics for 7 or 30 days (SQLite read only, 0 tokens)."""
    from . import consumo, models, report
    if days not in (7, 30):
        raise ValueError("days must be 7 or 30")
    since = time.time() - days * 86400
    rep = report.build(st, days=float(days))
    reg = ad.registry(cfg)
    commercial_names = {n for n, a in reg.items() if a.commercial}

    provider_rows = []
    local_calls = paid_calls = local_tokens = paid_tokens = 0
    for name, u in (rep.get("uso") or {}).items():
        is_paid = name in commercial_names
        att = int(u.get("attempts") or 0)
        in_tok = int(u.get("input_total") or 0)
        out_tok = int(u.get("output") or 0)
        reas_tok = int(u.get("reasoning") or 0)
        tot = in_tok + out_tok
        if is_paid:
            paid_calls += att
            paid_tokens += tot
        else:
            local_calls += att
            local_tokens += tot
        provider_rows.append({
            "name": name,
            "commercial": is_paid,
            "attempts": att,
            "input_total": in_tok,
            "output": out_tok,
            "reasoning": reas_tok,
            "total_tokens": tot,
        })
    provider_rows.sort(key=lambda r: (-r["total_tokens"], -r["attempts"], r["name"]))

    total_calls = local_calls + paid_calls
    local_share_pct = round(100 * local_calls / total_calls) if total_calls else None

    modes = []
    for row in consumo.por_modo(st, since=since):
        modes.append({
            "mode": row["mode"],
            "mode_label": consumo._mode_label(row["mode"], cfg),
            "provider": row["provider"],
            "n": row["n"],
            "input_median": row["input_median"],
            "input_sum": row["input_sum"],
            "output_sum": row["output_sum"],
            "cached_sum": row["cached_sum"],
            "reasoning_sum": row["reasoning_sum"],
        })

    fixed_costs = []
    for name in sorted(commercial_names):
        fc = models.fixed_cost(st, name)
        if fc:
            fixed_costs.append({
                "provider": name,
                "tokens": fc["tokens"],
                "n": fc["n"],
                "regime": fc.get("regime"),
            })

    accepted = int(rep.get("aceptadas") or 0)
    rejected = int(rep.get("rechazadas") or 0)
    judged = accepted + rejected
    return {
        "days": days,
        "quality": {
            "real_tasks": int(rep.get("tareas_reales") or 0),
            "accepted": accepted,
            "rejected": rejected,
            "unreviewed": int(rep.get("completadas_sin_revisar") or 0),
            "judged": judged,
            "accept_rate_pct": round(100 * accepted / judged) if judged else None,
            "commercial_in_total": int(rep.get("entrada_comercial_total") or 0),
            "commercial_in_per_accepted": rep.get("entrada_comercial_por_aceptada"),
        },
        "balance": {
            "local_calls": local_calls,
            "paid_calls": paid_calls,
            "local_tokens": local_tokens,
            "paid_tokens": paid_tokens,
            "local_share_pct": local_share_pct,
        },
        "providers": provider_rows,
        "modes": modes,
        "fixed_costs": fixed_costs,
    }


class Handler(BaseHTTPRequestHandler):
    server_version = "synodia-ui"

    def log_message(self, fmt, *args):      # silent: real logging lives in the database
        pass

    # --- helpers ---
    def _host_ok(self):
        host = (self.headers.get("Host") or "").lower()
        return host in self.server.allowed_hosts

    def _origin_ok(self):
        sfs = (self.headers.get("Sec-Fetch-Site") or "").strip().lower()
        if sfs == "cross-site":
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
        return secrets.compare_digest(self.headers.get("X-Synodia-Token", ""), self.server.token)

    def _child_env(self):
        return {**os.environ, "SYNODIA_HOME": str(self.server.home)}       # same state directory as the web view

    def _reap(self):
        self.server.children = [c for c in getattr(self.server, "children", []) if c.poll() is None]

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
        return Store(self.server.home / "synodia.db")

    # --- read ---
    def do_GET(self):
        if not self._host_ok():
            return self._send(421, {"error": "host no permitido"})
        if not self._origin_ok():
            return self._send(403, {"error": messages.text("sec_origin_rejected", home=self.server.home)})
        u = urlparse(self.path)
        if u.path in ("/", "/clasica", "/messages.js"):
            from .messages import browser_script, installation_language, page
            code = installation_language(self.server.home)
            if u.path == "/messages.js":
                return self._send(200, browser_script(code).encode("utf-8"), "text/javascript; charset=utf-8")
            template = CLASSIC if u.path == "/clasica" else PAGE
            html_out = page(template.read_text(encoding="utf-8"), code)
            nonce = None
            if u.path == "/clasica":
                nonce = secrets.token_urlsafe(16)
                html_out = html_out.replace("<script>", f'<script nonce="{nonce}">', 1)
            return self._send(200, html_out.encode("utf-8"), "text/html; charset=utf-8", csp_nonce=nonce)
        if u.path == "/v2.js":
            return self._send(200, V2_JS.read_bytes(), "text/javascript; charset=utf-8")
        if u.path == "/favicon.svg":
            return self._send(200, FAVICON.read_bytes(), "image/svg+xml")
        if u.path == "/review.js":
            return self._send(200, REVIEW_JS.read_bytes(), "text/javascript; charset=utf-8")
        if u.path == "/palette.js":
            return self._send(200, PALETTE_JS.read_bytes(), "text/javascript; charset=utf-8")
        if u.path == "/md.js":
            return self._send(200, MD_JS.read_bytes(), "text/javascript; charset=utf-8")
        if not self._token_ok():
            return self._send(403, {"error": "token ausente o inválido: abre la URL que imprime `synodia ui`"})
        if getattr(self.server, "cuotas", None):   # the page polls every 1-4 s while visible (app open)
            self.server.cuotas.latir()
        st = self._store()
        if u.path == "/api/changes":
            tid = parse_qs(u.query).get("task", [""])[0]
            try:
                data = ui_agent.get_changes(st, tid)
                data["reiniciar"] = bool(getattr(self.server, "supervised", False)
                                         and ui_agent.own_python_changes(data, ROOT))
                return self._send(200, data)
            except LookupError as e:
                return self._send(404, {"error": str(e)})
            except ValueError as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/agent/stream":
            qs = parse_qs(u.query)
            tid = qs.get("task", [""])[0]
            try:
                offset = int(qs.get("offset", ["0"])[0] or 0)
                return self._send(200, ui_agent.get_stream(st, self.server.home, tid, offset))
            except LookupError as e:
                return self._send(404, {"error": str(e)})
            except ValueError as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/ask/stream":
            try:
                return self._send(200, ask_stream(st, self.server.home, load_config(self.server.home),
                                                  parse_qs(u.query).get("task", [""])[0]))
            except LookupError as e:
                return self._send(404, {"error": str(e)})
            except ValueError as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/commands":     # action catalog for the palette (Ctrl+K)
            cfg = load_config(self.server.home)
            return self._send(200, ui_cmds.catalog(sorted(ad.registry(cfg)), lang=messages.language(cfg)))
        if u.path == "/api/dirs":         # read-only folder picker
            try:
                lang = messages.language(load_config(self.server.home))
                return self._send(200, ui_cmds.list_dirs(parse_qs(u.query).get("path", [""])[0] or None, lang=lang))
            except ValueError as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/state":
            lector = getattr(self.server, "cuotas", None)
            body = state(st, load_config(self.server.home))
            if lector:
                body["cuotas_auto"] = lector.estado()
            return self._send(200, body)
        if u.path == "/api/events":
            try:
                since = int(parse_qs(u.query).get("since", ["0"])[0] or 0)
            except ValueError:
                return self._send(400, {"error": "since inválido"})
            rows = st.query("SELECT seq, ts, task_id, attempt_id, type FROM events WHERE seq>? ORDER BY seq "
                            "LIMIT 300", (since,))
            return self._send(200, rows)
        if u.path == "/api/sessions":
            from .sessions import listing
            rows = listing(st)
            metas = proyectos.meta_sesiones(st)
            for r in rows:
                m = metas.get((r["project"], r["session"])) or {}
                r["title"] = m.get("title")
                r["pinned"] = bool(m.get("pinned", False))
                r["estado"] = m.get("estado")
            rows.sort(key=lambda r: not r["pinned"])
            return self._send(200, rows)
        if u.path == "/api/project":
            proj = parse_qs(u.query).get("project", [""])[0]
            try:
                return self._send(200, {
                    "project": proj,
                    "instrucciones": proyectos.leer_instrucciones(self.server.home, proj),
                    "conocimiento": proyectos.listar_conocimiento(self.server.home, proj),
                    "ficha": ficha.leer(self.server.home, proj),
                    "ficha_historial": ficha.historial(self.server.home, proj),
                })
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/ficha":
            qs = parse_qs(u.query)
            proj, version = qs.get("project", [""])[0], qs.get("version", [""])[0]
            try:
                return self._send(200, {"texto": ficha.leer_version(self.server.home, proj, version)})
            except FileNotFoundError:
                return self._send(404, {"error": "No existe esa versión de la ficha."})
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/provider-setup":
            from .provider_setup import inspect
            cfg = load_config(self.server.home)
            return self._send(200, {**inspect(st, cfg), "language": messages.language(cfg)})
        if u.path == "/api/project-init":
            qs = parse_qs(u.query)
            folder = qs.get("path", [""])[0]
            try:
                return self._send(200, project_init_payload(folder, load_config(self.server.home)))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/settings":
            try:
                return self._send(200, settings_get(self.server.home, load_config(self.server.home),
                                                    parse_qs(u.query).get("project", [""])[0]))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/search":
            qs = parse_qs(u.query)
            q = qs.get("q", [""])[0]
            proj = qs.get("project", [None])[0] or None
            try:
                return self._send(200, proyectos.buscar(st, q, project=proj))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/project-bundle/preview":
            from . import bundle
            proj = parse_qs(u.query).get("project", [""])[0]
            try:
                return self._send(200, bundle.preview_export(self.server.home, st, proj, cfg=load_config(self.server.home)))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/project-bundle":
            from . import bundle
            qs = parse_qs(u.query)
            proj = qs.get("project", [""])[0]
            if qs.get("confirm", [""])[0] != "1":
                return self._send(400, {"error": "explicit preview confirmation is required"})
            try:
                _, raw_zip = bundle.build_bundle_bytes(self.server.home, st, proj, cfg=load_config(self.server.home))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
            import re
            safe = re.sub(r"[^A-Za-z0-9._-]", "_", proj).strip("._-") or "project"
            return self._send(
                200,
                raw_zip,
                "application/zip",
                headers={"Content-Disposition": f'attachment; filename="{safe}-synodia.zip"'},
            )
        if u.path == "/api/export":
            qs = parse_qs(u.query)
            proj = qs.get("project", [""])[0]
            sess = qs.get("session", [""])[0]
            try:
                md = proyectos.exportar(st, proj, sess)
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
            import re
            safe = re.sub(r"[^A-Za-z0-9._-]", "_", f"{proj}-{sess}").strip("._-") or "chat"
            return self._send(
                200,
                md.encode("utf-8"),
                "text/markdown; charset=utf-8",
                headers={"Content-Disposition": f'attachment; filename="{safe}.md"'},
            )
        if u.path == "/api/session":
            from .sessions import turns
            qs = parse_qs(u.query)
            proj, sess = qs.get("project", [""])[0], qs.get("session", [""])[0]
            out = []
            for t in turns(st, proj, sess):
                meta = json.loads(t.pop("meta") or "{}")
                t["orq"] = {k: meta.get(k) for k in ("data", "effort", "route", "context_refs", "verdict", "attempt_verdicts",
                                                     "verdict_by", "session_history", "memory", "selection", "models", "images",
                                                     "plan", "orquestador", "modo", "discarded", "applied", "audit", "automatic_audit", "pruebas", "commit")}
                if t["orq"]["selection"]:
                    t["orq"]["selection"] = {"terms": t["orq"]["selection"].get("terms"),
                                             "chosen": len(t["orq"]["selection"].get("chosen", [])),
                                             "omitted": len(t["orq"]["selection"].get("omitted", []))}
                t["attempts"] = st.query("SELECT id, provider, model, status, simulated, duration_s, usage, output, "
                                         "error_class, error FROM attempts WHERE task_id=? ORDER BY started_at",
                                         (t["id"],))
                for a in t["attempts"]:
                    a["usage"] = json.loads(a["usage"] or "{}")
                t["memoria"] = st.query("SELECT id, kind, text, state FROM notes WHERE ref=? AND source IS NOT NULL "
                                        "ORDER BY id", (t["id"],))      # MEMORIA(...) proposals from this turn
                out.append(t)
            return self._send(200, out)
        if u.path == "/api/health":       # zero tokens: same check as `synodia check`
            from .health import checks
            rows = checks(st, load_config(self.server.home))
            pend = st.query("SELECT id, kind, project, source, text FROM notes WHERE state='proposed' ORDER BY id")
            return self._send(200, {"checks": [{"s": s, "what": w, "detail": d} for s, w, d in rows],
                                    "pending": pend})
        if u.path == "/api/metrics":      # local SQLite usage & quality (7d/30d, 0 tokens)
            qs = parse_qs(u.query)
            raw_days = qs.get("days", ["7"])[0]
            try:
                days = int(raw_days)
                return self._send(200, metrics_payload(st, load_config(self.server.home), days))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u.path == "/api/compare":      # deterministic 0-token comparison of parallel council answers
            from .stages import compare
            tid = parse_qs(u.query).get("task", [""])[0]
            t, att = st.task(tid)
            if not t:
                return self._send(404, {"error": "no existe"})
            return self._send(200, compare(t, att))
        if u.path.startswith("/api/task/"):
            t, att = st.task(u.path.rsplit("/", 1)[-1])
            if not t:
                return self._send(404, {"error": "no existe"})
            meta = json.loads(t["meta"] or "{}")
            t["meta"] = {k: meta.get(k) for k in ("data", "effort", "route", "context_refs", "verdict",
                                                  "verdict_note", "selection", "source_task", "images",
                                                  "plan", "orquestador", "project", "session", "modo")}
            for a in att:
                a["usage"] = json.loads(a["usage"] or "{}")
                a["usage"].pop("raw", None); a["usage"].pop("raw_cumulative", None)
            return self._send(200, {"task": t, "attempts": att})
        return self._send(404, {"error": "ruta desconocida"})

    def _launch(self, argv: list[str], *, recorded_failure: bool = False):
        log = self.server.home / "ui-ask.log"
        max_log, keep_log = 262_144, 65_536
        try:
            if log.exists() and log.stat().st_size > max_log:
                tail_bytes = log.read_bytes()[-keep_log:]
                log.write_bytes(tail_bytes)
        except OSError:
            pass
        start = log.stat().st_size if log.exists() else 0
        with open(log, "ab") as fh:     # independent process: survives page reloads; log stderr only
            if os.name != "nt":
                try:
                    os.chmod(log, 0o600)
                except OSError:
                    pass
            child = subprocess.Popen(
                argv, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=fh, env=self._child_env(),
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            self.server.children.append(child)
        try:                            # a policy rejection exits in ~1 s: surface it on the page
            rc = child.wait(timeout=2.5)
        except subprocess.TimeoutExpired:
            rc = None
        if rc not in (None, 0) and not (recorded_failure and rc == 3):
            with open(log, "rb") as fh:
                fh.seek(start); tail = fh.read().decode("utf-8", "replace")
            lines = [x for x in tail.splitlines() if x.strip() and not x.startswith("warning")]
            return self._send(400, {"error": (lines[-1] if lines else f"la orden terminó con código {rc}")[:500]})
        return self._send(202, {"started": True})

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
                prev = ui_cmds.run_sync(argv, env, ROOT, timeout)["out"]
            elif cmd["preview"] == "estimar":      # ask --estimate: 0 tokens
                prev = ui_cmds.run_sync(ui_cmds.build(cid, args, provs, extra=["--estimate"], lang=lang), env, ROOT, timeout)["out"]
            elif cmd["preview"] == "estimate":
                prev = ui_cmds.estimate_text(self._store(), cfg, self.server.home, cmd, args)
                if delegate_test_argv is not None:
                    prev += "\n" + tr["sec_delegate_test_preview"].format(argv=json.dumps(delegate_test_argv, ensure_ascii=False))
            else:
                prev = tr["cmd_preview_spends_quota"]
            return self._send(200, {"confirm": True, "risk": cmd["risk"], "title": tr.get(cmd["title"], cmd["title"]), "preview": prev})
        if cmd["run"] == "launch":
            return self._launch(argv)
        return self._send(200, ui_cmds.run_sync(argv, env, ROOT, timeout))

    # --- write: token required ---
    def do_POST(self):
        if not self._host_ok():
            return self._send(421, {"error": "host no permitido"})
        if not self._origin_ok():
            self.close_connection = True
            return self._send(403, {"error": messages.text("sec_origin_rejected", home=self.server.home)})
        u = urlparse(self.path).path
        if u == "/api/auth/exchange":
            return self._exchange_auth_code()
        if not self._token_ok():
            self.close_connection = True
            return self._send(403, {"error": "token ausente o inválido"})
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            n = -1
        from .images import MAX_IMAGE_BYTES
        from .adjuntos import MAX_ADJUNTO_BYTES
        from .bundle import MAX_BUNDLE_BYTES
        limit = (
            MAX_IMAGE_BYTES if u == "/api/image"
            else MAX_ADJUNTO_BYTES if u == "/api/attach"
            else MAX_BUNDLE_BYTES if u == "/api/project-bundle/import"
            else 100_000
        )
        if not 0 <= n <= limit:
            if 0 < n <= limit + 262_144:
                self.rfile.read(n)   # drain small oversized bodies so Windows does not RST before client reads 413
            self.close_connection = True
            return self._send(413 if n > limit else 400, {"error": "Content-Length inválido"})
        raw = self.rfile.read(n)
        if u == "/api/image":        # raw image bytes; validated by content, not by header
            try:
                return self._send(200, save_image(raw, self.server.home))
            except ValueError as e:
                return self._send(400, {"error": str(e)})
        if u == "/api/project-bundle/import":
            from . import bundle
            proj = parse_qs(urlparse(self.path).query).get("project", [None])[0] or None
            try:
                return self._send(200, bundle.import_bundle(
                    self.server.home, self._store(), raw, target_project=proj, cfg=load_config(self.server.home)
                ))
            except (PolicyError, ValueError) as e:
                return self._send(400, {"error": str(e)})
        if u == "/api/attach":       # raw bytes; filename in X-Nombre (URL-encoded) and optional project in query string
            proj = parse_qs(urlparse(self.path).query).get("project", [None])[0]
            try:
                return self._send(200, save_attachment(raw, self.headers.get("X-Nombre", ""), self.server.home, proj))
            except (PolicyError, ValueError, LookupError) as e:
                return self._send(400, {"error": str(e)})
        if not (self.headers.get("Content-Type") or "").startswith("application/json"):
            return self._send(415, {"error": "se espera JSON"})
        try:
            body = json.loads(raw or b"{}")
        except (json.JSONDecodeError, UnicodeDecodeError):
            return self._send(400, {"error": "JSON inválido"})
        if not isinstance(body, dict):
            return self._send(400, {"error": "se espera un objeto JSON"})
        self._reap()
        try:
            if u == "/api/context":
                proj, sess = body.get("project"), body.get("session")
                prompt, mode, budget = body.get("prompt", ""), body.get("mode"), body.get("budget")
                if not isinstance(proj, str) or not sessions.valid(proj) or (
                    sess is not None and (not isinstance(sess, str) or not sessions.valid(sess))
                ) or not isinstance(prompt, str) or mode not in ("chat", "plan", "agente"):
                    raise ValueError("Proyecto, sesión, mensaje o modo inválido")
                if budget is not None and not isinstance(budget, str):
                    raise ValueError("Presupuesto inválido")
                providers = body.get("providers")
                if providers is not None and (not isinstance(providers, list) or len(providers) > 8
                                              or not all(isinstance(x, str) for x in providers)):
                    raise ValueError("Proveedores inválidos")
                images_count = body.get("images", 0)
                if type(images_count) is not int or not 0 <= images_count <= 4:
                    raise ValueError("Imágenes inválidas")
                home, st = self.server.home, self._store()
                cfg = load_config(home)
                if mode != "agente" and sess:
                    pk = sessions.paquete_sesion(st, cfg, home, proj, sess, prompt, budget, registry={}, en_seco=True)
                    layers = pk["capas"]
                else:
                    memoria = sessions.memoria_proyecto(home, proj, st, prompt)
                    pk = {"chars": len(memoria)}
                    layers = {"memoria": len(memoria)}
                if mode == "chat":
                    kn = proyectos.seleccionar_conocimiento(home, proj, prompt, cfg.get("knowledge_char_budget", 4000))
                    layers["conocimiento"] = kn["chars"]
                ctx_chars = pk["chars"] + layers.get("conocimiento", 0)
                estimates = estimate_context_providers(
                    st, cfg, home, proj, mode, providers, len(prompt) + ctx_chars, images_count
                )
                return self._send(200, {
                    "capas": layers, "chars": ctx_chars, "prompt_chars": len(prompt),
                    "estimates": estimates,
                    "turnos_plegados": pk.get("turnos_plegados", 0),
                    "plegado_estimado": pk.get("plegado_estimado", False),
                })
            if u == "/api/ficha":
                proj, texto = body.get("project"), body.get("texto")
                if not isinstance(proj, str) or not isinstance(texto, str) or len(texto) > ficha.MAX_CHARS:
                    raise ValueError(f"Se espera un proyecto y una ficha de hasta {ficha.MAX_CHARS} caracteres")
                from .ficha_cli import guardar_manual
                anterior = body.get("anterior")
                if not isinstance(anterior, str):
                    raise ValueError("Se espera el contenido anterior de la ficha")
                saved = guardar_manual(self.server.home, self._store(), proj, texto, anterior)
                if saved is None:
                    return self._send(409, {"error": "La ficha cambió o se está actualizando. Vuelve a abrirla."})
                return self._send(200, saved)
            if u == "/api/project":
                proj = body.get("project")
                inst = body.get("instrucciones")
                if not isinstance(proj, str) or not isinstance(inst, str):
                    raise ValueError("project e instrucciones deben ser cadenas")
                proyectos.guardar_instrucciones(self.server.home, proj, inst)
                return self._send(200, {"ok": True, "chars": len(inst)})
            if u == "/api/chat":
                proj = body.get("project")
                sess = body.get("session")
                if not isinstance(proj, str) or not isinstance(sess, str):
                    raise ValueError("project y session son obligatorios")
                if not {"title", "pinned", "estado"} & set(body):
                    raise ValueError("se espera title, pinned o estado")
                st = self._store()
                if "title" in body and body["title"] is not None:
                    proyectos.renombrar(st, proj, sess, body["title"])
                if "pinned" in body and body["pinned"] is not None:
                    if not isinstance(body["pinned"], bool):
                        raise ValueError("pinned debe ser booleano")
                    proyectos.fijar(st, proj, sess, body["pinned"])
                if "estado" in body:         # archive, move to trash, or restore; never deletes tasks
                    proyectos.archivar(st, proj, sess, body["estado"])
                meta = proyectos.meta_sesiones(st).get((proj, sess)) or {}
                return self._send(200, {
                    "project": proj,
                    "session": sess,
                    "title": meta.get("title"),
                    "pinned": bool(meta.get("pinned", False)),
                    "estado": meta.get("estado"),
                })
            if u == "/api/settings":     # project settings; each module validates and writes atomically
                return self._send(200, settings_post(self.server.home, load_config(self.server.home), body))
            if u == "/api/project-init":
                cfg = load_config(self.server.home)
                return self._send(200, apply_project_init(
                    body.get("path"), body.get("approved"), body.get("confirm"), cfg
                ))
            if u == "/api/provider-setup":
                from . import provider_setup
                home = self.server.home
                action = body.get("action")
                if action == "local":
                    return self._send(200, {"provider": provider_setup.select_local(home, body.get("model"))})
                if action == "orchestrator":
                    status = provider_setup.inspect(self._store(), load_config(home))
                    return self._send(200, provider_setup.select_orchestrator(home, status, body.get("project"), body.get("name")))
                if action == "paid":
                    provider_setup.configure_paid(home, body.get("enabled"))
                    return self._send(200, {"ok": True})
                if action == "language":
                    provider_setup.configure_language(home, body.get("language"))
                    return self._send(200, {"ok": True})
                raise ValueError("Unknown provider setup action.")
            if u == "/api/fork":         # branch to edit, retry, or fork (0 tokens)
                from .ramas import bifurcar
                proj, sess, tid = body.get("project"), body.get("session"), body.get("task")
                if not all(isinstance(x, str) for x in (proj, sess, tid)) or not isinstance(body.get("include"), bool):
                    raise ValueError("se esperan project, session, task (cadenas) e include (booleano)")
                return self._send(200, bifurcar(self._store(), proj, sess, tid, body["include"]))
            if u == "/api/ask":
                return self._launch(ask_argv(body, self.server.home), recorded_failure=bool(body.get("auditor")))
            if u == "/api/agent":
                return self._launch(ui_agent.agent_argv(body, self.server.home))
            if u == "/api/run":          # any catalog action, with preview and confirmation
                return self._run(body)
            if u == "/api/approve-plan":     # "ask" mode: clicking is the approval and gets recorded
                return self._launch(ui_agent.approve_plan_argv(body))
            if u == "/api/apply":
                tid = str(body.get("task") or "")
                return self._send(200, ui_agent.post_apply(self._store(), tid, body.get("selection")))
            if u == "/api/pruebas":
                from .pruebas import task_tests
                return self._send(200, task_tests(self._store(), self.server.home, body.get("task"), body.get("scope")))
            if u == "/api/app-restart":
                if not getattr(self.server, "supervised", False) or body.get("confirm") is not True:
                    raise PolicyError("El reinicio necesita confirmación desde la app.")
                self._reap()
                if self.server.children:
                    raise PolicyError("Espera a que terminen las órdenes en curso.")
                return self._send(200, ui_agent.restart_check(self._store(), self.server.home, ROOT,
                                                            body.get("task"), body.get("force") is True))
            if u == "/api/discard":
                tid = str(body.get("task") or "")
                return self._send(200, ui_agent.post_discard(self._store(), tid))
            if u == "/api/memory":       # accept or reject a memory proposal (human approval)
                nid, action = body.get("id"), body.get("action")
                if not isinstance(nid, int) or action not in ("accept", "reject"):
                    raise ValueError("propuesta inválida")
                argv = [sys.executable, "-B", "-m", "synodia", "memory", action, str(nid)]
                r = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True, encoding="utf-8",
                                   errors="replace", stdin=subprocess.DEVNULL, timeout=30, env=self._child_env())
                return self._send(200 if r.returncode == 0 else 400, {"out": (r.stdout + r.stderr).strip()})
            if u in ("/api/cancel", "/api/verdict"):
                tid = str(body.get("task") or "")
                if not tid.startswith("T-") or len(tid) > 40:
                    raise ValueError("tarea inválida")
                argv = [sys.executable, "-B", "-m", "synodia", "cancel" if u.endswith("cancel") else "verdict", tid]
                if u.endswith("verdict"):
                    if body.get("value") not in ("aceptada", "rechazada", "accepted", "rejected"):
                        raise ValueError("veredicto inválido")
                    argv.append(body["value"])
                    att = body.get("attempt")
                    if att:
                        if not (isinstance(att, str) and att.startswith("A-") and len(att) <= 40):
                            raise ValueError("intento inválido")
                        argv += ["--attempt", att]
                r = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True, encoding="utf-8",
                                   errors="replace", stdin=subprocess.DEVNULL, timeout=30, env=self._child_env())
                return self._send(200 if r.returncode == 0 else 400, {"out": (r.stdout + r.stderr).strip()})
        except LookupError as e:
            return self._send(404, {"error": str(e)})
        except (PolicyError, ValueError) as e:
            return self._send(400, {"error": str(e)})
        except subprocess.TimeoutExpired:
            return self._send(504, {"error": "la orden tardó demasiado"})
        return self._send(404, {"error": "ruta desconocida"})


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


def make_server(port: int = DEFAULT_PORT, home: Path | None = None, *, token: str | None = None) -> tuple[ThreadingHTTPServer, str]:
    """Ready loopback server (not yet serving) and its startup URL with a one-time bootstrap code."""
    if port in FORBIDDEN_PORTS:
        raise SystemExit(f"Puerto {port} no permitido.")
    srv = LoopbackServer(("127.0.0.1", port), Handler)
    srv.daemon_threads = True
    srv.home = home or state_home()
    srv.token = token or secrets.token_urlsafe(24)
    srv.boot_codes = {}
    srv.boot_lock = threading.Lock()
    port = srv.server_address[1]                     # with port=0 (tests), the OS picks a free port
    srv.allowed_hosts = {f"127.0.0.1:{port}", f"localhost:{port}"}
    srv.children = []
    return srv, f"http://127.0.0.1:{port}/#code={issue_boot_code(srv)}"


def start_quota_reader(srv):
    """Token-free quota polling for Codex and agy while the page is open.
    config.quota_auto_s sets the interval (300 s by default; 0 disables it)."""
    from .cuotas_auto import LectorCuotas, lectores
    cfg = load_config(srv.home)
    intervalo = cfg.get("quota_auto_s", 300)
    if not intervalo:
        return None
    db = srv.home / "synodia.db"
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
