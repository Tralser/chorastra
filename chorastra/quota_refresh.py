"""Automatic quota reading while the UI is open. 0 tokens.

Claude (`/usage`), Codex (`account/rateLimits/read`) and agy (`agy usage`) report their quota without spending
tokens, so the app and the console read them automatically: Claude every minute, the others every few minutes. Only
while someone is watching: the thread reads only after a recent heartbeat, so with the window closed or a forgotten
tab there are no reads. The age of each reading is shown by the UI from `observed_at`.
"""
from __future__ import annotations

import subprocess
import threading
import time

from . import access, messages

INTERVALO_S = 300      # every 5 min
CLAUDE_S = 60           # Claude answers in about 1.5 s and moves fastest
LATIDO_S = 90          # the page requests /api/state every 1–4 s; 90 s without requesting it = nobody is watching


def lectores(registry: dict) -> dict:
    """Real readers for installed clients. Each observes into the database and raises if it could not."""
    from .router import refresh_agy, refresh_claude, refresh_codex
    out = {}
    if "claude" in registry and registry["claude"].available():
        out["claude"] = refresh_claude
    if "codex" in registry and registry["codex"].available():
        out["codex"] = refresh_codex
    if "agy" in registry and registry["agy"].available():
        out["agy"] = refresh_agy
    return out


class LectorCuotas(threading.Thread):
    """Daemon thread: while there was a heartbeat in the last `latido` s, reads each quota when its time comes.

    `intervalos` overrides the interval of single providers."""

    def __init__(self, store_factory, lectores_: dict, intervalo=INTERVALO_S, latido=LATIDO_S, reloj=time.time,
                 intervalos: dict | None = None, check_access: bool = True):
        super().__init__(name="chorastra-cuotas", daemon=True)
        self.store_factory, self.lectores = store_factory, dict(lectores_)
        self.intervalo, self.latido, self.reloj = intervalo, latido, reloj
        self.intervalos = {"claude": min(CLAUDE_S, intervalo), **(intervalos or {})}
        self.check_access = check_access
        self.visto = 0.0                 # last heartbeat (authenticated state request)
        self.ultima: dict[str, dict] = {}   # provider -> {"ts", "ok", "error"}
        self.parar = threading.Event()

    def latir(self):
        self.visto = self.reloj()

    def abierta(self) -> bool:
        return self.reloj() - self.visto <= self.latido

    def reintentar_fallos(self):
        """Read failed providers again on the next pass: their message is stored in the language of that moment."""
        self.ultima = {nombre: x for nombre, x in self.ultima.items() if x["ok"]}

    def ciclo(self) -> list[str]:
        """One pass over the readings that are due; returns their providers. Without a heartbeat it reads nothing."""
        if not self.abierta():
            return []
        if self.check_access:
            access.check(self.lectores)
        leidos = []
        for nombre, leer in self.lectores.items():
            if self.check_access and access.known_state(nombre) == access.SIGNED_OUT:      # nothing to read; tried again once it signs in
                self.ultima[nombre] = {"ts": 0, "ok": False, "error": messages.text("access_signed_out")}
                continue
            previa = self.ultima.get(nombre)
            if previa and self.reloj() - previa["ts"] < self.intervalos.get(nombre, self.intervalo):
                continue
            try:
                leer(self.store_factory())
                self.ultima[nombre] = {"ts": self.reloj(), "ok": True, "error": None}
            except (OSError, subprocess.SubprocessError, ValueError, RuntimeError) as e:
                # ObservationError inherits from RuntimeError: a read failure does not crash the thread
                self.ultima[nombre] = {"ts": self.reloj(), "ok": False, "error": str(e)[:200] or e.__class__.__name__}
            leidos.append(nombre)
        return leidos

    def run(self):
        # A first check soon after opening; later ones only look at what is due, so they cost nothing.
        while not self.parar.wait(min(self.intervalo, 10 if self.ultima else 2)):
            self.ciclo()

    def estado(self) -> dict:
        return {"intervalo_s": self.intervalo, "abierta": self.abierta(),
                "pendiente": len(self.ultima) < len(self.lectores), "lecturas": self.ultima}
