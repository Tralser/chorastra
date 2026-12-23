"""How fast a plan window is being used, and whether it lasts until it renews. 0 tokens: plain arithmetic.

It assumes the average pace of the window so far continues. Early in a window that says little, so nothing is
projected until a tenth of it has passed.
"""
from __future__ import annotations

import re

HOUR = 3600
MIN_ELAPSED = 0.10
MIN_GAP = 0.10           # running out just before the renewal is not worth a warning


def length(window: str) -> int | None:
    """Seconds a window lasts, or None when its name does not tell."""
    name = (window or "").casefold()
    if re.search(r"\b5 horas\b|\bfive hour\b|\b5[- ]hours?\b", name):
        return 5 * HOUR
    return 7 * 24 * HOUR if re.search(r"semanal|weekly", name) else None


def pace(window: str, remaining: float, resets_at: float | None, observed_at: float, now: float) -> dict | None:
    """`even`: what would be left at an even pace. Then `out_at`, when it runs out, or `left_at_reset`, what expires."""
    span = length(window)
    if not span or not resets_at or not now < resets_at <= now + span * 1.02:
        return None
    out = {"even": round(min(100.0, 100 * (resets_at - now) / span))}
    elapsed = observed_at - (resets_at - span)
    used = 100 - remaining
    if elapsed < span * MIN_ELAPSED or remaining <= 0:
        return out
    rate = used / elapsed
    if rate * span > 100:
        out_at = max(now, observed_at + remaining / rate)
        if resets_at - out_at >= span * MIN_GAP:
            out["out_at"] = round(out_at)
    else:
        out["left_at_reset"] = round(100 - rate * span)
    return out
