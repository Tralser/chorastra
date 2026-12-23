"""Living summary sheet per project: current project state in six fixed sections and at most 2,500
characters. Deterministic except for the injected local summarizer."""

from __future__ import annotations

import os
import re
import tempfile
from datetime import datetime, timedelta
from pathlib import Path

from .layers import Resumidor
from .memory import fold
from .policy import PolicyError
from .projects import carpeta


SECCIONES = (
    "Objetivo",
    "Decisiones",
    "Hecho",
    "Pendiente",
    "Archivos clave",
    "Reglas",
)

_ALIAS_SECCIONES = {
    "goal": "Objetivo",
    "objective": "Objetivo",
    "decisions": "Decisiones",
    "done": "Hecho",
    "pending": "Pendiente",
    "key files": "Archivos clave",
    "rules": "Reglas",
}

MAX_CHARS = 2500

PROMPT_RESUMIDOR = """Update the project brief using the supplied turns and previous brief.
Return only the brief in Markdown. Keep the content in its primary language and use these exact headings:

## Goal
## Decisions
## Done
## Pending
## Key files
## Rules

Use only the supplied material. Preserve existing decisions and rules.
Move completed items from Pending to Done. Use short bullets.
Keep the brief within {max_chars} characters."""

_MAX_HISTORIAL = 30
_FORMATO_VERSION = "%Y%m%d-%H%M%S-%f"
_VERSION_RE = re.compile(r"^\d{8}-\d{6}-\d{6}$")
_CABECERA_RE = re.compile(r"^##\s+(.+?)\s*$")
_LEGACY_HANDOFF_RE = re.compile(r"^Previous step summary:\s*.*?\n\nTask:\s*\n?", re.DOTALL)


def _seccion_canonica(nombre: str) -> str | None:
    if nombre in SECCIONES:
        return nombre
    return _ALIAS_SECCIONES.get(nombre.casefold())


def canonical_line(linea: str) -> str:
    """Map localized section heading aliases to their canonical storage heading."""
    cabecera = _CABECERA_RE.fullmatch(linea.strip())
    if cabecera:
        canon = _seccion_canonica(cabecera.group(1).strip())
        if canon:
            return f"## {canon}"
    return linea.strip()


def parse(texto: str) -> dict[str, str]:
    """Extract known sections and ignore unknown ones."""
    lineas: dict[str, list[str]] = {nombre: [] for nombre in SECCIONES}
    actual: str | None = None

    for linea in texto.splitlines():
        cabecera = _CABECERA_RE.fullmatch(linea.strip())
        if cabecera:
            actual = _seccion_canonica(cabecera.group(1).strip())
        elif actual is not None:
            lineas[actual].append(linea)

    return {
        nombre: "\n".join(contenido).strip()
        for nombre, contenido in lineas.items()
    }


def render(secciones: dict[str, str]) -> str:
    """Render a normalized sheet without cutting lines mid-line."""
    lineas = {
        nombre: secciones.get(nombre, "").strip().splitlines()
        for nombre in SECCIONES
    }
    recortadas: set[str] = set()

    def contenido(nombre: str) -> str:
        cuerpo = "\n".join(lineas[nombre])
        if nombre in recortadas:
            return f"{cuerpo}\n…" if cuerpo else "…"
        return cuerpo

    def componer() -> str:
        return "\n\n".join(
            f"## {nombre}\n{contenido(nombre)}"
            for nombre in SECCIONES
        ).rstrip("\n")

    texto = componer()

    while len(texto) > MAX_CHARS:
        candidatas = [nombre for nombre in SECCIONES if lineas[nombre]]
        if not candidatas:
            break

        nombre = max(candidatas, key=lambda s: len(contenido(s)))
        lineas[nombre].pop()
        recortadas.add(nombre)

        while lineas[nombre] and not lineas[nombre][-1].strip():
            lineas[nombre].pop()

        texto = componer()

    return texto


def _escribir_atomico(ruta: Path, texto: str) -> None:
    """Write atomically via a temporary file next to the destination."""
    ruta.parent.mkdir(parents=True, exist_ok=True)
    temporal: Path | None = None

    try:
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            newline="\n",
            dir=ruta.parent,
            prefix=f".{ruta.name}.",
            suffix=".tmp",
            delete=False,
        ) as archivo:
            temporal = Path(archivo.name)
            archivo.write(texto)
            archivo.flush()
            os.fsync(archivo.fileno())

        os.replace(temporal, ruta)
    finally:
        if temporal is not None:
            temporal.unlink(missing_ok=True)


def _versiones(directorio: Path) -> list[Path]:
    """Return valid history files from newest to oldest."""
    return sorted(
        (
            ruta
            for ruta in directorio.glob("*.md")
            if ruta.is_file() and _VERSION_RE.fullmatch(ruta.stem)
        ),
        key=lambda ruta: ruta.stem,
        reverse=True,
    )


def _nueva_version(directorio: Path) -> str:
    """Generate a timestamp version without overwriting existing ones."""
    instante = datetime.now()
    version = instante.strftime(_FORMATO_VERSION)

    while (directorio / f"{version}.md").exists():
        instante += timedelta(microseconds=1)
        version = instante.strftime(_FORMATO_VERSION)

    return version


def leer(home: Path, p: str) -> str:
    """Read the project's current sheet."""
    ruta = carpeta(home, p) / "ficha.md"

    try:
        return ruta.read_text(encoding="utf-8")
    except FileNotFoundError:
        return ""


def guardar(
    home: Path,
    p: str,
    texto: str,
    fuente: str = "humano",
) -> dict:
    """Normalize and save the sheet, keeping up to 30 previous versions."""
    if not isinstance(texto, str):
        raise TypeError("La ficha debe ser una cadena de texto.")

    base = carpeta(home, p)
    ruta = base / "ficha.md"
    directorio = base / "ficha_hist"
    normalizada = render(parse(texto))
    version = _nueva_version(directorio)

    if ruta.exists():
        anterior = ruta.read_text(encoding="utf-8")
        _escribir_atomico(directorio / f"{version}.md", anterior)

        for antigua in _versiones(directorio)[_MAX_HISTORIAL:]:
            antigua.unlink(missing_ok=True)

    _escribir_atomico(ruta, normalizada)

    return {
        "chars": len(normalizada),
        "version": version,
        "fuente": fuente,
    }


def historial(home: Path, p: str) -> list[dict]:
    """List previous versions along with their size in characters."""
    directorio = carpeta(home, p) / "ficha_hist"

    return [
        {
            "version": ruta.stem,
            "chars": len(ruta.read_text(encoding="utf-8")),
        }
        for ruta in _versiones(directorio)
    ]


def leer_version(home: Path, p: str, version: str) -> str:
    """Read a historical version after validating its identifier."""
    if not isinstance(version, str) or not _VERSION_RE.fullmatch(version):
        raise PolicyError("Identificador de versión de ficha inválido.")

    ruta = carpeta(home, p) / "ficha_hist" / f"{version}.md"
    return ruta.read_text(encoding="utf-8")


def propuesta(home: Path, p: str) -> str | None:
    """Return the pending proposal, if any."""
    ruta = carpeta(home, p) / "ficha_propuesta.md"

    try:
        return ruta.read_text(encoding="utf-8")
    except FileNotFoundError:
        return None


def descartar_propuesta(home: Path, p: str) -> None:
    """Remove the pending proposal, if any."""
    ruta = carpeta(home, p) / "ficha_propuesta.md"
    ruta.unlink(missing_ok=True)


def aceptar_propuesta(home: Path, p: str) -> dict:
    """Save the pending proposal and remove it after saving succeeds."""
    pendiente = propuesta(home, p)

    if pendiente is None:
        raise FileNotFoundError("No hay una propuesta de ficha pendiente.")

    resultado = guardar(home, p, pendiente, fuente="propuesta")
    descartar_propuesta(home, p)
    return resultado


def _lineas_comparables(texto: str) -> list[str]:
    """Normalize content lines for comparing sheets."""
    return [
        fold(linea.strip())
        for linea in texto.splitlines()
        if linea.strip() and not linea.strip().startswith("##")
    ]


def borrado(anterior: str, nueva: str) -> float:
    """Compute the fraction of previous lines missing from the new sheet."""
    anteriores = _lineas_comparables(anterior)

    if not anteriores:
        return 0.0

    nuevas = set(_lineas_comparables(nueva))
    eliminadas = sum(linea not in nuevas for linea in anteriores)

    return eliminadas / len(anteriores)


def _primera_frase(objetivo: str) -> str:
    """Extract the first sentence of the objective, stripping any legacy handoff prefix."""
    texto = _LEGACY_HANDOFF_RE.sub("", objetivo or "").strip()
    frase = re.split(r"(?<=[.!?])\s+|[\r\n]+", texto, maxsplit=1)[0]
    return frase[:160].rstrip()


def _turno_elegible_hecho(turno: dict) -> bool:
    kind = turno.get("kind")
    if kind in ("agente", "agent"):
        if turno.get("applied") is False or bool(turno.get("undone")):
            return False
    elif kind == "plan":
        if turno.get("ejecutado") is False:
            return False
    return True


def _extractivo(previa: str, turnos: list[dict]) -> str:
    """Append applied, non-undone edits and executed plans without duplicating lines."""
    secciones = parse(previa)
    hecho = secciones["Hecho"].splitlines()
    existentes = set(_lineas_comparables(previa))

    for turno in turnos:
        if not _turno_elegible_hecho(turno):
            continue
        frase = _primera_frase(turno["objective"])
        linea = f"- {turno['kind']}: {frase}".rstrip()
        clave = fold(linea)

        if clave not in existentes:
            hecho.append(linea)
            existentes.add(clave)

    secciones["Hecho"] = "\n".join(hecho)
    return render(secciones)


def quitar_hecho(home: Path, p: str, objetivo: str, kind: str = "agente") -> bool:
    """Remove a matching entry from the Done (`Hecho`) section of the project sheet."""
    previa = leer(home, p)
    if not previa:
        return False
    secciones = parse(previa)
    objetivo_linea = f"- {kind}: {_primera_frase(objetivo)}".rstrip()
    clave = fold(objetivo_linea)
    hecho = secciones["Hecho"].splitlines()
    filtradas = [linea for linea in hecho if fold(linea.strip()) != clave]
    if len(filtradas) == len(hecho):
        return False
    secciones["Hecho"] = "\n".join(filtradas)
    guardar(home, p, render(secciones), fuente="undo")
    return True


def actualizar(
    home: Path,
    p: str,
    eventos: list[dict],
    resumidor: Resumidor | None = None,
    umbral: float = 0.20,
) -> dict:
    """Update the sheet from finished project events.

    The caller passes executed plans, applied non-undone agents, and accepted chats.
    A local summarizer is injected via the Resumidor contract; without one,
    extractive mode is used.
    """
    previa = leer(home, p)
    turnos = [
        {
            "objective": evento["objetivo"],
            "answer": evento["resultado"][:1500],
            "kind": evento["tipo"],
            **({k: evento[k] for k in ("applied", "undone", "ejecutado") if k in evento}),
        }
        for evento in eventos
    ]

    fuente = "extractivo"
    error: str | None = None

    if resumidor is None:          # no model: extractive mode, not an error
        nueva = _extractivo(previa, turnos)
    else:
        elegibles = [
            {k: turno[k] for k in ("objective", "answer", "kind")}
            for turno in turnos
            if _turno_elegible_hecho(turno)
        ]
        try:
            texto, fuente_modelo = resumidor(
                previa,
                elegibles,
                MAX_CHARS,
            )

            if not isinstance(texto, str):
                raise TypeError("El resumidor no devolvió una cadena de texto.")

            secciones = parse(texto)

            if not any(secciones.values()):
                raise ValueError(
                    "El resumidor devolvió una ficha sin secciones con contenido."
                )

            nueva = render(secciones)
            fuente = fuente_modelo
        except Exception as exc:
            error = str(exc).strip() or type(exc).__name__
            nueva = _extractivo(previa, turnos)

    if nueva == previa:
        estado = "igual"
    elif borrado(previa, nueva) > umbral:
        ruta = carpeta(home, p) / "ficha_propuesta.md"
        _escribir_atomico(ruta, nueva)
        estado = "propuesta"
    else:
        guardar(home, p, nueva, fuente=fuente)
        estado = "aplicada"

    return {
        "estado": estado,
        "fuente": fuente,
        "error": error,
        "chars": len(nueva),
    }
