"""Catálogo de acciones de la interfaz (D41): cada subcomando de la CLI que tiene sentido desde la app, con sus
opciones, validadas aquí antes de construir el argv. La página lo pide en GET /api/commands y lo usa para la paleta
(Ctrl+K) y para un formulario genérico; POST /api/run lo ejecuta con la MISMA CLI, así que la política es idéntica.

Reglas:
- Nunca se pasa una cadena a un shell: argv en lista; las opciones van como `--flag=valor` y los posicionales
  después de `--`, así un valor que empieza por «-» no se toma como opción.
- Lo que gasta cuota comercial o es irreversible (`risk`) devuelve primero una vista previa (`preview`): la propia
  CLI en seco (sin --si), `ask --estimar` o la estimación de consumo.py; solo el segundo POST con confirm=true
  añade la marca de confirmación (`confirm`). El clic es la aprobación, igual que en `aprobar-plan`.
- Fuera del catálogo, con motivo: `ui` y `app` (son esta ventana) y `local` (servidor que vive hasta Ctrl+C; las
  consultas ya levantan Strata bajo demanda).
"""
from __future__ import annotations

import os
import re
import shlex
import string
import subprocess
import sys
from pathlib import Path

from .memory import KINDS

EFFORTS = ["none", "low", "medium", "high", "xhigh", "max"]
DATA = ["personal", "public", "synthetic", "work"]
BUDGETS = ["economico", "normal", "profundo"]
MODOS = ["preguntar", "lectura", "edicion", "plan"]
P = "providers"                                  # se resuelve con el registro de proveedores al servir el catálogo


def F(n, t="text", flag=None, label=None, req=False, choices=None, join=None, dflt=None):
    """Campo: nombre, tipo, opción (None = posicional), etiqueta, obligatorio, opciones, unión de multi."""
    f = {"n": n, "t": t, "flag": flag, "label": label or n, "req": req}
    if choices is not None:
        f["choices"] = choices
    if join:
        f["join"] = join
    if dflt is not None:
        f["dflt"] = dflt
    return f


def C(id_, group, title, argv, fields=(), run="sync", risk=None, confirm=None, preview=None, help="", **kw):
    return {"id": id_, "group": group, "title": title, "argv": argv, "fields": list(fields), "run": run,
            "risk": risk, "confirm": confirm, "preview": preview, "help": help, **kw}


TASK = F("tarea", "task", label="tarea (T-…)", req=True)
PROJ = F("project", "name", "--project", "proyecto")
SESS = F("session", "name", "--session", "sesión")

CATALOG = [
    C("local-models", "Modelos", "Local model profiles", ["local-models"],
      [F("discover", "bool", "--discover", "Discover Ollama models")]),
    # 1. Consilio y modelos ------------------------------------------------------------------------------------------
    C("models", "Modelos", "Cuotas de todos los modelos", ["models"],
      [F("refresh", "bool", "--refresh", "refrescar ahora (lectura sin tokens)"),
       F("list", "bool", "--list", "listar modelos por regla")], timeout=120,
      help="cuota restante por modelo de pago y modelo por regla (0 tokens)"),
    C("ask", "Consulta", "Consulta o consilio (avanzado)", ["ask"],
      [F("prompt", "area", None, "pregunta", True),
       F("provider", "multi", "--provider", "modelos (vacío = reglas)", choices=P),
       F("model", "text", "--model", "modelo concreto (solo con un proveedor)"),
       F("auditor", "choice", "--auditor", "auditor (requiere un ejecutor explícito)", choices=P),
       F("auditor_model", "text", "--auditor-model", "modelo concreto del auditor"),
       F("y", "multi", "--y", "otras preguntas en la MISMA llamada (una por línea)"),
       F("data", "choice", "--data", "clase de datos", choices=DATA, dflt="personal"),
       F("effort", "choice", "--effort", "esfuerzo", choices=EFFORTS),
       F("project", "name", "--project", "proyecto"), SESS,
       F("memory", "name", "--memory", "memoria del proyecto (nombre)"),
       F("presupuesto", "choice", "--presupuesto", "presupuesto de historial", choices=BUDGETS),
       F("budget", "int", "--budget", "presupuesto de memoria (caracteres)"),
       F("use_reserve", "bool", "--use-reserve", "usar la reserva de cuota")],
      run="launch", risk="gasto", preview="estimar",
      help="la misma orden que el chat, con todas las opciones; el resultado aparece en la lista de tareas"),
    C("follow", "Consulta", "Seguir una tarea: comparar, criticar o sintetizar", ["follow"],
      [TASK, F("op", "choice", "--op", "operación", True, ["compare", "critique", "synthesize"]),
       F("by", "choice", "--by", "lo hace", choices=P), F("model", "text", "--model", "modelo"),
       F("effort", "choice", "--effort", "esfuerzo", choices=EFFORTS),
       F("no_context", "bool", "--no-context", "sin contexto"),
       F("use_reserve", "bool", "--use-reserve", "usar la reserva")],
      run="launch", risk="gasto", risk_if=("op", ["critique", "synthesize"]), preview="estimate", est=("by", None),
      help="compare es local (0 tokens); critique y synthesize gastan cuota de quien lo haga"),
    C("context", "Consulta", "Vista previa del contexto (--find)", ["context"],
      [F("find", "text", None, "qué buscar (auto, símbolo o ruta)", True),
       F("question", "area", "--question", "pregunta"), F("repo", "folder", "--repo", "repositorio"),
       F("budget", "int", "--budget", "presupuesto")], help="sin inferencia, 0 tokens"),
    C("verdict", "Consulta", "Veredicto de una tarea o respuesta", ["verdict"],
      [TASK, F("value", "choice", None, "veredicto", True, ["aceptada", "rechazada"]),
       F("intento", "attempt", "--intento", "solo esta respuesta (A-…)"), F("note", "text", "--note", "nota"),
       F("por", "choice", "--por", "juicio de", choices=["humano", "claude"], dflt="humano")]),
    C("show", "Consulta", "Ver una tarea (o un plan)", ["show"], [TASK]),
    C("list", "Consulta", "Lista de tareas", ["list"],
      [F("n", "int", "-n", "cuántas"), F("pendientes", "bool", "--pendientes", "solo pendientes de veredicto"),
       F("desde", "text", "--desde", "desde (AAAA-MM-DD)")]),
    C("cancel", "Consulta", "Cancelar una tarea en curso", ["cancel"], [TASK]),
    C("dismiss", "Consulta", "Descartar un fallo ya resuelto", ["dismiss"],
      [TASK, F("reason", "text", "--reason", "motivo")]),
    C("sessions", "Proyectos", "Proyectos y sesiones", ["sessions"]),
    C("buscar", "Proyectos", "Buscar en los chats", ["buscar"],
      [F("texto", "text", None, "texto", True), PROJ, F("n", "int", "-n", "máximo")]),
    # 2. Plan y orquestador --------------------------------------------------------------------------------------------
    C("orquestador", "Orquestación", "Orquestador y ejecutores del proyecto", ["orquestador"],
      [F("proyecto", "name", None, "proyecto", dflt="general"),
       F("cadena", "multi", "--cadena", "orquesta (en orden de relevo)", choices=P, join=","),
       F("ejecutores", "multi", "--ejecutores", "ejecutan", choices=P, join=",")],
      help="sin elegir nada muestra la configuración actual"),
    C("plan", "Orquestación", "Crear un plan", ["plan"],
      [F("objetivo", "area", None, "objetivo", True), F("project", "name", "--project", "proyecto", dflt="general"),
       SESS, F("data", "choice", "--data", "clase de datos", choices=DATA, dflt="personal"),
       F("presupuesto", "choice", "--presupuesto", "presupuesto", choices=BUDGETS),
       F("cadena", "multi", "--cadena", "cadena solo para esta vez", choices=P, join=","),
       F("ejecutores", "multi", "--ejecutores", "ejecutores solo para esta vez", choices=P, join=","),
       F("use_reserve", "bool", "--use-reserve", "usar la reserva")],
      run="launch", risk="gasto", preview="estimate", est=("cadena", "objetivo"),
      help="lo pide al primer orquestador disponible de la cadena; el plan aparece como tarea (ábrela para verlo)"),
    C("plan-ejecutar", "Orquestación", "Ejecutar un plan aprobado", ["plan", "ejecutar"],
      [TASK, F("paso", "multi", "--paso", "solo estos pasos (números)")],
      run="launch", risk="gasto", confirm="--si", preview="dry",
      help="Synodia lanza cada paso con su ejecutor; sin confirmar solo muestra los pasos"),
    C("aprobar-plan", "Orquestación", "Aprobar un plan de agente («preguntar»)", ["aprobar-plan"], [TASK],
      run="launch", risk="gasto", confirm="--confirmo-gasto",
      help="ejecuta el plan del agente en modo edición, en su copia de trabajo"),
    # 3. Agente y cambios ----------------------------------------------------------------------------------------------
    C("agente", "Agentes", "Agente en una carpeta", ["agente"],
      [F("carpeta", "folder", None, "carpeta", True), F("tarea_txt", "area", None, "tarea para el agente", True),
       F("provider", "choice", "--provider", "agente", choices=["agy", "claude", "codex"]), F("model", "text", "--model", "modelo"),
       F("effort", "choice", "--effort", "esfuerzo", choices=EFFORTS),
       F("data", "choice", "--data", "clase de datos", choices=DATA, dflt="personal"),
       F("proyecto", "name", "--proyecto", "proyecto"), F("modo", "choice", "--modo", "permisos", choices=MODOS),
       F("session", "name", "--session", "sesión del chat")],
      run="launch", risk="gasto", confirm="--confirmo-gasto", preview="estimate", est=("provider", "tarea_txt"),
      help="trabaja en una copia aislada; luego revisas y aplicas o descartas"),
    C("cambios", "Agentes", "Cambios de una tarea de agente", ["cambios"], [TASK], review=True,
      help="abre la revisión rojo/verde"),
    C("aplicar", "Agentes", "Aplicar cambios a la carpeta real", ["aplicar"],
      [TASK, F("archivo", "multi", "--archivo", "solo estos archivos"), F("bloque", "multi", "--bloque", "solo estos bloques")],
      risk="irreversible", confirm="--si", preview="dry"),
    C("descartar", "Agentes", "Descartar la copia de trabajo", ["descartar"], [TASK],
      risk="irreversible", confirm="--si", preview="dry"),
    C("commit-tarea", "Agentes", "Commit de los archivos aplicados", ["commit-tarea"],
      [TASK, F("mensaje", "area", "--mensaje", "mensaje")],
      risk="irreversible", confirm="--si", preview="dry"),
    C("delegate", "Agentes", "Delegar una función (worktree + tests)", ["delegate"],
      [F("repo", "folder", "--repo", "repositorio", True), F("file", "text", "--file", "archivo", True),
       F("function", "text", "--function", "función", True), F("instruction", "area", "--instruction", "instrucción", True),
       F("tests", "text", "--tests", "orden de tests"), F("test_hint", "text", "--test-hint", "pista de tests"),
       F("provider", "multi", "--provider", "proveedores", choices=P), F("model", "text", "--model", "modelo"),
       F("base", "text", "--base", "rama base"), F("max_attempts", "int", "--max-attempts", "intentos máx."),
       F("data", "choice", "--data", "clase de datos", choices=DATA, dflt="personal"),
       F("effort", "choice", "--effort", "esfuerzo", choices=EFFORTS),
       F("use_reserve", "bool", "--use-reserve", "usar la reserva")],
      run="launch", risk="gasto", preview="estimate", est=("provider", "instruction")),
    C("reassign", "Agentes", "Relevar un intento a otro proveedor", ["reassign"],
      [TASK, F("to", "choice", "--to", "relevar a", True, P), F("attempt", "attempt", "--attempt", "intento (A-…)"),
       F("model", "text", "--model", "modelo"), F("use_reserve", "bool", "--use-reserve", "usar la reserva")],
      run="launch", risk="gasto", preview="estimate", est=("to", None)),
    C("permisos", "Agentes", "Permisos del proyecto", ["permisos"],
      [F("proyecto", "name", None, "proyecto", True, dflt="general"), F("modo", "choice", "--modo", "modo", choices=MODOS),
       F("herramientas", "text", "--herramientas", "reglas por herramienta"), F("umbral", "int", "--umbral", "umbral de gasto (tokens)")],
      help="sin cambios muestra los permisos actuales"),
    C("aprobaciones", "Agentes", "Registro de aprobaciones", ["aprobaciones"], [F("dias", "int", "--dias", "días")]),
    # 4. Lo demás ------------------------------------------------------------------------------------------------------
    C("nuevo", "Proyectos", "Proyecto nuevo o desordenado", ["nuevo"],
      [F("carpeta", "folder", None, "carpeta", True), F("aprobar", "text", "--aprobar", "propuestas a crear (p. ej. 1,2)")],
      risk="irreversible", risk_if=("aprobar", True), confirm="--si", preview="dry",
      help="sin aprobar nada solo diagnostica (0 tokens)"),
    C("proyecto", "Proyectos", "Conocimiento del proyecto", ["proyecto"],
      [F("proyecto", "name", None, "proyecto", True, dflt="general"),
       F("agregar", "multi", "--agregar", "añadir archivos (rutas)"), F("quitar", "multi", "--quitar", "quitar (nombres)")],
      help="las instrucciones se editan en la ficha del proyecto (Ctrl+,)"),
    C("ficha", "Proyectos", "Ficha del proyecto (dónde estamos)", ["ficha"],
      [F("proyecto", "name", None, "proyecto", True, dflt="general"),
       F("accion", "choice", None, "acción", choices=["ver", "actualizar", "historial", "aceptar", "descartar"],
         dflt="ver")], timeout=200,
      help="«actualizar» resume lo terminado con el modelo local (0 tokens); una propuesta que borra mucho espera a "
           "que la aceptes"),
    C("chat", "Proyectos", "Renombrar, fijar o ramificar un chat", ["chat"],
      [F("proyecto", "name", None, "proyecto", True, dflt="general"), F("sesion", "name", None, "sesión", True),
       F("titulo", "text", "--titulo", "título"), F("fijar", "bool", "--fijar", "fijar"),
       F("desfijar", "bool", "--desfijar", "desfijar"), F("rama", "text", "--rama", "ramificar desde (T-…)"),
       F("incluir", "bool", "--incluir", "la rama incluye ese turno")],
      help="exportar: botón «exportar» del chat (descarga .md)"),
    C("map", "Proyectos", "Mapa del repositorio", ["map"], [F("repo", "folder", "--repo", "repositorio")]),
    C("gh", "Proyectos", "GitHub (gh)", ["gh"], [F("args", "words", None, "subcomando, p. ej. pr list", True)],
      risk="irreversible", confirm="--si", preview="dry", timeout=90,
      help="lo de solo lectura corre directo; lo irreversible pide confirmar"),
    C("memory-brief", "Memoria", "Paquete de memoria (brief)", ["memory", "brief"],
      [F("consulta", "text", None, "para qué tarea", True), PROJ, F("budget", "int", "--budget", "presupuesto")]),
    C("memory-pending", "Memoria", "Propuestas de memoria pendientes", ["memory", "pending"]),
    C("memory-accept", "Memoria", "Aceptar una propuesta", ["memory", "accept"], [F("id", "int", None, "id", True)]),
    C("memory-reject", "Memoria", "Rechazar una propuesta", ["memory", "reject"], [F("id", "int", None, "id", True)]),
    C("note-list", "Memoria", "Notas del proyecto", ["note", "list"], [PROJ]),
    C("note-show", "Memoria", "Ver una nota", ["note", "show"], [F("id", "int", None, "id", True)]),
    C("note-add", "Memoria", "Añadir una nota", ["note", "add"],
      [F("kind", "choice", None, "tipo", True, list(KINDS)), F("text", "area", None, "texto", True),
       F("ref", "text", "--ref", "referencia"), PROJ]),
    C("note-close", "Memoria", "Cerrar una nota", ["note", "close"], [F("id", "int", None, "id", True)]),
    C("report", "Informes", "Informe del periodo", ["report"],
      [F("days", "int", "--days", "días"), F("desde", "text", "--desde", "desde (AAAA-MM-DD)")]),
    C("consumo", "Informes", "Consumo real de tokens", ["consumo"],
      [F("dias", "int", "--dias", "días"), F("por", "choice", "--por", "agrupar por", choices=["modo", "modelo"])]),
    C("check", "Informes", "Chequeo de salud", ["check"], help="0 tokens"),
    C("eval-recuerda", "Informes", "Medir memoria del proyecto con Qwen local", ["eval", "recuerda"],
      timeout=2500, help="20 consultas sintéticas locales. Informa los aciertos con y sin contexto de proyecto."),
    C("handoff", "Informes", "Relevo (handoff)", ["handoff"],
      [F("write", "bool", "--write", "escribir RELEVO.md")]),
    C("herramientas", "Informes", "Coste fijo por herramienta", ["herramientas"],
      [F("auditar", "bool", "--auditar", "auditar el argv registrado"), F("dias", "int", "--dias", "días")]),
    C("reconcile", "Informes", "Reconciliar intentos huérfanos", ["reconcile"]),
    C("quota-set", "Modelos", "Registrar cuota a mano", ["quota", "set"],
      [F("provider", "choice", None, "proveedor", True, P), F("remaining", "int", "--remaining", "restante (%)", True),
       F("window", "text", "--window", "ventana"), F("resets", "text", "--resets", "se renueva"),
       F("source", "text", "--source", "fuente")]),
    C("account", "Modelos", "Etiqueta de cuenta (sin credenciales)", ["account", "set"],
      [F("provider", "choice", None, "proveedor", True, P), F("label", "text", None, "etiqueta", True)]),
]
BY_ID = {c["id"]: c for c in CATALOG}
EXCLUDED = {"ui": "es esta misma ventana", "app": "es esta misma ventana",
            "local": "servidor hasta Ctrl+C; las consultas ya levantan Strata bajo demanda"}

# D43: los mismos nombres que acepta la CLI para proyectos y sesiones (sessions.valid), p. ej. «2026-12-17 09:30»;
# empiezan por letra o número, así que nunca se toman como opción, y van en argv sin shell.
NAME_RE = re.compile(r"^[\w][\w .:-]{0,59}$", re.UNICODE)
TASK_RE = re.compile(r"^T-[A-Za-z0-9_-]{1,40}$")
ATT_RE = re.compile(r"^A-[A-Za-z0-9_-]{1,40}$")
CTRL_RE = re.compile(r"[\x00-\x08\x0b-\x1f\x7f]")


def catalog(provider_names: list[str]) -> dict:
    """El catálogo para la página, con las opciones de proveedor resueltas. 0 tokens."""
    out = []
    for c in CATALOG:
        c = dict(c, fields=[dict(f, choices=provider_names) if f.get("choices") == P else f for f in c["fields"]])
        c.pop("argv")
        out.append(c)
    return {"commands": out, "excluded": EXCLUDED}


def _text(v, field, limit=500):
    if not isinstance(v, str):
        raise ValueError(f"{field['label']}: se espera texto")
    v = v.strip()
    if len(v) > limit or CTRL_RE.search(v) or (limit <= 500 and ("\n" in v or "\t" in v)):
        raise ValueError(f"{field['label']}: texto inválido o demasiado largo")
    return v


def _value(field: dict, v, providers: set[str]):
    """Valida un valor y lo devuelve como lista de cadenas (vacía = no se pasa)."""
    t = field["t"]
    if v is None or v == "" or v == [] or v is False:
        return []
    choices = field.get("choices")
    if choices == P:
        choices = sorted(providers)
    if t == "bool":
        if v is not True:
            raise ValueError(f"{field['label']}: se espera sí o no")
        return [""]
    if t == "multi":
        items = v if isinstance(v, list) else str(v).splitlines()
        items = [_text(x, field, 2000) for x in items if str(x).strip()]
        if len(items) > 12:
            raise ValueError(f"{field['label']}: demasiados valores")
        if choices is not None and any(x not in choices for x in items):
            raise ValueError(f"{field['label']}: valor fuera de las opciones")
        if field["flag"] == "--paso" and not all(x.isdigit() for x in items):
            raise ValueError("pasos: se esperan números")
        return [field["join"].join(items)] if field.get("join") and items else items
    if t == "int":
        s = str(v).strip()
        if not s.isdigit() or int(s) > 10_000_000:
            raise ValueError(f"{field['label']}: se espera un número entero")
        return [s]
    if t == "area":
        return [_text(v, field, 20000)]
    s = _text(v, field)
    if t == "choice":
        if s not in (choices or []):
            raise ValueError(f"{field['label']}: valor fuera de las opciones")
    elif t == "name":
        if not NAME_RE.match(s):
            raise ValueError(f"{field['label']}: solo letras, números, espacio, punto, dos puntos y guiones")
    elif t == "task":
        if not TASK_RE.match(s):
            raise ValueError("tarea inválida (T-…)")
    elif t == "attempt":
        if not ATT_RE.match(s):
            raise ValueError("intento inválido (A-…)")
    elif t == "folder":
        if not Path(s).is_dir():
            raise ValueError(f"{field['label']}: la carpeta no existe")
        s = str(Path(s).resolve())
    elif t == "words":
        try:
            words = shlex.split(s, posix=os.name != "nt")
        except ValueError:
            raise ValueError(f"{field['label']}: comillas sin cerrar")
        if not words or len(words) > 24:
            raise ValueError(f"{field['label']}: entre 1 y 24 palabras")
        return [w.strip('"') for w in words]
    return [s]


def needs_confirm(cmd: dict, args: dict) -> bool:
    if not cmd["risk"]:
        return False
    cond = cmd.get("risk_if")
    if not cond:
        return True
    v = args.get(cond[0])
    return bool(v) if cond[1] is True else v in cond[1]


def build(cmd_id: str, args, providers: set[str], confirmed: bool = False, extra: list[str] | None = None) -> list[str]:
    """argv completo y validado. Lanza ValueError con un mensaje para la interfaz."""
    cmd = BY_ID.get(cmd_id)
    if not cmd:
        raise ValueError("acción desconocida")
    if not isinstance(args, dict):
        raise ValueError("se espera un objeto de argumentos")
    known = {f["n"] for f in cmd["fields"]}
    if set(args) - known:
        raise ValueError(f"campos desconocidos: {', '.join(sorted(set(args) - known))}")
    opts, pos, gap = [], [], False
    for f in cmd["fields"]:
        vals = _value(f, args.get(f["n"]), providers)
        if f["req"] and not vals:
            raise ValueError(f"falta: {f['label']}")
        if f["flag"] is None:
            if vals and gap:
                raise ValueError(f"{f['label']}: falta un dato anterior")
            gap = gap or not vals
            pos += vals
        else:
            for v in vals:
                opts.append(f["flag"] if f["t"] == "bool" else
                            f"{f['flag']}={v}" if f["flag"].startswith("--") else f"{f['flag']}{v}")
    if cmd_id == "plan" and pos and pos[0].split()[:1] == ["ejecutar"]:
        raise ValueError("un objetivo no puede empezar por «ejecutar»: usa «Ejecutar un plan aprobado»")
    if cmd_id == "ask" and args.get("model") and len(args.get("provider") or []) != 1:
        raise ValueError("el modelo concreto vale con un solo proveedor")
    if confirmed and cmd["confirm"]:
        opts.append(cmd["confirm"])
    opts += extra or []
    pos = cmd["argv"][1:] + pos             # «plan ejecutar», «note add»…: palabras posicionales, tras «--»
    return [sys.executable, "-B", "-m", "synodia", cmd["argv"][0], *opts, *(["--", *pos] if pos else [])]


def estimate_text(store, cfg, home: Path, cmd: dict, args: dict) -> str:
    """Costo previsto sin llamar a nadie (consumo.estimate): fijo medido del cliente + prompt/4."""
    from . import adapters as ad
    from . import orquesta
    from .consumo import estimate, render_estimate
    field, text_field = cmd.get("est") or (None, None)
    names = args.get(field) if field else None
    names = names if isinstance(names, list) else [names] if names else []
    if not names and cmd["id"] == "plan":
        names = orquesta.get(home, args.get("project") or "general")["cadena"][:1]
    reg = ad.registry(cfg)
    rows = [estimate(store, reg[n], len(str(args.get(text_field) or "")) + 2000) for n in names if n in reg]
    if not rows:
        return "proveedor por regla: el costo exacto depende de a quién envíe el enrutador"
    return render_estimate(rows)


def run_sync(argv: list[str], env: dict, cwd: Path, timeout: float = 60) -> dict:
    r = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       stdin=subprocess.DEVNULL, timeout=timeout, env=env,
                       creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    out = (r.stdout + ("\n" if r.stdout and r.stderr else "") + r.stderr).strip()
    return {"rc": r.returncode, "ok": r.returncode == 0, "out": out[-30000:]}


def list_dirs(path: str | None) -> dict:
    """Selector de carpeta (D41): subcarpetas de una ruta local, solo lectura y 0 tokens. Sin ruta: el perfil del
    usuario y las unidades. Los nombres que empiezan por «.» se omiten (configuración, no proyectos)."""
    base = Path(path).expanduser() if path else Path.home()
    if not base.is_dir():
        raise ValueError("la carpeta no existe")
    base = base.resolve()
    try:
        dirs = sorted((e.name for e in os.scandir(base) if not e.name.startswith(".") and e.is_dir(follow_symlinks=False)),
                      key=str.lower)
    except OSError as e:
        raise ValueError(f"no se puede leer: {e.strerror or e}")
    roots = [f"{d}:\\" for d in string.ascii_uppercase if os.path.isdir(f"{d}:\\")] if os.name == "nt" else ["/"]
    return {"path": str(base), "parent": str(base.parent) if base.parent != base else None,
            "dirs": dirs[:500], "more": len(dirs) > 500, "home": str(Path.home()), "roots": roots}
