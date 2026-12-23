"""Task tests using the argv approved in the project settings."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from . import adapters, agent, permissions
from .policy import PolicyError, is_protected
from .runner import CREATE_SUSPENDED, Job, kill_tree, resume_process

DEFAULT = ["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]
TIMEOUT = 600


def validate(argv, timeout):
    if argv is not None and (not isinstance(argv, list) or not 1 <= len(argv) <= 64
                             or any(not isinstance(x, str) or "\x00" in x or len(x) > 2000 for x in argv)
                             or not argv[0].strip()):
        raise ValueError("Las pruebas requieren una lista argv con un ejecutable y sus argumentos.")
    if type(timeout) is not int or not 1 <= timeout <= 3600:
        raise ValueError("El límite de pruebas debe estar entre 1 y 3600 segundos.")


def python_for_projects() -> str:
    """Return the Python that runs project tests: this one, unless it is the private copy of the Windows installer."""
    exe = Path(sys.executable)
    if exe.with_name("chorastra-runtime.txt").is_file():
        for folder in os.environ.get("PATH", "").split(os.pathsep):
            found = Path(folder) / "python.exe"
            # Windows ships an empty python.exe that only opens the Store.
            if folder and found.is_file() and found.stat().st_size and found.parent != exe.parent:
                return str(found)
    return str(exe.with_name("python.exe") if exe.name.lower() == "pythonw.exe" else exe)


def run(argv: list[str], cwd: Path, timeout: int) -> dict:
    start = time.monotonic()
    rc, note = None, ""
    windows = os.name == "nt"
    flags = subprocess.CREATE_NO_WINDOW | CREATE_SUSPENDED if windows else 0
    with tempfile.TemporaryFile() as output:
        try:
            cmd = argv[0]
            if cmd.lower() == "python":
                cmd = python_for_projects()
            else:
                cmd = adapters.native_exe(cmd)
            with subprocess.Popen([cmd, *argv[1:]], cwd=cwd, env=adapters.clean_env(),
                                  stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
                                  creationflags=flags, start_new_session=not windows) as proc:
                job = Job()
                try:
                    job.assign(proc)
                    if windows and not resume_process(proc):
                        raise OSError("No se pudo iniciar el proceso de pruebas.")
                    rc = proc.wait(timeout)
                except subprocess.TimeoutExpired:
                    note = f"Tiempo límite agotado ({timeout} s)."
                finally:
                    if proc.poll() is None:
                        kill_tree(proc, job)
                    job.close()
        except (OSError, ValueError) as exc:
            note = str(exc)
        size = output.seek(0, 2)
        output.seek(max(0, size - 65536))
        lines = output.read().decode("utf-8", "replace").splitlines()
    if note:
        lines.append(note)
    return {"argv": argv, "rc": rc, "duracion": round(time.monotonic() - start, 3),
            "salida": "\n".join(lines[-60:])}


_FAILURE_MARKERS = (
    "FAIL:", "ERROR:", "FAILED", "Traceback (most recent call last):",
    "AssertionError", "SyntaxError", "TypeError", "NameError", "ImportError",
    "ModuleNotFoundError", "RuntimeError", "ValueError", "KeyError", "AttributeError",
    "Exception:", "error[", "error TS", "--- FAIL:", "::test_", "  File \"",
)


def extract_failures(output: str, max_chars: int = 3500) -> str:
    """Deterministically extract concise failing lines and tracebacks (0 tokens)."""
    lines = (output or "").splitlines()
    if not lines:
        return ""
    picked: list[str] = []
    seen: set[int] = set()
    in_trace = False
    for idx, line in enumerate(lines):
        stripped = line.strip()
        if "Traceback (most recent call last):" in line:
            in_trace = True
        is_hit = in_trace or any(marker in line for marker in _FAILURE_MARKERS)
        if is_hit:
            for j in range(max(0, idx - 1), min(len(lines), idx + 2)):
                if j not in seen:
                    seen.add(j)
                    picked.append(lines[j])
            if in_trace and stripped and not line.startswith((" ", "\t", "Traceback")):
                if any(tok in line for tok in ("Error", "Exception")):
                    in_trace = False
    if not picked:
        picked = lines[-40:]
    text = "\n".join(picked).strip()
    if len(text) > max_chars:
        text = text[: max_chars - 16].rstrip() + "\n... [truncated]"
    return text


def project_failures(home: Path, project: str, folder: Path, *, max_chars: int = 3500) -> dict:
    """Run the project's approved test command at 0 tokens and return concise failures."""
    from .bundle import sanitize_text
    cwd = Path(folder).expanduser().resolve()
    if not cwd.is_dir() or is_protected(cwd):
        raise PolicyError("The check folder is not available.")
    settings = permissions.get(home, project)
    argv, timeout = settings.get("pruebas"), settings.get("pruebas_timeout_s", TIMEOUT)
    validate(argv, timeout)
    if argv is None:
        return {"configured": False, "ok": None, "summary": "", "command": "", "rc": None, "duration_s": 0.0}
    result = run(argv, cwd, timeout)
    command = " ".join(argv)
    if result["rc"] == 0:
        return {
            "configured": True,
            "ok": True,
            "summary": "",
            "command": command,
            "rc": 0,
            "duration_s": result["duracion"],
        }
    raw_summary = extract_failures(result["salida"], max_chars=max_chars)
    clean_summary, _, _ = sanitize_text(raw_summary, Path(home))
    return {
        "configured": True,
        "ok": False,
        "summary": clean_summary,
        "command": command,
        "rc": result["rc"],
        "duration_s": result["duracion"],
    }


def status(meta: dict, scope: str) -> dict | None:
    return (meta.get("pruebas") or {}).get(scope)


def task_tests(store, home: Path, tid: str, scope: str) -> dict:
    if scope not in ("copia", "real"):
        raise ValueError("Elige la copia o la carpeta real.")
    info = agent.info_of(store, tid)
    task, _ = store.task(tid)
    meta = json.loads(task["meta"])
    if task["status"] in ("queued", "starting", "running"):
        raise PolicyError("Espera a que termine el agente.")
    if scope == "copia" and meta.get("discarded"):
        raise PolicyError("La copia fue descartada.")
    if scope == "real" and not (meta.get("applied") or {}).get("applied"):
        raise PolicyError("Aplica los cambios antes de probar en la carpeta real.")
    cwd = (Path(info["cwd"]) if scope == "copia" else Path(info["folder"]) / info.get("rel", "")).resolve()
    if not cwd.is_dir() or is_protected(cwd):
        raise PolicyError("La carpeta de pruebas no está disponible.")
    project = meta.get("project") or meta.get("proyecto") or "general"
    settings = permissions.get(home, project)
    argv, timeout = settings.get("pruebas"), settings.get("pruebas_timeout_s", TIMEOUT)
    validate(argv, timeout)
    if argv is None:
        python = any(cwd.glob("*.py")) or any(f.parent.name != "tests" for f in cwd.glob("*/*.py"))
        return {"project": project, "sugerencia": DEFAULT if (cwd / "tests").is_dir() and python else None}
    result = run(argv, cwd, timeout)
    with store.tx() as c:
        row = c.execute("SELECT meta FROM tasks WHERE id=?", (tid,)).fetchone()
        current = json.loads(row["meta"])
        current.setdefault("pruebas", {})[scope] = result
        c.execute("UPDATE tasks SET meta=?, updated_at=? WHERE id=?",
                  (json.dumps(current, ensure_ascii=False), time.time(), tid))
        store.event(c, "agent.pruebas", tid, alcance=scope, rc=result["rc"])
    return {"project": project, "resultado": result}
