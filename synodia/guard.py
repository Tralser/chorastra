"""Guards against self-calls, nesting, and runaway spend. Deterministic: no models, no network.

Four independent layers (if one fails, the others still hold):
1. Environment hygiene: child processes do not inherit session variables from Claude Code or other clients.
2. Nesting: every attempt carries SYNODIA_DEPTH; ancestor processes are also inspected and rejected if
   any is a running synodia attempt. An agent launched by synodia cannot launch synodia, even after clearing its environment.
3. Self-call: if synodia runs inside a client (via environment variables or an ancestor process), it will not call that
   same provider without --allow-self: it would charge the same subscription twice for startup.
4. Spend brake: maximum commercial attempts per window and daily input token budget per provider.
"""
from __future__ import annotations

import ctypes
import os
import re
import sys
import time

from .policy import PolicyError

# Session variables and credentials that must never reach an attempt. Broad denylist instead of
# allowlist: CLIs need profile variables we do not control, while sensitive names are caught by pattern.
SESSION_PREFIXES = ("CLAUDE", "ANTHROPIC_", "SYNODIA_", "ORQ_", "CODEX_", "ANTIGRAVITY_", "AGY_", "OPENAI_", "GEMINI_",
                    "GOOGLE_", "VERTEX_", "AZURE_", "AWS_", "MCP_", "GH_", "GITHUB_", "CURSOR_", "VSCODE_")
SENSITIVE = re.compile(r"TOKEN|SECRET|PASSW|API_?KEY|CREDENTIAL|PRIVATE_KEY|SESSION_ID|COOKIE", re.I)
KEEP = {"CODEX_HOME", "SYNODIA_HOME"}  # user-chosen locations, not secrets
# Non-secret switches set per call by the Claude adapter (consumo.CLAUDE_LEAN_ENV).
from .consumo import CLAUDE_LEAN_ENV  # noqa: E402
KEEP |= set(CLAUDE_LEAN_ENV)
HARD_MAX_BURST = 40                # hard cap in code: config.json cannot raise the limit above this
# How to detect that synodia is running INSIDE a client: client env vars and ancestor executable names.
CLIENT_MARKERS = {
    # Claude: env vars only. The desktop app is also named claude.exe and is an ancestor of the
    # user's pane terminal; matching by process name would block the user rather than an agent session.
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
    raw = os.environ.get("SYNODIA_DEPTH") or os.environ.get("ORQ_DEPTH", "")  # ORQ_: legacy prefix
    try:
        return max(0, int(raw)) if raw else 0
    except ValueError:
        return 1                    # tampered value: treat as nested


def job_name(root_pid: int) -> str:
    return f"Local\\synodia-intento-pid-{root_pid}"


class _PidList(ctypes.Structure):
    _fields_ = [("assigned", ctypes.c_uint32), ("listed", ctypes.c_uint32), ("ids", ctypes.c_size_t * 4096)]


def attempt_job_root() -> int | None:
    """Root PID of the synodia attempt whose Job Object contains this process, or None.

    Independent of environment variables and the database: survives a cleared environment, a different
    SYNODIA_HOME, and exited intermediate parents. Lists the processes of Jobs containing this process,
    opens the named Job for each PID, and confirms membership with IsProcessInJob."""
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
    """pid -> (ppid, executable name). Windows: Toolhelp; POSIX: /proc if available."""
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
                    with open(f"/proc/{d}/stat", encoding="utf-8", errors="replace") as fh:
                        stat = fh.read()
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
    """Reject if this synodia runs inside a synodia attempt: by env var, Job Object, or ancestor process."""
    raw = os.environ.get("SYNODIA_DEPTH") or os.environ.get("ORQ_DEPTH", "")  # ORQ_: legacy prefix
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
    """Providers whose client this process is currently running inside."""
    environ = os.environ if environ is None else environ
    chain = ancestors() if chain is None else chain
    names = {n for _, n in chain}
    return {prov for prov, m in CLIENT_MARKERS.items()
            if any(v in environ for v in m["env"]) or names & set(m["exe"])}


def check_self_call(adapter, allow_self: bool, inside: set[str], interactive: bool | None = None, ask=input):
    """--allow-self only works in an interactive terminal with typed confirmation: an agent or script
    (without a TTY) cannot use it to call itself."""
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
    """Spend brake: commercial attempt burst limit (including those this command is about to launch) and daily
    input budget, counting in-flight attempts (estimated from prompt size) and the upcoming request."""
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
