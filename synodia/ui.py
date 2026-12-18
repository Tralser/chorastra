"""Interfaz web local (F5). Solo loopback, sin dependencias. Las acciones invocan la misma CLI, así que la
política (admisión, cuenta, reserva, esfuerzo) es idéntica a la de la terminal.

Seguridad (REV-03): escucha en 127.0.0.1 y rechaza cabeceras Host ajenas (rebinding DNS). Toda ruta /api exige
el token aleatorio de la sesión, que nunca se sirve por HTTP: solo aparece en la URL de arranque que imprime la
consola (fragmento #t=, que el navegador no envía al servidor). Otro usuario o proceso local que alcance el
puerto no puede leer tareas ni gastar cuota sin ese token.
"""
from __future__ import annotations

import json
import os
import secrets
import socket
import subprocess
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

from . import adapters as ad
from . import ficha, messages, proyectos, sessions, ui_agent, ui_cmds
from .handoff import usage_by_provider
from .policy import PolicyError, load_config, state_home
from .store import Store

ROOT = Path(__file__).resolve().parent.parent
PAGE = Path(__file__).with_name("ui_v2.html")           # D43: dirección «Planetario»
V2_JS = Path(__file__).with_name("ui_v2.js")
CLASSIC = Path(__file__).with_name("ui_page.html")      # D24 «Consola», en /clasica como respaldo
FAVICON = Path(__file__).with_name("ui_favicon.svg")   # logo «Órbita» (D24), estático y sin datos
REVIEW_JS = Path(__file__).with_name("ui_review.js")
PALETTE_JS = Path(__file__).with_name("ui_palette.js")   # D41: paleta de acciones (Ctrl+K)
MD_JS = Path(__file__).with_name("ui_md.js")              # V5b: markdown seguro (sin innerHTML)
DEFAULT_PORT = 18800
FORBIDDEN_PORTS = {8080}                 # reservado por el usuario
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
    if not prompt or len(prompt) > 20000:
        raise ValueError("prompt vacío o demasiado largo")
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
    if prefer is not None:           # D44: con -p auto, «solo locales» los pone primero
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
    model = body.get("model")                    # D41: modelo concreto (la CLI exige un solo proveedor)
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
    more = body.get("y") or []                   # D41: otras preguntas en la misma llamada (un solo coste fijo)
    if not (isinstance(more, list) and len(more) <= 8 and all(isinstance(q, str) and 0 < len(q.strip()) <= 4000
                                                              and "\x00" not in q for q in more)):
        raise ValueError("preguntas agrupadas inválidas")
    for q in more:
        argv += [f"--y={q.strip()}"]
    if body.get("use_reserve") is True:
        argv += ["--use-reserve"]
    if body.get("session"):                      # D19: proyecto y sesión (conversación agrupada)
        from .sessions import valid
        proj = body.get("project") or "general"
        if not (valid(body["session"]) and valid(proj)):
            raise ValueError("proyecto o sesión inválidos")
        argv += ["--project", proj, "--session", body["session"]]
        if body.get("memory"):
            argv += ["--memory", proj]
        if body.get("presupuesto") in ("economico", "normal", "profundo"):      # V3
            argv += ["--presupuesto", body["presupuesto"]]
    for path in image_paths(body.get("images"), home):     # D26: adjuntas antes por /api/image
        argv += ["--imagen", str(path)]
    if body.get("files"):                                  # V5c: texto soltado en el chat, subido por /api/attach
        from .adjuntos import rutas
        for path in rutas(home or state_home(), body["files"]):
            argv += ["-f", str(path)]
    return argv + ["--", prompt]          # REV-03 #2: un prompt que empieza por "-" no se toma como opción


def settings_get(home: Path, cfg: dict, proj: str) -> dict:
    """V5c: ajustes del proyecto que la interfaz deja cambiar (modo de permisos, umbral de gasto y cadena del
    orquestador) más el presupuesto de sesión por defecto. Lectura local, 0 tokens."""
    from . import orquesta, permisos
    if not isinstance(proj, str) or not proj:
        raise ValueError("proyecto obligatorio")
    return {"project": proj, "permisos": permisos.get(home, proj), "modos": list(permisos.MODES),
            "orquestacion": orquesta.get(home, proj), "proveedores": sorted(ad.registry(cfg)),
            "presupuesto": cfg.get("session_budget", "normal")}


def settings_post(home: Path, cfg: dict, body: dict) -> dict:
    """Escribe solo los campos presentes, cada uno con la validación (y la escritura atómica) de su módulo."""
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
    """V5c: guarda un archivo de texto soltado en el chat. Con `proj`, además lo agrega al conocimiento del
    proyecto (mismo filtro de credenciales que la CLI)."""
    from urllib.parse import unquote
    from .adjuntos import guardar, ruta
    r = guardar(home, unquote(name_q or ""), raw)
    if proj:
        r["conocimiento"] = proyectos.agregar_conocimiento(home, proj, ruta(home, r["sha256_16"]))
    return r


STREAM_MAX = 4_000_000          # bytes de stream.jsonl que se leen por intento en vivo (claude manda deltas)


def ask_stream(store, home: Path, cfg: dict, tid: str) -> dict:
    """V5b: texto en vivo de cada intento de una consulta. En curso, del stream.jsonl del intento, interpretado
    por su adaptador (`partial`); terminado, la salida guardada. 0 tokens: solo lee archivos locales."""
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
        if live:
            adapter = reg.get(a["provider"]) or (ad.Fake(a["provider"]) if a["provider"].startswith("fake") else None)
            f = home / "runs" / a["id"] / "stream.jsonl"
            text = ""
            if adapter and f.is_file():
                with open(f, "rb") as fh:
                    size = fh.seek(0, 2)
                    fh.seek(max(0, size - STREAM_MAX))
                    raw = fh.read().decode("utf-8", "replace")
                text = adapter.partial(raw)
        out.append({"id": a["id"], "provider": a["provider"], "status": a["status"], "live": live,
                    "started_at": a.get("started_at"), "text": text})
    return {"task": tid, "status": task["status"], "attempts": out}


IMAGE_EXT = {"image/png": ".png", "image/jpeg": ".jpg", "image/webp": ".webp"}


def save_image(raw: bytes, home: Path) -> dict:
    """D26: la página no conoce rutas; la imagen subida se guarda por su hash en .state/adjuntos (nunca en la
    base) y `ask --imagen` la valida y registra igual que una ruta del CLI."""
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


class Handler(BaseHTTPRequestHandler):
    server_version = "synodia-ui"

    def log_message(self, fmt, *args):      # silencioso: el registro real está en la base de datos
        pass

    # --- utilidades ---
    def _host_ok(self):
        host = (self.headers.get("Host") or "").lower()
        return host in self.server.allowed_hosts

    def _token_ok(self):
        return secrets.compare_digest(self.headers.get("X-Synodia-Token", ""), self.server.token)

    def _child_env(self):
        return {**os.environ, "SYNODIA_HOME": str(self.server.home)}       # REV-03 #3: misma base que la vista

    def _reap(self):
        self.server.children = [c for c in getattr(self.server, "children", []) if c.poll() is None]

    def _send(self, code, body, ctype="application/json; charset=utf-8", headers=None):
        data = body if isinstance(body, bytes) else json.dumps(body, ensure_ascii=False, default=str).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Content-Security-Policy",
                         "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; "
                         "connect-src 'self'; frame-ancestors 'none'")
        if headers:
            for k, v in headers.items():
                self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    def _store(self):
        return Store(self.server.home / "synodia.db")

    # --- lectura ---
    def do_GET(self):
        if not self._host_ok():
            return self._send(421, {"error": "host no permitido"})
        u = urlparse(self.path)
        if u.path in ("/", "/clasica", "/messages.js"):
            from .messages import browser_script, installation_language, page
            code = installation_language(self.server.home)
            if u.path == "/messages.js":
                return self._send(200, browser_script(code).encode("utf-8"), "text/javascript; charset=utf-8")
            template = CLASSIC if u.path == "/clasica" else PAGE
            return self._send(200, page(template.read_text(encoding="utf-8"), code).encode("utf-8"),
                              "text/html; charset=utf-8")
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
        if getattr(self.server, "cuotas", None):   # V3: la página sondea cada 1–4 s si está visible = app abierta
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
        if u.path == "/api/commands":     # D41: catálogo de acciones para la paleta (Ctrl+K)
            cfg = load_config(self.server.home)
            return self._send(200, ui_cmds.catalog(sorted(ad.registry(cfg)), lang=messages.language(cfg)))
        if u.path == "/api/dirs":         # D41: selector de carpeta, solo lectura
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
            return self._send(200, inspect(st, load_config(self.server.home)))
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
                                                     "plan", "orquestador", "modo", "discarded", "applied", "audit", "automatic_audit", "pruebas", "commit")}   # D43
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
                                        "ORDER BY id", (t["id"],))      # D45: propuestas MEMORIA(...) del turno
                out.append(t)
            return self._send(200, out)
        if u.path == "/api/health":       # cero tokens: mismo chequeo que `synodia check`
            from .health import checks
            rows = checks(st, load_config(self.server.home))
            pend = st.query("SELECT id, kind, project, source, text FROM notes WHERE state='proposed' ORDER BY id")
            return self._send(200, {"checks": [{"s": s, "what": w, "detail": d} for s, w, d in rows],
                                    "pending": pend})
        if u.path.startswith("/api/task/"):
            t, att = st.task(u.path.rsplit("/", 1)[-1])
            if not t:
                return self._send(404, {"error": "no existe"})
            meta = json.loads(t["meta"] or "{}")
            t["meta"] = {k: meta.get(k) for k in ("data", "effort", "route", "context_refs", "verdict",
                                                  "verdict_note", "selection", "source_task", "images",
                                                  "plan", "orquestador", "project", "session", "modo")}   # D43
            for a in att:
                a["usage"] = json.loads(a["usage"] or "{}")
                a["usage"].pop("raw", None); a["usage"].pop("raw_cumulative", None)
            return self._send(200, {"task": t, "attempts": att})
        return self._send(404, {"error": "ruta desconocida"})

    def _launch(self, argv: list[str], *, recorded_failure: bool = False):
        log = self.server.home / "ui-ask.log"
        start = log.stat().st_size if log.exists() else 0
        with open(log, "ab") as fh:     # proceso independiente: sobrevive a la página
            child = subprocess.Popen(
                argv, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=fh, stderr=fh, env=self._child_env(),
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            self.server.children.append(child)
        try:                            # un rechazo de política sale en ~1 s: mostrarlo en la página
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
        env, timeout = self._child_env(), cmd.get("timeout", 60)
        if ui_cmds.needs_confirm(cmd, args) and not confirmed:
            if cmd["preview"] == "dry":            # la CLI en seco: sin --si solo muestra lo que haría
                prev = ui_cmds.run_sync(argv, env, ROOT, timeout)["out"]
            elif cmd["preview"] == "estimar":      # ask --estimar: 0 tokens
                prev = ui_cmds.run_sync(ui_cmds.build(cid, args, provs, extra=["--estimar"], lang=lang), env, ROOT, timeout)["out"]
            elif cmd["preview"] == "estimate":
                prev = ui_cmds.estimate_text(self._store(), cfg, self.server.home, cmd, args)
            else:
                prev = tr["cmd_preview_spends_quota"]
            return self._send(200, {"confirm": True, "risk": cmd["risk"], "title": tr.get(cmd["title"], cmd["title"]), "preview": prev})
        if cmd["run"] == "launch":
            return self._launch(argv)
        return self._send(200, ui_cmds.run_sync(argv, env, ROOT, timeout))

    # --- escritura: token obligatorio ---
    def do_POST(self):
        if not self._host_ok():
            return self._send(421, {"error": "host no permitido"})
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            n = -1
        from .images import MAX_IMAGE_BYTES
        from .adjuntos import MAX_ADJUNTO_BYTES
        u = urlparse(self.path).path
        limit = MAX_IMAGE_BYTES if u == "/api/image" else MAX_ADJUNTO_BYTES if u == "/api/attach" else 100_000
        if not 0 <= n <= limit:
            self.close_connection = True
            return self._send(413 if n > limit else 400, {"error": "Content-Length inválido"})
        raw = self.rfile.read(n)     # se lee antes de rechazar: Windows corta la conexión si queda cuerpo sin leer
        if not self._token_ok():
            return self._send(403, {"error": "token ausente o inválido"})
        if u == "/api/image":        # D26: bytes crudos de la imagen; se valida por contenido, no por cabecera
            try:
                return self._send(200, save_image(raw, self.server.home))
            except ValueError as e:
                return self._send(400, {"error": str(e)})
        if u == "/api/attach":       # V5c: bytes crudos; nombre en X-Nombre (codificado) y proyecto opcional en la URL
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
                return self._send(200, {
                    "capas": layers, "chars": pk["chars"] + layers.get("conocimiento", 0),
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
                if "estado" in body:         # D44: archivar, a la papelera o restaurar; no borra tareas
                    proyectos.archivar(st, proj, sess, body["estado"])
                meta = proyectos.meta_sesiones(st).get((proj, sess)) or {}
                return self._send(200, {
                    "project": proj,
                    "session": sess,
                    "title": meta.get("title"),
                    "pinned": bool(meta.get("pinned", False)),
                    "estado": meta.get("estado"),
                })
            if u == "/api/settings":     # V5c: ajustes del proyecto; cada módulo valida y escribe atómico
                return self._send(200, settings_post(self.server.home, load_config(self.server.home), body))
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
            if u == "/api/fork":         # V5b: rama para editar, reintentar o bifurcar (0 tokens)
                from .ramas import bifurcar
                proj, sess, tid = body.get("project"), body.get("session"), body.get("task")
                if not all(isinstance(x, str) for x in (proj, sess, tid)) or not isinstance(body.get("include"), bool):
                    raise ValueError("se esperan project, session, task (cadenas) e include (booleano)")
                return self._send(200, bifurcar(self._store(), proj, sess, tid, body["include"]))
            if u == "/api/ask":
                return self._launch(ask_argv(body, self.server.home), recorded_failure=bool(body.get("auditor")))
            if u == "/api/agent":
                return self._launch(ui_agent.agent_argv(body, self.server.home))
            if u == "/api/run":          # D41: cualquier acción del catálogo, con vista previa y confirmación
                return self._run(body)
            if u == "/api/approve-plan":     # «preguntar» (V2): el clic es la aprobación; queda registrada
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
            if u == "/api/memory":       # aceptar o rechazar una propuesta de memoria (aprobación humana)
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
                    if body.get("value") not in ("aceptada", "rechazada"):
                        raise ValueError("veredicto inválido")
                    argv.append(body["value"])
                    att = body.get("attempt")
                    if att:
                        if not (isinstance(att, str) and att.startswith("A-") and len(att) <= 40):
                            raise ValueError("intento inválido")
                        argv += ["--intento", att]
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
    """En Windows, SO_REUSEADDR (el valor de HTTPServer) deja que otro proceso abra el mismo puerto y le robe
    peticiones; se usa SO_EXCLUSIVEADDRUSE para que un segundo `ui`/`app` falle en vez de compartirlo (D28)."""
    allow_reuse_address = os.name != "nt"

    def server_bind(self):
        if os.name == "nt" and hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        super().server_bind()


def make_server(port: int = DEFAULT_PORT, home: Path | None = None, *, token: str | None = None) -> tuple[ThreadingHTTPServer, str]:
    """Servidor loopback listo (aún sin atender) y su URL de arranque con el token. Lo comparten `ui` y `app`."""
    if port in FORBIDDEN_PORTS:
        raise SystemExit(f"Puerto {port} no permitido.")
    srv = LoopbackServer(("127.0.0.1", port), Handler)
    srv.daemon_threads = True
    srv.home = home or state_home()
    srv.token = token or secrets.token_urlsafe(24)
    port = srv.server_address[1]                     # con port=0 (pruebas) el sistema elige uno libre
    srv.allowed_hosts = {f"127.0.0.1:{port}", f"localhost:{port}"}
    srv.children = []
    return srv, f"http://127.0.0.1:{port}/#t={srv.token}"


def start_quota_reader(srv):
    """V3 (nota 91): lectura de cuotas de Codex y agy sin tokens mientras la página esté abierta.
    config.quota_auto_s fija el intervalo (300 s por defecto; 0 la apaga)."""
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
    print(f"synodia ui en {url}\n(solo loopback; la URL incluye el token de esta sesión: no la compartas; Ctrl+C cierra)",
          flush=True)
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
