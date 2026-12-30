"""The pieces of the console, asked one by one: keys, editor, menus, pickers, answers that arrive in parts and Markdown.

They are asked through `--tui-test`, which only the debug build has.
"""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import random
import re
import subprocess
import unittest
from pathlib import Path

from tests.test_rust_commands import ROOT

EXE = "chorastra.exe" if os.name == "nt" else "chorastra"
DEBUG_RUST = Path(os.environ.get("CHORASTRA_TUI_DEBUG") or (ROOT / "rust" / "target" / "debug" / EXE))
RELEASE_RUST = ROOT / "rust" / "target" / "release" / EXE


def rust_tui(payload: dict) -> dict:
    env = {**os.environ, "CHORASTRA_PYTHON": "no-such-python"}
    done = subprocess.run(
        [str(DEBUG_RUST), "--tui-test"],
        input=json.dumps(payload, ensure_ascii=False).encode("utf-8"),
        capture_output=True,
        env=env,
        timeout=60,
    )
    if done.returncode != 0:
        raise AssertionError(f"--tui-test failed ({done.returncode}): {done.stderr.decode('utf-8', 'replace')}")
    return json.loads(done.stdout.decode("utf-8"))


class Screen:
    """The smallest terminal that understands the sequences of the program."""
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
                assert self.c <= 200, f"row too wide: {self.rows[self.r]!r}"


def render_screen(raw: str) -> str:
    """What is left on the screen."""
    screen = Screen()
    screen.write(raw)
    return "\n".join(row.rstrip() for row in screen.rows).rstrip()


def strip_ansi(text: str) -> str:
    return re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text)


@unittest.skipUnless(RELEASE_RUST.is_file(), "Release Rust binary is not built")
class TestReleaseExcludesHarness(unittest.TestCase):
    def test_release_binary_does_not_expose_tui_test_mode(self):
        env = {**os.environ, "CHORASTRA_PYTHON": "no-such-python"}
        done = subprocess.run(
            [str(RELEASE_RUST), "--tui-test"],
            input=b'{"op":"decode_posix","data":"abc"}',
            capture_output=True,
            env=env,
            timeout=20,
        )
        self.assertNotEqual(done.returncode, 0, "--tui-test must not be compiled into release builds")
        self.assertNotIn(b'"keys"', done.stdout)


@unittest.skipUnless(DEBUG_RUST.is_file(), "Debug Rust binary is not built")
class TestPieces(unittest.TestCase):
    def test_random_decode_posix_2000_sequences(self):
        rng = random.Random(20261230)
        tokens = [
            "a", "Z", " ", "ñ", "á", "e\u0301", "日", "😀", "🎵",
            "\r", "\n", "\t", "\x7f", "\x08", "\x1b", "\x03", "\x04", "\x0c", "\x15", "\x17", "\x01", "\x05", "\x00", "\x07",
            "\x1b[A", "\x1b[B", "\x1b[C", "\x1b[D", "\x1b[H", "\x1b[F",
            "\x1bOA", "\x1bOB", "\x1bOC", "\x1bOD", "\x1bOH", "\x1bOF",
            "\x1b[1~", "\x1b[4~", "\x1b[3~", "\x1b[Z", "\x1b[1;5C", "\x1b[1;5D",
            "\x1b\r", "\x1b\n", "\x1bb", "\x1bf", "\x1b[15~", "\x1b[99;2u", "\x1b[", "\x1bO", "\x1bx",
            "\x1b[200~hello\r\nworld\tñ\x07\x1b[201~",
            "\x1b[200~unclosed\nline",
        ]
        samples = [
            "", "\x1b", "\x1b[A", "\x1b\r", "\x1b[200~a\r\nb\tc\x1b[201~\r",
            "a\x1b[15~b\x1b[Z\x1b[1;5C\x1b[1;5Dñ😀\x7f\x03",
        ]
        for _ in range(2000):
            samples.append("".join(rng.choice(tokens) for _ in range(rng.randint(1, 14))))
        got = rust_tui({"op": "batch", "items": [{"op": "decode_posix", "data": s} for s in samples]})["results"]
        support_expected.same_many(self, "all", [item["keys"] for item in got], samples)

    def test_random_edit_2000_steps(self):
        rng = random.Random(20261231)
        alphabet = ["a", "b", " ", "\n", "\t", "ñ", "é", "e\u0301", "日", "本", "😀"]
        keys = [
            "x", "ñ", "😀", " ", "\t", "<newline>", "<tab>", "<backspace>", "<delete>",
            "<left>", "<right>", "<home>", "<end>", "<ctrl-u>", "<ctrl-w>", "<word-left>", "<word-right>",
            "<resize>", "<esc>",
        ]
        cases = []
        for _ in range(2000):
            text = "".join(rng.choice(alphabet) for _ in range(rng.randint(0, 24)))
            cases.append((text, rng.randint(0, len(text)), rng.choice(keys)))
        got = rust_tui({"op": "batch", "items": [{"op": "edit", "text": t, "cursor": c, "key": k} for t, c, k in cases]})["results"]
        support_expected.same_many(self, "all", [(item["text"], item["cursor"]) for item in got], cases)

    def test_random_rows_of_and_move_row_1500_cases(self):
        rng = random.Random(20270101)
        pieces = ["word", " ", "  ", "\n", "ñandú", "e\u0301", "日本語", "😀", "supercalifragilistic", "a"]
        cases = []
        for _ in range(1500):
            text = "".join(rng.choice(pieces) for _ in range(rng.randint(0, 12)))
            width = rng.choice([1, 2, 3, 5, 7, 10, 14, 25, 60])
            cases.append((text, width, rng.randint(0, len(text)), rng.choice([-1, 1])))
        rows = [item["rows"] for item in rust_tui({"op": "batch", "items": [{"op": "rows_of", "text": text, "width": width} for text, width, _, _ in cases]})["results"]]
        moved = rust_tui({"op": "batch", "items": [{"op": "move_row", "spans": spans, "cursor": cursor, "step": step}
                                                   for spans, (_, _, cursor, step) in zip(rows, cases)]})["results"]
        support_expected.same_many(self, "all", [([tuple(span) for span in spans], item["cursor"]) for spans, item in zip(rows, moved)], cases)

    def test_random_menu_rows_500_cases(self):
        rng = random.Random(20270102)
        words = ["claude", "agy-claude", "Option ñ", "日本語モデル", "😀 fast", "very-long-provider-name-exceeding-half"]
        details = ["", "short", "detail with accents áéíóú and extra words to trigger truncation"]
        cases = []
        for _ in range(500):
            th_spec = {"color_mode": rng.choice(["24", "16", "none"]), "unicode_ok": rng.choice([True, False]), "width": rng.randint(24, 100)}
            n_items = rng.randint(0, 16)
            items = [
                {"value": f"v{k}", "label": rng.choice(["", rng.choice(words)]), "detail": rng.choice(details), "more": rng.choice([True, False])}
                for k in range(n_items)
            ]
            index = rng.randint(0, max(0, n_items - 1))
            limit = rng.randint(2, 10)
            width = rng.randint(20, th_spec["width"])
            marks = None if rng.random() < 0.5 else [f"v{k}" for k in range(n_items) if rng.random() < 0.4]
            cases.append({"op": "menu_rows", "theme": th_spec, "items": items, "index": index, "limit": limit, "width": width, "marks": marks})
        got = rust_tui({"op": "batch", "items": cases})["results"]
        support_expected.same_many(self, "all", [item["rows"] for item in got], cases)

    def test_windows_record_decoding_surrogates_dead_keys_and_paste(self):
        # UTF-16 surrogate pair for 😀 (0xD83D, 0xDE00), dead key (ch=0), Shift+Tab, Ctrl+Enter, Ctrl+Left/Right, Resize, paste.
        records = [
            {"type": "key", "down": True, "vk": 0xDE, "ch": 0, "state": 0},
            {"type": "key", "down": False, "vk": 0x41, "ch": ord("a"), "state": 0},
            {"type": "key", "down": True, "vk": 0, "ch": 0xD83D, "state": 0},
            {"type": "key", "down": True, "vk": 0, "ch": 0xDE00, "state": 0},
            {"type": "key", "down": True, "vk": 0x09, "ch": 9, "state": 0x0010},
            {"type": "key", "down": True, "vk": 0x0D, "ch": 13, "state": 0x0008},
            {"type": "key", "down": True, "vk": 0x25, "ch": 0, "state": 0x0008},
            {"type": "key", "down": True, "vk": 0x27, "ch": 0, "state": 0x0004},
            {"type": "resize"},
        ]
        res = rust_tui({"op": "windows_batch", "records": records})
        self.assertEqual(res["keys"], ["😀", "<backtab>", "<newline>", "<word-left>", "<word-right>", "<resize>"])
        self.assertIsNone(res["high"])

        # Surrogate split across two batches preserves high surrogate cleanly.
        r1 = rust_tui({"op": "windows_batch", "records": [{"type": "key", "down": True, "vk": 0, "ch": 0xD83D, "state": 0}]})
        self.assertEqual((r1["keys"], r1["high"]), ([], 0xD83D))
        r2 = rust_tui({"op": "windows_batch", "high": r1["high"], "records": [{"type": "key", "down": True, "vk": 0, "ch": 0xDE00, "state": 0}]})
        self.assertEqual((r2["keys"], r2["high"]), (["😀"], None))

        # Multi-line paste in one batch keeps internal line breaks as <newline>.
        pasted = [
            {"type": "key", "down": True, "vk": 0, "ch": ord("h"), "state": 0},
            {"type": "key", "down": True, "vk": 0, "ch": ord("i"), "state": 0},
            {"type": "key", "down": True, "vk": 0x0D, "ch": 13, "state": 0},
            {"type": "key", "down": True, "vk": 0, "ch": ord("2"), "state": 0},
            {"type": "key", "down": True, "vk": 0x0D, "ch": 13, "state": 0},
        ]
        r_paste = rust_tui({"op": "windows_batch", "records": pasted})
        self.assertEqual(r_paste["keys"], ["h", "i", "<newline>", "2", "<enter>"])

    def test_term_extras_box_rule_prop_bar_cursor_and_clear_screen(self):
        cases = []
        for color_mode in ("24", "16", "none"):
            for unicode_ok in (True, False):
                for width in (32, 80, 110):
                    cases.append({
                        "op": "term_extras",
                        "theme": {"color_mode": color_mode, "unicode_ok": unicode_ok, "width": width},
                        "body": ["short", "año 日本 😀 " + "x" * 90, ""],
                        "title": "Plan",
                        "right": "3/5",
                        "indent": 2,
                        "max_width": 86,
                        "border": "brass",
                        "title_tone": "brass_bright",
                        "right_tone": "muted",
                        "rule_label": "Section ñ",
                        "rule_indent": 2,
                        "rule_tone": "faint",
                        "prop_value": 37.5,
                        "prop_total": 100.0,
                        "prop_cells": 8,
                        "prop_tone": "cyan",
                        "up": 3,
                        "right_n": 7,
                        "ansi": "\x1b[1;38;2;90;210;198mhello\x1b[0m",
                    })
        got = rust_tui({"op": "batch", "items": cases})["results"]
        parts = ("rule", "prop_bar", "cursor_up", "cursor_right", "clear_screen", "stripped")
        support_expected.same(self, "all", [{part: item[part] for part in parts} for item in got])


@unittest.skipUnless(DEBUG_RUST.is_file(), "Debug Rust binary is not built")
class TestInteractive(unittest.TestCase):
    def test_editor_handcrafted_and_200_random_sessions(self):
        slash = [{"value": "/mode"}, {"value": "/model"}, {"value": "/estimate", "more": True}]
        mentions = [{"value": "@app.py"}, {"value": "@añ.py"}]
        handcrafted = [
            # Long wrapping text + Unicode + emoji + combining marks
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 60}, "lines": 24,
             "keys": [*"several words ñandú 日本 😀 e\u0301 " * 4, "<enter>"], "status": ["left", "right"], "placeholder": "ask"},
            # Resize mid-typing
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"typing a long prompt before resize ", {"resize": [36, 12]}, *"and after resize", {"resize": [90, 28]}, "<enter>"],
             "status": ["st", "hint"]},
            # History up/down keeping draft
            {"theme": {"color_mode": "16", "unicode_ok": False, "width": 80}, "lines": 24,
             "history": ["first", "second"], "keys": [*"draft", "<up>", "<up>", "<down>", "<down>", "<enter>"], "status": ["s", "h"]},
            # Menu completion, mention completion, Esc hiding menu, BackTab, Ctrl+L, Ctrl+C
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "slash_items": slash, "keys": [*"/m", "<down>", "<enter>"], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "slash_items": slash, "keys": [*"/est", "<enter>", *"hi", "<enter>"], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "mention_items": mentions, "keys": [*"see @a", "<enter>", *"now", "<enter>"], "status": ["s", "h"]},
            {"theme": {"color_mode": "none", "unicode_ok": False, "width": 70}, "lines": 24,
             "slash_items": slash, "keys": [*"/m", "<esc>", "<backtab>", "<enter>"], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"abc", "<ctrl-c>", "<ctrl-c>"], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"abc", "<esc>", "<esc>"], "remember": False, "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": ["<ctrl-d>"], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"abc", "<ctrl-l>"], "status": ["s", "h"]},
            # Pasted multiline text does not submit until Enter
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"line 1", "<newline>", *"line 2", "<up>", "<home>", *"X", "<enter>"], "status": ["s", "h"]},
        ]
        rng = random.Random(20270103)
        key_pool = [
            "a", " ", "ñ", "日", "😀", "<newline>", "<backspace>", "<delete>", "<left>", "<right>",
            "<up>", "<down>", "<home>", "<end>", "<ctrl-u>", "<ctrl-w>", "<word-left>", "<word-right>",
            "<backtab>", "<esc>", "<tab>",
        ]
        for _ in range(200):
            seq = [rng.choice(key_pool) for _ in range(rng.randint(5, 25))]
            seq.extend(rng.choice([["<enter>", "<ctrl-c>", "<ctrl-c>"], ["<ctrl-d>", "<ctrl-c>", "<ctrl-c>"], ["<ctrl-l>"]]))
            handcrafted.append({
                "theme": {"color_mode": rng.choice(["24", "16", "none"]), "unicode_ok": rng.choice([True, False]), "width": rng.choice([36, 60, 80, 105])},
                "lines": rng.choice([10, 18, 24]),
                "history": rng.sample(["one", "two\nlines", "ñandú"], rng.randint(0, 3)),
                "keys": seq,
                "status": ["left status", "right hint", *(["extra"] if rng.random() < 0.3 else [])],
                "placeholder": "write here",
                "remember": rng.choice([True, False]),
            })
        reqs = [{"op": "editor_run", **case} for case in handcrafted]
        got = rust_tui({"op": "batch", "items": reqs})["results"]
        parts = ("result", "history", "backtabs", "stream")
        support_expected.same_many(self, "all", [{part: res[part] for part in parts} for res in got], reqs)

    def test_picker_single_multi_filter_digits_and_escape(self):
        small = [{"value": f"v{n}", "label": f"Option {n}", "detail": f"det {n}"} for n in range(1, 4)]
        large = [{"value": f"v{n}", "label": f"Opción {n}", "detail": "tamaño" if n == 12 else "other"} for n in range(1, 25)]
        cases = [
            {"choices": small, "keys": ["<down>", "<enter>"]},
            {"choices": small, "keys": ["<up>", "<enter>"]},
            {"choices": small, "keys": ["2"]},
            {"choices": small, "keys": ["9", "<enter>"]},
            {"choices": small, "keys": ["<enter>"], "current": "v3"},
            {"choices": small, "keys": ["<esc>"]},
            {"choices": small, "keys": [" ", "<down>", "<down>", " ", "<enter>"], "many": []},
            {"choices": small, "keys": [" ", "<down>", "<enter>"], "many": ["v1"]},
            {"choices": large, "keys": [*"12", "<enter>"]},
            {"choices": large, "keys": [*"TAMA", "<backspace>", *"AÑO", "<enter>"]},
            {"choices": large, "keys": [*"zzz", "<backspace>", "<backspace>", "<backspace>", "<down>", "<enter>"]},
            {"choices": large, "keys": ["<ctrl-c>"], "theme": {"color_mode": "none", "unicode_ok": False, "width": 50}},
        ]
        reqs = [
            {
                "op": "pick_run",
                "theme": case.get("theme", {"color_mode": "24", "unicode_ok": True, "width": 80}),
                "lines": 24,
                "title": "Pick one",
                "hint": "arrows and enter",
                "choices": case["choices"],
                "keys": case["keys"],
                "current": case.get("current"),
                "many": case.get("many"),
            }
            for case in cases
        ]
        got = rust_tui({"op": "batch", "items": reqs})["results"]
        support_expected.same(self, "all", [(item["result"], item["stream"]) for item in got])

    def test_live_answer_random_chunking_hides_memory(self):
        answer = (
            "# Title ñ\n\n"
            "A **bold** word, `code`, and [link](https://example.org) with 日本語 😀 in a paragraph long enough to wrap.\n"
            "Memoria RAM: 16 GB\n"
            "MEMORIA(next): hidden secret line\n"
            "  - **MEMORIA(decision)**: hidden bullet\n"
            "- item one\n- item two\n\n"
            "> a quoted note\n\n"
            "---\n\n"
            "```py\n# comment line\nMEMORIA(next): visible inside fence\nprint('ok')\n```\n\n"
            "| A | B |\n|---|---|\n| 1 | two |\n\n"
            "Done"
        )
        rng = random.Random(20270104)
        for color_mode, unicode_ok in (("24", True), ("16", True), ("none", False)):
            th_spec = {"color_mode": color_mode, "unicode_ok": unicode_ok, "width": 80}
            got_once = rust_tui({"op": "live_answer", "theme": th_spec, "live": False, "indent": 2, "lines": 24,
                                  "chunks": [{"chunk": answer, "status": ""}]})
            once = support_expected.same(self, color_mode, got_once["stream"])
            expected_plain = strip_ansi(once).rstrip()

            # 50 random chunking schedules: verify exact final screen AND zero intermediate memory leaks.
            items = []
            for _ in range(50):
                cuts = sorted(rng.sample(range(1, len(answer)), rng.randint(4, min(40, len(answer) - 1))))
                bounds = [0, *cuts, len(answer)]
                chunks = [{"chunk": answer[a:b], "status": "  working"} for a, b in zip(bounds, bounds[1:])]
                items.append({"op": "live_answer", "theme": th_spec, "live": True, "indent": 2, "lines": 24,
                              "chunks": chunks, "capture_frames": True})
            results = rust_tui({"op": "batch", "items": items})["results"]
            for idx, res in enumerate(results):
                for frame in res["frames"]:
                    shown = render_screen(frame)
                    self.assertNotIn("hidden secret", shown, f"memory leaked at chunk in run {idx}")
                    self.assertNotIn("hidden bullet", shown, f"bullet memory leaked in run {idx}")
                self.assertEqual(render_screen(res["stream"]), expected_plain, f"final screen mismatch in run {idx}")

        # Verify character-by-character MEMORIA(...) never flashes partial prefixes.
        th_spec = {"color_mode": "24", "unicode_ok": True, "width": 80}
        prefix_chunks = ["Hello\n", "  - **M", "EM", "ORIA", "(", "next): secret\n", "World"]
        got_live = rust_tui({
            "op": "live_answer",
            "theme": th_spec,
            "live": True,
            "indent": 2,
            "lines": 24,
            "chunks": [{"chunk": piece, "status": "  working"} for piece in prefix_chunks],
            "capture_frames": True,
        })
        support_expected.same(self, "live", got_live["stream"])
        for frame in got_live["frames"]:
            shown = render_screen(frame)
            self.assertNotIn("MEM", shown, "partial MEMORIA prefix flashed during streaming")

        # Compare is_memory_line and may_be_memory directly across edge cases.
        probes = [
            "", "  ", "M", "ME", "MEM", "MEMORIA", "MEMORIA(", "MEMORIA (next", "MEMORIA(next): x",
            "  - **MEM", "  - **MEMORIA(decision)**: x", "Memoria RAM: 16 GB", "Hello world", "> `MEM",
        ]
        mem_got = rust_tui({"op": "batch", "items": [{"op": "memory_check", "line": p} for p in probes]})["results"]
        support_expected.same(self, "memory", [(item["is_memory"], item["may_be_memory"]) for item in mem_got])

        # Verify pure markdown without memory lines AND MarkdownView.preview inside fences/tables.
        clean_md = "# Heading\n\nParagraph with **bold** and `code`.\n\n```rs\nfn main() {}\n```\n\n| K | V |\n|---|---|\n| a | b |\n\nEnd"
        steps = [
            {"feed": "```py"},
            {"preview": "# inside fence not heading"},
            {"feed": "x = 1"},
            {"feed": "```"},
            {"feed": "| K | V |"},
            {"feed": "|---|---|"},
            {"preview": "| a | b |"},
            {"feed": "| a | b |"},
        ]
        md_res = rust_tui({
            "op": "markdown_view",
            "theme": th_spec,
            "indent": 2,
            "steps": steps,
            "render": clean_md,
        })
        support_expected.same(self, "markdown", {part: md_res[part] for part in ("fed", "previews", "closed", "render")})


if __name__ == "__main__":
    unittest.main()
