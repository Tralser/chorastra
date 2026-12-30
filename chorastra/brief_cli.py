"""Automatic living sheet updates and the `chorastra ficha` command. The sheet updates itself in the background
with the local model whenever a full plan, an agent, or an accepted chat finishes."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

from . import brief, messages, sessions, no_windows, term
from .policy import PolicyError, clock_shift
from .projects import carpeta


_MAX_EDAD_CERROJO = 600

_PROYECTO_SQL = """
    COALESCE(
        json_extract(meta, '$.project'),
        CASE WHEN kind = 'agent' THEN json_extract(meta, '$.proyecto') END
    )
"""

# Simulated attempts never feed the real sheet (simulated=1 rule).
_ELEGIBLE_SQL = """
    json_extract(meta, '$.ficha') IS NULL
    AND COALESCE(json_extract(meta, '$.automatic_audit'), 0) = 0
    AND EXISTS (SELECT 1 FROM attempts a WHERE a.task_id = tasks.id AND a.simulated = 0)
    AND (
        (kind = 'plan' AND json_extract(meta, '$.ejecutado') = 1)
        OR (
            kind = 'agent'
            AND status = 'completed'
            AND COALESCE(json_extract(meta, '$.verdict'), '') <> 'rechazada'
            AND json_type(meta, '$.applied.applied') = 'array'
            AND json_array_length(meta, '$.applied.applied') > 0
            AND COALESCE(json_extract(meta, '$.undone.undone'), 0) = 0
        )
        OR (
            kind NOT IN ('plan', 'agent')
            AND json_extract(meta, '$.verdict') = 'aceptada'
        )
    )
"""


def resumidor_ficha(adapter, timeout_s=180):
    """Create a strictly local sheet summarizer."""
    if adapter.commercial:
        raise ValueError(messages.text("err_brief_local"))

    def resumir(previa: str, turnos: list[dict], max_chars: int) -> tuple[str, str]:
        cuerpo = "\n\n".join(
            f"[{t['kind']}] {t['objective'][:1500]}\n"
            f"Result: {t['answer'][:1500]}"
            for t in turnos
        )
        prompt = (
            brief.PROMPT_RESUMIDOR.format(max_chars=max_chars)
            + f"\n\nPrevious brief:\n{previa or '(empty)'}\n\nTurns:\n"
            + cuerpo
        )
        sp = adapter.spec(prompt, None)
        r = subprocess.run(
            sp.argv,
            input=sp.stdin,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            env=sp.env,
            timeout=timeout_s,
        )
        res = adapter.parse(r.stdout, r.stderr, r.returncode)
        if not res.ok:
            raise RuntimeError(
                f"{adapter.name}: {res.error_class} {str(res.error)[:200]}"
            )
        texto = re.sub(r"<think>.*?</think>", "", res.output, flags=re.S).strip()
        return texto, f"local:{adapter.name}"

    return resumir


def _meta_of(task_row: dict) -> dict:
    try:
        parsed = json.loads(task_row.get("meta") or "{}")
    except (TypeError, ValueError):
        return {}
    return parsed if isinstance(parsed, dict) else {}


def _agent_is_applied(meta: dict) -> bool:
    applied_meta = meta.get("applied") if isinstance(meta.get("applied"), dict) else {}
    undone_meta = meta.get("undone") if isinstance(meta.get("undone"), dict) else {}
    return bool(applied_meta.get("applied")) and not bool(undone_meta.get("undone"))


def _plan_code_outcome(store, t: dict) -> tuple[list[dict], bool, list[str], list[str]]:
    """Return `(applied_steps, eligible, applied_agent_ids, unattributed_partial_files)` for a plan."""
    from . import orchestrator
    meta = _meta_of(t)
    validos = [p for p in (meta.get("plan") or {}).get("pasos") or [] if isinstance(p, dict) and p.get("valido")]
    code_steps = [p for p in validos if orchestrator.is_code_step(p)]
    if not code_steps:
        return [], True, [], []
    step_results = {
        sr.get("step"): sr
        for sr in (meta.get("step_results") or [])
        if isinstance(sr, dict)
    }
    code_step_nums = {p.get("n") for p in code_steps}
    candidate_ids: set[str] = set()
    copy_tid = meta.get("agent_copy_task")
    if isinstance(copy_tid, str) and copy_tid:
        candidate_ids.add(copy_tid)
    for num in code_step_nums:
        sr = step_results.get(num) or {}
        if isinstance(sr.get("task_id"), str) and sr.get("task_id"):
            candidate_ids.add(sr["task_id"])
    if not candidate_ids:
        return [], False, [], []

    metas_by_tid: dict[str, dict] = {}
    work_by_tid: dict[str, str] = {}
    applied_ids: set[str] = set()
    full_applied_works: set[str] = set()
    partial_by_work: dict[str, dict] = {}
    for cid in sorted(candidate_ids):
        row, _ = store.task(cid)
        if not row:
            continue
        cm = _meta_of(row)
        metas_by_tid[cid] = cm
        wc = cm.get("workcopy") if isinstance(cm.get("workcopy"), dict) else {}
        work_key = wc.get("work") if isinstance(wc.get("work"), str) and wc["work"] else cid
        work_by_tid[cid] = work_key
        if _agent_is_applied(cm):
            applied_ids.add(cid)
            am = cm.get("applied") if isinstance(cm.get("applied"), dict) else {}
            is_partial = bool(am.get("partial")) or bool(am.get("conflicts"))
            if is_partial:
                partial_by_work[work_key] = am
            else:
                full_applied_works.add(work_key)

    if not applied_ids:
        return [], False, [], []

    # Map each succeeded code step to the files it edited (when known via local_agent_edits).
    step_files_by_n: dict[object, set[str]] = {}
    file_owners: dict[str, set[object]] = {}
    for p in code_steps:
        sr = step_results.get(p.get("n")) or {}
        stid = sr.get("task_id")
        if sr.get("status") not in ("succeeded", "completed"):
            continue
        edits = (metas_by_tid.get(stid) or {}).get("local_agent_edits") if isinstance(stid, str) else None
        if isinstance(edits, dict):
            touched = {str(x) for x in (edits.get("written") or [])} | {str(x) for x in (edits.get("deleted") or [])}
            if touched:
                step_files_by_n[p.get("n")] = touched
                for fp in touched:
                    file_owners.setdefault(fp, set()).add(p.get("n"))

    applied_steps: list[dict] = []
    attributed_files: set[str] = set()
    for p in code_steps:
        sr = step_results.get(p.get("n")) or {}
        stid = sr.get("task_id")
        if sr.get("status") not in ("succeeded", "completed"):
            continue
        wkey = work_by_tid.get(stid) if isinstance(stid, str) else None
        if wkey in full_applied_works or (stid in applied_ids and wkey not in partial_by_work):
            applied_steps.append(p)
            continue
        if wkey in partial_by_work:
            am = partial_by_work[wkey]
            full_files = {str(x) for x in (am.get("full_applied") or [])}
            touched = step_files_by_n.get(p.get("n")) or set()
            if touched and touched <= full_files and all(len(file_owners.get(fp, ())) == 1 for fp in touched):
                applied_steps.append(p)
                attributed_files |= touched

    unattributed: list[str] = []
    seen_unattr: set[str] = set()
    for wkey, am in partial_by_work.items():
        if wkey in full_applied_works:
            continue
        for fp in am.get("applied") or []:
            s = str(fp)
            if s not in attributed_files and s not in seen_unattr:
                unattributed.append(s)
                seen_unattr.add(s)

    eligible = bool(applied_steps) or bool(unattributed)
    return applied_steps, eligible, sorted(applied_ids), unattributed


def _plan_code_state(store, t: dict) -> tuple[list[dict], bool, list[str]]:
    """Return `(applied_code_steps, eligible, applied_agent_ids)` for a plan task."""
    steps, eligible, aids, _ = _plan_code_outcome(store, t)
    return steps, eligible, aids


def _plan_owned_agent_ids(store, p: str) -> set[str]:
    rows = store.query(
        f"SELECT meta FROM tasks WHERE kind = 'plan' AND {_PROYECTO_SQL} = ?",
        (p,),
    )
    owned: set[str] = set()
    for row in rows:
        meta = _meta_of(row)
        copy_tid = meta.get("agent_copy_task")
        if isinstance(copy_tid, str) and copy_tid:
            owned.add(copy_tid)
        for sr in meta.get("step_results") or []:
            if isinstance(sr, dict) and isinstance(sr.get("task_id"), str) and sr["task_id"]:
                owned.add(sr["task_id"])
    return owned


def elegibles(store, p: str, limite: int = 10) -> list[dict]:
    """Fetch tasks pending inclusion, from oldest to newest."""
    if limite <= 0:
        return []
    rows = store.query(
        f"""
        SELECT id, kind, objective, status, meta, created_at
        FROM tasks
        WHERE {_PROYECTO_SQL} = ?
          AND {_ELEGIBLE_SQL}
        ORDER BY created_at, rowid
        """,
        (p,),
    )
    owned_agents = _plan_owned_agent_ids(store, p)
    out: list[dict] = []
    for row in rows:
        if row["kind"] == "agent" and row["id"] in owned_agents:
            continue
        if row["kind"] == "plan":
            _, ok, _ = _plan_code_state(store, row)
            if not ok:
                continue
        out.append(row)
        if len(out) >= limite:
            break
    return out


def eventos_de(store, t: dict) -> list[dict]:
    """Convert a task into one or more events compatible with ficha.actualizar."""
    if t["kind"] == "plan":
        applied_steps, _, _, partial_files = _plan_code_outcome(store, t)
        if applied_steps or partial_files:
            out = [
                {
                    "tipo": "plan",
                    "objetivo": str(step.get("tarea") or ""),
                    "resultado": str(step.get("tarea") or ""),
                    "ejecutado": True,
                }
                for step in applied_steps
            ]
            if partial_files:
                label = f"aplicado parcialmente: {', '.join(partial_files)}"
                out.append({
                    "tipo": "plan",
                    "objetivo": label,
                    "resultado": label,
                    "ejecutado": True,
                })
            return out
    return [evento_de(store, t)]


def evento_de(store, t: dict) -> dict:
    """Convert a task into an event compatible with ficha.actualizar."""
    meta = json.loads(t["meta"] or "{}")
    extra: dict[str, bool] = {}
    if t["kind"] == "plan":
        pasos = (meta.get("plan") or {}).get("pasos") or []
        resultado = "\n".join(
            f"{paso['n']}. [{paso['ejecutor']}] {paso['tarea']}"
            for paso in pasos
        )
        tipo = "plan"
        extra["ejecutado"] = bool(meta.get("ejecutado"))
    else:
        tipo = "agente" if t["kind"] == "agent" else "chat"
        resultado = sessions.answer_of(store, t["id"])[1] or ""
        if t["kind"] == "agent":
            applied_meta = meta.get("applied") if isinstance(meta.get("applied"), dict) else {}
            undone_meta = meta.get("undone") if isinstance(meta.get("undone"), dict) else {}
            extra["applied"] = bool(applied_meta.get("applied"))
            extra["undone"] = bool(undone_meta.get("undone"))

    return {
        "tipo": tipo,
        "objetivo": t["objective"],
        "resultado": resultado,
        **extra,
    }


def quitar_hecho_tarea(store, home, tid: str) -> bool:
    """Remove a reverted agent task and any owning plan step lines from the project brief."""
    t, _ = store.task(tid)
    if not t:
        return False
    meta = _meta_of(t)
    proyecto = meta.get("project") or meta.get("proyecto")
    if not sessions.valid(proyecto):
        return False
    kind = "agente" if t["kind"] == "agent" else t["kind"]
    removed = brief.quitar_hecho(Path(home), proyecto, t["objective"], kind=kind)

    target_work = None
    wc = meta.get("workcopy") if isinstance(meta.get("workcopy"), dict) else {}
    if isinstance(wc.get("work"), str) and wc["work"]:
        target_work = wc["work"]

    plan_rows = store.query(
        f"SELECT id, objective, meta FROM tasks WHERE kind = 'plan' AND {_PROYECTO_SQL} = ?",
        (proyecto,),
    )
    for prow in plan_rows:
        pmeta = _meta_of(prow)
        linked_ids: set[str] = set()
        if isinstance(pmeta.get("agent_copy_task"), str):
            linked_ids.add(pmeta["agent_copy_task"])
        for sr in pmeta.get("step_results") or []:
            if isinstance(sr, dict) and isinstance(sr.get("task_id"), str):
                linked_ids.add(sr["task_id"])
        owns = tid in linked_ids
        if not owns and target_work:
            for lid in linked_ids:
                lrow, _ = store.task(lid)
                lwc = _meta_of(lrow).get("workcopy") if lrow else None
                if isinstance(lwc, dict) and lwc.get("work") == target_work:
                    owns = True
                    break
        if not owns:
            continue
        for step in (pmeta.get("plan") or {}).get("pasos") or []:
            if isinstance(step, dict) and step.get("tarea"):
                removed = brief.quitar_hecho(Path(home), proyecto, str(step["tarea"]), kind="plan") or removed
        removed = brief.quitar_hecho(Path(home), proyecto, prow["objective"], kind="plan") or removed
        applied_meta = meta.get("applied") if isinstance(meta.get("applied"), dict) else {}
        for key in ("applied", "partial_files"):
            flist = applied_meta.get(key) or []
            if flist:
                partial_label = f"aplicado parcialmente: {', '.join(str(x) for x in flist)}"
                removed = brief.quitar_hecho(Path(home), proyecto, partial_label, kind="plan") or removed
        with store.tx() as c:
            c.execute("UPDATE tasks SET meta = json_remove(meta, '$.ficha') WHERE id = ?", (prow["id"],))
    return removed


def _adquirir_cerrojo(store, ruta: Path) -> os.stat_result | None:
    """Acquire the lock, reclaiming stale locks older than ten minutes."""
    ruta.parent.mkdir(parents=True, exist_ok=True)
    banderas = os.O_CREAT | os.O_EXCL | os.O_WRONLY

    # Serialize stale-lock replacement across processes.
    # The transaction finishes before running the summarizer.
    with store.tx():
        try:
            fd = os.open(ruta, banderas, 0o600)
        except FileExistsError:
            try:
                edad = time.time() - clock_shift() - ruta.stat().st_mtime
                if edad < _MAX_EDAD_CERROJO:
                    return None
                ruta.unlink()
            except FileNotFoundError:
                pass

            try:
                fd = os.open(ruta, banderas, 0o600)
            except FileExistsError:
                return None

        try:
            return os.fstat(fd)
        finally:
            os.close(fd)


def _liberar_cerrojo(store, ruta: Path, propio: os.stat_result) -> None:
    """Release only the lock acquired by this update."""
    with store.tx():
        try:
            actual = ruta.stat()
            if os.path.samestat(propio, actual):
                ruta.unlink()
        except FileNotFoundError:
            pass


def guardar_manual(home, store, p: str, texto: str, anterior: str) -> dict | None:
    """Save a manual edit if the read sheet is still current and not being updated."""
    from collections import Counter

    normalizada = brief.render(brief.parse(texto))
    originales = Counter(brief.canonical_line(line) for line in texto.splitlines() if line.strip())
    conservadas = Counter(line.strip() for line in normalizada.splitlines() if line.strip())
    if originales - conservadas:
        raise PolicyError(messages.text("cli_ficha_err_loss", home=home))
    ruta = carpeta(home, p) / "ficha.lock"
    propio = _adquirir_cerrojo(store, ruta)
    if propio is None:
        return None
    try:
        if brief.leer(home, p) != anterior:
            return None
        return brief.guardar(home, p, texto)
    finally:
        _liberar_cerrojo(store, ruta, propio)


def actualizar_pendientes(home, store, cfg, p, registry=None) -> dict:
    """Update the sheet with up to ten pending project events."""
    if not sessions.valid(p):
        raise PolicyError(messages.text("cli_ficha_err_project", cfg))

    sin_eventos = {"estado": "sin_eventos", "eventos": 0}
    if not elegibles(store, p, limite=1):
        return sin_eventos

    home = Path(home)
    ruta = carpeta(home, p) / "ficha.lock"
    propio = _adquirir_cerrojo(store, ruta)
    if propio is None:
        return {"estado": "ocupada", "eventos": 0}

    try:
        # Another update may have finished between the query and lock acquisition.
        tareas = elegibles(store, p)
        if not tareas:
            return sin_eventos

        nombre = cfg.get(
            "ficha_resumidor",
            cfg.get("session_summarizer", "qwen-4b"),
        )
        resumidor = None
        if nombre:
            if registry is None:
                from . import adapters
                registry = adapters.registry(cfg)
            adapter = registry.get(nombre)
            if adapter is not None and not adapter.commercial:
                resumidor = resumidor_ficha(adapter)

        eventos = [ev for t in tareas for ev in eventos_de(store, t)]
        resultado = brief.actualizar(home, p, eventos, resumidor=resumidor)
        marca = {
            "estado": resultado["estado"],
            "fuente": resultado["fuente"],
        }
        for t in tareas:
            store.set_meta(t["id"], "ficha.update", ficha=marca)

        return {**resultado, "eventos": len(eventos)}
    finally:
        _liberar_cerrojo(store, ruta, propio)


def programar(home, p, popen=subprocess.Popen, env=None) -> bool:
    """Launch the background update without waiting or opening console windows."""
    try:
        if os.environ.get("CHORASTRA_FICHA_AUTO") == "0":
            return False
        if not sessions.valid(p):
            return False

        entorno = dict(os.environ if env is None else env)
        if entorno.get("CHORASTRA_FICHA_AUTO") == "0":
            return False
        entorno["CHORASTRA_HOME"] = str(home)

        argv = [
            sys.executable, "-B", "-m", "chorastra",
            "brief", p, "update",
        ]
        popen(
            argv,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=no_windows.flags(0) if os.name == "nt" else 0,
            env=entorno,
        )
        return True
    except Exception:
        return False


def al_terminar(store, home, tid, popen=subprocess.Popen) -> bool:
    """Schedule a sheet update if the task (or its owning plan) is eligible."""
    try:
        filas = store.query(
            f"""
            SELECT id, kind, objective, status, meta, created_at, {_PROYECTO_SQL} AS proyecto
            FROM tasks
            WHERE id = ?
              AND {_ELEGIBLE_SQL}
            """,
            (tid,),
        )
        if filas:
            row = filas[0]
            proyecto = row["proyecto"]
            if sessions.valid(proyecto):
                if row["kind"] == "plan":
                    _, ok, _ = _plan_code_state(store, row)
                    if not ok:
                        return False
                if row["kind"] == "agent" and tid in _plan_owned_agent_ids(store, proyecto):
                    plan_rows = store.query(
                        f"SELECT id, kind, meta FROM tasks WHERE kind = 'plan' AND {_PROYECTO_SQL} = ?",
                        (proyecto,),
                    )
                    for prow in plan_rows:
                        _, ok, _ = _plan_code_state(store, prow)
                        if ok:
                            return programar(home, proyecto, popen=popen)
                    return False
                return programar(home, proyecto, popen=popen)
        return False
    except Exception:
        return False


_ACTION_LABEL_KEYS: dict[str, str] = {
    "ver": "cli_ficha_act_view",
    "actualizar": "cli_ficha_act_update",
    "historial": "cli_ficha_act_history",
    "aceptar": "cli_ficha_act_accept",
    "descartar": "cli_ficha_act_discard",
}
_STATE_LABEL_KEYS: dict[str, str] = {
    "aplicada": "cli_ficha_st_applied",
    "sin_eventos": "cli_ficha_st_no_events",
    "igual": "cli_ficha_st_unchanged",
    "ocupada": "cli_ficha_st_busy",
    "propuesta": "cli_ficha_st_proposal",
}
_SECTION_LABEL_KEYS: dict[str, str] = {
    "Objetivo": "cli_ficha_sec_goal",
    "Decisiones": "cli_ficha_sec_decisions",
    "Hecho": "cli_ficha_sec_done",
    "Pendiente": "cli_ficha_sec_pending",
    "Archivos clave": "cli_ficha_sec_files",
    "Reglas": "cli_ficha_sec_rules",
}


def render_ficha_view(
    project: str,
    raw_text: str,
    cfg=None,
    *,
    proposal_delete_pct: float | None = None,
    theme: term.Theme | None = None,
) -> list[str]:
    """Render a project brief cleanly in Planetarium style without empty Markdown walls."""
    th = term.current() if theme is None else theme
    parsed = brief.parse(raw_text) if raw_text else {}
    non_empty = [(sec, body) for sec, body in parsed.items() if body.strip()]
    out: list[str] = []
    if not non_empty:
        out.append(th.item(th.icon("off"), messages.text("cli_ficha_empty", cfg, project=project),
                           name_width=1, name_color="muted"))
    else:
        for idx, (sec, body) in enumerate(non_empty):
            if idx > 0:
                out.append("")
            sec_title = messages.text(_SECTION_LABEL_KEYS[sec], cfg) if sec in _SECTION_LABEL_KEYS else sec
            out.append(th.section(sec_title))
            for raw_line in body.splitlines():
                item = raw_line.strip()
                if not item:
                    continue
                if item.startswith(("- ", "* ")):
                    item = item[2:].strip()
                out.extend(th.wrap_item(th.icon("local"), "", item, name_width=0, detail_color="cream"))
    if proposal_delete_pct is not None:
        out.append("")
        prop_msg = messages.text("cli_ficha_pending_proposal", cfg, pct=proposal_delete_pct).strip()
        out.extend(th.wrap_item(th.icon("warn"), "", prop_msg, name_width=0, detail_color="warn"))
    return out


def cmd_ficha(a) -> int:
    """Inspect and manage a project's living sheet."""
    from .cli import ctx

    p = a.proyecto
    if not sessions.valid(p):
        raise PolicyError(messages.text("cli_ficha_err_project"))
    if a.version is not None and a.accion != "ver":
        raise PolicyError(messages.text("cli_ficha_err_version_action"))

    home, store, cfg = ctx()
    porcentaje: float | None = None
    texto = ""

    if a.accion == "ver":
        if a.version is not None:
            try:
                texto = brief.leer_version(home, p, a.version)
            except FileNotFoundError:
                raise PolicyError(
                    messages.text("cli_ficha_err_version_missing", cfg, version=a.version, project=p)
                ) from None
            resultado = {
                "proyecto": p,
                "version": a.version,
                "texto": texto,
            }
            mensaje = texto
        else:
            texto = brief.leer(home, p)
            pendiente = brief.propuesta(home, p)
            resultado = {
                "proyecto": p,
                "texto": texto,
                "propuesta": pendiente,
            }
            mensaje = texto or messages.text("cli_ficha_empty", cfg, project=p)
            if pendiente is not None:
                porcentaje = brief.borrado(texto, pendiente) * 100
                resultado["borrado_pct"] = porcentaje
                mensaje += messages.text("cli_ficha_pending_proposal", cfg, pct=porcentaje)

    elif a.accion == "actualizar":
        resultado = actualizar_pendientes(home, store, cfg, p)
        estado = resultado["estado"]
        estado_lbl = messages.text(_STATE_LABEL_KEYS[estado], cfg) if estado in _STATE_LABEL_KEYS else estado
        n = resultado["eventos"]
        fuente = resultado.get("fuente")
        fuente_lbl = messages.text("cli_ficha_src_extractive", cfg) if fuente == "extractivo" else fuente
        detalle = messages.text(
            "cli_ficha_events_one" if n == 1 else "cli_ficha_events_other",
            cfg,
            count=n,
        )
        if fuente_lbl:
            detalle = f"{fuente_lbl}, {detalle}"
        mensaje = messages.text("cli_ficha_updated", cfg, project=p, state=estado_lbl, detail=detalle)
        if resultado.get("error"):
            mensaje += messages.text("cli_ficha_summarizer_err", cfg, error=resultado["error"])

    elif a.accion == "historial":
        resultado = brief.historial(home, p)
        mensaje = "\n".join(
            messages.text("version_chars", cfg, version=v["version"], chars=v["chars"])
            for v in resultado
        ) or messages.text("cli_ficha_no_history", cfg, project=p)

    elif a.accion in ("aceptar", "descartar"):
        if brief.propuesta(home, p) is None:
            raise PolicyError(messages.text("cli_ficha_err_no_proposal", cfg, project=p))

        if a.accion == "aceptar":
            try:
                datos = brief.aceptar_propuesta(home, p)
            except FileNotFoundError:
                raise PolicyError(
                    messages.text("cli_ficha_err_no_proposal", cfg, project=p)
                ) from None
            resultado = {"estado": "aceptada", **datos}
            mensaje = messages.text(
                "cli_ficha_proposal_accepted",
                cfg,
                project=p,
                chars=datos["chars"],
            )
        else:
            brief.descartar_propuesta(home, p)
            resultado = {"estado": "descartada"}
            mensaje = messages.text("cli_ficha_proposal_discarded", cfg, project=p)

    else:
        raise PolicyError(messages.text("cli_ficha_err_action", cfg, action=a.accion))

    if a.json:
        print(json.dumps(resultado, ensure_ascii=False))
    elif a.accion == "ver" and a.version is not None:
        print(mensaje)
    else:
        th = term.current()
        act_lbl = messages.text(_ACTION_LABEL_KEYS[a.accion], cfg) if a.accion in _ACTION_LABEL_KEYS else a.accion
        head_right = f"{p} {th.sym('dot')} {act_lbl}"
        out = [th.header(messages.text("cli_ficha_title", cfg), head_right), ""]
        if a.accion == "historial":
            if resultado:
                for v in resultado:
                    out.extend(th.wrap_item(th.icon("local"), "", messages.text("version_chars", cfg, version=v["version"], chars=v["chars"]), name_width=0, detail_color="cream"))
            else:
                out.append(th.item(th.icon("off"), mensaje, name_width=1, name_color="muted"))
        elif a.accion in ("actualizar", "aceptar", "descartar"):
            tone = "warn" if a.accion == "actualizar" and resultado.get("error") else "cyan"
            out.extend(th.summary_lines(mensaje, color=tone))
        else:
            out.extend(render_ficha_view(p, texto, cfg, proposal_delete_pct=porcentaje, theme=th))
        print("\n".join(out))
    return 0


def register(sub, labels: dict[str, str] | None = None) -> None:
    """Register the `chorastra brief` subcommand (with `ficha` as hidden alias)."""
    from .cli import choice_map
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    action_type = choice_map(
        {"view": "ver", "update": "actualizar", "history": "historial", "accept": "aceptar", "discard": "descartar",
         "ver": "ver", "actualizar": "actualizar", "historial": "historial", "aceptar": "aceptar", "descartar": "descartar"},
        "view, update, history, accept, discard",
    )
    x = sub.add_parser("brief", help=labels["cli_help_ficha"])
    x.add_argument("proyecto", metavar="PROJECT", help=labels["cli_help_project_name"])
    x.add_argument(
        "accion",
        nargs="?",
        default="ver",
        type=action_type,
        metavar="{view,update,history,accept,discard}",
        help=labels["cli_help_ficha_action"],
    )
    x.add_argument("--version", metavar="VERSION", help=labels["cli_help_ficha_version"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_ficha_json"])
    x.set_defaults(fn=cmd_ficha)
