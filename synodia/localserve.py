"""Arranque bajo demanda de los modelos locales de Strata (Qwen4 IQ3/IQ4). Cero tokens.

Ollama carga sus modelos solo al recibir la petición; Strata necesita un servidor. Si el puerto del perfil
no responde, Synodia usa el lanzador configurado localmente,
que conserva sus protecciones: comprueba que no haya un juego activo, se niega a reemplazar un servidor ajeno,
limita el contexto a 32K y escucha solo en loopback. El proceso entra en un Job Object con
KILL_ON_JOB_CLOSE: al terminar la orden (o si Synodia muere) el motor se cierra y libera la GPU.
Un servidor que ya estaba levantado por otra persona se usa tal cual y nunca se detiene.
"""
from __future__ import annotations

import ctypes
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

from .policy import PolicyError, is_protected

LEGACY_PROFILES = {"qwen-iq4": "strata-iq4"}


def configured_launcher(cfg: dict, provider: str) -> tuple[Path, str] | None:
    launchers = cfg.get("local_launchers", {})
    if not isinstance(launchers, dict):
        raise PolicyError("local_launchers must map provider names to launcher settings.")
    entry = launchers.get(provider)
    if entry is None and provider in LEGACY_PROFILES and cfg.get("strata_launcher"):
        entry = {"script": cfg["strata_launcher"], "profile": LEGACY_PROFILES[provider]}
    if entry is None:
        return None
    if not isinstance(entry, dict):
        raise PolicyError(f"Invalid local launcher configuration for {provider}.")
    script, profile = entry.get("script"), entry.get("profile")
    if not isinstance(script, str) or not isinstance(profile, str) or not script or not profile:
        raise PolicyError(f"Local launcher {provider} requires a script path and profile.")
    path = Path(script).expanduser().resolve()
    if is_protected(path):
        raise PolicyError(f"Local launcher {provider} uses a protected path.")
    return path, profile


class _Limits(ctypes.Structure):
    _fields_ = [("PerProcessUserTimeLimit", ctypes.c_int64), ("PerJobUserTimeLimit", ctypes.c_int64),
                ("LimitFlags", ctypes.c_uint32), ("MinimumWorkingSetSize", ctypes.c_size_t),
                ("MaximumWorkingSetSize", ctypes.c_size_t), ("ActiveProcessLimit", ctypes.c_uint32),
                ("Affinity", ctypes.c_size_t), ("PriorityClass", ctypes.c_uint32),
                ("SchedulingClass", ctypes.c_uint32)]


class _IoCounters(ctypes.Structure):
    _fields_ = [(n, ctypes.c_uint64) for n in ("r", "w", "o", "rb", "wb", "ob")]


class _ExtLimits(ctypes.Structure):
    _fields_ = [("Basic", _Limits), ("Io", _IoCounters), ("ProcessMemoryLimit", ctypes.c_size_t),
                ("JobMemoryLimit", ctypes.c_size_t), ("PeakProcessMemoryUsed", ctypes.c_size_t),
                ("PeakJobMemoryUsed", ctypes.c_size_t)]


class Served:
    """Servidor local que esta orden levantó. `close()` lo detiene; si nadie lo llama, lo hace Windows."""

    def __init__(self, proc, job_handle, kernel, address):
        self.proc, self.h, self.k, self.address = proc, job_handle, kernel, address

    def close(self):
        if self.h:
            self.k.TerminateJobObject(ctypes.c_void_p(self.h), 0)
            self.k.CloseHandle(ctypes.c_void_p(self.h))
            self.h = None
        try:
            self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            pass


def ensure_up(adapter, cfg, timeout_s=200, up=None) -> Served | None:
    """None si no hace falta (no es Strata o ya responde). Lanza PolicyError con el motivo si no puede."""
    from .router import local_up
    up = up or local_up
    configured = configured_launcher(cfg, adapter.name)
    if not configured or up(adapter):
        return None
    if os.name != "nt":
        raise PolicyError("El arranque de Strata bajo demanda solo está implementado en Windows.")
    launcher, profile = configured
    if not launcher.is_file():
        raise PolicyError(f"{adapter.name} is offline and has no available local launcher.")
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.CreateJobObjectW.restype = ctypes.c_void_p
    k.SetInformationJobObject.argtypes = (ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32)
    k.AssignProcessToJobObject.argtypes = (ctypes.c_void_p, ctypes.c_void_p)
    k.TerminateJobObject.argtypes = (ctypes.c_void_p, ctypes.c_uint)
    k.CloseHandle.argtypes = (ctypes.c_void_p,)
    h = k.CreateJobObjectW(None, None)
    info = _ExtLimits()
    info.Basic.LimitFlags = 0x2000                                     # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    k.SetInformationJobObject(h, 9, ctypes.byref(info), ctypes.sizeof(info))
    flags = subprocess.CREATE_NEW_PROCESS_GROUP | 0x00000004            # CREATE_SUSPENDED
    proc = subprocess.Popen([sys.executable, "-B", str(launcher), profile, "--real", "--serve"],
                            cwd=str(launcher.parent.parent), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
                            creationflags=flags)
    k.AssignProcessToJobObject(h, ctypes.c_void_p(int(proc._handle)))
    ntdll = ctypes.WinDLL("ntdll")
    ntdll.NtResumeProcess.argtypes = (ctypes.c_void_p,)
    ntdll.NtResumeProcess(ctypes.c_void_p(int(proc._handle)))
    served = Served(proc, h, k, None)
    lines: list[str] = []
    reader = threading.Thread(target=lambda: lines.extend(proc.stdout), daemon=True)
    reader.start()
    t0 = time.monotonic()
    print(f"levantando {adapter.name} con Strata (puede tardar ~1-2 min la primera carga)…", file=sys.stderr)
    while time.monotonic() - t0 < timeout_s:
        if any(l.startswith("http://127.0.0.1") for l in lines) and up(adapter):
            served.address = next(l.strip() for l in lines if l.startswith("http://127.0.0.1"))
            print(f"{adapter.name} listo en {round(time.monotonic() - t0)} s", file=sys.stderr)
            return served
        if proc.poll() is not None:
            reason = (proc.stderr.read() or "".join(lines)).strip()[-400:]
            served.close()
            raise PolicyError(f"Strata no arrancó: {reason or 'sin motivo informado'}")
        time.sleep(1)
    served.close()
    raise PolicyError(f"Strata no quedó listo en {timeout_s} s.")
