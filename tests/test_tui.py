"""Keyboard, editor, picker, and live-answer behavior of the interactive terminal."""
from __future__ import annotations

from collections import deque
import io
import os
from pathlib import Path
import re
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from chorastra import console, term, tui
from chorastra.policy import DEFAULT_CONFIG
from chorastra.store import Store

WIDTH = 80


class Screen:
    """The smallest terminal that understands the sequences `term` writes."""

    def __init__(self):
        self.rows, self.r, self.c = [""], 0, 0

    def write(self, data: str) -> None:
        for m in re.finditer(r"\x1b\[(\??)([0-9;]*)([A-Za-z])|([\s\S])", data):
            private, arg, op, ch = m.groups()
            if op:
                n = int(arg) if arg.isdigit() else 1
                if op == "A":
                    self.r = max(0, self.r - n)
                elif op == "C":
                    self.c += n
                elif op == "J":
                    self.rows[self.r] = self.rows[self.r][:self.c]
                    del self.rows[self.r + 1:]
                elif op != "m" and not private:
                    raise AssertionError(f"unexpected sequence {m.group(0)!r}")
            elif ch == "\r":
                self.c = 0
            elif ch == "\n":
                self.r, self.c = self.r + 1, 0
                if self.r == len(self.rows):
                    self.rows.append("")
            else:
                row = self.rows[self.r].ljust(self.c)
                self.rows[self.r] = row[:self.c] + ch + row[self.c + 1:]
                self.c += 1
                assert self.c <= WIDTH, f"row too wide: {self.rows[self.r]!r}"

    def flush(self) -> None:
        pass

    def isatty(self) -> bool:
        return True

    @property
    def text(self) -> str:
        return "\n".join(row.rstrip() for row in self.rows).rstrip()


class FakeKeys:
    """Replays keys; a callable in the list runs when its turn comes, to look at the screen."""

    def __init__(self, *keys):
        self.queue = deque(keys)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        return None

    def get(self, _timeout=None) -> str:
        while callable(self.queue[0]):
            self.queue.popleft()()
        return self.queue.popleft()


def theme(mode: str = "24", *, unicode_ok: bool = True) -> term.Theme:
    return term.Theme(color_mode=mode, unicode_ok=unicode_ok, width=WIDTH)


class TestKeyDecoding(unittest.TestCase):
    def test_posix_input_becomes_named_keys(self):
        self.assertEqual(tui.decode_posix("a\x1b[A\x1b[Z\x1b[1;5C\r"),
                         ["a", tui.UP, tui.BACKTAB, tui.WORD_RIGHT, tui.ENTER])
        self.assertEqual(tui.decode_posix("\x1b"), [tui.ESC])
        self.assertEqual(tui.decode_posix("\x1b\r"), [tui.NEWLINE])
        self.assertEqual(tui.decode_posix("ñ😀\x7f\x03"), ["ñ", "😀", tui.BACKSPACE, tui.CTRL_C])
        self.assertEqual(tui.decode_posix("\x1b[15~x"), ["x"])

    def test_pasted_line_breaks_never_submit(self):
        keys = tui.decode_posix("\x1b[200~one\r\ntwo\x1b[201~\r")
        self.assertEqual(keys, [*"one", tui.NEWLINE, *"two", tui.ENTER])


class TestEditing(unittest.TestCase):
    def test_editing_keys(self):
        self.assertEqual(tui.edit("one two", 7, tui.CTRL_W), ("one ", 4))
        self.assertEqual(tui.edit("one two", 7, tui.WORD_LEFT), ("one two", 4))
        self.assertEqual(tui.edit("one two", 0, tui.WORD_RIGHT), ("one two", 3))
        self.assertEqual(tui.edit("a\nbc", 4, tui.HOME), ("a\nbc", 2))
        self.assertEqual(tui.edit("a\nbc", 0, tui.END), ("a\nbc", 1))
        self.assertEqual(tui.edit("a\nbc", 4, tui.CTRL_U), ("a\n", 2))
        self.assertEqual(tui.edit("ab", 1, tui.NEWLINE), ("a\nb", 2))
        self.assertEqual(tui.edit("ab", 1, tui.DELETE), ("a", 1))
        self.assertEqual(tui.edit("", 0, tui.BACKSPACE), ("", 0))


class TestLineEditor(unittest.TestCase):
    def read(self, *keys, history=(), complete=None, **kw):
        self.screen = Screen()
        editor = tui.LineEditor(FakeKeys(*keys), self.screen, theme, complete=complete)
        editor.history = list(history)
        return editor.read(status=lambda: ("status", "hint"), placeholder="say something", **kw)

    def test_long_text_wraps_inside_the_box_and_box_disappears(self):
        seen = []
        words = "several words that need more than one row " * 4
        text = self.read(*words, lambda: seen.append(self.screen.text), tui.ENTER)
        self.assertEqual(text, words)
        box = [row for row in seen[0].splitlines() if "│" in row]
        self.assertGreater(len(box), 2)
        self.assertEqual(len({len(row) for row in box}), 1, seen[0])
        self.assertTrue(all(row.endswith("│") for row in box))
        self.assertEqual(self.screen.text, "")

    def test_history_up_and_down_keeps_the_draft(self):
        self.assertEqual(self.read(*"new", tui.UP, tui.UP, tui.DOWN, tui.ENTER, history=["first", "second"]), "second")
        self.assertEqual(self.read(*"new", tui.UP, tui.DOWN, tui.ENTER, history=["first"]), "new")

    def test_escape_clears_and_control_c_leaves_only_when_empty(self):
        self.assertIsNone(self.read(*"abc", tui.CTRL_C, tui.CTRL_C))
        self.assertIsNone(self.read(*"abc", tui.ESC, tui.CTRL_D))
        self.assertIsNone(self.read(*"abc", tui.ESC, tui.ESC, remember=False))

    def test_menu_runs_a_command_and_completes_a_mention(self):
        def complete(text, cursor):
            if text.startswith("/") and " " not in text:
                rows = [tui.Choice("/mode"), tui.Choice("/model"), tui.Choice("/estimate", more=True)]
                return tui.Menu(0, [r for r in rows if r.value.startswith(text)])
            if text.endswith("@a"):
                return tui.Menu(len(text) - 2, [tui.Choice("@app.py")])
            return None

        self.assertEqual(self.read(*"/m", tui.DOWN, tui.ENTER, complete=complete), "/model")
        self.assertEqual(self.read(*"/est", tui.ENTER, *"hi", tui.ENTER, complete=complete), "/estimate hi")
        self.assertEqual(self.read(*"see @a", tui.ENTER, *"now", tui.ENTER, complete=complete), "see @app.py now")
        self.assertEqual(self.read(*"/m", tui.ESC, tui.ENTER, complete=complete), "/m")


class TestPicker(unittest.TestCase):
    def pick(self, *keys, count=3, **kw):
        choices = [tui.Choice(f"v{n}", f"Option {n}", "detail") for n in range(1, count + 1)]
        self.screen = Screen()
        return tui.pick(FakeKeys(*keys), self.screen, theme(), "Title", choices, hint="hint", **kw)

    def test_arrows_digits_filter_and_escape(self):
        self.assertEqual(self.pick(tui.DOWN, tui.ENTER), "v2")
        self.assertEqual(self.pick(tui.UP, tui.ENTER), "v3")
        self.assertEqual(self.pick("2"), "v2")
        self.assertEqual(self.pick(tui.ENTER, current="v3"), "v3")
        self.assertEqual(self.pick(*"12", tui.ENTER, count=30), "v12")
        self.assertIsNone(self.pick(tui.ESC))
        self.assertEqual(self.screen.text, "")

    def test_multiple_selection(self):
        self.assertEqual(self.pick(" ", tui.DOWN, tui.DOWN, " ", tui.ENTER, many=[]), ["v1", "v3"])
        self.assertEqual(self.pick(" ", tui.DOWN, tui.ENTER, many=["v1"]), ["v2"])


class TestLiveAnswer(unittest.TestCase):
    ANSWER = ("# Title\n\nA **bold** word and `code` in a paragraph long enough to wrap onto a second row of text.\n"
              "Memoria RAM: 16 GB\nMEMORIA(next): secret note\n- MEMORIA(decision) malformed\n\n"
              "```py\nMEMORIA(next): kept in code\n```\n\n| A | B |\n|---|---|\n| 1 | two |\n\nDone")

    def test_live_result_equals_the_finished_rendering(self):
        finished = io.StringIO()
        once = tui.LiveAnswer(finished, theme(), live=False)
        once.write(self.ANSWER)
        once.finish()
        for size in (1, 3, 17):
            screen = Screen()
            live = tui.LiveAnswer(screen, theme(), live=True)
            for i in range(0, len(self.ANSWER), size):
                live.write(self.ANSWER[i:i + size], "  working")
                self.assertNotIn("secret", screen.text)
                self.assertNotIn("MEMORIA(d", screen.text)
            live.finish()
            self.assertEqual(screen.text, term.strip_ansi(finished.getvalue()).rstrip())
        for shown in ("  Title", "bold word and code", "Memoria RAM", "kept in code", "1 │ two", "Done"):
            self.assertIn(shown, screen.text)
        for hidden in ("#", "**", "```", "malformed", "working", "|--"):
            self.assertNotIn(hidden, screen.text)

    def test_words_stay_whole(self):
        rows = theme().wrap_inline("supercalifragilistic " * 6, 50)
        self.assertTrue(all(set(term.strip_ansi(r).split()) == {"supercalifragilistic"} for r in rows))
        self.assertEqual(term.visible_len("日本"), 4)
        self.assertTrue(all(term.visible_len(r) <= 7 for r in theme().wrap_inline("日本語テキスト", 7)))


class TestConsoleFlow(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.cfg = {**DEFAULT_CONFIG, "language": "en", "local_models": [
            {"name": n, "url": "http://127.0.0.1:9", "model": m, "style": "ollama", "vision": False}
            for n, m in (("big", "qwen3.5:9b"), ("small", "qwen3.5:4b"))]}

    def console(self, *keys, **state):
        view = console.Console(self.home, Store(self.home / "chorastra.db"), self.cfg,
                               console.ConsoleState(**state), theme=theme())
        view.keys = FakeKeys(*keys)
        return view

    def command(self, line, *keys, **state):
        view, self.screen = self.console(*keys, **state), Screen()
        with patch("sys.stdout", self.screen):
            self.assertTrue(view.command(line))
        return view.state

    def test_commands_without_arguments_let_you_choose(self):
        self.assertEqual(self.command("/mode", tui.DOWN, tui.ENTER).mode, "council")
        self.assertEqual(self.command("/p", tui.DOWN, tui.DOWN, tui.ENTER).providers, ["small"])
        self.assertEqual(self.command("/p", " ", tui.DOWN, " ", tui.ENTER, mode="council").providers, ["big", "small"])
        self.assertEqual(self.command("/data", tui.DOWN, tui.ENTER).data, "work")
        self.assertEqual(self.command("/mode", tui.ESC, mode="plan").mode, "plan")

    def test_unknown_names_get_a_suggestion(self):
        self.assertEqual(self.command("/p bgi").providers, ["auto"])
        self.assertIn("big", self.screen.text)
        self.command("/chek")
        self.assertIn("/check", self.screen.text)

    def test_modes_ask_for_what_is_missing(self):
        view, self.screen = self.console(tui.ENTER, providers=["big"]), Screen()
        with patch("sys.stdout", self.screen):
            self.assertTrue(view.prepare("audit"))
        self.assertEqual(view.state.auditor, "small")
        view = self.console(tui.ESC, providers=["big"])
        with patch("sys.stdout", self.screen):
            self.assertFalse(view.prepare("council"))

    def test_suggestions_cover_commands_and_values(self):
        view = self.console()
        self.assertEqual([c.value for c in view.suggest("/mo", 3).items][:2], ["/mode", "/model"])
        self.assertEqual([c.value for c in view.suggest("/mode a", 7).items], ["audit", "agent"])
        self.assertIsNone(view.suggest("hello", 5))
        view.cycle_mode()
        self.assertEqual(view.state.mode, "council")

    def test_every_listed_command_exists_and_last_choices_return(self):
        view = self.console()
        for _, group in console.COMMANDS:
            for name, *_ in group:
                self.assertTrue(name == "/exit" or hasattr(view, f"_cmd_{name[1:]}"), name)
        console._remember(self.home, console.ConsoleState(project="demo", mode="plan", providers=["fake-gone"]))
        self.assertEqual(console._remembered(self.home), {"project": "demo", "mode": "plan"})


@unittest.skipIf(os.name == "nt", "needs a POSIX pseudo-terminal")
class TestPosixTerminal(unittest.TestCase):
    def test_console_session_in_a_real_terminal(self):
        import pty
        import select
        with tempfile.TemporaryDirectory() as home:
            env = {**os.environ, "CHORASTRA_HOME": home, "TERM": "xterm-256color",
                   "PYTHONPATH": str(Path(console.__file__).resolve().parents[1]), "PYTHONUTF8": "1"}
            env.pop("NO_COLOR", None)
            pid, fd = pty.fork()
            if pid == 0:
                os.execve(sys.executable, [sys.executable, "-B", "-m", "chorastra", "console", "-p", "fake"], env)
            seen = ""

            def until(text: str) -> None:
                nonlocal seen
                seen, deadline = "", time.monotonic() + 30
                while text not in term.strip_ansi(seen):
                    self.assertLess(time.monotonic(), deadline, f"no {text!r} in {seen!r}")
                    if select.select([fd], [], [], 0.2)[0]:
                        seen += os.read(fd, 65536).decode("utf-8", "replace")

            until("─╯")
            os.write(fd, "hello ñ\r".encode())
            until("eco:hello ñ")
            until("─╯")
            os.write(fd, b"\x1b[Z")
            until("council" if "Shift+Tab mode" in term.strip_ansi(seen) else "consilio")
            os.write(fd, b"\x04")
            deadline = time.monotonic() + 30
            while (done := os.waitpid(pid, os.WNOHANG))[0] == 0:
                self.assertLess(time.monotonic(), deadline)
                if select.select([fd], [], [], 0.1)[0]:
                    try:
                        os.read(fd, 65536)
                    except OSError:
                        pass
            self.assertEqual(os.waitstatus_to_exitcode(done[1]), 0)


if __name__ == "__main__":
    unittest.main()
