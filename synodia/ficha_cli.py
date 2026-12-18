"""Ficha viva automática y la orden `synodia ficha` (D45, tanda 2). La ficha se actualiza sola, en segundo plano y
con el modelo local, al terminar un plan entero, un agente o un chat con veredicto «aceptada». Escrito por Codex en
modo texto (T-20261217-004947-b10332) y revisado por Claude Code."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

from . import ficha, messages, sessions, sin_ventanas
from .policy import PolicyError
from .proyectos import carpeta


_MAX_EDAD_CERROJO = 600

_PROYECTO_SQL = """
    COALESCE(
        json_extract(meta, '$.project'),
        CASE WHEN kind = 'agent' THEN json_extract(meta, '$.proyecto') END
    )
"""

# Lo simulado nunca alimenta la ficha real (regla simulated=1).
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
        )
        OR (
            kind NOT IN ('plan', 'agent')
            AND json_extract(meta, '$.verdict') = 'aceptada'
        )
    )
"""


def resumidor_ficha(adapter, timeout_s=180):
    """Crea un resumidor de fichas exclusivamente local."""
    if adapter.commercial:
        raise ValueError("El resumidor de ficha debe ser local.")

    def resumir(previa: str, turnos: list[dict], max_chars: int) -> tuple[str, str]:
        cuerpo = "\n\n".join(
            f"[{t['kind']}] {t['objective'][:1500]}\n"
            f"Resultado: {t['answer'][:1500]}"
            for t in turnos
        )
        prompt = (
            ficha.PROMPT_RESUMIDOR.format(max_chars=max_chars)
            + f"\n\nFicha previa:\n{previa or '(vacía)'}\n\nTurnos:\n"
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
    """Obtiene las tareas pendientes de incorporar, de la más antigua a la reciente."""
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
    """Convierte una tarea en un evento compatible con ficha.actualizar."""
    if t["kind"] == "plan":
        meta = json.loads(t["meta"] or "{}")
        pasos = (meta.get("plan") or {}).get("pasos") or []
        resultado = "\n".join(
            f"{paso['n']}. [{paso['ejecutor']}] {paso['tarea']}"
            for paso in pasos
        )
        tipo = "plan"
    else:
        tipo = "agente" if t["kind"] == "agent" else "chat"
        resultado = sessions.answer_of(store, t["id"])[1] or ""

    return {
        "tipo": tipo,
        "objetivo": t["objective"],
        "resultado": resultado,
    }


def _adquirir_cerrojo(store, ruta: Path) -> os.stat_result | None:
    """Adquiere el cerrojo y recupera los abandonados tras diez minutos."""
    ruta.parent.mkdir(parents=True, exist_ok=True)
    banderas = os.O_CREAT | os.O_EXCL | os.O_WRONLY

    # Serializa la sustitución de cerrojos caducados entre procesos.
    # La transacción termina antes de ejecutar el resumidor.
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
    """Retira únicamente el cerrojo adquirido por esta actualización."""
    with store.tx():
        try:
            actual = ruta.stat()
            if os.path.samestat(propio, actual):
                ruta.unlink()
        except FileNotFoundError:
            pass


def guardar_manual(home, store, p: str, texto: str, anterior: str) -> dict | None:
    """Guarda una edición si la ficha leída sigue vigente y no se está actualizando."""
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
    """Actualiza la ficha con hasta diez eventos pendientes del proyecto."""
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
        # Otra actualización pudo terminar entre la consulta y el cerrojo.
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
    """Lanza la actualización en segundo plano sin esperar ni abrir ventanas."""
    try:
        if os.environ.get("SYNODIA_FICHA_AUTO") == "0":
            return False
        if not sessions.valid(p):
            return False

        entorno = dict(os.environ if env is None else env)
        if entorno.get("SYNODIA_FICHA_AUTO") == "0":
            return False
        entorno["SYNODIA_HOME"] = str(home)

        argv = [
            sys.executable, "-B", "-m", "synodia",
            "ficha", p, "actualizar",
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
    """Programa la ficha si la tarea es elegible, sin interrumpir su cierre."""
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
    """Consulta y administra la ficha viva de un proyecto."""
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
    else:
        print(mensaje)
    return 0


def register(sub) -> None:
    """Register the `synodia ficha` subcommand."""
    labels = messages.catalog(messages.installation_language())
    x = sub.add_parser("ficha", help=labels["cli_help_ficha"])
    x.add_argument("proyecto", metavar="P")
    x.add_argument(
        "accion",
        nargs="?",
        default="ver",
        choices=("ver", "actualizar", "historial", "aceptar", "descartar"),
    )
    x.add_argument("--version", metavar="V", help=labels["cli_help_ficha_version"])
    x.add_argument("--json", action="store_true", help=labels["cli_help_ficha_json"])
    x.set_defaults(fn=cmd_ficha)
