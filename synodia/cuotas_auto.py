"""Automatic quota reading while the UI is open (V3, note 91). 0 tokens.

Codex (`account/rateLimits/read`) and agy (`agy usage`) report their quota without spending tokens, so the UI
reads them automatically every few minutes. Only while the app is open: the thread reads only if the page requested
state recently (heartbeat); with the window closed or a forgotten tab there are no reads. Claude has no tokenless
reading: its quota is updated when called (rate_limit_event, D21). The age of each reading is shown by the UI
from `observed_at`.
"""
from __future__ import annotations

import subprocess
import threading
import time

INTERVALO_S = 300      # every 5 min
LATIDO_S = 90          # the page requests /api/state every 1–4 s; 90 s without requesting it = nobody is watching


def lectores(registry: dict) -> dict:
    """Real readers for installed clients. Each observes into the database and raises if it could not."""
    from .router import refresh_agy, refresh_codex
    out = {}
    if "codex" in registry and registry["codex"].available():
        out["codex"] = refresh_codex
    if "agy" in registry and registry["agy"].available():
        out["agy"] = refresh_agy
    return out


class LectorCuotas(threading.Thread):
    """Daemon thread: every `intervalo` s, if there was a heartbeat in the last `latido` s, reads each quota once."""

    def __init__(self, store_factory, lectores_: dict, intervalo=INTERVALO_S, latido=LATIDO_S, reloj=time.time):
        super().__init__(name="synodia-cuotas", daemon=True)
        self.store_factory, self.lectores = store_factory, dict(lectores_)
        self.intervalo, self.latido, self.reloj = intervalo, latido, reloj
        self.visto = 0.0                 # last heartbeat (authenticated state request)
        self.ultima: dict[str, dict] = {}   # provider -> {"ts", "ok", "error"}
        self.parar = threading.Event()

    def latir(self):
        self.visto = self.reloj()

    def abierta(self) -> bool:
        return self.reloj() - self.visto <= self.latido

    def ciclo(self) -> list[str]:
        """One pass; returns the read providers. Without a recent heartbeat it reads nothing."""
        if not self.abierta():
            return []
        leidos = []
        for nombre, leer in self.lectores.items():
            try:
                leer(self.store_factory())
                self.ultima[nombre] = {"ts": self.reloj(), "ok": True, "error": None}
            except (OSError, subprocess.SubprocessError, ValueError, RuntimeError) as e:
                # ObservationError inherits from RuntimeError: a read failure does not crash the thread
                self.ultima[nombre] = {"ts": self.reloj(), "ok": False, "error": f"{e.__class__.__name__}: {e}"[:200]}
            leidos.append(nombre)
        return leidos

    def run(self):
        # Until the first read, check every 15 s (so it reads soon after opening the page); afterwards, every interval.
        while not self.parar.wait(self.intervalo if self.ultima else min(self.intervalo, 15)):
            self.ciclo()

    def estado(self) -> dict:
        return {"intervalo_s": self.intervalo, "abierta": self.abierta(), "lecturas": self.ultima}
