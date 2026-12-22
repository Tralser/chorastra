"""Claude Code status line: `chorastra statusline claude` (0 tokens, never fails).

Claude Code runs the configured `statusLine` command whenever its interface updates and passes one JSON document on
stdin. This module turns that document into a single Planetarium line (model, 5-hour quota, weekly quota, context
used) and keeps the subscription quota readings it carries, so Chorastra sees them without spending a token.

Design rules:
- It reads stdin and Chorastra's own database only. It never opens Claude's settings or credentials.
- Any problem degrades to a minimal line and exit code 0: a status line must never break the host UI.
- It stays under ~100 ms: it imports almost nothing and prints the line before it touches the database.
"""
from __future__ import annotations

import json
import math
import os
import sys
import time
from pathlib import Path

from . import messages, term

PROVIDER = "claude"                 # same account key the stream-json `rate_limit_event` readings use
SOURCE = "statusline"
# Window names match adapters.CLAUDE_WINDOWS so both sources feed one reading per window (a test keeps them equal);
# adapters is not imported here because it would cost more than half of the time budget.
WINDOWS = {"five_hour": "Claude / Five Hour Limit Remaining", "seven_day": "Claude / Weekly Limit Remaining"}
SHORT_LABEL_KEYS = {"five_hour": "cli_win_five_short", "seven_day": "cli_win_week_short"}
UNCHANGED_REFRESH_S = 120           # an unchanged reading is stored again at most this often
MAX_STDIN_BYTES = 1_000_000
MODEL_MAX_CHARS = 40
RESERVE_PCT = 5.0                   # default quota reserve; the line does not read configuration for it
DB_BUSY_TIMEOUT_S = 0.05            # never wait on a locked database: skipping one reading is harmless


def _number(value) -> float | None:
    """A finite JSON number, or None for anything else (missing, null, text, booleans, NaN)."""
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        return None
    return float(value)


def _percent(value) -> float | None:
    num = _number(value)
    return None if num is None else min(100.0, max(0.0, num))


def _iso_utc(value) -> str | None:
    """Epoch seconds (or milliseconds) to the `YYYY-MM-DDTHH:MM:SSZ` format the quota table uses."""
    num = _number(value)
    if num is None or num <= 0:
        return None
    if num > 1e11:                  # milliseconds
        num /= 1000
    try:
        return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(num))
    except (OverflowError, OSError, ValueError):
        return None


def _printable(text: str) -> str:
    """Drop control characters (including escape sequences) from text that came from outside."""
    return "".join(ch for ch in text if ch.isprintable()).strip()


def parse_payload(raw: str | bytes | None) -> dict:
    """Extract what the line needs. Never raises: invalid or unexpected input yields an empty result.

    Returns {"model": str | None, "context_used": float | None, "windows": {key: {"used", "resets_at"}}}.
    """
    out: dict = {"model": None, "context_used": None, "windows": {}}
    try:
        data = json.loads(raw) if raw else None
    except (ValueError, TypeError):
        return out
    if not isinstance(data, dict):
        return out
    model = data.get("model")
    if isinstance(model, dict):
        model = model.get("display_name") or model.get("id")
    if isinstance(model, str) and _printable(model):
        out["model"] = _printable(model)[:MODEL_MAX_CHARS]
    context = data.get("context_window")
    if isinstance(context, dict):
        out["context_used"] = _percent(context.get("used_percentage"))
    limits = data.get("rate_limits")
    if isinstance(limits, dict):
        for key in WINDOWS:
            window = limits.get(key)
            used = _percent(window.get("used_percentage")) if isinstance(window, dict) else None
            if used is not None:
                out["windows"][key] = {"used": used, "resets_at": _iso_utc(window.get("resets_at"))}
    return out


def _pct_text(value: float) -> str:
    return f"{value:.0f}" if abs(value - round(value)) < 0.05 else f"{value:.1f}"


def render(info: dict, cfg=None, *, theme: term.Theme | None = None) -> str:
    """One line in Planetarium style. Quotas show what is left, as the rest of Chorastra does."""
    th = term.current() if theme is None else theme
    t = lambda key, **kw: messages.text(key, cfg, **kw)
    parts = [f"{th.icon('brand')} {th.style('Chorastra', 'brass_bright', bold=True)}"]
    if info.get("model"):
        parts.append(th.style(info["model"], "cream"))
    for key in WINDOWS:
        window = info["windows"].get(key)
        if window is None:
            continue
        left = 100.0 - window["used"]
        tone = th.quota_tone(left, reserve=RESERVE_PCT)
        figure = th.style(f"{_pct_text(left)}%", tone if tone in ("warn", "error") else "cream")
        label = t("cli_win_five_short") if key == "five_hour" else t("cli_win_week_short")
        parts.append(f"{th.style(label, 'muted')} {figure} {th.style(t('statusline_left'), 'muted')}")
    if info.get("context_used") is not None:
        tone = th.quota_tone(100.0 - info["context_used"], reserve=RESERVE_PCT)
        figure = th.style(f"{_pct_text(info['context_used'])}%", tone if tone in ("warn", "error") else "cream")
        parts.append(f"{th.style(t('statusline_context'), 'muted')} {figure} {th.style(t('statusline_used'), 'muted')}")
    return th.dot().join(parts)


def save_readings(home: Path, windows: dict, now: float | None = None) -> int:
    """Store each window like a `rate_limit_event` reading (source `statusline`). Returns rows written; never raises."""
    import sqlite3
    if not windows:
        return 0
    now = time.time() if now is None else now
    from .policy import database_path

    path = database_path(Path(home))
    for attempt in (1, 2):
        written = 0
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            conn = sqlite3.connect(path, timeout=DB_BUSY_TIMEOUT_S, isolation_level=None)
            try:
                for key, window in windows.items():
                    remaining = round(100.0 - window["used"], 1)
                    name = WINDOWS[key]
                    last = conn.execute(
                        "SELECT remaining, resets_at, observed_at FROM quota_obs WHERE provider=? AND window=? "
                        "AND source=? ORDER BY id DESC LIMIT 1", (PROVIDER, name, SOURCE)).fetchone()
                    if last and last[0] == remaining and last[1] == window["resets_at"] \
                            and now - last[2] < UNCHANGED_REFRESH_S:
                        continue
                    conn.execute(
                        "INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at,raw)"
                        " VALUES(?,?,?,?,?,?,?,?,?,?)",
                        (PROVIDER, None, name, "%", remaining, window["resets_at"],
                         "available" if remaining > 0 else "limited", SOURCE, now, None))
                    written += 1
            finally:
                conn.close()
            return written
        except sqlite3.OperationalError as error:
            if attempt == 1 and "no such table" in str(error):
                try:                # first run: let Store create the schema once, then retry
                    from .store import Store
                    Store(path)
                    continue
                except Exception:
                    return 0
            return 0
        except Exception:
            return 0
    return 0


def _read_stdin(stream=None) -> bytes:
    stream = sys.stdin if stream is None else stream
    try:
        if stream is None or stream.isatty():       # run by hand: do not wait for input that will never come
            return b""
        source = getattr(stream, "buffer", stream)
        data = source.read(MAX_STDIN_BYTES)
        return data if isinstance(data, bytes) else str(data).encode("utf-8", "replace")
    except Exception:
        return b""


def _theme(stdout, plain: bool) -> term.Theme:
    """Claude Code reads UTF-8 and renders color from a pipe, so color and Unicode are on unless NO_COLOR is set;
    `--plain` turns color off and uses the ASCII symbols."""
    env = dict(os.environ)
    if not plain and not env.get("NO_COLOR"):
        env["FORCE_COLOR"] = "1"
    return term.Theme.for_stream(stdout, plain=plain, env=env, encoding="ascii" if plain else "utf-8", width=200)


def _emit(line: str, stdout) -> None:
    data = (line + "\n").encode("utf-8", "replace")
    buffer = getattr(stdout, "buffer", None)
    if buffer is not None:
        buffer.write(data)
        buffer.flush()
    else:
        stdout.write(data.decode("utf-8"))
        stdout.flush()


def run(plain: bool = False, *, stdin=None, stdout=None, home: Path | None = None) -> int:
    """Print the status line for the JSON on stdin and store its quota readings. Always returns 0."""
    stdout = sys.stdout if stdout is None else stdout
    try:
        info = parse_payload(_read_stdin(stdin))
        try:
            home = Path(home) if home is not None else _default_home()
            cfg = {"language": messages.installation_language(home)}
            line = render(info, cfg, theme=_theme(stdout, plain))
        except Exception:
            line = "Chorastra"
        _emit(line, stdout)
        try:                        # after the line is out: a slow or locked database never delays the host UI
            save_readings(home, info["windows"])
        except Exception:
            pass
    except BaseException:           # includes a closed pipe or an interrupt: the status line must not fail
        try:
            _emit("Chorastra", stdout)
        except BaseException:
            pass
    return 0


def _default_home() -> Path:
    from .policy import configured_state
    return configured_state()


def cmd_statusline(args) -> int:
    return run(plain=bool(getattr(args, "plain", False)) or term.is_plain())


def register(subparsers, labels: dict[str, str] | None = None) -> None:
    if labels is None:
        labels = messages.catalog(messages.installation_language())
    parser = subparsers.add_parser("statusline", help=labels["cli_help_statusline"])
    parser.add_argument("client", choices=["claude"], help=labels["cli_help_statusline_client"])
    parser.set_defaults(fn=cmd_statusline)
