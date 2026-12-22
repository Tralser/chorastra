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
import time
import unicodedata
from typing import Iterable, Sequence

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
_RESET = "\x1b[0m"

# Planetarium palette from chorastra/ui_v2.html: ((R, G, B), 16-color SGR code)
PALETTE: dict[str, tuple[tuple[int, int, int] | None, str]] = {
    "brass_bright": ((240, 176, 70), "93"),
    "brass": ((201, 164, 92), "33"),
    "cyan": ((90, 210, 198), "96"),
    "cream": (None, ""),                        # the terminal's own foreground: readable on light and dark themes
    "muted": ((168, 154, 124), "90"),
    "faint": ((138, 127, 102), "90"),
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
    "bar": "│",
    "rule": "─",
    "corner_top": "┌",
    "corner_bot": "└",
    "bullet": "•",
    "box_tl": "╭",
    "box_tr": "╮",
    "box_bl": "╰",
    "box_br": "╯",
    "chevron": "›",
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
    "bar": "|",
    "rule": "-",
    "corner_top": "+",
    "corner_bot": "+",
    "bullet": "-",
    "box_tl": "+",
    "box_tr": "+",
    "box_bl": "+",
    "box_br": "+",
    "chevron": ">",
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
    "│": "|",
    "─": "-",
    "┌": "+",
    "└": "+",
    "•": "-",
    "╭": "+",
    "╮": "+",
    "╰": "+",
    "╯": "+",
    "›": ">",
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


def char_width(ch: str) -> int:
    """Return how many terminal cells one character occupies (0, 1, or 2)."""
    if ch < "\u0300":
        return 1
    if unicodedata.combining(ch) or ch in "\u200b\u200d\ufe0e\ufe0f":
        return 0
    return 2 if unicodedata.east_asian_width(ch) in "WF" else 1


def visible_len(text: str) -> int:
    """Return the number of terminal cells text occupies, ignoring ANSI escapes."""
    clean = strip_ansi(text)
    return len(clean) if clean.isascii() else sum(map(char_width, clean))


# --- Cursor control for interactive views. Only this module writes escape sequences. ---
ESCAPE = "\x1b"                             # also starts the key sequences terminals send
HIDE_CURSOR = "\x1b[?25l"
SHOW_CURSOR = "\x1b[?25h"
CLEAR_DOWN = "\x1b[J"
PASTE_ON = "\x1b[?2004h"
PASTE_OFF = "\x1b[?2004l"
_SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"


def cursor_up(rows: int) -> str:
    """Return the sequence that moves the cursor up, or nothing for zero rows."""
    return f"\x1b[{rows}A" if rows > 0 else ""


def cursor_right(cells: int) -> str:
    """Return the sequence that moves the cursor right, or nothing for zero cells."""
    return f"\x1b[{cells}C" if cells > 0 else ""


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
        or (os.name == "nt" and is_tty)         # every Windows console with VT support accepts 24-bit color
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
            rgb, sgr16 = PALETTE[color]
            if rgb is not None:
                codes.append("38;2;{};{};{}".format(*rgb) if self.color_mode == "24" else sgr16)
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

    def spinner(self) -> str:
        """Return the current frame of the working indicator."""
        if not self.unicode_ok:
            return self.style("|/-\\"[int(time.monotonic() * 6) % 4], "brass_bright")
        return self.style(_SPINNER[int(time.monotonic() * 10) % len(_SPINNER)], "brass_bright")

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

    def prop_bar(self, value: float, total: float, *, cells: int = 8, tone: str = "cyan") -> str:
        """Render a proportional weight bar (without quota-depletion alarm tones)."""
        ratio = 0.0 if total <= 0 or value <= 0 else min(1.0, float(value) / float(total))
        filled = 0 if ratio <= 0 else max(1, min(cells, round(ratio * cells)))
        empty = cells - filled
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
        return self.style(fill_s, tone) + self.style("░" * empty, "faint")

    def rule(self, label: str = "", *, indent: int = 2, width: int | None = None, color: str = "faint") -> str:
        """Render a subtle horizontal rule bounded to terminal width."""
        ch = self.sym("rule")
        cap = min(self.width, 84 if width is None else int(width))
        span = max(8, cap - max(0, indent))
        prefix = " " * max(0, indent)
        clean = self.safe(label).strip()
        if not clean:
            return prefix + self.style(ch * span, color)
        tag = f" {self.style(clean, 'brass', bold=True)} "
        rem = max(2, span - 2 - visible_len(tag))
        return self.truncate(prefix + self.style(ch * 2, color) + tag + self.style(ch * rem, color))

    def box(
        self,
        body_lines: Sequence[str],
        *,
        title: str = "",
        right: str = "",
        indent: int = 2,
        max_width: int = 86,
        border_color: str = "brass",
        title_color: str = "brass_bright",
        right_color: str = "muted",
    ) -> list[str]:
        """Render a rounded Planetarium frame bounded cleanly to terminal width."""
        pad = " " * max(0, indent)
        outer = max(24, min(self.width, int(max_width)) - max(0, indent))
        inner = max(18, outer - 4)  # "| " + content + " |"
        tl = self.sym("box_tl")
        tr = self.sym("box_tr")
        bl = self.sym("box_bl")
        br = self.sym("box_br")
        h = self.sym("rule")
        v = self.sym("bar")

        top_inner = outer - 2
        left_tag = f" {title} " if title else ""
        right_tag = f" {right} " if right else ""
        left_w = visible_len(left_tag)
        right_w = visible_len(right_tag)
        styled_left = left_tag if "\x1b[" in left_tag else self.style(left_tag, title_color, bold=True)
        styled_right = right_tag if "\x1b[" in right_tag else self.style(right_tag, right_color)
        if left_tag and right_tag and left_w + right_w + 4 <= top_inner:
            fill = top_inner - 1 - left_w - right_w - 1
            top = (
                self.style(tl + h, border_color)
                + styled_left
                + self.style(h * fill, border_color)
                + styled_right
                + self.style(h + tr, border_color)
            )
        elif left_tag and left_w + 3 <= top_inner:
            fill = top_inner - 1 - left_w
            top = (
                self.style(tl + h, border_color)
                + styled_left
                + self.style(h * fill + tr, border_color)
            )
        else:
            top = self.style(tl + (h * top_inner) + tr, border_color)

        out = [pad + top]
        v_styled = self.style(v, border_color)
        for raw in body_lines:
            line = self.safe(raw)
            vis = visible_len(line)
            if vis > inner:
                line = self.truncate(line, inner)
                vis = visible_len(line)
            fill_sp = " " * max(0, inner - vis)
            out.append(f"{pad}{v_styled} {line}{fill_sp} {v_styled}")
        out.append(pad + self.style(bl + (h * top_inner) + br, border_color))
        return out

    def clear_screen(self) -> str:
        """Return the ANSI sequence to clear the terminal, or empty string when color is off."""
        if self.color_mode == "none":
            return ""
        return "\x1b[2J\x1b[H"

    def erase_line(self) -> str:
        """Return the sequence to erase the current line on interactive terminals."""
        if self.color_mode == "none":
            return "\r"
        return "\r\x1b[2K"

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
        rule_cells = [
            self.style(self.sym("rule") * widths[i], "faint")
            for i in range(ncols)
        ]
        out = [
            self.truncate(prefix + spacer.join(head_cells)),
            self.truncate(prefix + spacer.join(rule_cells)),
        ]
        for r in data:
            cells = [
                fmt_cell(r[i] if i < len(r) else "", widths[i], col_aligns[i])
                for i in range(ncols)
            ]
            out.append(self.truncate(prefix + spacer.join(cells)))
        return out

    def inline_markdown(self, text: str, base_color: str = "cream") -> str:
        """Style inline `code`, **bold**, and links on one line."""
        clean = self.safe(text)
        if not clean or self.color_mode == "none":
            return clean
        return "".join(self.style(t, c, bold=b) for t, c, b in _inline_spans(clean, base_color))

    def wrap_inline(self, text: str, width: int, base_color: str = "cream", *, bold: bool = False) -> list[str]:
        """Word-wrap one line of inline Markdown to `width` cells, keeping styles across line breaks."""
        clean = self.safe(text)
        spans = [(clean, base_color, False)] if self.color_mode == "none" else _inline_spans(clean, base_color)
        cells = [(ch, (color, heavy or bold)) for part, color, heavy in spans for ch in part]
        rows = []
        for start, end in wrap_offsets([ch for ch, _ in cells], max(1, width)):
            row, pos = [], start
            while pos < end:
                stop = pos
                while stop < end and cells[stop][1] == cells[pos][1]:
                    stop += 1
                color, heavy = cells[pos][1]
                row.append(self.style("".join(ch for ch, _ in cells[pos:stop]), color, bold=heavy))
                pos = stop
            rows.append("".join(row))
        return rows

    def wrap_plain(self, text: str, width: int, color: str = "cream", *, bold: bool = False) -> list[str]:
        """Word-wrap literal text to `width` cells without reading it as Markdown."""
        clean = self.safe(text)
        return [self.style(clean[a:b], color, bold=bold) for a, b in wrap_offsets(clean, max(1, width))]

    def markdown(self, text: str, *, indent: int = 2) -> str:
        """Render model Markdown for terminal reading (headings, code, lists, quotes, and tables)."""
        if not (text or "").strip():
            return ""
        view = MarkdownView(self, indent=indent)
        rows = [row for line in text.splitlines() for row in view.feed(line)]
        return "\n".join(rows + view.close())

    def diff_hunk(
        self,
        hunk_id: int,
        header: str,
        lines: Sequence[tuple[str, str]],
        *,
        indent: int = 2,
    ) -> list[str]:
        """Render a unified diff hunk with line-number gutter and semantic +/- coloring."""
        pad = " " * max(0, indent)
        m = re.match(r"^(@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@)(.*)$", header.strip())
        if m:
            range_part, old_s, new_s, ctx_tail = m.group(1), int(m.group(2)), int(m.group(3)), m.group(4)
        else:
            range_part, old_s, new_s, ctx_tail = header.strip(), 1, 1, ""

        badge = self.style(f"[#{hunk_id}]", "brass_bright", bold=True)
        head_line = f"{pad}{badge} {self.style(range_part, 'cyan')}"
        if ctx_tail.strip():
            head_line += f" {self.style(ctx_tail.strip(), 'muted')}"
        out = [self.truncate(head_line)]

        old_ln, new_ln = old_s, new_s
        numbered: list[tuple[str, int | None, int | None, str]] = []
        max_ln = max(old_s, new_s, 1)
        for op, raw_text in lines:
            if op == "+":
                numbered.append((op, None, new_ln, raw_text))
                max_ln = max(max_ln, new_ln)
                new_ln += 1
            elif op == "-":
                numbered.append((op, old_ln, None, raw_text))
                max_ln = max(max_ln, old_ln)
                old_ln += 1
            elif op == "\\":
                numbered.append((op, None, None, raw_text))
            else:
                numbered.append((" ", old_ln, new_ln, raw_text))
                max_ln = max(max_ln, old_ln, new_ln)
                old_ln += 1
                new_ln += 1

        ln_w = max(2, len(str(max_ln)))
        bar = self.sym("bar")
        for op, o_no, n_no, raw_text in numbered:
            o_col = f"{o_no:>{ln_w}}" if o_no is not None else (" " * ln_w)
            n_col = f"{n_no:>{ln_w}}" if n_no is not None else (" " * ln_w)
            gutter = self.style(f"{o_col} {n_col} {bar}", "faint")
            sign = op if op in "+-" else " "
            tone = {"+": "ok", "-": "error", "\\": "muted"}.get(op, "cream")
            more = self.style(f"{' ' * ln_w} {' ' * ln_w} {bar}", "faint")
            room = self.width - visible_len(pad) - 2 * ln_w - 5
            for n, row in enumerate(self.wrap_plain(raw_text, room, tone) if self.color_mode != "none" else [self.safe(raw_text)]):
                out.append(f"{pad}{more if n else gutter} {self.style(' ' if n else sign, tone)}{row}")
        return out


_INLINE_RE = re.compile(r"`([^`\n]+)`|\*\*([^*\n]+)\*\*|\[([^\]\n]+)\]\((https?://[^)\s]+)\)")


def _inline_spans(text: str, base_color: str) -> list[tuple[str, str, bool]]:
    """Split inline Markdown into `(text, color, bold)` spans without its markers."""
    spans: list[tuple[str, str, bool]] = []
    pos = 0
    for m in _INLINE_RE.finditer(text):
        spans.append((text[pos:m.start()], base_color, False))
        if m.group(1):
            spans.append((m.group(1), "cyan", False))
        elif m.group(2):
            spans.append((m.group(2), base_color, True))
        else:
            spans.extend([(m.group(3), base_color, True), (f" ({m.group(4)})", "muted", False)])
        pos = m.end()
    spans.append((text[pos:], base_color, False))
    return [s for s in spans if s[0]]


def wrap_offsets(chars: Sequence[str], width: int) -> list[tuple[int, int]]:
    """Return `(start, end)` offsets that wrap `chars` to `width` cells, at spaces when possible."""
    rows: list[tuple[int, int]] = []
    start, used, last_space = 0, 0, -1
    i, n = 0, len(chars)
    while i < n:
        w = char_width(chars[i])
        if used + w > width and i > start:
            if chars[i] == " ":
                rows.append((start, i))
                start = i + 1
            elif last_space > start:
                rows.append((start, last_space))
                start = last_space + 1
            else:
                rows.append((start, i))
                start = i
            i, used, last_space = start, 0, -1
            continue
        if chars[i] == " ":
            last_space = i
        used += w
        i += 1
    rows.append((start, n))
    return rows


class MarkdownView:
    """Render Markdown one source line at a time, so a streaming answer looks like the finished one."""

    def __init__(self, theme: Theme, *, indent: int = 2):
        self.theme = theme
        self.indent = max(0, indent)
        self.pad = " " * self.indent
        self.width = max(16, min(theme.width - 1, 100) - self.indent)
        self.fence = ""
        self.table: list[str] = []

    def feed(self, line: str) -> list[str]:
        """Return the finished rows for one complete source line."""
        if not self.fence and self._is_table(line):
            self.table.append(line)
            return []
        return self._flush_table() + self._line(self.theme.safe(line.expandtabs(4)))

    def preview(self, partial: str) -> list[str]:
        """Return rows for text still being received, without changing any state."""
        fence, table = self.fence, self.table
        try:
            if not fence and (table or self._is_table(partial)):
                self.table = table + ([partial] if self._is_table(partial) else [])
                return self._flush_table()
            return self._line(self.theme.safe(partial.expandtabs(4)))
        finally:
            self.fence, self.table = fence, table

    def close(self) -> list[str]:
        """Return the rows still pending at the end of the text."""
        rows = self._flush_table()
        if self.fence:
            self.fence = ""
            rows.append(self._code_edge("corner_bot"))
        return rows

    def _is_table(self, line: str) -> bool:
        clean = line.strip()
        return self.theme.color_mode != "none" and len(clean) > 2 and clean[0] == clean[-1] == "|"

    def _code_edge(self, corner: str, lang: str = "") -> str:
        th = self.theme
        edge = th.sym(corner) + th.sym("rule") * 2
        if lang:
            return f"{self.pad}{th.style(edge, 'faint')} {th.style(lang, 'brass')}"
        return self.pad + th.style(edge, "faint")

    def _line(self, line: str) -> list[str]:
        th, pad = self.theme, self.pad
        fence = re.match(r"^\s*(`{3,}|~{3,})\s*(\S*).*$", line)
        if fence and not self.fence:
            self.fence = fence.group(1)
            return [self._code_edge("corner_top", fence.group(2))]
        if self.fence:
            if fence and fence.group(1).startswith(self.fence) and not fence.group(2):
                self.fence = ""
                return [self._code_edge("corner_bot")]
            return [f"{pad}{th.style(th.sym('bar'), 'faint')} {self._code(line)}"]
        clean = line.strip()
        if not clean:
            return [""]
        if re.fullmatch(r"([-*_])(?:\s*\1){2,}", clean):
            return [th.rule(indent=self.indent)]
        head = re.match(r"^(#{1,6})\s+(.+?)\s*#*$", clean)
        if head:
            tone = {1: "brass_bright", 2: "brass"}.get(len(head.group(1)), "cyan")
            return [pad + row for row in th.wrap_inline(head.group(2), self.width, tone, bold=True)]
        quote = re.match(r"^>\s?(.*)$", clean)
        if quote:
            bar = th.style(th.sym("bar"), "brass")
            return [f"{pad}{bar} {row}" for row in th.wrap_inline(quote.group(1), self.width - 2, "muted")]
        item = re.match(r"^(\s*)([-*+]|\d+[.)])\s+(.+)$", line)
        if item:
            nest = " " * min(8, len(item.group(1)))
            mark = item.group(2)
            if mark in "-*+" and th.color_mode != "none":
                mark = th.sym("bullet")
            lead = f"{pad}{nest}{th.style(mark, 'brass')} "
            hang = " " * visible_len(lead)
            rows = th.wrap_inline(item.group(3), self.width + self.indent - len(hang))
            return [(lead if n == 0 else hang) + row for n, row in enumerate(rows)]
        return [pad + row for row in th.wrap_inline(clean, self.width)]

    def _code(self, line: str) -> str:
        """Tone down whole-line comments; keep every character so code can be copied."""
        tone = "muted" if re.match(r"\s*(#|//|--\s|/\*)", line) else "cyan"
        return self.theme.style(line, tone)

    def _flush_table(self) -> list[str]:
        if not self.table:
            return []
        th = self.theme
        grid = [[c.strip() for c in re.split(r"(?<!\\)\|", row.strip()[1:-1])] for row in self.table]
        self.table = []
        head_rule = len(grid) > 1 and all(re.fullmatch(r":?-+:?", c) for c in grid[1] if c)
        if head_rule:
            del grid[1]
        cols = max(map(len, grid))
        grid = [row + [""] * (cols - len(row)) for row in grid]
        plain = lambda cell: "".join(t for t, _, _ in _inline_spans(th.safe(cell), "cream"))
        widths = [max(1, *(visible_len(plain(row[c])) for row in grid)) for c in range(cols)]
        room = max(cols * 4, self.width - 3 * (cols - 1))
        while sum(widths) > room:
            widths[widths.index(max(widths))] -= 1
        gap = th.style(f" {th.sym('bar')} ", "faint")
        out: list[str] = []
        for n, row in enumerate(grid):
            is_head = head_rule and n == 0
            cells = [th.wrap_inline(cell, widths[c], "brass" if is_head else "cream", bold=is_head)
                     for c, cell in enumerate(row)]
            for k in range(max(map(len, cells))):
                parts = [cell[k] if k < len(cell) else "" for cell in cells]
                out.append(self.pad + gap.join(t + " " * (widths[c] - visible_len(t))
                                               for c, t in enumerate(parts)).rstrip())
            if is_head:
                line = th.sym("rule")
                out.append(self.pad + th.style(f"{line}{line}{line}".join(line * w for w in widths), "faint"))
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
        return f"  {th.spinner()} {th.dot().join(parts)}"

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
