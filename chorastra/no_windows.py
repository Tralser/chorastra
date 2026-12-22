"""No empty console windows on Windows.

When Chorastra runs without a console (the app with pythonw, or a child launched with CREATE_NO_WINDOW), each console
program it launches (git, agy, claude, rg, powershell…) used to open its own black, empty window that closed on
exit: when opening the app and with "Read now". Without a console of its own there is nothing to inherit, so adding
CREATE_NO_WINDOW to those children (those that capture their output, which is all of Chorastra's) does not change their output,
it only avoids the window. With a console (chorastra in a terminal)
nothing is touched.
"""
from __future__ import annotations

import os
import subprocess

NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)
_OWN_CONSOLE = 0x00000010 | 0x00000008      # CREATE_NEW_CONSOLE | DETACHED_PROCESS: the caller already decided


def sin_consola() -> bool:
    if os.name != "nt":
        return False
    try:
        import ctypes
        return not ctypes.windll.kernel32.GetConsoleWindow()
    except (OSError, AttributeError):
        return False


def flags(creationflags: int) -> int:
    """Flags with CREATE_NO_WINDOW added, unless they request their own console or a detached process."""
    return creationflags if creationflags & _OWN_CONSOLE else creationflags | NO_WINDOW


def instalar(forzar: bool = False) -> bool:
    """Patches subprocess.Popen once if this process has no console. Returns whether it was installed."""
    if getattr(subprocess.Popen, "_chorastra_quiet", False):
        return True
    if os.name != "nt" or not (forzar or sin_consola()):
        return False
    original = subprocess.Popen.__init__

    def __init__(self, *args, **kwargs):
        # Only if it redirects any stream (capture_output, PIPE, file): without redirections, the child inherits the
        # parent's handles and is left to start as usual (the runner's grandchildren remain subject to its Job).
        if any(kwargs.get(k) is not None for k in ("stdin", "stdout", "stderr")):
            kwargs["creationflags"] = flags(kwargs.get("creationflags", 0) or 0)
        original(self, *args, **kwargs)

    subprocess.Popen.__init__ = __init__
    subprocess.Popen._chorastra_quiet = True
    return True
