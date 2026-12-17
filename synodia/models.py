"""Cuánto queda de cada modelo de pago (D20). Sin tokens: solo observaciones oficiales del cliente o datos
declarados por el usuario. Lo que el cliente no expone queda como 'sin dato oficial', nunca estimado.
"""
from __future__ import annotations

import subprocess
import time

from . import adapters as ad
from .router import _ts, quota_windows

NOTES = {
    "claude": "se actualiza en cada respuesta si el CLI informa utilización (rate_limit_event); si no, "
              "decláralo con `synodia quota set claude --remaining N`",
    "codex": "lectura oficial sin tokens con `synodia models --refresh` (codex app-server)",
}


def windows(store, provider: str, family: str | None, now: float | None = None) -> list[dict]:
    """Última observación vigente de cada ventana (semanal, 5 horas…) del proveedor y familia."""
    now = now or time.time()
    out = []
    for q in quota_windows(store, provider, family, now):
        name = (q["window"] or "cuota").split(" / ")[-1]
        name = {"weekly limit remaining": "semanal", "five hour limit remaining": "5 horas"}.get(name.strip().casefold(), name)
        prefix = (q["window"] or "").rpartition(" / ")[0].strip()
        if prefix and prefix.casefold() != provider.casefold() and prefix != family:
            name = f"{prefix} / {name}"
        out.append({"window": name, "remaining": q["remaining"], "resets_at": q["resets_at"], "left": left(q["resets_at"], now),
                    "age_min": round((now - q["observed_at"]) / 60), "source": q["source"]})
    return sorted(out, key=lambda w: w["window"] != "semanal")      # la semanal primero: es la que agota


def fixed_cost(store, provider: str) -> dict | None:
    """D23: coste fijo de entrada por llamada, medido: mediana de (entrada informada − prompt/4) en intentos
    reales exitosos. Es lo que el cliente añade por su cuenta (instrucciones de agente, herramientas).
    D25: sin intentos con imágenes (su coste no es fijo) y, si el cliente pasó a modo liviano, solo los
    intentos desde entonces; mientras no haya ninguno se usan los anteriores, marcados `regime: anterior`."""
    import statistics
    from .consumo import LEAN_SINCE
    rows = store.query("SELECT a.prompt_chars, a.started_at, json_extract(a.usage,'$.input_total') i FROM attempts a "
                       "JOIN tasks t ON t.id=a.task_id WHERE a.provider=? AND a.status='succeeded' AND a.simulated=0 "
                       "AND a.prompt_chars IS NOT NULL AND json_extract(a.usage,'$.input_total') IS NOT NULL "
                       "AND json_extract(t.meta,'$.images') IS NULL", (provider,))
    if not rows:
        return None
    since, regime = LEAN_SINCE.get(provider), None
    if since:
        lean = [r for r in rows if (r["started_at"] or 0) >= since]
        rows, regime = (lean, "liviano") if lean else (rows, "anterior")
    return {"tokens": round(statistics.median(r["i"] - r["prompt_chars"] / 4 for r in rows)), "n": len(rows),
            "regime": regime}


def overview(store, cfg) -> list[dict]:
    rows = []
    rules = cfg.get("model_defaults") or {}
    for name, x in ad.registry(cfg).items():
        if not x.commercial:
            continue
        rule = rules.get(name) or {}
        default = rule.get("*")
        if hasattr(x, "model_base"):
            default = f"{ad.AGY_ALIASES.get(default, default or x.model_base)}-<esfuerzo>"
        rows.append({"provider": name, "family": x.family or name, "installed": x.available(),
                     "default_model": default or "elección del cliente",
                     "windows": windows(store, x.account_key, x.family), "note": NOTES.get(name),
                     "fixed": fixed_cost(store, name)})
    return rows


def agy_models() -> dict[str, list[str]]:
    """`agy models` (sin tokens) agrupado por familia de cuota."""
    r = subprocess.run([ad.native_exe("agy"), "models"], capture_output=True, text=True, encoding="utf-8",
                       errors="replace", timeout=60, stdin=subprocess.DEVNULL)
    fams: dict[str, list[str]] = {}
    for line in r.stdout.splitlines():
        mid = line.split("\t")[0].strip()
        if not mid or " " in mid:
            continue
        fam = "Claude and GPT models (-p agy-claude)" if mid.startswith(("claude-", "gpt-")) else "Gemini Models (-p agy)"
        fams.setdefault(fam, []).append(mid)
    return fams


def left(iso: str | None, now: float | None = None) -> str | None:
    """Tiempo hasta la renovación: '2 d 3 h', '4 h 12 min', '35 min'."""
    t = _ts(iso) if iso else None
    if t is None:
        return None
    s = max(0, int(t - (now or time.time())))
    d, h, m = s // 86400, s % 86400 // 3600, s % 3600 // 60
    return f"{d} d {h} h" if d else (f"{h} h {m} min" if h else f"{m} min")


def _local(iso: str) -> str:
    """'2026-12-19T04:20:34Z' → '19-12 01:20 (en 2 d 17 h)' en la hora local del PC."""
    t = _ts(iso)
    return f"{time.strftime('%d-%m %H:%M', time.localtime(t))}, en {left(iso)}" if t else iso


def render(rows: list[dict]) -> str:
    out = ["Cuota restante por modelo de pago (observada, sin tokens):", ""]
    for r in rows:
        w = " · ".join(f"{x['window']} {x['remaining']:g}%" + (f" (renueva {_local(x['resets_at'])})"
                                                              if x["resets_at"] else "") for x in r["windows"])
        out.append(f"  {r['provider']:<11} {r['family']:<22} {w or 'sin observación vigente'}")
        out.append(f"  {'':<11} modelo por regla: {r['default_model']}" + (f" · {r['note']}" if r["note"] else ""))
        if r.get("fixed"):
            out.append(f"  {'':<11} coste fijo medido: ~{r['fixed']['tokens']:,} tokens de entrada por llamada "
                       f"(mediana de {r['fixed']['n']})")
    return "\n".join(out)
