"""Projects and chats: instructions, knowledge, titles, pins, search, and export.

All local and without models (0 tokens). Knowledge is not resent in full: `seleccionar_conocimiento` attaches only
the fragments that share terms with the question, within a budget.
"""
from __future__ import annotations

from datetime import datetime
import hashlib
import os
from pathlib import Path
import re
import sqlite3
import tempfile
import time

from chorastra.memory import fold, terms
from chorastra.policy import PolicyError
from chorastra.sessions import answer_of, turns, valid

MAX_INSTRUCCIONES_CHARS = 20_000
MAX_CONOCIMIENTO_BYTES = 512 * 1024
MAX_FRAGMENTO_CHARS = 800
CONTEXTO_BUSQUEDA = 60

EXTENSIONES_CONOCIMIENTO = frozenset(
    {
        ".md",
        ".txt",
        ".py",
        ".json",
        ".csv",
        ".toml",
        ".yaml",
        ".yml",
        ".html",
        ".js",
        ".ts",
        ".css",
        ".sql",
    }
)

ENCABEZADO_CONOCIMIENTO = (
    "## Conocimiento del proyecto (fragmentos elegidos por búsqueda local)"
)

_NOMBRE_SIMPLE_RE = re.compile(r"^[\w.-]+$")
_SANITIZAR_RE = re.compile(r"[^\w.-]")


def _validar_nombre(valor: str, etiqueta: str) -> str:
    if not isinstance(valor, str) or not valid(valor):
        raise PolicyError(f"{etiqueta} inválido: {valor!r}")
    return valor


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _escribir_atomico_bytes(destino: Path, data: bytes) -> None:
    destino.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_ruta = tempfile.mkstemp(
        dir=destino.parent, prefix=f".{destino.name}.", suffix=".tmp"
    )
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp_ruta, destino)
    except Exception:
        try:
            os.unlink(tmp_ruta)
        except OSError:
            pass
        raise


def _tabla_existe(store, nombre: str) -> bool:
    filas = store.query(
        "SELECT 1 AS ok FROM sqlite_master WHERE type = 'table' AND name = ?",
        (nombre,),
    )
    return bool(filas)


def _a_timestamp(valor) -> float:
    if isinstance(valor, (int, float)):
        return float(valor)
    if isinstance(valor, str):
        try:
            return float(valor)
        except ValueError:
            try:
                return datetime.fromisoformat(valor).timestamp()
            except ValueError:
                return 0.0
    return 0.0


def _formatear_fecha_local(valor) -> str:
    if isinstance(valor, str):
        try:
            dt = datetime.fromisoformat(valor)
            if dt.tzinfo is not None:
                return dt.astimezone().isoformat(timespec="minutes")
            return dt.isoformat(timespec="minutes")
        except ValueError:
            pass
    ts = _a_timestamp(valor)
    return datetime.fromtimestamp(ts).astimezone().isoformat(timespec="minutes")


def carpeta(home: str | Path, proyecto: str) -> Path:
    _validar_nombre(proyecto, "Proyecto")
    if _NOMBRE_SIMPLE_RE.fullmatch(proyecto):
        slug = proyecto
    else:
        limpio = _SANITIZAR_RE.sub("_", proyecto)
        resumen = _sha256_bytes(proyecto.encode("utf-8"))[:8]
        slug = f"{limpio}-{resumen}"
    return Path(home) / "proyectos" / slug


def leer_instrucciones(home: str | Path, p: str) -> str:
    ruta = carpeta(home, p) / "instrucciones.md"
    if not ruta.is_file():
        return ""
    return ruta.read_text(encoding="utf-8")


def guardar_instrucciones(home: str | Path, p: str, texto: str) -> None:
    if not isinstance(texto, str):
        raise PolicyError("Las instrucciones deben ser una cadena de texto")
    if len(texto) > MAX_INSTRUCCIONES_CHARS:
        raise PolicyError(
            f"Las instrucciones superan el máximo de {MAX_INSTRUCCIONES_CHARS} caracteres"
        )
    base = carpeta(home, p)
    ruta = base / "instrucciones.md"
    if texto == "":
        if ruta.is_file():
            ruta.unlink()
        return
    _escribir_atomico_bytes(ruta, texto.encode("utf-8"))


_CREDENCIAL_PARTES = {".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker", "secrets", "credentials"}
_CREDENCIAL_NOMBRE = re.compile(r"(^\.env|^id_(rsa|ed25519|ecdsa)|credential|secret|token|password|passwd|"
                                r"\.pem$|\.key$|auth\.json$|\.netrc$|\.npmrc$|\.pypirc$)", re.IGNORECASE)


def _parece_credencial(src: Path) -> bool:
    from .policy import is_credential_path
    return is_credential_path(src)


def agregar_conocimiento(home: str | Path, p: str, origen: str | Path) -> dict:
    from . import messages
    from .policy import is_protected

    base = carpeta(home, p)
    src = Path(origen)
    if is_protected(src):
        raise PolicyError(messages.text("sec_credential_file_rejected", name=src.name, home=Path(home)))
    src_res = src.resolve()
    if is_protected(src_res) or _parece_credencial(src_res):
        raise PolicyError(messages.text("sec_credential_file_rejected", name=src.name, home=Path(home)))
    if not src_res.is_file():
        raise PolicyError(f"Archivo de origen inexistente: {src}")
    ext = src.suffix.lower()
    if ext not in EXTENSIONES_CONOCIMIENTO:
        raise PolicyError(f"Extensión no permitida para conocimiento: {ext!r}")

    tamano = src_res.stat().st_size
    if tamano > MAX_CONOCIMIENTO_BYTES:
        raise PolicyError(
            f"El archivo supera el máximo permitido de {MAX_CONOCIMIENTO_BYTES} bytes"
        )

    raw = src_res.read_bytes()
    if len(raw) > MAX_CONOCIMIENTO_BYTES:
        raise PolicyError(
            f"El archivo supera el máximo permitido de {MAX_CONOCIMIENTO_BYTES} bytes"
        )
    if b"\x00" in raw:
        raise PolicyError("El archivo contiene bytes nulos y no es texto válido")
    try:
        decoded = raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise PolicyError("El archivo no es UTF-8 válido") from exc
    from .bundle import contains_secret
    if contains_secret(decoded):
        raise PolicyError(messages.text("sec_secret_content_rejected", name=src.name, home=Path(home)))

    sha = _sha256_bytes(raw)
    sha_16 = sha[:16]
    dir_con = base / "conocimiento"
    dir_con.mkdir(parents=True, exist_ok=True)

    stem = src.stem
    suffix = src.suffix
    indice = 1
    while True:
        nombre_dest = src.name if indice == 1 else f"{stem}-{indice}{suffix}"
        destino = dir_con / nombre_dest
        if not destino.exists():
            _escribir_atomico_bytes(destino, raw)
            return {"nombre": destino.name, "bytes": len(raw), "sha256_16": sha_16}
        if destino.is_file() and _sha256_bytes(destino.read_bytes()) == sha:
            return {"nombre": destino.name, "bytes": len(raw), "sha256_16": sha_16}
        indice += 1


def listar_conocimiento(home: str | Path, p: str) -> list[dict]:
    dir_con = carpeta(home, p) / "conocimiento"
    if not dir_con.is_dir():
        return []
    resultado: list[dict] = []
    for entrada in sorted(dir_con.iterdir(), key=lambda x: x.name):
        if not entrada.is_file() or entrada.name.startswith("."):
            continue
        raw = entrada.read_bytes()
        resultado.append(
            {
                "nombre": entrada.name,
                "bytes": len(raw),
                "sha256_16": _sha256_bytes(raw)[:16],
            }
        )
    return resultado


def quitar_conocimiento(home: str | Path, p: str, nombre: str) -> bool:
    base = carpeta(home, p)
    if (
        not isinstance(nombre, str)
        or not nombre
        or nombre in {".", ".."}
        or "/" in nombre
        or "\\" in nombre
        or ".." in nombre
        or Path(nombre).name != nombre
    ):
        raise PolicyError(f"Nombre de archivo inválido: {nombre!r}")

    dir_con = base / "conocimiento"
    if not dir_con.is_dir():
        return False

    objetivo = dir_con / nombre
    try:
        objetivo.resolve().relative_to(dir_con.resolve())
    except ValueError as exc:
        raise PolicyError(f"Ruta fuera de conocimiento: {nombre!r}") from exc

    if not objetivo.is_file():
        return False
    objetivo.unlink()
    return True


def _trocear_archivo(nombre: str, texto: str) -> list[dict]:
    lineas = texto.splitlines()
    if not lineas:
        return []

    bloques: list[tuple[int, int, str]] = []
    ini: int | None = None
    actual: list[str] = []

    for idx, linea in enumerate(lineas, start=1):
        if linea.strip() == "":
            if ini is not None:
                bloques.append((ini, idx - 1, "\n".join(actual)))
                ini = None
                actual = []
        else:
            if ini is None:
                ini = idx
            actual.append(linea)
    if ini is not None:
        bloques.append((ini, len(lineas), "\n".join(actual)))

    if not bloques:
        return []

    fragmentos: list[dict] = []
    g_ini, g_fin, _ = bloques[0]
    for b_ini, b_fin, _ in bloques[1:]:
        texto_candidato = "\n".join(lineas[g_ini - 1 : b_fin])
        if len(texto_candidato) <= MAX_FRAGMENTO_CHARS:
            g_fin = b_fin
        else:
            fragmentos.append(
                {
                    "nombre": nombre,
                    "ini": g_ini,
                    "fin": g_fin,
                    "texto": "\n".join(lineas[g_ini - 1 : g_fin]),
                }
            )
            g_ini, g_fin = b_ini, b_fin

    fragmentos.append(
        {
            "nombre": nombre,
            "ini": g_ini,
            "fin": g_fin,
            "texto": "\n".join(lineas[g_ini - 1 : g_fin]),
        }
    )
    return fragmentos


_SCOPE_DIRECTIVE_RE = re.compile(
    r"^\s*(?:<!--\s*scope\s*:\s*(.+?)\s*-->|(?:#|//|--)\s*scope\s*:\s*(.+?))\s*$",
    re.IGNORECASE,
)


def extract_knowledge_scope(texto: str) -> tuple[list[str], str]:
    """Extract an optional glob scope directive from the first five lines and strip it."""
    if not texto:
        return [], ""
    lines = texto.splitlines()
    head_limit = min(5, len(lines))
    for idx in range(head_limit):
        match = _SCOPE_DIRECTIVE_RE.match(lines[idx])
        if match:
            raw_spec = match.group(1) or match.group(2) or ""
            patterns = [p.strip() for p in raw_spec.split(",") if p.strip()]
            cleaned = "\n".join(lines[:idx] + lines[idx + 1 :])
            return patterns, cleaned
    return [], texto


def _scope_matches_paths(patterns: list[str], active_paths: list[str]) -> bool:
    from chorastra.workcopy import _glob_match
    for raw_path in active_paths:
        norm = str(raw_path).replace("\\", "/")
        name = Path(norm).name
        for pat in patterns:
            if _glob_match(norm, pat) or _glob_match(name, pat):
                return True
    return False


def seleccionar_conocimiento(
    home: str | Path,
    p: str,
    pregunta: str,
    presupuesto: int = 4000,
    *,
    active_paths: list[str] | None = None,
) -> dict:
    base = carpeta(home, p)
    vacio = {"text": "", "chars": 0, "fragmentos": []}
    if not isinstance(pregunta, str) or presupuesto <= 0:
        return vacio

    terminos_pregunta = terms(pregunta)
    if len(terminos_pregunta) < 2:
        return vacio

    dir_con = base / "conocimiento"
    if not dir_con.is_dir():
        return vacio

    active_clean = [str(x) for x in (active_paths or []) if x]
    candidatos: list[dict] = []
    for entrada in sorted(dir_con.iterdir(), key=lambda x: x.name):
        if not entrada.is_file() or entrada.name.startswith("."):
            continue
        try:
            raw_contenido = entrada.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        scope_pats, contenido = extract_knowledge_scope(raw_contenido)
        if scope_pats and active_clean and not _scope_matches_paths(scope_pats, active_clean):
            continue
        for frag in _trocear_archivo(entrada.name, contenido):
            puntos = len(terminos_pregunta & terms(frag["texto"]))
            if puntos >= 2:
                frag["puntos"] = puntos
                frag["render"] = (
                    f"### {frag['nombre']}:{frag['ini']}-{frag['fin']}\n{frag['texto']}"
                )
                candidatos.append(frag)

    if not candidatos:
        return vacio

    candidatos.sort(key=lambda f: (-f["puntos"], f["nombre"], f["ini"]))

    elegidos: list[dict] = []
    largo_actual = 0
    for frag in candidatos:
        bloque = frag["render"]
        nuevo_largo = (
            len(ENCABEZADO_CONOCIMIENTO) + 2 + len(bloque)
            if not elegidos
            else largo_actual + 2 + len(bloque)
        )
        if nuevo_largo <= presupuesto:
            elegidos.append(frag)
            largo_actual = nuevo_largo

    if not elegidos:
        return vacio

    elegidos.sort(key=lambda f: (f["nombre"], f["ini"]))
    texto_final = (
        ENCABEZADO_CONOCIMIENTO
        + "\n\n"
        + "\n\n".join(frag["render"] for frag in elegidos)
    )
    return {
        "text": texto_final,
        "chars": len(texto_final),
        "fragmentos": [
            {
                "nombre": frag["nombre"],
                "ini": frag["ini"],
                "fin": frag["fin"],
                "puntos": frag["puntos"],
            }
            for frag in elegidos
        ],
    }


def migrate(c: sqlite3.Connection) -> None:
    c.execute(
        """
        CREATE TABLE IF NOT EXISTS session_meta (
            project TEXT NOT NULL,
            session TEXT NOT NULL,
            title TEXT,
            pinned INTEGER NOT NULL DEFAULT 0,
            updated_at REAL NOT NULL,
            PRIMARY KEY(project, session)
        )
        """
    )
    cols = {r[1] for r in c.execute("PRAGMA table_info(session_meta)")}
    if "estado" not in cols:          # NULL = visible; archivado; eliminado (trash, restorable)
        c.execute("ALTER TABLE session_meta ADD COLUMN estado TEXT")


def renombrar(store, p: str, s: str, titulo: str) -> None:
    _validar_nombre(p, "Proyecto")
    _validar_nombre(s, "Sesión")
    if not isinstance(titulo, str):
        raise PolicyError("El título debe ser una cadena de texto")
    limpio = titulo.strip()
    if not (1 <= len(limpio) <= 80):
        raise PolicyError("El título debe tener entre 1 y 80 caracteres tras strip")

    ahora = time.time()
    with store.tx() as c:
        migrate(c)
        c.execute(
            """
            INSERT INTO session_meta (project, session, title, pinned, updated_at)
            VALUES (?, ?, ?, 0, ?)
            ON CONFLICT(project, session) DO UPDATE SET
                title = excluded.title,
                updated_at = excluded.updated_at
            """,
            (p, s, limpio, ahora),
        )


def fijar(store, p: str, s: str, fijado: bool) -> None:
    _validar_nombre(p, "Proyecto")
    _validar_nombre(s, "Sesión")
    pin_val = 1 if fijado else 0
    ahora = time.time()
    with store.tx() as c:
        migrate(c)
        c.execute(
            """
            INSERT INTO session_meta (project, session, title, pinned, updated_at)
            VALUES (?, ?, NULL, ?, ?)
            ON CONFLICT(project, session) DO UPDATE SET
                pinned = excluded.pinned,
                updated_at = excluded.updated_at
            """,
            (p, s, pin_val, ahora),
        )


ESTADOS = (None, "archivado", "eliminado")


def archivar(store, p: str, s: str, estado: str | None) -> None:
    """Hides a chat (archivado) or moves it to trash (eliminado); None makes it visible again.

    Never deletes tasks: spend and quota history is preserved."""
    _validar_nombre(p, "Proyecto")
    _validar_nombre(s, "Sesión")
    if estado not in ESTADOS:
        raise PolicyError(f"Estado no válido: {estado!r}; se espera archivado, eliminado o nada")
    with store.tx() as c:
        migrate(c)
        c.execute(
            """
            INSERT INTO session_meta (project, session, title, pinned, updated_at, estado)
            VALUES (?, ?, NULL, 0, ?, ?)
            ON CONFLICT(project, session) DO UPDATE SET
                estado = excluded.estado,
                pinned = CASE WHEN excluded.estado IS NULL THEN session_meta.pinned ELSE 0 END,
                updated_at = excluded.updated_at
            """,
            (p, s, time.time(), estado),
        )


def meta_sesiones(store) -> dict[tuple[str, str], dict]:
    if not _tabla_existe(store, "session_meta"):
        return {}
    if "estado" not in {r["name"] for r in store.query("PRAGMA table_info(session_meta)", ())}:
        with store.tx() as c:       # one-time migration for older databases
            migrate(c)
    filas = store.query(
        "SELECT project, session, title, pinned, estado FROM session_meta", ()
    )
    return {
        (fila["project"], fila["session"]): {
            "title": fila["title"],
            "pinned": bool(fila["pinned"]),
            "estado": fila["estado"],
        }
        for fila in filas
    }


def _indice_en_original(texto: str, aguja_plegada: str) -> tuple[int, int] | None:
    plegado = fold(texto)
    pos = plegado.find(aguja_plegada)
    if pos < 0:
        return None
    if len(plegado) == len(texto):
        return pos, pos + len(aguja_plegada)

    fin_plegado = pos + len(aguja_plegada)
    orig_ini: int | None = None
    orig_fin = len(texto)
    acum = 0
    for idx, ch in enumerate(texto):
        ch_len = len(fold(ch))
        if orig_ini is None and acum + ch_len > pos:
            orig_ini = idx
        acum += ch_len
        if acum >= fin_plegado:
            orig_fin = idx + 1
            break
    if orig_ini is None:
        return 0, len(texto)
    return orig_ini, orig_fin


def _extraer_fragmento(texto: str, aguja_plegada: str) -> str:
    rango = _indice_en_original(texto, aguja_plegada)
    if rango is None:
        return texto[: CONTEXTO_BUSQUEDA * 2]
    start, end = rango
    ini = max(0, start - CONTEXTO_BUSQUEDA)
    fin = min(len(texto), end + CONTEXTO_BUSQUEDA)
    prefijo = "…" if ini > 0 else ""
    sufijo = "…" if fin < len(texto) else ""
    return f"{prefijo}{texto[ini:fin]}{sufijo}"


def buscar(
    store, texto: str, project: str | None = None, limite: int = 30
) -> list[dict]:
    if not isinstance(texto, str):
        raise PolicyError("El texto de búsqueda debe ser una cadena")
    consulta = texto.strip()
    if len(consulta) < 2:
        raise PolicyError("El texto de búsqueda debe tener al menos 2 caracteres")
    if project is not None:
        _validar_nombre(project, "Proyecto")
    if limite <= 0:
        return []

    aguja = fold(consulta)
    if len(aguja) < 2:
        raise PolicyError("El texto de búsqueda debe tener al menos 2 caracteres")

    aciertos: list[dict] = []

    if _tabla_existe(store, "session_meta"):
        if project is not None:
            filas_meta = store.query(
                """
                SELECT project, session, title, updated_at
                FROM session_meta
                WHERE title IS NOT NULL AND project = ?
                """,
                (project,),
            )
        else:
            filas_meta = store.query(
                """
                SELECT project, session, title, updated_at
                FROM session_meta
                WHERE title IS NOT NULL
                """,
                (),
            )
        for fila in filas_meta:
            titulo = fila["title"] or ""
            if aguja in fold(titulo):
                aciertos.append(
                    {
                        "project": fila["project"],
                        "session": fila["session"],
                        "task_id": None,
                        "campo": "titulo",
                        "fragmento": _extraer_fragmento(titulo, aguja),
                        "created_at": fila["updated_at"],
                    }
                )

    if _tabla_existe(store, "tasks"):
        sql_tasks = """
            SELECT
                id,
                objective,
                created_at,
                json_extract(meta, '$.project') AS project,
                json_extract(meta, '$.session') AS session
            FROM tasks
            WHERE json_valid(meta)
              AND json_extract(meta, '$.project') IS NOT NULL
              AND json_extract(meta, '$.project') != ''
              AND json_extract(meta, '$.session') IS NOT NULL
              AND json_extract(meta, '$.session') != ''
        """
        args: tuple = ()
        if project is not None:
            sql_tasks += " AND json_extract(meta, '$.project') = ?"
            args = (project,)

        for tarea in store.query(sql_tasks, args):
            tid = tarea["id"]
            proj = tarea["project"]
            sess = tarea["session"]
            creado = tarea["created_at"]
            objetivo = tarea["objective"] or ""
            if objetivo and aguja in fold(objetivo):
                aciertos.append(
                    {
                        "project": proj,
                        "session": sess,
                        "task_id": tid,
                        "campo": "pregunta",
                        "fragmento": _extraer_fragmento(objetivo, aguja),
                        "created_at": creado,
                    }
                )
            _, respuesta = answer_of(store, tid)
            if respuesta and aguja in fold(respuesta):
                aciertos.append(
                    {
                        "project": proj,
                        "session": sess,
                        "task_id": tid,
                        "campo": "respuesta",
                        "fragmento": _extraer_fragmento(respuesta, aguja),
                        "created_at": creado,
                    }
                )

    aciertos.sort(key=lambda item: _a_timestamp(item["created_at"]), reverse=True)
    return aciertos[:limite]


def exportar(store, p: str, s: str, *, home: Path | None = None) -> str:
    from .bundle import sanitize_text
    _validar_nombre(p, "Proyecto")
    _validar_nombre(s, "Sesión")
    state_dir = Path(home) if home is not None else store.path.parent

    meta = meta_sesiones(store).get((p, s))
    raw_titulo = meta["title"] if meta and meta.get("title") else s
    titulo, _, _ = sanitize_text(raw_titulo, state_dir)

    lineas = [
        f"# {titulo}",
        "",
        f"Proyecto: {p} · Sesión: {s}",
    ]

    for indice, turno in enumerate(turns(store, p, s), start=1):
        fecha = _formatear_fecha_local(turno.get("created_at"))
        pregunta, _, _ = sanitize_text(turno.get("objective") or "", state_dir)
        prov, raw_output = answer_of(store, turno["id"])
        output = sanitize_text(raw_output, state_dir)[0] if raw_output is not None else None

        lineas.extend(
            [
                "",
                f"## Turno {indice} · {fecha}",
                "",
                "**Usuario**",
                "",
                pregunta,
                "",
            ]
        )
        if prov is not None and output is not None:
            lineas.extend([f"**Respuesta ({prov})**", "", output])
        else:
            estado = turno.get("status") or "desconocido"
            lineas.append(f"_(sin respuesta: {estado})_")

    return "\n".join(lineas)
