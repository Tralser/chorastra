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

from . import ficha, messages, sessions, sin_ventanas, term
from .policy import PolicyError
from .proyectos import carpeta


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
        raise ValueError("El resumidor de ficha debe ser local.")

    def resumir(previa: str, turnos: list[dict], max_chars: int) -> tuple[str, str]:
        cuerpo = "\n\n".join(
            f"[{t['kind']}] {t['objective'][:1500]}\n"
            f"Result: {t['answer'][:1500]}"
            for t in turnos
        )
        prompt = (
            ficha.PROMPT_RESUMIDOR.format(max_chars=max_chars)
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


def elegibles(store, p: str, limite: int = 10) -> list[dict]:
    """Fetch tasks pending inclusion, from oldest to newest."""
    return store.query(
        f"""
        SELECT id, kind, objective, status, meta, created_at
        FROM tasks
        WHERE {_PROYECTO_SQL} = ?
          AND {_ELEGIBLE_SQL}
        ORDER BY created_at, rowid
        LIMIT ?
        """,
        (p, max(0, limite)),
    )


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
    """Remove a reverted agent task's Done line from its project brief."""
    t, _ = store.task(tid)
    if not t:
        return False
    meta = json.loads(t["meta"] or "{}")
    proyecto = meta.get("project") or meta.get("proyecto")
    if not sessions.valid(proyecto):
        return False
    kind = "agente" if t["kind"] == "agent" else t["kind"]
    return ficha.quitar_hecho(Path(home), proyecto, t["objective"], kind=kind)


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
                edad = time.time() - ruta.stat().st_mtime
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

    normalizada = ficha.render(ficha.parse(texto))
    originales = Counter(ficha.canonical_line(line) for line in texto.splitlines() if line.strip())
    conservadas = Counter(line.strip() for line in normalizada.splitlines() if line.strip())
    if originales - conservadas:
        raise PolicyError(messages.text("cli_ficha_err_loss", home=home))
    ruta = carpeta(home, p) / "ficha.lock"
    propio = _adquirir_cerrojo(store, ruta)
    if propio is None:
        return None
    try:
        if ficha.leer(home, p) != anterior:
            return None
        return ficha.guardar(home, p, texto)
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

        eventos = [evento_de(store, t) for t in tareas]
        resultado = ficha.actualizar(home, p, eventos, resumidor=resumidor)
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
            creationflags=sin_ventanas.flags(0) if os.name == "nt" else 0,
            env=entorno,
        )
        return True
    except Exception:
        return False


def al_terminar(store, home, tid, popen=subprocess.Popen) -> bool:
    """Schedule a sheet update if the task is eligible, without disrupting its completion."""
    try:
        filas = store.query(
            f"""
            SELECT {_PROYECTO_SQL} AS proyecto
            FROM tasks
            WHERE id = ?
              AND {_ELEGIBLE_SQL}
            """,
            (tid,),
        )
        if not filas:
            return False

        proyecto = filas[0]["proyecto"]
        if not sessions.valid(proyecto):
            return False
        return programar(home, proyecto, popen=popen)
    except Exception:
        return False


def cmd_ficha(a) -> int:
    """Inspect and manage a project's living sheet."""
    from .cli import ctx

    p = a.proyecto
    if not sessions.valid(p):
        raise PolicyError(messages.text("cli_ficha_err_project"))
    if a.version is not None and a.accion != "ver":
        raise PolicyError(messages.text("cli_ficha_err_version_action"))

    home, store, cfg = ctx()

    if a.accion == "ver":
        if a.version is not None:
            try:
                texto = ficha.leer_version(home, p, a.version)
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
            texto = ficha.leer(home, p)
            pendiente = ficha.propuesta(home, p)
            resultado = {
                "proyecto": p,
                "texto": texto,
                "propuesta": pendiente,
            }
            mensaje = texto or messages.text("cli_ficha_empty", cfg, project=p)
            if pendiente is not None:
                porcentaje = ficha.borrado(texto, pendiente) * 100
                resultado["borrado_pct"] = porcentaje
                mensaje += messages.text("cli_ficha_pending_proposal", cfg, pct=porcentaje)

    elif a.accion == "actualizar":
        resultado = actualizar_pendientes(home, store, cfg, p)
        estado = resultado["estado"]
        n = resultado["eventos"]
        fuente = resultado.get("fuente")
        detalle = messages.text(
            "cli_ficha_events_one" if n == 1 else "cli_ficha_events_other",
            cfg,
            count=n,
        )
        if fuente:
            detalle = f"{fuente}, {detalle}"
        mensaje = messages.text("cli_ficha_updated", cfg, project=p, state=estado, detail=detalle)
        if resultado.get("error"):
            mensaje += messages.text("cli_ficha_summarizer_err", cfg, error=resultado["error"])

    elif a.accion == "historial":
        resultado = ficha.historial(home, p)
        mensaje = "\n".join(
            messages.text("version_chars", cfg, version=v["version"], chars=v["chars"])
            for v in resultado
        ) or messages.text("cli_ficha_no_history", cfg, project=p)

    elif a.accion in ("aceptar", "descartar"):
        if ficha.propuesta(home, p) is None:
            raise PolicyError(messages.text("cli_ficha_err_no_proposal", cfg, project=p))

        if a.accion == "aceptar":
            try:
                datos = ficha.aceptar_propuesta(home, p)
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
            ficha.descartar_propuesta(home, p)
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
        head_right = f"{p} · {a.accion}"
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
            out.extend(th.wrap(mensaje, indent=2, color="cream"))
        print("\n".join(out))
    return 0


def register(sub) -> None:
    """Register the `chorastra brief` subcommand (with `ficha` as hidden alias)."""
    from .cli import choice_map
    labels = messages.catalog(messages.installation_language())
    action_type = choice_map(
        {"view": "ver", "update": "actualizar", "history": "historial", "accept": "aceptar", "discard": "descartar",
         "ver": "ver", "actualizar": "actualizar", "historial": "historial", "aceptar": "aceptar", "descartar": "descartar"},
        "view, update, history, accept, discard",
    )
    x = sub.add_parser("brief", help=labels["cli_help_ficha"])
    x.add_argument("proyecto", metavar="PROJECT")
    x.add_argument(
        "accion",
        nargs="?",
        default="ver",
        type=action_type,
        metavar="{view,update,history,accept,discard}",
    )
    x.add_argument("--version", metavar="VERSION", help=labels["cli_help_ficha_version"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_ficha_json"])
    x.set_defaults(fn=cmd_ficha)
