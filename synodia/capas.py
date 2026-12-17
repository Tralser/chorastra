"""Layered conversation memory (V3, note 91). Deterministic; the summarizer (local model) is injected.

The full history lives locally (tasks and attempts). A fixed-order package goes to the model, with what
changes least first so the provider cache reuses the prefix: project memory, rolling summary of folded
turns, literal turns since the last fold (growing only at the end between folds), and finally older turns
retrieved by local term search. It is the "neutral context" that works for any model.
Implemented by agy (T-20261216-181447-34e9f5) from the V3 spec; reviewed by Claude.
"""

from __future__ import annotations

import re
import sqlite3
import time
from typing import Callable

from .memory import terms

PRESUPUESTOS: dict[str, dict[str, int]] = {
    "economico": {"literal": 2, "cada": 2, "recuperados": 1, "resumen": 800, "turno": 1200},
    "normal": {"literal": 4, "cada": 4, "recuperados": 2, "resumen": 1500, "turno": 3000},
    "profundo": {"literal": 8, "cada": 4, "recuperados": 4, "resumen": 3000, "turno": 8000},
}

Resumidor = Callable[[str, list[dict], int], tuple[str, str]]


def migrate(c: sqlite3.Connection) -> None:
    """Creates the `session_summary` table if it does not exist yet."""
    c.execute(
        """
        CREATE TABLE IF NOT EXISTS session_summary (
            project TEXT NOT NULL,
            session TEXT NOT NULL,
            upto TEXT NOT NULL,
            covered INTEGER NOT NULL,
            text TEXT NOT NULL,
            source TEXT NOT NULL,
            updated_at REAL NOT NULL,
            PRIMARY KEY (project, session)
        )
        """
    )


def leer_resumen(store, project: str, session: str) -> dict | None:
    """Reads the saved rolling summary for `(project, session)` or returns None."""
    rows = store.query(
        "SELECT project, session, upto, covered, text, source, updated_at "
        "FROM session_summary WHERE project = ? AND session = ?",
        (project, session),
    )
    return dict(rows[0]) if rows else None


def guardar_resumen(
    store,
    project: str,
    session: str,
    upto: str,
    covered: int,
    text: str,
    source: str,
) -> None:
    """Saves or replaces the rolling summary for `(project, session)`."""
    with store.tx() as c:
        migrate(c)
        c.execute(
            """
            INSERT OR REPLACE INTO session_summary
                (project, session, upto, covered, text, source, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            """,
            (project, session, str(upto), int(covered), text, source, time.time()),
        )


def _recortar(texto: str, max_chars: int) -> str:
    if max_chars <= 0:
        return ""
    if len(texto) <= max_chars:
        return texto
    return texto[: max_chars - 1] + "…"


def _primera_frase(texto: str, max_chars: int = 200) -> str:
    limpio = (texto or "").strip()
    if not limpio:
        return ""
    primera_linea = next((ln.strip() for ln in limpio.splitlines() if ln.strip()), "")
    corte = re.search(r"[.!?](?:\s|$)", primera_linea)
    frase = primera_linea[: corte.start() + 1] if corte else primera_linea
    return _recortar(" ".join(frase.split()), max_chars)


def resumen_extractivo(previo: str, turnos: list[dict], max_chars: int) -> tuple[str, str]:
    """Deterministic fallback summarizer that keeps the most recent lines."""
    lineas = [ln for ln in (previo or "").splitlines() if ln.strip()]
    for turno in turnos:
        q_txt = _recortar(" ".join((turno.get("q") or "").split()), 120)
        a_txt = _primera_frase(turno.get("a") or "", 200)
        lineas.append(f"- {q_txt} → {a_txt}")

    texto = "\n".join(lineas)
    while len(texto) > max_chars and len(lineas) > 1:
        lineas.pop(0)
        texto = "\n".join(lineas)
    if len(texto) > max_chars:
        texto = _recortar(texto, max_chars)
    return texto, "extractivo"


def _render_turno(turno: dict, num: int, max_chars: int) -> str:
    q = turno.get("q") or ""
    a = turno.get("a") or ""
    prov = turno.get("prov") or ""
    t_id = str(turno["id"])
    if len(q) + len(a) > max_chars:
        marca = f" … [recortado; el turno {t_id} está completo en local]"
        if len(q) > max_chars // 2:          # a huge question (e.g. a pasted file) does not fit in full either
            q = q[: max_chars // 2].rstrip() + " …"
        disponible = max_chars - len(q) - len(marca)
        a_out = (a[:disponible].rstrip() + marca) if disponible > 0 else marca
    else:
        a_out = a
    return f"### Turno {num}\nUsuario: {q}\nRespuesta ({prov}): {a_out}"


def _ejecutar_resumidor(
    resumidor: Resumidor | None,
    previo: str,
    turnos: list[dict],
    max_chars: int,
) -> tuple[str, str, str | None]:
    error: str | None = None
    if resumidor is not None:
        try:
            texto, fuente = resumidor(previo, turnos, max_chars)
            if not isinstance(texto, str) or not texto.strip():
                raise ValueError("resumidor devolvió texto vacío")
            source = str(fuente or "local")
        except Exception as exc:
            error = str(exc) or type(exc).__name__
            texto, source = resumen_extractivo(previo, turnos, max_chars)
    else:
        texto, source = resumen_extractivo(previo, turnos, max_chars)

    if len(texto) > max_chars:
        texto = _recortar(texto, max_chars)
    return texto, source, error


def _seleccionar_recuperados(
    pregunta: str,
    plegados_enum: list[tuple[int, dict]],
    limite: int,
) -> list[tuple[int, dict]]:
    q_terms = terms(pregunta)
    if not q_terms or limite <= 0 or not plegados_enum:
        return []
    candidatos: list[tuple[int, int, dict]] = []
    for n, turno in plegados_enum:
        t_terms = terms(f"{turno.get('q') or ''} {turno.get('a') or ''}")
        score = len(q_terms & t_terms)
        if score >= 2:
            candidatos.append((score, n, turno))
    candidatos.sort(key=lambda item: (-item[0], -item[1]))
    elegidos = [(n, turno) for _, n, turno in candidatos[:limite]]
    elegidos.sort(key=lambda item: item[0])
    return elegidos


def paquete(
    store,
    project: str,
    session: str,
    pregunta: str,
    turnos: list[dict],
    presupuesto: str = "normal",
    memoria: str = "",
    resumidor: Resumidor | None = None,
    *,
    en_seco: bool = False,
) -> dict:
    """Builds the layered context package and folds turns when applicable."""
    if presupuesto not in PRESUPUESTOS:
        raise ValueError(f"Presupuesto desconocido: {presupuesto!r}")
    cfg = PRESUPUESTOS[presupuesto]

    enumerados = list(enumerate(turnos, start=1))
    saved = leer_resumen(store, project, session)

    idx_upto: int | None = None
    if saved is not None:
        upto_saved = str(saved["upto"])
        for i, turno in enumerate(turnos):
            if str(turno["id"]) == upto_saved:
                idx_upto = i
                break

    if idx_upto is not None:
        corte = idx_upto + 1
        previo_texto = saved["text"]
        previo_covered = int(saved["covered"])
        resumen_info: dict | None = {
            "upto": str(saved["upto"]),
            "covered": previo_covered,
            "source": saved["source"],
            "actualizado": False,
        }
        resumen_texto = previo_texto
    else:
        corte = 0
        previo_texto = ""
        previo_covered = 0
        resumen_info = None
        resumen_texto = ""

    pendientes_enum = enumerados[corte:]
    resumen_error: str | None = None

    plegado_pendiente = len(pendientes_enum) >= cfg["literal"] + cfg["cada"]
    if plegado_pendiente:
        n_plegar = len(pendientes_enum) - cfg["literal"]
        a_plegar_enum = pendientes_enum[:n_plegar]
        a_plegar = [t for _, t in a_plegar_enum]
        pendientes_enum = pendientes_enum[n_plegar:]

        resumen_texto, resumen_source, resumen_error = _ejecutar_resumidor(
            None if en_seco else resumidor, previo_texto, a_plegar, cfg["resumen"]
        )
        nuevo_upto = str(a_plegar[-1]["id"])
        nuevo_covered = previo_covered + len(a_plegar)
        if not en_seco:
            guardar_resumen(
                store, project, session, nuevo_upto, nuevo_covered, resumen_texto, resumen_source
            )
        resumen_info = {
            "upto": nuevo_upto,
            "covered": nuevo_covered,
            "source": resumen_source,
            "actualizado": True,
        }
        corte += n_plegar

    plegados_enum = enumerados[:corte]
    literales_enum = pendientes_enum
    recuperados_enum = _seleccionar_recuperados(pregunta, plegados_enum, cfg["recuperados"])

    memoria_txt = (memoria or "").strip()
    sec_memoria = f"## Memoria del proyecto\n{memoria_txt}" if memoria_txt else ""
    sec_resumen = (
        f"## Resumen de la sesión (turnos 1–{resumen_info['covered']})\n{resumen_texto}"
        if resumen_info is not None and resumen_texto
        else ""
    )
    sec_literales = (
        "## Turnos recientes (literales)\n"
        + "\n\n".join(_render_turno(t, n, cfg["turno"]) for n, t in literales_enum)
        if literales_enum
        else ""
    )
    sec_recuperados = (
        "## Turnos antiguos relevantes (recuperados por búsqueda local)\n"
        + "\n\n".join(_render_turno(t, n, cfg["turno"] // 2) for n, t in recuperados_enum)
        if recuperados_enum
        else ""
    )

    secciones = [s for s in (sec_memoria, sec_resumen, sec_literales, sec_recuperados) if s]
    texto = "\n\n".join(secciones)
    completo_chars = sum(len(t.get("q") or "") + len(t.get("a") or "") for t in turnos)

    resultado = {
        "text": texto,
        "chars": len(texto),
        "presupuesto": presupuesto,
        "capas": {
            "memoria": len(sec_memoria),
            "resumen": len(sec_resumen),
            "literales": len(sec_literales),
            "recuperados": len(sec_recuperados),
        },
        "literal_ids": [t["id"] for _, t in literales_enum],
        "recuperados_ids": [t["id"] for _, t in recuperados_enum],
        "resumen": resumen_info,
        "completo_chars": completo_chars,
    }
    if en_seco:
        resultado["plegado_estimado"] = plegado_pendiente
        resultado["turnos_plegados"] = corte - len(recuperados_enum)
    if resumen_error is not None:
        resultado["resumen_error"] = resumen_error
    return resultado


def ratio(p: dict) -> float | None:
    """Ratio between package characters and the full history."""
    completo = p.get("completo_chars", 0)
    if not completo:
        return None
    return p["chars"] / completo
