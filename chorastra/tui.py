"""Interactive terminal building blocks: keyboard input, line editor, pickers, and live answers (stdlib only).

Everything here draws a small region at the bottom of the terminal and leaves finished text in the normal
scrollback. Escape sequences come from `term`; this module never writes its own.
"""
from __future__ import annotations

from collections import deque
from dataclasses import dataclass, field
import os
import re
import shutil
import sys
import time
from typing import Callable, Sequence

from . import term
from .memory import is_memory_line

ENTER, ESC, TAB, BACKTAB = "<enter>", "<esc>", "<tab>", "<backtab>"
UP, DOWN, LEFT, RIGHT, HOME, END = "<up>", "<down>", "<left>", "<right>", "<home>", "<end>"
WORD_LEFT, WORD_RIGHT = "<word-left>", "<word-right>"
BACKSPACE, DELETE, NEWLINE, RESIZE = "<backspace>", "<delete>", "<newline>", "<resize>"
CTRL_C, CTRL_D, CTRL_L, CTRL_U, CTRL_W = "<ctrl-c>", "<ctrl-d>", "<ctrl-l>", "<ctrl-u>", "<ctrl-w>"

_CONTROL = {"\r": ENTER, "\n": NEWLINE, "\t": TAB, "\x7f": BACKSPACE, "\x08": BACKSPACE, term.ESCAPE: ESC, "\x03": CTRL_C,
            "\x04": CTRL_D, "\x0c": CTRL_L, "\x15": CTRL_U, "\x17": CTRL_W, "\x01": HOME, "\x05": END}
_ESCAPES = {"[A": UP, "[B": DOWN, "[C": RIGHT, "[D": LEFT, "[H": HOME, "[F": END, "OA": UP, "OB": DOWN, "OC": RIGHT,
            "OD": LEFT, "OH": HOME, "OF": END, "[1~": HOME, "[4~": END, "[3~": DELETE, "[Z": BACKTAB,
            "[1;5C": WORD_RIGHT, "[1;5D": WORD_LEFT, "\r": NEWLINE, "\n": NEWLINE, "b": WORD_LEFT, "f": WORD_RIGHT}
_PASTE_START, _PASTE_END = term.ESCAPE + "[200~", term.ESCAPE + "[201~"

_SEQUENCE_RE = re.compile(re.escape(term.ESCAPE) + r"(\[[0-9;]*[A-Za-z~]|O[A-Z]|[\r\nbf])")


def decode_posix(data: str) -> list[str]:
    """Translate raw terminal input into key names, keeping pasted line breaks as text."""
    keys: list[str] = []
    i = 0
    while i < len(data):
        if data.startswith(_PASTE_START, i):
            end = data.find(_PASTE_END, i)
            end = len(data) if end < 0 else end
            keys.extend(NEWLINE if ch in "\r\n" else ch
                        for ch in data[i + len(_PASTE_START):end].replace("\r\n", "\n") if ch in "\r\n\t" or ch >= " ")
            i = end + len(_PASTE_END)
            continue
        if data[i] == term.ESCAPE and i + 1 < len(data):
            m = _SEQUENCE_RE.match(data, i)
            if m:
                key = _ESCAPES.get(m.group(1))
                if key:
                    keys.append(key)
                i = m.end()
                continue
        ch = data[i]
        key = _CONTROL.get(ch, ch)
        if len(key) > 1 or key >= " ":
            keys.append(key)
        i += 1
    return keys


IDLE_REFRESH_S = 3.0            # how often the status rows are checked while nobody types


class _PosixKeys:
    """Read keys from a POSIX terminal in raw mode."""

    def __init__(self, stream):
        self.fd = sys.stdin.fileno()
        self.stream = stream
        self.queue: deque[str] = deque()
        self._saved = None

    def start(self, *, signals: bool) -> None:
        import termios
        self._saved = termios.tcgetattr(self.fd)
        mode = termios.tcgetattr(self.fd)
        mode[0] &= ~(termios.ICRNL | termios.IXON)
        mode[3] &= ~(termios.ICANON | termios.ECHO | termios.IEXTEN | (0 if signals else termios.ISIG))
        termios.tcsetattr(self.fd, termios.TCSADRAIN, mode)
        self.stream.write(term.PASTE_ON)
        self.stream.flush()

    def stop(self) -> None:
        import termios
        self.stream.write(term.PASTE_OFF)
        self.stream.flush()
        if self._saved is not None:
            termios.tcsetattr(self.fd, termios.TCSADRAIN, self._saved)
            self._saved = None

    def fill(self, timeout: float) -> None:
        import select
        if not select.select([self.fd], [], [], timeout)[0]:
            return
        raw = os.read(self.fd, 65536)
        if not raw:
            self.queue.append(CTRL_D)
            return
        # A paste, a split escape sequence, or a multi-byte character may arrive in several reads.
        while (raw.count(_PASTE_START.encode()) > raw.count(_PASTE_END.encode())
               or select.select([self.fd], [], [], 0.02)[0]):
            more = os.read(self.fd, 65536)
            if not more:
                break
            raw += more
        self.queue.extend(decode_posix(raw.decode("utf-8", "ignore")))


class _WindowsKeys:
    """Read key records from the Windows console, so Shift+Tab, Ctrl+Enter, and paste are unambiguous."""

    _VK = {0x25: LEFT, 0x26: UP, 0x27: RIGHT, 0x28: DOWN, 0x24: HOME, 0x23: END, 0x2E: DELETE}
    _CTRL, _SHIFT, _ALT = 0x000C, 0x0010, 0x0003

    def __init__(self, _stream):
        import ctypes
        from ctypes import wintypes

        class KeyEvent(ctypes.Structure):
            _fields_ = [("down", wintypes.BOOL), ("repeat", wintypes.WORD), ("vk", wintypes.WORD),
                        ("scan", wintypes.WORD), ("char", wintypes.WCHAR), ("state", wintypes.DWORD)]

        class Event(ctypes.Union):
            _fields_ = [("key", KeyEvent), ("raw", ctypes.c_byte * 16)]

        class Record(ctypes.Structure):
            _fields_ = [("type", wintypes.WORD), ("event", Event)]

        self._ct, self._wt = ctypes, wintypes
        self._records = Record * 256
        self._k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self._k32.GetStdHandle.restype = wintypes.HANDLE
        self._handle = wintypes.HANDLE(self._k32.GetStdHandle(-10))
        self._saved: int | None = None
        self._high = ""
        self.queue: deque[str] = deque()

    def start(self, *, signals: bool) -> None:
        mode = self._wt.DWORD()
        if not self._k32.GetConsoleMode(self._handle, self._ct.byref(mode)):
            raise OSError("no console input")
        self._saved = mode.value
        # ENABLE_WINDOW_INPUT plus, optionally, ENABLE_PROCESSED_INPUT (Ctrl+C as a signal).
        self._k32.SetConsoleMode(self._handle, 0x0080 | 0x0008 | (0x0001 if signals else 0))

    def stop(self) -> None:
        if self._saved is not None:
            self._k32.SetConsoleMode(self._handle, self._saved)
            self._saved = None

    def fill(self, timeout: float) -> None:
        if self._k32.WaitForSingleObject(self._handle, int(timeout * 1000)) != 0:
            return
        records, count = self._records(), self._wt.DWORD()
        if not self._k32.ReadConsoleInputW(self._handle, records, 256, self._ct.byref(count)):
            self.queue.append(CTRL_D)
            return
        keys: list[str] = []
        for rec in records[:count.value]:
            if rec.type == 4:
                keys.append(RESIZE)
            elif rec.type == 1 and rec.event.key.down:
                keys.extend(self._key(rec.event.key) * max(1, rec.event.key.repeat))
        # Text that arrives together with an Enter was pasted: keep its line breaks as text.
        pasted = sum(len(k) == 1 for k in keys) > 1
        last = len(keys) - 1
        self.queue.extend(NEWLINE if k == ENTER and pasted and n < last else k for n, k in enumerate(keys))

    def _key(self, ev) -> list[str]:
        ctrl, shift = ev.state & self._CTRL, ev.state & self._SHIFT
        if ev.vk == 0x09:
            return [BACKTAB if shift else TAB]
        if ev.vk == 0x0D:
            return [NEWLINE if ctrl or shift or ev.state & self._ALT else ENTER]
        if ev.vk in self._VK and ev.char == "\0":
            key = self._VK[ev.vk]
            return [{LEFT: WORD_LEFT, RIGHT: WORD_RIGHT}.get(key, key) if ctrl else key]
        ch = ev.char
        if ch == "\0":
            return []
        if "\ud800" <= ch <= "\udbff":
            self._high = ch
            return []
        if "\udc00" <= ch <= "\udfff":
            pair, self._high = self._high + ch, ""
            return [pair.encode("utf-16", "surrogatepass").decode("utf-16", "ignore")] if len(pair) == 2 else []
        key = _CONTROL.get(ch, ch)
        return [key] if len(key) > 1 or key >= " " else []


class Keys:
    """Keyboard reader shared by the editor, the pickers, and the live answer."""

    def __init__(self, stream=None):
        self._impl = (_WindowsKeys if os.name == "nt" else _PosixKeys)(stream or sys.stdout)

    def __enter__(self) -> "Keys":
        self._impl.start(signals=False)
        return self

    def __exit__(self, *_exc) -> None:
        self._impl.stop()

    def watch(self) -> "_Watch":
        """Listen for Esc while output is streaming; Ctrl+C stays a normal interrupt."""
        return _Watch(self._impl)

    def get(self, timeout: float | None = None) -> str:
        """Wait for the next key. With `timeout`, return "" when nothing was pressed in that many seconds."""
        end = None if timeout is None else time.monotonic() + timeout
        while not self._impl.queue:
            if end is not None and time.monotonic() >= end:
                return ""
            self._impl.fill(0.25)
        return self._impl.queue.popleft()


class _Watch:
    def __init__(self, impl):
        self._impl = impl

    def __enter__(self) -> "_Watch":
        self._impl.start(signals=True)
        return self

    def __exit__(self, *_exc) -> None:
        self._impl.stop()

    def escaped(self) -> bool:
        """Return True once Esc was pressed; keep any other typed text for the next prompt."""
        self._impl.fill(0)
        if ESC not in self._impl.queue:
            return False
        self._impl.queue.clear()
        return True


class Region:
    """A few rows at the end of the output that can be redrawn in place."""

    def __init__(self, stream):
        self.stream = stream
        self._row = 0
        self._open = False

    def draw(self, rows: Sequence[str], cursor: tuple[int, int] | None = None, above: Sequence[str] = ()) -> None:
        """Replace the region with `rows`, optionally leaving `above` as permanent text before it."""
        out = [term.HIDE_CURSOR, "\r", term.cursor_up(self._row), term.CLEAR_DOWN]
        out.extend(row + "\n" for row in above)
        out.append("\n".join(rows))
        self._row = max(0, len(rows) - 1)
        if cursor is not None:
            row, col = cursor
            out.extend(["\r", term.cursor_up(self._row - row), term.cursor_right(col), term.SHOW_CURSOR])
            self._row = row
        self._open = True
        self.stream.write("".join(out))
        self.stream.flush()

    def close(self, above: Sequence[str] = ()) -> None:
        """Erase the region, optionally leaving `above` as permanent text."""
        if self._open or above:
            self.draw([""], above=above)
            self.stream.write(term.SHOW_CURSOR)
            self.stream.flush()
        self._row, self._open = 0, False


@dataclass
class Choice:
    """One selectable row in a menu or picker."""

    value: str
    label: str = ""
    detail: str = ""
    more: bool = False              # the user still has to type something after it


@dataclass
class Menu:
    """Suggestions for the text between `start` and the cursor."""

    start: int
    items: list[Choice] = field(default_factory=list)


def _menu_rows(th: term.Theme, items: Sequence[Choice], index: int, *, limit: int, width: int,
               marks: set[str] | None = None) -> list[str]:
    first = max(0, min(index - limit // 2, len(items) - limit))
    shown = items[first:first + limit]
    label_w = min(max((term.visible_len(c.label or c.value) for c in shown), default=0), max(12, width // 2))
    rows = []
    for n, item in enumerate(shown, first):
        on = n == index
        mark = th.style(th.sym("chevron"), "brass_bright", bold=True) if on else " "
        check = ""
        if marks is not None:
            check = th.icon("paid" if item.value in marks else "off") + " "
        label = th.truncate(item.label or item.value, label_w)
        gap = " " * (label_w - term.visible_len(label) + 2)
        row = f"  {mark} {check}{th.style(label, 'brass_bright' if on else 'cream', bold=on)}{gap}"
        rows.append(th.truncate(row + th.style(item.detail, "muted"), width))
    if len(items) > limit:
        rows.append("    " + th.style(f"{index + 1}/{len(items)}", "faint"))
    return rows


class LineEditor:
    """Multi-line prompt in a rounded box with history, suggestions, and a status line."""

    def __init__(self, keys: Keys, stream, theme: Callable[[], term.Theme], *,
                 complete: Callable[[str, int], Menu | None] | None = None):
        self.keys = keys
        self.stream = stream
        self.theme = theme
        self.complete = complete or (lambda _text, _cursor: None)
        self.history: list[str] = []

    def read(self, *, status: Callable[[], tuple[str, ...]], placeholder: str = "",
             on_backtab: Callable[[], None] | None = None, remember: bool = True, text: str = "") -> str | None:
        """Return the submitted text, or None when the user leaves with Esc, Ctrl+C, or Ctrl+D on an empty prompt.

        `status` gives the left and right text under the box and any extra rows. While nobody types it is asked
        again every few seconds, and the screen is redrawn only when it changed."""
        cursor, pick, hidden = len(text), 0, False
        past, draft = len(self.history), ""
        region = Region(self.stream)
        with self.keys:
            while True:
                th = self.theme()
                menu = None if hidden else self.complete(text, cursor)
                items = menu.items if menu else []
                pick = min(pick, max(0, len(items) - 1))
                rows, spans, pos = self._layout(th, text, cursor, placeholder, shown := status(), items, pick)
                region.draw(rows, pos)
                while not (key := self.keys.get(IDLE_REFRESH_S)) and status() == shown:
                    pass
                if not key:
                    continue
                if key in (UP, DOWN) and items:
                    pick = (pick + (1 if key == DOWN else -1)) % len(items)
                    continue
                if key in (TAB, ENTER) and items:
                    item = items[pick]
                    if key == TAB or item.more or text[menu.start:cursor] != item.value:
                        stay = key == TAB or item.more or item.value.startswith("@")
                        text = text[:menu.start] + item.value + (" " if stay else "") + text[cursor:]
                        cursor, pick = menu.start + len(item.value) + stay, 0
                        if stay:
                            continue
                if key == ENTER:
                    if not text.strip():
                        continue
                    region.close()
                    if remember and (not self.history or self.history[-1] != text):
                        self.history.append(text)
                    return text
                hidden = False
                if key == ESC:
                    if items:
                        hidden = True
                    elif text:
                        text, cursor = "", 0
                    elif not remember:
                        region.close()
                        return None
                elif key in (CTRL_C, CTRL_D):
                    if not text or not remember:
                        region.close()
                        return None
                    if key == CTRL_C:
                        text, cursor = "", 0
                elif key == CTRL_L:
                    region.close()
                    return "/clear"
                elif key == BACKTAB:
                    if on_backtab:
                        on_backtab()
                elif key in (UP, DOWN):
                    step = -1 if key == UP else 1
                    moved = _move_row(spans, text, cursor, step)
                    if moved is not None:
                        cursor = moved
                    elif 0 <= past + step <= len(self.history):
                        if past == len(self.history):
                            draft = text
                        past += step
                        text = draft if past == len(self.history) else self.history[past]
                        cursor, hidden = len(text), True
                else:
                    text, cursor = edit(text, cursor, key)
                    pick = 0

    def _layout(self, th, text, cursor, placeholder, status, items, pick):
        width = min(th.width - 1, 100)
        inner = max(10, width - 8)
        spans = _rows_of(text, inner)
        row = next(n for n, (_, end) in enumerate(spans) if cursor <= end)
        size = shutil.get_terminal_size((80, 24)).lines
        limit = max(1, min(10, size - 6))
        first = max(0, min(row - limit // 2, len(spans) - limit))
        edge = "brass"
        line = th.sym("rule")
        out = ["  " + th.style(th.sym("box_tl") + line * (inner + 4) + th.sym("box_tr"), edge)]
        bar = th.style(th.sym("bar"), edge)
        for n, (start, end) in enumerate(spans[first:first + limit], first):
            lead = th.style(th.sym("chevron"), "brass_bright", bold=True) if n == 0 else " "
            body = th.safe(text[start:end])
            shown = th.style(body, "cream") if text else th.style(th.truncate(placeholder, inner), "faint")
            out.append(f"  {bar} {lead} {shown}{' ' * max(0, inner - term.visible_len(shown))} {bar}")
        out.append("  " + th.style(th.sym("box_bl") + line * (inner + 4) + th.sym("box_br"), edge))
        if items:
            out.extend(_menu_rows(th, items, pick, limit=max(2, min(8, size - len(out) - 2)), width=width))
        else:
            left, right, *below = status
            gap = width - 4 - term.visible_len(left) - term.visible_len(right)
            out.append(th.truncate(f"    {left}{' ' * gap}{right}" if gap >= 2 else f"    {left}", width))
            out.extend(th.truncate(f"    {row}", width) for row in below)
        col = 6 + term.visible_len(text[spans[row][0]:cursor])
        return out, spans, (1 + row - first, col)


def _rows_of(text: str, width: int) -> list[tuple[int, int]]:
    """Return the visual rows of a multi-line text as offsets."""
    rows, base = [], 0
    for line in text.split("\n"):
        rows.extend((base + a, base + b) for a, b in term.wrap_offsets(line, width))
        base += len(line) + 1
    return rows


def _move_row(spans, text: str, cursor: int, step: int) -> int | None:
    row = next(n for n, (_, end) in enumerate(spans) if cursor <= end)
    if not 0 <= row + step < len(spans):
        return None
    start, end = spans[row + step]
    return min(end, start + cursor - spans[row][0])


def edit(text: str, cursor: int, key: str) -> tuple[str, int]:
    """Apply one editing key and return the new text and cursor."""
    before, after = text[:cursor], text[cursor:]
    line_start = before.rfind("\n") + 1
    if key == NEWLINE:
        key = "\n"
    if len(key) == 1:
        return before + key + after, cursor + 1
    if key == TAB:
        return text, cursor
    if key == BACKSPACE:
        return before[:-1] + after, max(0, cursor - 1)
    if key == DELETE:
        return before + after[1:], cursor
    if key == LEFT:
        return text, max(0, cursor - 1)
    if key == RIGHT:
        return text, min(len(text), cursor + 1)
    if key == HOME:
        return text, line_start
    if key == END:
        stop = text.find("\n", cursor)
        return text, len(text) if stop < 0 else stop
    if key == CTRL_U:
        return before[:line_start] + after, line_start
    if key in (WORD_LEFT, CTRL_W):
        at = len(re.sub(r"\S*\s*$", "", before))
        return (before[:at] + after if key == CTRL_W else text), at
    if key == WORD_RIGHT:
        return text, cursor + len(re.match(r"\s*\S*", after).group(0))
    return text, cursor


def pick(keys: Keys, stream, th: term.Theme, title: str, choices: Sequence[Choice], *, hint: str,
         current: str | None = None, many: Sequence[str] | None = None) -> str | list[str] | None:
    """Let the user choose with the arrows. Returns the value, a list when `many` is given, or None on Esc."""
    index = next((n for n, c in enumerate(choices) if c.value == current), 0)
    marks = set(many) if many is not None else None
    query = ""
    region = Region(stream)
    width = min(th.width - 1, 100)
    with keys:
        while True:
            shown = [c for c in choices if query.casefold() in f"{c.label} {c.value} {c.detail}".casefold()]
            index = min(index, max(0, len(shown) - 1))
            limit = max(3, min(10, shutil.get_terminal_size((80, 24)).lines - 6))
            find = th.style(f"  {query}", "cyan") if query else ""
            rows = ["", f"  {th.style(title, 'brass', bold=True)}{find}",
                    *_menu_rows(th, shown, index, limit=limit, width=width, marks=marks),
                    "    " + th.style(th.truncate(hint, width - 4), "faint")]
            region.draw([th.truncate(row, width) for row in rows])
            key = keys.get()
            if key in (ESC, CTRL_C, CTRL_D):
                region.close()
                return None
            if key in (UP, DOWN) and shown:
                index = (index + (1 if key == DOWN else -1)) % len(shown)
            elif key == ENTER and shown:
                region.close()
                if marks is None:
                    return shown[index].value
                return [c.value for c in choices if c.value in marks] or [shown[index].value]
            elif key == " " and marks is not None and shown:
                marks ^= {shown[index].value}
            elif key == BACKSPACE:
                query = query[:-1]
            elif len(key) == 1 and key.isprintable():
                if key.isdigit() and not query and len(choices) < 10 and marks is None:
                    if 0 < int(key) <= len(shown):
                        region.close()
                        return shown[int(key) - 1].value
                elif len(choices) > 5:
                    query, index = query + key, 0


class LiveAnswer:
    """Write a streaming answer as formatted Markdown, hiding internal memory lines."""

    def __init__(self, stream, theme: term.Theme, *, live: bool, indent: int = 2):
        self.stream = stream
        self.live = live
        self.view = term.MarkdownView(theme, indent=indent)
        self.region = Region(stream)
        self.wrote = False
        self._partial = ""
        self._blank = 0

    def write(self, chunk: str, status: str = "") -> None:
        """Add received text; `status` is shown under the answer while it is live."""
        lines = (self._partial + chunk.replace("\r", "")).split("\n")
        self._partial = lines.pop()
        done = [row for line in lines if self.view.fence or not is_memory_line(line) for row in self.view.feed(line)]
        self._emit(done, status)

    def finish(self) -> None:
        """Write what is left and remove the live status."""
        rest, self._partial = self._partial, ""
        rows = self.view.feed(rest) if rest and (self.view.fence or not is_memory_line(rest)) else []
        self._emit(rows + self.view.close(), "")
        self.region.close()

    def _emit(self, rows: list[str], status: str) -> None:
        # Hold blank rows until more text arrives, so hidden lines never leave a gap.
        ready: list[str] = []
        for row in rows:
            if not term.strip_ansi(row).strip():
                self._blank += self.wrote or bool(ready)
                continue
            ready.extend([""] * min(1, self._blank) + [row])
            self._blank = 0
        self.wrote = self.wrote or bool(ready)
        if not self.live:
            if ready:
                self.stream.write("\n".join(ready) + "\n")
                self.stream.flush()
            return
        hide = not self.view.fence and _may_be_memory(self._partial)
        ahead = self.view.preview(self._partial) if self._partial.strip() and not hide else []
        room = max(3, shutil.get_terminal_size((80, 24)).lines - 4)
        ahead = ([""] if self._blank and ahead else []) + ahead[-room:]
        self.region.draw([*ahead, *(["", status] if status else [""])], above=ready)


def _may_be_memory(partial: str) -> bool:
    probe = partial.lstrip(" \t-*•_`>")
    return is_memory_line(partial) or not probe or "MEMORIA(".startswith(probe[:8]) or probe.startswith("MEMORIA (")
