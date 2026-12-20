"""Deterministic handoff: generated from persisted state without asking any model to summarize."""
from __future__ import annotations

import json
import subprocess
import re
import time
from pathlib import Path

from .adapters import git_exe
from .store import Store

FIELDS = ("input_total", "input_cached", "input_uncached", "output", "reasoning")


def git(root: Path, *args) -> str:
    r = subprocess.run([git_exe(), "-C", str(root), *args], capture_output=True, text=True, encoding="utf-8")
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
        # Unknown in all: None. Unknown in some: the sum is a lower bound, not a total.
        a["partial_fields"] = sorted(f for f, n in a["unknown"].items() if 0 < n < with_usage)
        for f, n in a.pop("unknown").items():
            if with_usage and n == with_usage:
                a[f] = None
        a["seconds"] = round(a["seconds"], 1)
    return agg



def headline(text: str, limit: int = 90) -> str:
    """Headline of a note: the first sentence (up to ': ' or '. '), capped at `limit` characters."""
    m = re.search(r"(:|\.)\s", text)
    head = text[:m.start()] if m and m.start() >= 12 else text
    return head if len(head) <= limit else head[:limit - 1].rstrip() + "…"

def render(store: Store, root: Path, cfg=None) -> str:
    from . import messages
    from .bundle import sanitize_text
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    state_dir = store.path.parent
    now = time.strftime("%Y-%m-%d %H:%M")
    notes = store.query("SELECT * FROM notes WHERE closed_at IS NULL AND state='active' "
                        "AND project IN ('chorastra','global') ORDER BY kind, id")
    open_tasks = store.query("SELECT id, kind, status, objective FROM tasks WHERE status IN "
                             "('queued','running','waiting_quota','partial') ORDER BY created_at DESC LIMIT 20")
    recent = store.query("SELECT t.id, t.status, t.objective, group_concat(a.provider || ':' || a.status, ', ') AS att "
                         "FROM tasks t JOIN attempts a ON a.task_id=t.id GROUP BY t.id "
                         "ORDER BY t.created_at DESC LIMIT 10")
    quota = store.query("SELECT provider, window, remaining, unit, resets_at, state, source, "
                        "max(observed_at) AS observed_at FROM quota_obs WHERE provider NOT LIKE 'fake%' GROUP BY provider, window ORDER BY provider")
    none_line = t("handoff_none")
    out = [t("handoff_title", now=now), "",
           t("handoff_intro"), "",
           t("handoff_sec_repo"), "",
           t("handoff_repo_path", root=Path(root).name or "repo"),
           t("handoff_repo_head", branch=git(root, "rev-parse", "--abbrev-ref", "HEAD"), head=git(root, "rev-parse", "--short", "HEAD")),
           t("handoff_repo_dirty"), "", "```", git(root, "status", "--short") or t("handoff_clean"), "```", ""]
    for kind in ("objective", "rule", "next", "blocker", "decision", "evidence"):
        title = t(f"cli_memory_kind_{kind}")
        items = [n for n in notes if n["kind"] == kind]
        if kind == "evidence":      # id and headline only; full text is retrieved with `chorastra note show <id>`
            out += [t("handoff_evidence_heading", title=title), ""] + (
                [f"- [{n['id']}] {headline(n['text'])}" for n in items] or [none_line]) + [""]
            continue
        out += [f"## {title}", ""] + ([f"- [{n['id']}] {n['text']}" + (f" ({n['ref']})" if n["ref"] else "")
                                       for n in items] or [none_line]) + [""]
    out += [t("handoff_sec_open_tasks"), ""] + ([f"- `{tk['id']}` {tk['kind']} **{tk['status']}**: {tk['objective'][:90]}"
                                                 for tk in open_tasks] or [none_line]) + [""]
    out += [t("handoff_sec_recent_tasks"), ""] + [f"- `{tk['id']}` **{tk['status']}** [{tk['att']}] {tk['objective'][:70]}"
                                                  for tk in recent] + [""]
    out += [t("handoff_sec_usage"), "",
            t("handoff_usage_cols"),
            "|---|---:|---:|---:|---:|---:|---:|---|"]
    unknown = t("cli_unknown_word")
    def cell(a, f):
        v = a[f]
        return unknown if v is None else (f"≥{v}" if f in a["partial_fields"] else str(v))
    for p, a in sorted(usage_by_provider(store).items()):
        out.append(f"| {p} | {a['attempts']} | {a['succeeded']} | " + " | ".join(cell(a, f) for f in
                   ("input_total", "input_cached", "input_uncached", "output")) +
                   f" | {', '.join(a['unknown_fields']) or '-'} |")
    out += ["", t("handoff_sec_quota"), ""]
    out += [f"- {q['provider']} · {q['window'] or '-'}: {q['state']}"
            + (t("handoff_quota_remaining", remaining=q["remaining"], unit=q["unit"] or "") if q["remaining"] is not None else "")
            + (t("handoff_quota_resets", when=q["resets_at"]) if q["resets_at"] else "")
            + t("handoff_quota_source", source=q["source"], when=time.strftime("%Y-%m-%d %H:%M", time.localtime(q["observed_at"])))
            for q in quota] or [t("handoff_quota_none")]
    return sanitize_text("\n".join(out) + "\n", state_dir)[0]
