"""Chorastra — local AI orchestrator"""

from . import sin_ventanas as _sin_ventanas

_sin_ventanas.instalar()      # without its own console, child processes do not open empty windows
