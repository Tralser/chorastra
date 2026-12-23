"""Pure read/aggregation payloads for the local web interface (no HTTP layer)."""
from __future__ import annotations

import json
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Lock
from pathlib import Path

from . import adapters as ad
from . import access, later, messages, today
from .handoff import usage_by_provider
from .policy import DATA_CLASSES, PolicyError, admit, in_auto
from .store import Store


class LocalReadiness:
    """Cache token-free readiness checks, sharing one probe for profiles on the same server."""

    def __init__(self):
        self.lock = Lock()
        self.entries = {}

    def get(self, adapters):
        from .local_models import discover_ollama, discover_openai

        def query(adapter):
            discover = discover_ollama if adapter.style == "ollama" else discover_openai
            try:
                return set(discover(adapter.url, timeout=0.75))
            except (PolicyError, ValueError):
                return set()

        def target(adapter):
            return adapter.url.split("/api/")[0].split("/v1/")[0], adapter.style

        locals_ = [adapter for adapter in adapters if isinstance(adapter, ad.HttpLocal)]
        targets = {target(adapter): adapter for adapter in locals_}
        with self.lock:
            now = time.monotonic()
            stale = [key for key in targets if key not in self.entries or now - self.entries[key][0] >= 20]
            if stale:
                with ThreadPoolExecutor(max_workers=min(8, len(stale))) as executor:
                    models = list(executor.map(query, (targets[key] for key in stale)))
                self.entries.update((key, (now, value)) for key, value in zip(stale, models))
            self.entries = {key: self.entries[key] for key in targets}
            ready = {}
            for adapter in locals_:
                names = self.entries[target(adapter)][1]
                model = adapter.default_model
                ready[adapter.name] = model in names or (adapter.style == "ollama" and model + ":latest" in names)
            return ready


def state(store: Store, cfg: dict, readiness: LocalReadiness | None = None) -> dict:
    from .localserve import configured_launcher
    from .router import claude_quota_needs_confirmation, pace_state, reserve_state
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
    registry = ad.registry(cfg)
    local_ready = readiness.get(registry.values()) if readiness is not None else {}
    for name, x in registry.items():
        allowed_data = []
        for data in DATA_CLASSES:
            try:
                admit(cfg, x, data)
            except PolicyError:
                continue
            allowed_data.append(data)
        acc = store.account(x.account_key)
        blocked = access.known(store, x)
        rem, win = reserve_state(store, cfg, x) if x.commercial and not blocked else (None, None)
        turn, going = pace_state(store, x) if x.commercial and not blocked else (0, {})
        from .models import windows
        providers.append({"name": name, "commercial": x.commercial, "installed": x.available(),
                          "access": blocked,
                          "windows": windows(store, x.account_key, x.family) if x.commercial and not blocked else [],
                          "fixed": __import__("chorastra.models", fromlist=["x"]).fixed_cost(store, name) if x.commercial else None,
                          "default_model": ((cfg.get("model_defaults") or {}).get(name) or {}).get("*"),
                          "models": ad.model_options(x), "local_ready": local_ready.get(name),
                          "allowed_data": allowed_data, "vision": x.vision, "in_auto": in_auto(cfg, name),
                          "exclusive_local": bool(configured_launcher(cfg, name)),
                          "remaining": rem, "window": win, "turn": turn, "max_chars": x.max_chars, "expires_pct": going.get("left_at_reset"),
                          "quota_needs_confirmation": name == "claude" and claude_quota_needs_confirmation(store),
                          "account": acc["label"] if acc else None,
                          "confirmed": bool(acc["confirmed"]) if acc else None,
                          "reserve": rem is not None and rem <= cfg.get("quota_reserve_pct", 5)})
    notes = store.query("SELECT id, kind, text, project FROM notes WHERE closed_at IS NULL ORDER BY kind, id")
    seq = store.query("SELECT max(seq) s FROM events")[0]["s"] or 0
    template_projects = [row["project"] for row in store.query(
        "SELECT DISTINCT project FROM project_templates ORDER BY project"
    )]
    return {"tasks": tasks, "attempts": atts, "providers": providers, "notes": notes, "seq": seq,
            "template_projects": template_projects, "later": later.pending(store), "waiting": len(today.waiting(store, time.time())),
            "usage7d": usage_by_provider(store, time.time() - 7 * 86400),
            "policy": {"allow_commercial": cfg.get("allow_commercial"), "auto_commercial": cfg.get("auto_commercial"),
                       "reserve_pct": cfg.get("quota_reserve_pct", 5)}}


STREAM_MAX = 4_000_000          # bytes of stream.jsonl read per live attempt (claude sends deltas)


def ask_stream(store, home: Path, cfg: dict, tid: str) -> dict:
    """Live text for each attempt of a query. While running, reads the attempt's stream.jsonl parsed
    by its adapter (`partial`); once finished, returns the saved output. 0 tokens: local files only."""
    if not isinstance(tid, str) or not tid.startswith("T-") or len(tid) > 40:
        raise ValueError(messages.text("err_task"))
    task, atts = store.task(tid)
    if not task:
        raise LookupError(messages.text("err_task_missing"))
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


def project_init_payload(folder: str, cfg: dict) -> dict:
    """Return a sanitized `chorastra init` diagnosis for an existing, non-protected folder (0 tokens)."""
    from . import assistant
    from .policy import is_protected
    if not isinstance(folder, str) or not folder.strip():
        raise ValueError(messages.text("init_err_path", cfg))
    root = Path(folder).expanduser().resolve()
    if not root.is_dir() or is_protected(root):
        raise ValueError(messages.text("init_err_path", cfg))
    diag = assistant.diagnosticar(root, cfg=cfg)
    status = diag["estado"]
    return {
        "folder": diag["carpeta"],
        "status": status,
        "status_label": messages.text(assistant._STATUS_KEYS[status], cfg) if status in assistant._STATUS_KEYS else status,
        "findings": [{"ok": bool(h["ok"]), "text": h["texto"]} for h in diag["hallazgos"]],
        "proposals": [
            {
                "n": p["n"],
                "type": p["tipo"],
                "type_label": messages.text(assistant._TYPE_KEYS[p["tipo"]], cfg) if p["tipo"] in assistant._TYPE_KEYS else p["tipo"],
                "path": p["ruta"],
                "reason": p["motivo"],
            }
            for p in diag["propuestas"]
        ],
    }


def apply_project_init(folder: str, approved, confirm, cfg: dict) -> dict:
    """Apply explicitly confirmed `chorastra init` proposals and return results plus fresh diagnosis."""
    from . import assistant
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
    diag = assistant.diagnosticar(root, cfg=cfg)
    valid_nums = {p["n"] for p in diag["propuestas"]}
    chosen = set(approved)
    if not chosen.issubset(valid_nums):
        raise ValueError(messages.text("init_err_approved", cfg))
    res = assistant.aplicar(root, diag, chosen, cfg=cfg)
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
    routed: list[str] | None = None,
) -> list[dict]:
    """Compute measured fixed + prompt/context input token estimates (0 tokens). `routed`: whom Auto would choose."""
    from . import orchestration
    from .router import too_long
    from .usage import estimate
    from .images import TOKENS_PER_IMAGE_MAX
    reg = ad.registry(cfg)
    chosen: list[str] = []
    if isinstance(providers, list):
        for name in providers:
            if isinstance(name, str) and name in reg and name not in chosen:
                chosen.append(name)
    if not chosen:
        if mode == "plan":
            chain = orchestration.get(home, proj).get("cadena") or []
            chosen = [n for n in chain[:1] if n in reg]
        elif mode == "chat":
            chosen = [n for n in routed or [] if n in reg]
    img_tokens = max(0, int(images_count)) * TOKENS_PER_IMAGE_MAX
    rows = []
    for name in chosen:
        row = estimate(st, reg[name], total_chars)
        if too_long(reg[name], total_chars):
            row["max_chars"] = reg[name].max_chars
        if img_tokens:
            row["prompt"] += img_tokens
            if row["total"] is not None:
                row["total"] += img_tokens
        rows.append(row)
    return rows


def metrics_payload(st: Store, cfg: dict, days: int) -> dict:
    """Local usage and quality metrics for 7 or 30 days (SQLite read only, 0 tokens)."""
    from . import usage, models, report
    if days not in (7, 30):
        raise ValueError(messages.text("err_days_choice"))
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
    for row in usage.por_modo(st, since=since):
        modes.append({
            "mode": row["mode"],
            "mode_label": usage._mode_label(row["mode"], cfg),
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
            "accepted_per_100k": rep.get("aceptadas_por_100k"),
        },
        "context_savings": rep.get("ahorro_contexto") or {
            "tasks": 0, "full_chars": 0, "sent_chars": 0, "saved_chars": 0, "saved_tokens_est": 0,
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
