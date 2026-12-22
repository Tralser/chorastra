"""Chorastra — local AI orchestrator"""

from . import no_windows as _sin_ventanas

_sin_ventanas.instalar()      # without its own console, child processes do not open empty windows
