"""Request validation and local write helpers for the web interface."""
from __future__ import annotations

import json
import sys
from pathlib import Path

from . import adapters as ad
from . import messages, model_preferences, projects
from .policy import state_home
from .version import project_version

PROVIDER_RE = r"^[a-z0-9-]{1,20}$"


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
    argv = [sys.executable, "-B", "-m", "chorastra", "ask", "--json"]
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
    if body.get("exclude") is not None:
        from .usage import CONTEXT_PARTS
        raw_ex = body["exclude"]
        if not isinstance(raw_ex, list) or not all(isinstance(k, str) and k in CONTEXT_PARTS for k in raw_ex):
            raise ValueError("exclude inválido")
        for k in dict.fromkeys(raw_ex):
            argv += ["--exclude", k]
    excluded = set(body.get("exclude") or ())
    if body.get("files") and "files" not in excluded:      # text dropped in chat, uploaded via /api/attach
        from .attachments import rutas
        for path in rutas(home or state_home(), body["files"]):
            argv += ["-f", str(path)]
    return argv + ["--", prompt]          # a prompt starting with "-" must not be parsed as an option


def set_auxiliary_model(home: Path, cfg: dict, raw_name) -> str:
    """Persist the free local auxiliary model used for summaries and maintenance."""
    from .policy import atomic_write_text, load_config
    name = "" if raw_name is None else str(raw_name).strip()
    if name.lower() in ("", "none"):
        chosen = ""
    else:
        reg = ad.registry(cfg)
        adapter = reg.get(name)
        if adapter is None:
            raise ValueError(messages.text("aux_err_unknown", cfg, name=name))
        if adapter.commercial:
            raise ValueError(messages.text("aux_err_commercial", cfg, name=name))
        chosen = name
    cfg_path = Path(home) / "config.json"
    stored = json.loads(cfg_path.read_text(encoding="utf-8")) if cfg_path.is_file() else dict(load_config(home))
    if chosen:
        stored["session_summarizer"] = chosen
        stored.pop("ficha_resumidor", None)
    else:
        stored.pop("session_summarizer", None)
        stored.pop("ficha_resumidor", None)
    atomic_write_text(cfg_path, json.dumps(stored, indent=2, ensure_ascii=False) + "\n", prefix=".config.")
    return chosen


def settings_get(home: Path, cfg: dict, proj: str, *, store=None) -> dict:
    """Project settings editable from the UI (permission mode, spend threshold, and orchestrator chain)
    plus the session budget, auxiliary local model, and application version. Local read, 0 tokens."""
    from . import orchestration, permissions
    if not isinstance(proj, str) or not proj:
        raise ValueError("proyecto obligatorio")
    results = {}
    if store is not None:
        rows = store.query(
            """SELECT json_extract(meta, '$.pruebas') results FROM tasks
               WHERE kind='agent' AND COALESCE(json_extract(meta, '$.project'),
                                                json_extract(meta, '$.proyecto'), 'general')=?
                 AND json_type(meta, '$.pruebas')='object'
               ORDER BY updated_at DESC LIMIT 1""", (proj,))
        if rows:
            results = {scope: {"rc": result.get("rc"), "duration": result.get("duracion")}
                       for scope, result in json.loads(rows[0]["results"]).items()
                       if scope in ("copia", "real") and isinstance(result, dict)}
    reg = ad.registry(cfg)
    aux = cfg.get("session_summarizer") or cfg.get("ficha_resumidor") or ""
    local_provs = sorted(k for k, v in reg.items() if not v.commercial)
    return {"project": proj, "test_results": results, "permisos": permissions.get(home, proj), "modos": list(permissions.MODES),
            "orquestacion": orchestration.get(home, proj), "proveedores": sorted(reg),
            "local_providers": local_provs, "auxiliary_model": aux,
            "presupuesto": cfg.get("session_budget", "normal"), "version": project_version(),
            "model_preferences": model_preferences.get(store, proj) if store is not None else {}}


def settings_post(home: Path, cfg: dict, body: dict, *, store=None) -> dict:
    """Writes only the provided fields, each with its module's validation (and atomic write)."""
    from . import orchestration, permissions
    from .policy import load_config
    proj = body.get("project")
    if not isinstance(proj, str) or not proj:
        raise ValueError("proyecto obligatorio")
    perm = {k: body[k] for k in ("modo", "umbral_tokens", "pruebas", "pruebas_timeout_s") if k in body}
    if perm:
        permissions.set_(home, proj, **perm)
    if "cadena" in body or "ejecutores" in body:
        orchestration.set_(home, proj, cadena=body.get("cadena"), ejecutores=body.get("ejecutores"),
                      nombres_validos=set(ad.registry(cfg)))
    has_aux = "auxiliary_model" in body
    if has_aux:
        set_auxiliary_model(home, cfg, body.get("auxiliary_model"))
    if not perm and "cadena" not in body and "ejecutores" not in body and not has_aux:
        raise ValueError("nada que cambiar")
    fresh_cfg = load_config(home) if has_aux else cfg
    return settings_get(home, fresh_cfg, proj, store=store)


def save_attachment(raw: bytes, name_q: str, home: Path, proj: str | None) -> dict:
    """Saves a text file dropped in chat. With `proj`, also adds it to the project knowledge base
    (same credential filter as the CLI)."""
    from urllib.parse import unquote
    from .attachments import guardar, ruta
    r = guardar(home, unquote(name_q or ""), raw)
    if proj:
        r["conocimiento"] = projects.agregar_conocimiento(home, proj, ruta(home, r["sha256_16"]))
    return r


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
