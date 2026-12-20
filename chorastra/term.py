"""Planetarium terminal styling for the Chorastra CLI (standard library only).

Centralizes all ANSI escape sequences, symbols, quota bars, aligned rows, tables,
width truncation, and live progress lines. No other module should emit ANSI codes.
"""
from __future__ import annotations

import os
import re
import shutil
import sys
import textwrap
from typing import Iterable, Sequence

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
_RESET = "\x1b[0m"

# Planetarium palette from chorastra/ui_v2.html: ((R, G, B), 16-color SGR code)
PALETTE: dict[str, tuple[tuple[int, int, int], str]] = {
    "brass_bright": ((240, 176, 70), "93"),
    "brass": ((201, 164, 92), "33"),
    "cyan": ((90, 210, 198), "96"),
    "cream": ((232, 225, 210), "97"),
    "muted": ((168, 154, 124), "90"),
    "faint": ((111, 103, 84), "90"),
    "ok": ((156, 201, 138), "32"),
    "warn": ((240, 176, 70), "93"),
    "error": ((232, 115, 94), "91"),
}

UNICODE_SYMBOLS: dict[str, str] = {
    "brand": "◉",
    "paid": "●",
    "local": "○",
    "warn": "◐",
    "off": "◌",
    "error": "✗",
    "summary": "✦",
    "dot": "·",
    "ellipsis": "…",
    "arrow": "→",
    "minus": "−",
}

ASCII_SYMBOLS: dict[str, str] = {
    "brand": "*",
    "paid": "*",
    "local": "o",
    "warn": "~",
    "off": "-",
    "error": "x",
    "summary": "*",
    "dot": "|",
    "ellipsis": "...",
    "arrow": "->",
    "minus": "-",
}

DEFAULT_ICON_COLORS: dict[str, str] = {
    "brand": "cream",
    "paid": "cyan",
    "local": "cyan",
    "warn": "warn",
    "off": "muted",
    "error": "error",
    "summary": "brass_bright",
}

_UNICODE_PROBE = "".join(UNICODE_SYMBOLS.values()) + "▐█▌░˙"
_ASCII_FALLBACK_TRANS = str.maketrans({
    "◉": "*",
    "●": "*",
    "○": "o",
    "◐": "~",
    "◌": "-",
    "✗": "x",
    "✓": "v",
    "✦": "*",
    "·": "|",
    "…": "...",
    "→": "->",
    "−": "-",
    "—": "-",
    "–": "-",
    "«": '"',
    "»": '"',
    "“": '"',
    "”": '"',
    "≥": ">=",
    "×": "x",
})
_PLAIN = False


def set_plain(enabled: bool) -> bool:
    """Set process-wide plain mode (used by the global --plain flag)."""
    global _PLAIN
    prev = _PLAIN
    _PLAIN = bool(enabled)
    return prev


def is_plain() -> bool:
    """Return whether global plain mode is active."""
    return _PLAIN


def strip_ansi(text: str) -> str:
    """Remove ANSI SGR escape sequences from text."""
    return ANSI_RE.sub("", text)


def visible_len(text: str) -> int:
    """Return the printable character count of text, ignoring ANSI escapes."""
    return len(strip_ansi(text))


def enable_windows_vt(stream=None) -> bool:
    """Enable virtual terminal processing on Windows consoles using ctypes."""
    if os.name != "nt":
        return True
    try:
        import ctypes
        kernel32 = ctypes.windll.kernel32
        handle_id = -12 if stream is sys.stderr else -11  # STD_ERROR_HANDLE / STD_OUTPUT_HANDLE
        handle = kernel32.GetStdHandle(handle_id)
        if not handle or handle == ctypes.c_void_p(-1).value:
            return False
        mode = ctypes.c_uint32()
        if not kernel32.GetConsoleMode(handle, ctypes.byref(mode)):
            return False
        vt_flag = 0x0004  # ENABLE_VIRTUAL_TERMINAL_PROCESSING
        if mode.value & vt_flag:
            return True
        return bool(kernel32.SetConsoleMode(handle, mode.value | vt_flag))
    except Exception:
        return False


def detect_color_mode(stream=None, env=None, plain: bool = False, vt_enabler=None) -> str:
    """Return '24', '16', or 'none' based on TTY, env vars, --plain, and Windows VT."""
    env = os.environ if env is None else env
    if plain or bool(env.get("NO_COLOR")):
        return "none"
    forced = bool(env.get("FORCE_COLOR"))
    is_tty = bool(stream is not None and hasattr(stream, "isatty") and stream.isatty())
    if not forced and not is_tty:
        return "none"
    if os.name == "nt" and is_tty:
        enabler = enable_windows_vt if vt_enabler is None else vt_enabler
        if not enabler(stream) and not forced:
            return "none"
    colorterm = (env.get("COLORTERM") or "").lower()
    term_prog = (env.get("TERM_PROGRAM") or "").lower()
    term_env = (env.get("TERM") or "").lower()
    if (
        colorterm in ("truecolor", "24bit")
        or "WT_SESSION" in env
        or term_prog in ("vscode", "iterm.app", "wezterm", "hyper", "ghostty", "alacritty")
        or "truecolor" in term_env
        or "24bit" in term_env
    ):
        return "24"
    return "16"


def supports_unicode(stream=None, encoding: str | None = None) -> bool:
    """Return True only if the stream uses a UTF encoding that can represent all symbols."""
    enc = (encoding if encoding is not None else getattr(stream, "encoding", None) or "").lower()
    if "utf" not in enc:
        return False
    try:
        _UNICODE_PROBE.encode(enc)
        return True
    except (LookupError, UnicodeEncodeError):
        return False


def terminal_width(stream=None, width: int | None = None) -> int:
    """Resolve usable terminal width in columns."""
    if width is not None:
        return max(20, int(width))
    try:
        cols = shutil.get_terminal_size((80, 24)).columns
    except OSError:
        cols = 80
    return max(40, cols)


class Theme:
    """Stateless formatter bound to a specific color mode, symbol set, and column width."""

    def __init__(
        self,
        *,
        color_mode: str = "none",
        unicode_ok: bool = True,
        width: int = 80,
        stream=None,
        plain: bool = False,
    ):
        self.color_mode = "none" if plain else color_mode
        self.unicode_ok = bool(unicode_ok)
        self.width = max(20, int(width))
        self.stream = stream
        self.plain = bool(plain)
        self._symbols = UNICODE_SYMBOLS if self.unicode_ok else ASCII_SYMBOLS

    @classmethod
    def for_stream(
        cls,
        stream=None,
        *,
        plain: bool | None = None,
        width: int | None = None,
        env=None,
        encoding: str | None = None,
        vt_enabler=None,
    ) -> "Theme":
        target = sys.stdout if stream is None else stream
        use_plain = _PLAIN if plain is None else bool(plain)
        mode = detect_color_mode(target, env=env, plain=use_plain, vt_enabler=vt_enabler)
        uni = supports_unicode(target, encoding=encoding)
        cols = terminal_width(target, width=width)
        return cls(color_mode=mode, unicode_ok=uni, width=cols, stream=target, plain=use_plain)

    def safe(self, text: str) -> str:
        """Replace non-ASCII glyphs with ASCII equivalents when unicode_ok is False."""
        if self.unicode_ok or not text:
            return text
        return text.translate(_ASCII_FALLBACK_TRANS)

    def sym(self, name: str) -> str:
        """Return a fixed symbol (Unicode or ASCII fallback)."""
        return self._symbols[name]

    def status_icon(self, status: str) -> str:
        """Return a Planetarium icon reflecting a task, attempt, or check status."""
        st = (status or "").strip().lower()
        if st in ("completed", "succeeded", "ok", "active", "accepted", "aceptada", "available", "confirmed", "passed", "ordenada"):
            return self.icon("local")
        if st in ("running", "starting", "queued", "partial", "waiting_quota", "limited", "proposed", "pending", "warn", "aviso", "desordenada", "nueva"):
            return self.icon("warn")
        if st in ("failed", "error", "timeout", "rate_limited", "interrupted", "rejected", "rechazada", "fallo", "conflict"):
            return self.icon("error")
        return self.icon("off")

    def status_tone(self, status: str) -> str:
        """Return the palette tone matching a status string."""
        st = (status or "").strip().lower()
        if st in ("completed", "succeeded", "ok", "active", "accepted", "aceptada", "available", "confirmed", "passed", "ordenada"):
            return "cyan"
        if st in ("running", "starting", "queued", "partial", "waiting_quota", "limited", "proposed", "pending", "warn", "aviso", "desordenada", "nueva"):
            return "warn"
        if st in ("failed", "error", "timeout", "rate_limited", "interrupted", "rejected", "rechazada", "fallo", "conflict"):
            return "error"
        return "muted"

    def style(self, text: str, color: str | None = None, *, bold: bool = False, dim: bool = False) -> str:
        """Wrap text in 24-bit or 16-color ANSI SGR codes when color is enabled."""
        text = self.safe(text)
        if not text or self.color_mode == "none":
            return text
        codes: list[str] = []
        if bold:
            codes.append("1")
        if dim:
            codes.append("2")
        if color and color in PALETTE:
            (r, g, b), sgr16 = PALETTE[color]
            if self.color_mode == "24":
                codes.append(f"38;2;{r};{g};{b}")
            else:
                codes.append(sgr16)
        if not codes:
            return text
        return f"\x1b[{';'.join(codes)}m{text}{_RESET}"

    def icon(self, name: str, color: str | None = None) -> str:
        """Return a styled fixed-meaning symbol."""
        tone = DEFAULT_ICON_COLORS.get(name) if color is None else color
        mark = self.style(self.sym(name), tone)
        if name == "brand" and color is None and self.unicode_ok and self.color_mode != "none":
            return mark + self.style("˙", "brass_bright")
        return mark

    def dot(self, spaced: bool = True) -> str:
        """Return the styled inline separator."""
        raw = f" {self.sym('dot')} " if spaced else self.sym("dot")
        return self.style(raw, "faint")

    def truncate(self, text: str, max_width: int | None = None) -> str:
        """Truncate text to max_width visible columns without breaking ANSI escapes."""
        if not self.unicode_ok:
            text = text.translate(_ASCII_FALLBACK_TRANS)
        limit = self.width if max_width is None else max(1, int(max_width))
        if visible_len(text) <= limit:
            return text
        ell = self.sym("ellipsis")
        if limit <= len(ell):
            return ell[:limit]
        target = limit - len(ell)
        out: list[str] = []
        seen = 0
        opened = False
        i = 0
        n = len(text)
        while i < n and seen < target:
            if text[i] == "\x1b":
                m = ANSI_RE.match(text, i)
                if m:
                    seq = m.group(0)
                    out.append(seq)
                    opened = seq != _RESET
                    i = m.end()
                    continue
            out.append(text[i])
            seen += 1
            i += 1
        if opened:
            out.append(_RESET)
        out.append(self.style(ell, "faint") if self.color_mode != "none" else ell)
        return "".join(out)

    def quota_tone(self, pct: float, reserve: float = 5.0) -> str:
        """Pick bar tone: cyan above reserve, amber near reserve, red below reserve."""
        if pct < reserve:
            return "error"
        near = max(reserve * 3.0, reserve + 10.0)
        if pct <= near:
            return "warn"
        return "cyan"

    def quota_bar(self, pct: float, *, reserve: float = 5.0, cells: int = 10) -> str:
        """Render a 10-cell quota bar without the numeric percentage."""
        val = max(0.0, min(100.0, float(pct)))
        filled = 0 if val <= 0 else max(1, min(cells, round(val / 100.0 * cells)))
        empty = cells - filled
        tone = self.quota_tone(val, reserve=reserve)
        if not self.unicode_ok:
            left = self.style("[", "muted")
            body = self.style("#" * filled, tone) + self.style("-" * empty, "faint")
            right = self.style("]", "muted")
            return f"{left}{body}{right}"
        if filled == 0:
            fill_s = ""
        elif filled == 1:
            fill_s = "▌"
        elif filled == 2:
            fill_s = "▐▌"
        else:
            fill_s = "▐" + ("█" * (filled - 2)) + "▌"
        empty_s = "░" * empty
        return self.style(fill_s, tone) + self.style(empty_s, "faint")

    def quota_meter(self, pct: float, *, reserve: float = 5.0, cells: int = 10) -> str:
        """Render a 10-cell quota bar paired with its numeric percentage."""
        val = max(0.0, min(100.0, float(pct)))
        bar = self.quota_bar(val, reserve=reserve, cells=cells)
        tone = self.quota_tone(val, reserve=reserve)
        pct_num = f"{round(val):>3d}%" if val == int(val) or val >= 1 else f"{val:>3.1f}%"
        pct_tone = tone if tone in ("warn", "error") else "cream"
        return f"{bar} {self.style(pct_num, pct_tone)}"

    def header(self, title: str, right: str = "") -> str:
        """Render the Planetarium command header with 2-space indent."""
        left = (
            f"  {self.icon('brand')} "
            f"{self.style('Chorastra', 'brass_bright', bold=True)}"
            f"  {self.style(self.sym('dot'), 'faint')}  "
            f"{self.style(title, 'cream')}"
        )
        if not right:
            return self.truncate(left)
        right_styled = self.style(right, "muted")
        target = min(self.width, 84)
        gap = target - visible_len(left) - visible_len(right_styled)
        if gap >= 2:
            return self.truncate(f"{left}{' ' * gap}{right_styled}")
        combined = f"{left}  {right_styled}"
        if visible_len(combined) <= self.width:
            return combined
        return self.truncate(left)

    def section(self, title: str) -> str:
        """Render a brass section heading with 2-space indent."""
        return self.truncate(f"  {self.style(title, 'brass', bold=True)}")

    def line(self, text: str = "", *, indent: int = 2) -> str:
        """Render an indented line truncated to terminal width."""
        if not text:
            return ""
        return self.truncate(f"{' ' * indent}{text}")

    def wrap(
        self,
        text: str,
        *,
        indent: int = 2,
        subindent: int | None = None,
        color: str | None = None,
        bold: bool = False,
        dim: bool = False,
    ) -> list[str]:
        """Wrap plain text cleanly to terminal width without dropping information."""
        clean = self.safe(text or "")
        if not clean:
            return []
        first_ind = " " * max(0, indent)
        cont_ind = " " * max(0, indent if subindent is None else subindent)
        out: list[str] = []
        for para in clean.splitlines():
            if not para.strip():
                out.append("")
                continue
            avail = max(12, self.width - len(first_ind))
            chunks = textwrap.wrap(
                para,
                width=self.width,
                initial_indent=first_ind,
                subsequent_indent=cont_ind,
                break_long_words=True,
                break_on_hyphens=False,
                drop_whitespace=True,
                replace_whitespace=False,
            )
            if not chunks:
                chunks = [first_ind]
            for chunk in chunks:
                prefix_len = len(first_ind) if chunk.startswith(first_ind) and len(out) == 0 else len(cont_ind)
                if len(chunk) > self.width and avail >= 12:
                    prefix = chunk[:prefix_len]
                    body = chunk[prefix_len:]
                    out.append(prefix + self.style(body, color, bold=bold, dim=dim))
                else:
                    lead = len(chunk) - len(chunk.lstrip(" "))
                    out.append(chunk[:lead] + self.style(chunk[lead:], color, bold=bold, dim=dim))
        return out

    def wrap_item(
        self,
        symbol: str,
        name: str,
        detail: str = "",
        *,
        name_width: int = 12,
        indent: int = 2,
        name_color: str = "cream",
        detail_color: str | None = None,
    ) -> list[str]:
        """Render an aligned item row, wrapping long plain detail onto continuation lines instead of clipping."""
        safe_name = self.safe(name)
        if not safe_name:
            head = f"{' ' * indent}{symbol}"
        else:
            pad = max(1, name_width - visible_len(safe_name))
            head = f"{' ' * indent}{symbol} {self.style(safe_name, name_color)}{' ' * pad}"
        if not detail:
            return [head.rstrip()]
        detail_col = visible_len(head) + 1
        # If detail already carries ANSI escapes and fits, keep it verbatim.
        if "\x1b[" in detail:
            combined = f"{head} {self.safe(detail)}"
            if visible_len(combined) <= self.width:
                return [combined]
            return [head.rstrip(), f"{' ' * (indent + 2)}{self.safe(detail)}"]
        clean_detail = self.safe(detail)
        avail = self.width - detail_col
        if avail >= 22:
            wrapped = textwrap.wrap(
                clean_detail,
                width=avail,
                break_long_words=True,
                break_on_hyphens=False,
            ) or [""]
            lines = [f"{head} {self.style(wrapped[0], detail_color)}"]
            cont_prefix = " " * detail_col
            for extra in wrapped[1:]:
                lines.append(f"{cont_prefix}{self.style(extra, detail_color)}")
            return lines
        # Narrow column: place wrapped detail underneath with 4-space indent so nothing gets squeezed.
        lines = [head.rstrip()]
        lines.extend(self.wrap(clean_detail, indent=indent + 2, color=detail_color))
        return lines

    def kv(
        self,
        label: str,
        value: str,
        *,
        label_width: int = 14,
        indent: int = 2,
        value_color: str = "cream",
    ) -> list[str]:
        """Render an aligned key-value pair that wraps cleanly to terminal width."""
        safe_label = self.safe(label)
        pad = max(1, label_width - visible_len(safe_label))
        head = f"{' ' * indent}{self.style(safe_label, 'muted')}{' ' * pad}"
        col = visible_len(head) + 1
        clean_val = self.safe(value)
        if "\x1b[" in clean_val:
            combined = f"{head} {clean_val}"
            if visible_len(combined) <= self.width:
                return [combined]
            return [head.rstrip(), f"{' ' * (indent + 2)}{clean_val}"]
        avail = self.width - col
        if avail >= 20:
            wrapped = textwrap.wrap(
                clean_val,
                width=avail,
                break_long_words=True,
                break_on_hyphens=False,
            ) or [""]
            lines = [f"{head} {self.style(wrapped[0], value_color)}"]
            cont_prefix = " " * col
            for extra in wrapped[1:]:
                lines.append(f"{cont_prefix}{self.style(extra, value_color)}")
            return lines
        lines = [head.rstrip()]
        lines.extend(self.wrap(clean_val, indent=indent + 2, color=value_color))
        return lines

    def item(self, symbol: str, name: str, detail: str = "", *, name_width: int = 12, indent: int = 2,
             name_color: str = "cream") -> str:
        """Render an aligned item row: indent + symbol + padded name + detail."""
        pad = max(1, name_width - visible_len(name))
        head = f"{' ' * indent}{symbol} {self.style(name, name_color)}{' ' * pad}"
        if not detail:
            return self.truncate(head.rstrip())
        return self.truncate(f"{head} {detail}")

    def subitem(self, detail: str, *, name_width: int = 12, indent: int = 2) -> str:
        """Render a continuation line aligned under the detail column of item()."""
        offset = indent + 2 + name_width + 1
        return self.truncate(f"{' ' * offset}{detail}")

    def summary(self, text: str) -> str:
        """Render the final Planetarium summary footer."""
        return self.truncate(f"  {self.icon('summary')} {text}")

    def summary_lines(self, text: str, *, color: str | None = None) -> list[str]:
        """Render the final Planetarium summary footer, wrapping cleanly if needed."""
        head = f"  {self.icon('summary')} "
        if "\x1b[" in text:
            combined = f"{head}{self.safe(text)}"
            if visible_len(combined) <= self.width:
                return [combined]
            return [self.truncate(combined)]
        clean = self.safe(text)
        avail = max(16, self.width - 4)
        wrapped = textwrap.wrap(clean, width=avail, break_long_words=True, break_on_hyphens=False) or [""]
        lines = [f"{head}{self.style(wrapped[0], color)}"]
        for extra in wrapped[1:]:
            lines.append(f"    {self.style(extra, color)}")
        return lines

    def table(
        self,
        headers: Sequence[str],
        rows: Iterable[Sequence[str]],
        *,
        aligns: Sequence[str] | None = None,
        indent: int = 2,
        gap: int = 2,
    ) -> list[str]:
        """Render a column-aligned table that fits within self.width without wrapping."""
        data = [list(r) for r in rows]
        ncols = len(headers)
        if ncols == 0:
            return []
        col_aligns = list(aligns) if aligns is not None else ["<"] * ncols
        widths = [visible_len(h) for h in headers]
        for r in data:
            for i in range(min(ncols, len(r))):
                widths[i] = max(widths[i], visible_len(r[i]))

        # Shrink widest columns cleanly if table exceeds terminal width.
        avail = max(10, self.width - indent - gap * (ncols - 1))
        while sum(widths) > avail:
            widest = max(range(ncols), key=lambda i: widths[i])
            if widths[widest] <= 4:
                break
            widths[widest] -= 1

        def fmt_cell(val: str, w: int, align: str) -> str:
            clipped = self.truncate(val, w)
            pad = max(0, w - visible_len(clipped))
            return f"{' ' * pad}{clipped}" if align == ">" else f"{clipped}{' ' * pad}"

        spacer = " " * gap
        prefix = " " * indent
        head_cells = [
            self.style(fmt_cell(headers[i], widths[i], col_aligns[i]), "brass", bold=True)
            for i in range(ncols)
        ]
        out = [self.truncate(prefix + spacer.join(head_cells))]
        for r in data:
            cells = [
                fmt_cell(r[i] if i < len(r) else "", widths[i], col_aligns[i])
                for i in range(ncols)
            ]
            out.append(self.truncate(prefix + spacer.join(cells)))
        return out


_ACTIVITY_ASCII_TRANS = str.maketrans({
    "🔧": "",
    "💬": "",
    "✔": "v",
    "✖": "x",
})


def _sanitize_activity(text: str, unicode_ok: bool) -> str:
    """Normalize event summaries so ASCII-only terminals never hit encoding errors."""
    clean = " ".join(str(text or "").split())
    if not clean or unicode_ok:
        return clean
    clean = clean.translate(_ACTIVITY_ASCII_TRANS).translate(_ASCII_FALLBACK_TRANS)
    return clean.encode("ascii", "replace").decode("ascii").strip()


class Progress:
    """Single-line in-place status indicator while waiting for a model; silent when non-TTY."""

    def __init__(self, theme: Theme, stream=None):
        self.theme = theme
        self.stream = sys.stderr if stream is None else stream
        self._active = (
            not theme.plain
            and self.stream is not None
            and hasattr(self.stream, "isatty")
            and self.stream.isatty()
        )
        self._last_len = 0

    def format_line(
        self,
        provider: str,
        elapsed: str,
        status: str,
        *,
        step: str | None = None,
        detail: str | None = None,
    ) -> str:
        """Build the uniform Planetarium progress line: icon provider · elapsed [· step] · status [· detail]."""
        th = self.theme
        parts = [
            th.style(provider, "cream"),
            th.style(elapsed, "muted"),
        ]
        if step:
            parts.append(th.style(step, "brass"))
        parts.append(th.style(status, "cyan"))
        if detail:
            safe_detail = _sanitize_activity(detail, th.unicode_ok)
            if safe_detail:
                parts.append(th.style(safe_detail, "muted"))
        return f"  {th.icon('warn')} {th.dot().join(parts)}"

    def update(self, text: str) -> None:
        if not self._active:
            return
        line = self.theme.truncate(text, max(20, self.theme.width - 1))
        vis = visible_len(line)
        pad = " " * max(0, self._last_len - vis)
        self.stream.write(f"\r{line}{pad}")
        self.stream.flush()
        self._last_len = vis

    def clear(self) -> None:
        if not self._active or self._last_len == 0:
            return
        if self.theme.color_mode != "none":
            self.stream.write("\r\x1b[2K")
        else:
            self.stream.write("\r" + (" " * self._last_len) + "\r")
        self.stream.flush()
        self._last_len = 0

    def __enter__(self) -> "Progress":
        return self

    def __exit__(self, *_exc) -> None:
        self.clear()


def current(stream=None, *, plain: bool | None = None, width: int | None = None) -> Theme:
    """Convenience constructor for the active CLI output theme."""
    return Theme.for_stream(stream, plain=plain, width=width)
