"""Relevo determinista: se genera desde el estado persistido, sin pedir a ningún modelo que resuma."""
from __future__ import annotations

import json
import subprocess
import re
import time
from pathlib import Path

from .store import Store

FIELDS = ("input_total", "input_cached", "input_uncached", "output", "reasoning")


def git(root: Path, *args) -> str:
    r = subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True, encoding="utf-8")
    return r.stdout.strip() if r.returncode == 0 else f"(git {' '.join(args)} falló)"


def usage_by_provider(store: Store, since: float = 0.0, include_simulated=False) -> dict:
    rows = store.query("SELECT provider, status, usage, simulated, duration_s FROM attempts "
                       "WHERE COALESCE(started_at,0) >= ?", (since,))
    agg: dict[str, dict] = {}
    for r in rows:
        if r["simulated"] and not include_simulated:
            continue
        a = agg.setdefault(r["provider"], {"attempts": 0, "succeeded": 0, "without_usage": 0, "seconds": 0.0,
                                           **{f: 0 for f in FIELDS}, "unknown": {f: 0 for f in FIELDS}})
        a["attempts"] += 1
        a["succeeded"] += r["status"] == "succeeded"
        a["seconds"] += r["duration_s"] or 0
        u = json.loads(r["usage"] or "{}")
        if not u:
            a["without_usage"] += 1
            continue
        for f in FIELDS:
            if u.get(f) is None:
                a["unknown"][f] += 1
            else:
                a[f] += u[f]
    for a in agg.values():
        with_usage = a["attempts"] - a["without_usage"]
        a["unknown_fields"] = sorted(f for f, n in a["unknown"].items() if n)
        # Desconocido en todos: None. Desconocido en algunos: la suma es un mínimo, no un total.
        a["partial_fields"] = sorted(f for f, n in a["unknown"].items() if 0 < n < with_usage)
        for f, n in a.pop("unknown").items():
            if with_usage and n == with_usage:
                a[f] = None
        a["seconds"] = round(a["seconds"], 1)
    return agg



def headline(text: str, limit: int = 90) -> str:
    """Titular de una nota: la primera frase (hasta «: » o «. »), sin pasar de `limit` caracteres."""
    m = re.search(r"(:|\.)\s", text)
    head = text[:m.start()] if m and m.start() >= 12 else text
    return head if len(head) <= limit else head[:limit - 1].rstrip() + "…"

def render(store: Store, root: Path) -> str:
    now = time.strftime("%Y-%m-%d %H:%M")
    notes = store.query("SELECT * FROM notes WHERE closed_at IS NULL AND state='active' "
                        "AND project IN ('synodia','global') ORDER BY kind, id")
    open_tasks = store.query("SELECT id, kind, status, objective FROM tasks WHERE status IN "
                             "('queued','running','waiting_quota','partial') ORDER BY created_at DESC LIMIT 20")
    recent = store.query("SELECT t.id, t.status, t.objective, group_concat(a.provider || ':' || a.status, ', ') AS att "
                         "FROM tasks t JOIN attempts a ON a.task_id=t.id GROUP BY t.id "
                         "ORDER BY t.created_at DESC LIMIT 10")
    quota = store.query("SELECT provider, window, remaining, unit, resets_at, state, source, "
                        "max(observed_at) AS observed_at FROM quota_obs WHERE provider NOT LIKE 'fake%' GROUP BY provider, window ORDER BY provider")
    out = [f"# Relevo — generado {now}", "",
           "Generado por `python -m synodia handoff` desde `.state/synodia.db` y Git. No editar a mano: añade notas con",
           "`python -m synodia note add <decision|next|blocker|evidence> \"texto\"` y regenera.", "",
           "## Repositorio", "",
           f"- Ruta: `{root}`",
           f"- Rama y HEAD: `{git(root, 'rev-parse', '--abbrev-ref', 'HEAD')}` @ `{git(root, 'rev-parse', '--short', 'HEAD')}`",
           "- Cambios sin commit:", "", "```", git(root, "status", "--short") or "(limpio)", "```", ""]
    for kind, title in (("objective", "Objetivo"), ("rule", "Reglas"), ("next", "Próximas acciones"), ("blocker", "Bloqueos"), ("decision", "Decisiones vigentes"),
                        ("evidence", "Evidencia registrada")):
        items = [n for n in notes if n["kind"] == kind]
        if kind == "evidence":      # D27: solo id y titular; el texto entero con `synodia note show <id>`
            out += [f"## {title} (texto completo: `synodia note show <id>`)", ""] + (
                [f"- [{n['id']}] {headline(n['text'])}" for n in items] or ["- (ninguna)"]) + [""]
            continue
        out += [f"## {title}", ""] + ([f"- [{n['id']}] {n['text']}" + (f" ({n['ref']})" if n["ref"] else "")
                                       for n in items] or ["- (ninguna)"]) + [""]
    out += ["## Tareas abiertas", ""] + ([f"- `{t['id']}` {t['kind']} **{t['status']}**: {t['objective'][:90]}"
                                          for t in open_tasks] or ["- (ninguna)"]) + [""]
    out += ["## Últimas tareas", ""] + [f"- `{t['id']}` **{t['status']}** [{t['att']}] {t['objective'][:70]}"
                                        for t in recent] + [""]
    out += ["## Consumo observado (intentos reales, sin simulados)", "",
            "| Proveedor | Intentos | OK | Entrada | En caché | Sin caché | Salida | Campos desconocidos |",
            "|---|---:|---:|---:|---:|---:|---:|---|"]
    def cell(a, f):
        v = a[f]
        return "desconocido" if v is None else (f"≥{v}" if f in a["partial_fields"] else str(v))
    for p, a in sorted(usage_by_provider(store).items()):
        out.append(f"| {p} | {a['attempts']} | {a['succeeded']} | " + " | ".join(cell(a, f) for f in
                   ("input_total", "input_cached", "input_uncached", "output")) +
                   f" | {', '.join(a['unknown_fields']) or '-'} |")
    out += ["", "## Cuota observada", ""]
    out += [f"- {q['provider']} · {q['window'] or '-'}: {q['state']}"
            + (f", {q['remaining']}{q['unit'] or ''} restante" if q["remaining"] is not None else "")
            + (f", renueva {q['resets_at']}" if q["resets_at"] else "")
            + f" (fuente {q['source']}, {time.strftime('%Y-%m-%d %H:%M', time.localtime(q['observed_at']))})"
            for q in quota] or ["- Sin observaciones. Desconocida."]
    return "\n".join(out) + "\n"
