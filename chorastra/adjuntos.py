"""Local management of text attachments for queries."""

import hashlib
from pathlib import Path
import re

from .policy import PolicyError
from .proyectos import EXTENSIONES_CONOCIMIENTO, _CREDENCIAL_NOMBRE

MAX_ADJUNTO_BYTES = 200_000
MAX_POR_CONSULTA = 5

_MAX_NOMBRE_CHARS = 120
_SHA16_RE = re.compile(r"[0-9a-f]{16}")
_CONTROL_RE = re.compile(r"[\x00-\x1f\x7f-\x9f]")

_PATRONES_SECRETO: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("clave privada PEM", re.compile(r"-----BEGIN [^\r\n]*PRIVATE KEY")),
    ("clave AWS", re.compile(r"AKIA[0-9A-Z]{16}")),
    ("token de GitHub", re.compile(r"gh[pousr]_[A-Za-z0-9]{30,}")),
    ("clave API", re.compile(r"sk-[A-Za-z0-9_-]{20,}")),
    ("token de Slack", re.compile(r"xox[bp]-")),
)


def _validar_nombre(nombre: str) -> None:
    if not isinstance(nombre, str):
        raise PolicyError("el nombre del adjunto debe ser texto")
    if not nombre:
        raise PolicyError("el nombre del adjunto no puede estar vacío")
    if len(nombre) > _MAX_NOMBRE_CHARS:
        raise PolicyError("el nombre del adjunto supera los 120 caracteres")
    if "/" in nombre or "\\" in nombre or ":" in nombre or _CONTROL_RE.search(nombre):
        raise PolicyError("el nombre del adjunto contiene caracteres no permitidos")
    if nombre in {".", ".."}:
        raise PolicyError("el nombre del adjunto no es válido")
    if _CREDENCIAL_NOMBRE.search(nombre):
        raise PolicyError("el nombre del adjunto corresponde a una credencial")
    if Path(nombre).suffix.lower() not in EXTENSIONES_CONOCIMIENTO:
        raise PolicyError("extensión de adjunto no permitida")


def _validar_contenido(raw: bytes) -> None:
    if not isinstance(raw, bytes):
        raise PolicyError("el contenido del adjunto debe ser bytes")
    if not raw:
        raise PolicyError("el adjunto está vacío")
    if len(raw) > MAX_ADJUNTO_BYTES:
        raise PolicyError(f"el adjunto supera el máximo de {MAX_ADJUNTO_BYTES} bytes")
    if b"\x00" in raw:
        raise PolicyError("el adjunto contiene bytes nulos")
    try:
        texto = raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise PolicyError("el adjunto no es UTF-8 válido") from exc

    for tipo, patron in _PATRONES_SECRETO:
        if patron.search(texto):
            raise PolicyError(f"el adjunto parece contener un secreto ({tipo})")


def guardar(home, nombre: str, raw: bytes) -> dict:
    """Validates and saves an attachment under <home>/adjuntos/<sha16>/<nombre>."""
    _validar_nombre(nombre)
    _validar_contenido(raw)

    sha16 = hashlib.sha256(raw).hexdigest()[:16]
    carpeta = Path(home) / "adjuntos" / sha16
    previos = [x for x in carpeta.iterdir() if x.is_file()] if carpeta.is_dir() else []
    if previos:                  # same content with another name: reuse the first one (ruta() requires a single file)
        nombre = previos[0].name
    else:
        carpeta.mkdir(parents=True, exist_ok=True)
        (carpeta / nombre).write_bytes(raw)

    return {
        "sha256_16": sha16,
        "nombre": nombre,
        "bytes": len(raw),
    }


def ruta(home, sha16: str) -> Path:
    """Resolves the path of the single stored file for a valid sha16."""
    if not isinstance(sha16, str) or not _SHA16_RE.fullmatch(sha16):
        raise ValueError("sha16 inválido")

    carpeta = Path(home) / "adjuntos" / sha16
    if not carpeta.is_dir():
        raise LookupError(f"no existe el adjunto {sha16}")

    entradas = list(carpeta.iterdir())
    if len(entradas) != 1 or not entradas[0].is_file():
        raise LookupError(f"adjunto inválido o ambiguo para {sha16}")

    return entradas[0]


def rutas(home, shas) -> list[Path]:
    """Resolves a list of sha16 values, validating the limit and preserving order without duplicates."""
    if shas is None:
        return []
    if not isinstance(shas, list):
        raise ValueError("shas debe ser una lista")
    if len(shas) > MAX_POR_CONSULTA:
        raise ValueError(f"no se permiten más de {MAX_POR_CONSULTA} adjuntos por consulta")

    resultado: list[Path] = []
    vistos: set[str] = set()
    for sha16 in shas:
        if not isinstance(sha16, str):
            raise ValueError("sha16 inválido")
        if sha16 in vistos:
            continue
        vistos.add(sha16)
        resultado.append(ruta(home, sha16))
    return resultado
