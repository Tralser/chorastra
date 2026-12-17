"""Guardas contra autollamadas, anidamiento y gasto desbocado. Deterministas: sin modelos, sin red.

Cuatro capas independientes (si una falla, las otras siguen):
1. Higiene de entorno: los hijos no heredan variables de sesión de Claude Code ni de otros clientes.
2. Anidamiento: todo intento lleva SYNODIA_DEPTH; además se recorren los procesos antecesores y se rechaza si
   alguno es un intento de synodia en curso. Un agente lanzado por synodia no puede lanzar synodia, aunque limpie su entorno.
3. Autollamada: si synodia se ejecuta dentro de un cliente (por variables o por proceso antecesor), no envía a ese
   mismo proveedor sin --allow-self: sería la misma suscripción pagando dos veces el arranque.
4. Freno de gasto: máximo de intentos comerciales por ventana y presupuesto diario de entrada por proveedor.
"""
from __future__ import annotations

import ctypes
import os
import re
import sys
import time

from .policy import PolicyError

# Variables de sesión y credenciales que nunca deben llegar a un intento (REV-04 #6). Lista negra amplia en
# vez de lista blanca: los CLIs necesitan variables de perfil que no controlamos; lo sensible va por patrón.
SESSION_PREFIXES = ("CLAUDE", "ANTHROPIC_", "SYNODIA_", "ORQ_", "CODEX_", "ANTIGRAVITY_", "AGY_", "OPENAI_", "GEMINI_",
                    "GOOGLE_", "VERTEX_", "AZURE_", "AWS_", "MCP_", "GH_", "GITHUB_", "CURSOR_", "VSCODE_")
SENSITIVE = re.compile(r"TOKEN|SECRET|PASSW|API_?KEY|CREDENTIAL|PRIVATE_KEY|SESSION_ID|COOKIE", re.I)
KEEP = {"CODEX_HOME", "SYNODIA_HOME"}  # ubicaciones elegidas por el usuario, no secretos
# D25: interruptores sin secreto que el adaptador de Claude fija por llamada (consumo.CLAUDE_LEAN_ENV).
from .consumo import CLAUDE_LEAN_ENV  # noqa: E402
KEEP |= set(CLAUDE_LEAN_ENV)
HARD_MAX_BURST = 40                # techo en código: config.json no puede subir el freno por encima
# Cómo se reconoce que synodia corre DENTRO de un cliente: variables propias y nombre del ejecutable antecesor.
CLIENT_MARKERS = {
    # Claude: solo por variables. La app de escritorio también se llama claude.exe y es antecesora de la
    # terminal del panel del usuario; por nombre de proceso se bloquearía al usuario, no a una sesión de agente.
    "claude": {"env": ("CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_ENTRYPOINT"), "exe": ()},
    "codex": {"env": ("CODEX_SANDBOX", "CODEX_THREAD_ID", "CODEX_SANDBOX_NETWORK_DISABLED"),
              "exe": ("codex.exe", "codex")},
    "agy": {"env": ("ANTIGRAVITY_AGENT", "AGY_SESSION_ID"),
            "exe": ("agy.exe", "agy", "antigravity.exe")},
}


def child_env(env: dict, task_id: str, attempt_id: str) -> dict:
    out = {k: v for k, v in env.items()
           if k.upper() in KEEP or not (k.upper().startswith(SESSION_PREFIXES) or SENSITIVE.search(k))}
    out.update({"SYNODIA_DEPTH": str(_depth() + 1), "SYNODIA_TASK": task_id, "SYNODIA_ATTEMPT": attempt_id})
    return out


def _depth() -> int:
    raw = os.environ.get("SYNODIA_DEPTH") or os.environ.get("ORQ_DEPTH", "")  # ORQ_: nombre anterior
    try:
        return max(0, int(raw)) if raw else 0
    except ValueError:
        return 1                    # valor manipulado: se trata como anidado


def job_name(root_pid: int) -> str:
    return f"Local\\synodia-intento-pid-{root_pid}"


class _PidList(ctypes.Structure):
    _fields_ = [("assigned", ctypes.c_uint32), ("listed", ctypes.c_uint32), ("ids", ctypes.c_size_t * 4096)]


def attempt_job_root() -> int | None:
    """PID raíz del intento de synodia cuyo Job Object contiene a este proceso, o None.

    No depende de variables ni de la base de datos: sobrevive a un entorno limpiado, a otro SYNODIA_HOME y a padres
    intermedios muertos (REV-04 #2). Se listan los procesos de los Jobs que contienen a este proceso y, para
    cada uno, se abre el Job con nombre de ese PID y se confirma la pertenencia con IsProcessInJob."""
    if os.name != "nt":
        return None
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.QueryInformationJobObject.argtypes = (ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32,
                                            ctypes.c_void_p)
    k.OpenJobObjectW.restype = ctypes.c_void_p
    k.OpenJobObjectW.argtypes = (ctypes.c_uint32, ctypes.c_int, ctypes.c_wchar_p)
    k.IsProcessInJob.argtypes = (ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_int))
    k.GetCurrentProcess.restype = ctypes.c_void_p
    k.CloseHandle.argtypes = (ctypes.c_void_p,)
    inside = ctypes.c_int(0)
    if not k.IsProcessInJob(k.GetCurrentProcess(), None, ctypes.byref(inside)) or not inside.value:
        return None
    buf = _PidList()
    if not k.QueryInformationJobObject(None, 3, ctypes.byref(buf), ctypes.sizeof(buf), None):
        raise PolicyError("No se pudo leer el Job Object de este proceso (fallo cerrado).")
    for pid in buf.ids[:buf.listed]:
        h = k.OpenJobObjectW(0x0004, 0, job_name(pid))                # JOB_OBJECT_QUERY
        if not h:
            continue
        res = ctypes.c_int(0)
        try:
            if k.IsProcessInJob(k.GetCurrentProcess(), h, ctypes.byref(res)) and res.value:
                return pid
        finally:
            k.CloseHandle(h)
    return None


class _Entry(ctypes.Structure):
    _fields_ = [("dwSize", ctypes.c_uint32), ("cntUsage", ctypes.c_uint32), ("th32ProcessID", ctypes.c_uint32),
                ("th32DefaultHeapID", ctypes.c_size_t), ("th32ModuleID", ctypes.c_uint32),
                ("cntThreads", ctypes.c_uint32), ("th32ParentProcessID", ctypes.c_uint32),
                ("pcPriClassBase", ctypes.c_long), ("dwFlags", ctypes.c_uint32), ("szExeFile", ctypes.c_wchar * 260)]


def process_table() -> dict[int, tuple[int, str]]:
    """pid -> (ppid, nombre del ejecutable). Windows: Toolhelp; POSIX: /proc si existe."""
    table = {}
    if os.name == "nt":
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.CreateToolhelp32Snapshot.restype = ctypes.c_void_p
        k.Process32FirstW.argtypes = k.Process32NextW.argtypes = (ctypes.c_void_p, ctypes.POINTER(_Entry))
        k.CloseHandle.argtypes = (ctypes.c_void_p,)
        snap = k.CreateToolhelp32Snapshot(0x2, 0)
        if not snap or snap == ctypes.c_void_p(-1).value:
            raise PolicyError("No se pudo enumerar procesos para comprobar anidamiento (fallo cerrado).")
        e = _Entry()
        e.dwSize = ctypes.sizeof(_Entry)
        ok = k.Process32FirstW(snap, ctypes.byref(e))
        while ok:
            table[e.th32ProcessID] = (e.th32ParentProcessID, e.szExeFile.lower())
            ok = k.Process32NextW(snap, ctypes.byref(e))
        k.CloseHandle(snap)
    elif os.path.isdir("/proc"):
        for d in os.listdir("/proc"):
            if d.isdigit():
                try:
                    stat = open(f"/proc/{d}/stat").read()
                    name = stat[stat.index("(") + 1:stat.rindex(")")]
                    table[int(d)] = (int(stat[stat.rindex(")") + 2:].split()[1]), name.lower())
                except (OSError, ValueError):
                    pass
    return table


def ancestors(pid: int | None = None, table: dict | None = None) -> list[tuple[int, str]]:
    table = process_table() if table is None else table
    pid = os.getpid() if pid is None else pid
    out, seen = [], set()
    while pid in table and pid not in seen:
        if len(out) >= 256:
            raise PolicyError("Cadena de procesos anómala (>256 antecesores): anidamiento bloqueado.")
        seen.add(pid)
        ppid, _ = table[pid]
        if ppid in table and ppid not in seen:
            out.append((ppid, table[ppid][1]))
        pid = ppid
    return out


def check_nesting(store, chain=None, job_probe=attempt_job_root):
    """Rechaza si este synodia corre dentro de un intento de synodia: por variable, por Job Object o por antecesor."""
    raw = os.environ.get("SYNODIA_DEPTH") or os.environ.get("ORQ_DEPTH", "")  # ORQ_: nombre anterior
    if raw not in ("", "0"):
        raise PolicyError(f"synodia invocado desde el intento {os.environ.get('SYNODIA_ATTEMPT', '?')}: el anidamiento está "
                          f"bloqueado (un agente no puede lanzar más agentes).")
    root = job_probe()
    if root:
        raise PolicyError(f"synodia se está ejecutando dentro del Job Object de un intento (PID raíz {root}): "
                          f"anidamiento bloqueado.")
    running = store.query("SELECT id, pid FROM attempts WHERE status IN ('running','starting') AND pid IS NOT NULL")
    chain = ancestors() if chain is None else chain
    pids = {p for p, _ in chain}
    hit = [r["id"] for r in running if r["pid"] in pids]
    if hit:
        raise PolicyError(f"synodia se está ejecutando dentro del intento {hit[0]}: anidamiento bloqueado.")


def running_inside(environ=None, chain=None) -> set[str]:
    """Proveedores dentro de cuyo cliente se está ejecutando este proceso."""
    environ = os.environ if environ is None else environ
    chain = ancestors() if chain is None else chain
    names = {n for _, n in chain}
    return {prov for prov, m in CLIENT_MARKERS.items()
            if any(v in environ for v in m["env"]) or names & set(m["exe"])}


def check_self_call(adapter, allow_self: bool, inside: set[str], interactive: bool | None = None, ask=input):
    """--allow-self solo vale en una terminal interactiva y con confirmación escrita: un agente o un script
    (sin TTY) no puede usarlo para llamarse a sí mismo (REV-04 #3)."""
    if not (adapter.commercial and getattr(adapter, "account_key", adapter.name) in inside):
        return
    if allow_self:
        interactive = sys.stdin.isatty() if interactive is None else interactive
        if interactive and ask(f"Vas a enviar a {adapter.name} desde una sesión de {adapter.name} (misma "
                               f"suscripción). Escribe SI para confirmar: ").strip().upper() == "SI":
            return
        raise PolicyError("--allow-self exige una terminal interactiva y confirmación escrita.")
    raise PolicyError(f"Estás dentro de una sesión de {adapter.name}: enviarle desde aquí gasta la misma "
                      f"suscripción otra vez y paga de nuevo el arranque. Hazlo en la propia sesión o elige "
                      f"otro proveedor.")


def check_spend(store, cfg, adapter, now=None, planned=1, est_tokens=0, commercial=("codex", "agy", "claude")):
    """Freno de gasto: ráfaga de intentos comerciales (incluidos los que este comando va a lanzar) y presupuesto
    diario que cuenta también lo que está en curso (estimado por tamaño de prompt) y lo que se va a enviar."""
    if not adapter.commercial:
        return
    now = now or time.time()
    window = cfg.get("burst_window_s", 600)
    limit = min(cfg.get("burst_max_commercial", 15), HARD_MAX_BURST)
    marks = ",".join("?" * len(commercial))
    n = store.query(f"SELECT count(*) n FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND "
                    f"a.provider IN ({marks}) AND COALESCE(a.started_at, t.created_at)>?",
                    (*commercial, now - window))[0]["n"]
    if n + planned > limit:
        raise PolicyError(f"Freno de ráfaga: {n} intentos comerciales en {window // 60} min + {planned} nuevos "
                          f"superan el límite {limit}. Si no es un bucle, espera unos minutos.")
    budget = (cfg.get("daily_input_budget") or {}).get(adapter.name)
    if budget:
        used = store.query("SELECT COALESCE(sum(COALESCE(json_extract(usage,'$.input_total'), prompt_chars/4)),0) s "
                           "FROM attempts WHERE provider=? AND simulated=0 AND COALESCE(started_at, ?)>?",
                           (adapter.name, now, now - 86400))[0]["s"]
        if used + est_tokens > budget:
            raise PolicyError(f"Presupuesto diario de {adapter.name}: {used:,} usados + ~{est_tokens:,} de este envío "
                              f"superan {budget:,} tokens de entrada en 24 h (config.daily_input_budget).")
