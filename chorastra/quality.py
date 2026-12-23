"""Measured quality by provider and mode, from verdicts. Deterministic, without models.

Attribution: a per-answer verdict (council, `verdict --intento`) counts for its provider; the task
verdict counts only if it had a single real successful attempt (in councils it is not split). With a small sample nothing is concluded:
routing only excludes with at least MIN_N verdicts and only sorts by the smoothed rate (Laplace).
"""
from __future__ import annotations

import json
import statistics
import time

from . import messages

MIN_N = 5            # minimum verdicts to exclude or suggest
LOW = 0.5            # acceptance rate below which it is excluded from auto mode


def stats(store, kind: str | None = None, days: float = 60) -> dict:
    since = time.time() - days * 86400
    out: dict[str, dict] = {}
    q = "SELECT id, kind, meta FROM tasks WHERE created_at>=?" + (" AND kind=?" if kind else "")
    for t in store.query(q, (since, kind) if kind else (since,)):
        meta = json.loads(t["meta"] or "{}")
        v, av = meta.get("verdict"), meta.get("attempt_verdicts") or {}
        ok = store.query("SELECT id, provider, duration_s FROM attempts WHERE task_id=? AND simulated=0 AND "
                         "status='succeeded'", (t["id"],))
        judged = [(r, av[r["id"]]["value"]) for r in ok if r["id"] in av]      # per answer (council)
        if not judged and v and len(ok) == 1:
            judged = [(ok[0], v)]
        for r, val in judged:
            s = out.setdefault(r["provider"], {"juzgadas": 0, "aceptadas": 0, "_seg": []})
            s["juzgadas"] += 1
            s["aceptadas"] += val == "aceptada"
            if r["duration_s"] is not None:
                s["_seg"].append(r["duration_s"])
    for s in out.values():
        segs = s.pop("_seg")
        s["seg_mediana"] = round(statistics.median(segs), 1) if segs else None
        s["tasa"] = round(s["aceptadas"] / s["juzgadas"], 2)
        s["puntaje"] = (s["aceptadas"] + 1) / (s["juzgadas"] + 2)       # smoothed: 0 data points = 0.5
    return out


def low_quality(s: dict | None) -> bool:
    return bool(s) and s["juzgadas"] >= MIN_N and s["tasa"] < LOW


def suggestions(store, days: float = 60) -> list[str]:
    """Proposals for the user; they never change configuration on their own."""
    out = []
    for kind in ("ask", "delegate"):
        st = stats(store, kind, days)
        for p, s in sorted(st.items()):
            if low_quality(s):
                out.append(messages.text("quality_low", kind=kind, provider=p,
                                         accepted=s["aceptadas"], judged=s["juzgadas"]))
        good = [(p, s) for p, s in st.items() if s["juzgadas"] >= MIN_N and s["tasa"] >= 0.8]
        if good:
            p, s = min(good, key=lambda x: (x[1]["seg_mediana"] or 1e9))
            out.append(messages.text("quality_fastest", kind=kind, provider=p,
                                     accepted=s["aceptadas"], judged=s["juzgadas"], seconds=s["seg_mediana"]))
        thin = [p for p, s in st.items() if s["juzgadas"] < MIN_N]
        if thin:
            out.append(messages.text("quality_thin", kind=kind, minimum=MIN_N, providers=', '.join(sorted(thin))))
    return out
