"""Shared memory across agents and projects, without re-reading the entire context. Deterministic: without models.

Single source: Synodia's `notes` table. Each note is one line with id, kind, project, and reference.
- Read: `brief()` builds a budgeted bundle: objective and rules always; open blockers and next
  actions; decisions and evidence only if they touch the task (by terms). What does not fit is listed by id
  to request with `synodia note show <id>`, never silently omitted.
- Write: agents do not write (they run without tools). They can propose with a line
  `MEMORIA(kind): text` at the end of their answer; it stays as a proposal until accepted by a person or the
  lead (`synodia memory accept <id>`), just like any other project write.
"""
from __future__ import annotations

import re
import time
import unicodedata

KINDS = ("objective", "rule", "blocker", "next", "decision", "evidence")
TITLES = {"objective": "Objetivo", "rule": "Reglas", "blocker": "Bloqueos", "next": "Próximas acciones",
          "decision": "Decisiones", "evidence": "Evidencia"}
ALWAYS = ("objective", "rule", "blocker", "next")      # always included (if they fit)
PROPOSAL = re.compile(r"^\s*MEMORIA\s*\((decision|next|blocker|evidence|rule)\)\s*:\s*(.{8,600})$", re.M | re.I)
STOP = set("""para como este esta estos estas pero sino sobre entre desde hasta cuando donde porque aunque
todo toda todos todas cada otro otra otros otras solo sólo tambien también mismo misma ante bajo según
tiene tienen hace hacer puede pueden debe deben sido será esta está ese esa eso aquí alli allí the and with
from that this what which tarea nota notas antes después sobre usar usa uso""".split())
LINE_MAX = 240
MEMORY_RULE = ("\n\nMemoria del proyecto: si descubres algo que otro agente deba saber después (decisión, "
               "bloqueo, próxima acción o evidencia medida), añade al final una línea por hecho con el formato "
               "exacto `MEMORIA(next|decision|blocker|evidence): texto`. Solo hechos verificables; queda como "
               "propuesta hasta que alguien la acepte.")


def fold(s: str) -> str:
    return "".join(c for c in unicodedata.normalize("NFD", s.lower()) if unicodedata.category(c) != "Mn")


SHORT_STOP = set("que los las del con por una uno sin mas más hay son ser fue era pues muy and the for are not you"
                 .split())


def terms(text: str) -> set[str]:
    """Words of 3+ letters and short alphanumeric codes (e.g. a15, agy, 429) in lowercase without accents."""
    words = re.findall(r"[a-z0-9_]{3,}|\b[a-z]\d{1,3}\b", fold(text or ""))
    return {w for w in words if w not in STOP and w not in SHORT_STOP}


def migrate(c):
    cols = {r[1] for r in c.execute("PRAGMA table_info(notes)")}
    for col in ("project TEXT NOT NULL DEFAULT 'synodia'", "state TEXT NOT NULL DEFAULT 'active'", "source TEXT"):
        if col.split()[0] not in cols:
            c.execute(f"ALTER TABLE notes ADD COLUMN {col}")


def _line(n) -> str:
    keep = n["kind"] in ("objective", "rule") or len(n["text"]) <= LINE_MAX   # keep full objective and rules
    text = n["text"] if keep else n["text"][:LINE_MAX - 1].rstrip() + "… (recortada)"
    return f"- [{n['id']}] {text}" + (f" ({n['ref']})" if n["ref"] else "")


def _ranges(ids: list[int]) -> str:
    """[1,2,3,7,9,10] -> '1-3, 7, 9-10': the omitted list must not eat up the budget."""
    out, start = [], None
    for i, x in enumerate(ids):
        if start is None:
            start = x
        if i + 1 == len(ids) or ids[i + 1] != x + 1:
            out.append(str(start) if start == x else f"{start}-{x}")
            start = None
    return ", ".join(out)


def brief(store, project="synodia", task=None, budget=3000, evidence_max=4) -> dict:
    """Character-budgeted memory bundle. Returns text, included ids, and omitted ids."""
    rows = store.query("SELECT * FROM notes WHERE closed_at IS NULL AND state='active' AND project IN (?, 'global') "
                       "ORDER BY id", (project,))
    want = terms(task) if task else set()

    def score(n):
        return len(want & terms(n["text"] + " " + (n["ref"] or "")))

    picked: list = []
    for kind in ALWAYS:
        picked += [n for n in rows if n["kind"] == kind]
    decisions = [n for n in rows if n["kind"] == "decision"]
    evidence = [n for n in rows if n["kind"] == "evidence"]
    if want:   # with task: only what shares terms, most relevant first
        decisions = sorted((n for n in decisions if score(n)), key=lambda n: (-score(n), -n["id"]))
        evidence = sorted((n for n in evidence if score(n)), key=lambda n: (-score(n), -n["id"]))[:evidence_max]
    else:      # without task: all decisions and the most recent evidence
        evidence = sorted(evidence, key=lambda n: -n["id"])[:evidence_max]
    picked += decisions + evidence

    header = (f"# Memoria de {project} (Synodia)\n"
              f"Paquete selectivo: amplía una nota con `python -m synodia note show <id>`.")
    used, body, included = len(header), {}, []
    for n in picked:
        line = _line(n)
        if used + len(line) + 1 > budget and n["kind"] not in ("objective", "rule"):
            continue
        body.setdefault(n["kind"], []).append(line)
        included.append(n["id"]); used += len(line) + 1
    omitted = [n["id"] for n in rows if n["id"] not in included]
    kind_of = {n["id"]: n["kind"] for n in rows}
    pending = store.query("SELECT count(*) n FROM notes WHERE state='proposed' AND project IN (?, 'global')",
                          (project,))[0]["n"]
    parts = [header]
    for kind in KINDS:
        if body.get(kind):
            parts += [f"\n## {TITLES[kind]}"] + body[kind]
    if omitted:
        groups = {}
        for i in omitted:
            groups.setdefault(kind_of[i], []).append(i)
        parts.append(f"\nNo incluidas ({len(omitted)}; pídelas por id si hacen falta): "
                     + "; ".join(f"{k} {_ranges(v)}" for k, v in groups.items()))
    if pending:
        parts.append(f"Propuestas de agentes sin aceptar: {pending} (no se usan hasta `synodia memory accept`).")
    text = "\n".join(parts)
    return {"text": text, "included": included, "omitted": omitted, "chars": len(text),
            "tokens_est": len(text) // 4, "notes_total": len(rows)}


def proposals_from(output: str) -> list[tuple[str, str]]:
    return [(k.lower(), t.strip()) for k, t in PROPOSAL.findall(output or "")]


def record_proposals(store, attempts, project="synodia") -> list[int]:
    """Saves MEMORIA(...) lines from successful attempts as proposals. Never activates them."""
    ids = []
    for att in attempts:
        if att["status"] != "succeeded" or att["simulated"]:
            continue
        for kind, text in proposals_from(att["output"]):
            with store.tx() as c:
                dup = c.execute("SELECT 1 FROM notes WHERE text=? AND project=?", (text, project)).fetchone()
                if dup:
                    continue
                c.execute("INSERT INTO notes(kind,text,ref,created_at,project,state,source) "
                          "VALUES(?,?,?,?,?,'proposed',?)",
                          (kind, text, att["task_id"], time.time(), project, att["id"]))
                ids.append(c.execute("SELECT last_insert_rowid()").fetchone()[0])
    return ids
