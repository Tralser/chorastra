"""Parity and property tests for Rust terminal building blocks (`rust/src/tui/`, `term.rs`, `markdown.rs`).

Compares pure decoders, editor math, menu rendering, full LineEditor sessions, pickers, streaming Markdown/LiveAnswer,
and term extras against Python's `chorastra.tui` and `chorastra.term` using the debug-only `--tui-test` harness,
and verifies that `--tui-test` does NOT exist in `--release` binaries.
"""
from __future__ import annotations

import io
import json
import os
import random
import subprocess
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import memory, term, tui
from tests.test_rust_parity import ROOT
from tests.test_tui import FakeKeys, Screen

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


def make_theme(spec: dict) -> term.Theme:
    return term.Theme(color_mode=spec["color_mode"], unicode_ok=spec["unicode_ok"], width=spec["width"])


def render_screen(raw: str, width: int = 80) -> str:
    """Replay ANSI cursor sequences onto a virtual terminal screen matching tests.test_tui.Screen."""
    import tests.test_tui as test_tui_mod

    old = test_tui_mod.WIDTH
    test_tui_mod.WIDTH = max(width, 200)
    try:
        screen = Screen()
        screen.write(raw)
        return screen.text
    finally:
        test_tui_mod.WIDTH = old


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
class TestPureParity(unittest.TestCase):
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
        for sample, item in zip(samples, got, strict=True):
            self.assertEqual(item["keys"], tui.decode_posix(sample), f"sample={sample!r}")

    def test_random_edit_2000_steps(self):
        rng = random.Random(20261231)
        alphabet = ["a", "b", " ", "\n", "\t", "ñ", "é", "e\u0301", "日", "本", "😀"]
        keys = [
            "x", "ñ", "😀", " ", "\t", tui.NEWLINE, tui.TAB, tui.BACKSPACE, tui.DELETE,
            tui.LEFT, tui.RIGHT, tui.HOME, tui.END, tui.CTRL_U, tui.CTRL_W, tui.WORD_LEFT, tui.WORD_RIGHT,
            tui.RESIZE, tui.ESC,
        ]
        cases = []
        text, cursor = "", 0
        for _ in range(2000):
            if rng.random() < 0.15:
                text = "".join(rng.choice(alphabet) for _ in range(rng.randint(0, 24)))
                cursor = rng.randint(0, len(text))
            key = rng.choice(keys)
            cases.append((text, cursor, key))
            text, cursor = tui.edit(text, cursor, key)
        got = rust_tui({"op": "batch", "items": [{"op": "edit", "text": t, "cursor": c, "key": k} for t, c, k in cases]})["results"]
        for (t, c, k), item in zip(cases, got, strict=True):
            expected_t, expected_c = tui.edit(t, c, k)
            self.assertEqual((item["text"], item["cursor"]), (expected_t, expected_c), f"({t!r}, {c}, {k!r})")

    def test_random_rows_of_and_move_row_1500_cases(self):
        rng = random.Random(20270101)
        pieces = ["word", " ", "  ", "\n", "ñandú", "e\u0301", "日本語", "😀", "supercalifragilistic", "a"]
        cases = []
        for _ in range(1500):
            text = "".join(rng.choice(pieces) for _ in range(rng.randint(0, 12)))
            width = rng.choice([1, 2, 3, 5, 7, 10, 14, 25, 60])
            spans = tui._rows_of(text, width)
            cursor = rng.randint(0, len(text))
            step = rng.choice([-1, 1])
            cases.append((text, width, spans, cursor, step))
        batch_items = []
        for text, width, spans, cursor, step in cases:
            batch_items.append({"op": "rows_of", "text": text, "width": width})
            batch_items.append({"op": "move_row", "spans": [list(s) for s in spans], "cursor": cursor, "step": step})
        got = rust_tui({"op": "batch", "items": batch_items})["results"]
        for idx, (text, width, spans, cursor, step) in enumerate(cases):
            rust_rows = [tuple(p) for p in got[2 * idx]["rows"]]
            self.assertEqual(rust_rows, spans, f"rows_of({text!r}, {width})")
            self.assertEqual(got[2 * idx + 1]["cursor"], tui._move_row(spans, text, cursor, step), f"move_row({spans}, {cursor}, {step})")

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
        for req, item in zip(cases, got, strict=True):
            th = make_theme(req["theme"])
            choices = [tui.Choice(**c) for c in req["items"]]
            marks = set(req["marks"]) if req["marks"] is not None else None
            expected = tui._menu_rows(th, choices, req["index"], limit=req["limit"], width=req["width"], marks=marks)
            self.assertEqual(item["rows"], expected, f"theme={req['theme']} width={req['width']}")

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
        self.assertEqual(res["keys"], ["😀", tui.BACKTAB, tui.NEWLINE, tui.WORD_LEFT, tui.WORD_RIGHT, tui.RESIZE])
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
        self.assertEqual(r_paste["keys"], ["h", "i", tui.NEWLINE, "2", tui.ENTER])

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
        for req, item in zip(cases, got, strict=True):
            th = make_theme(req["theme"])
            self.assertEqual(item["boxed"], th.box(req["body"], title=req["title"], right=req["right"], indent=req["indent"], max_width=req["max_width"]))
            self.assertEqual(item["rule"], th.rule(req["rule_label"], indent=req["rule_indent"]))
            self.assertEqual(item["prop_bar"], th.prop_bar(req["prop_value"], req["prop_total"], cells=req["prop_cells"], tone=req["prop_tone"]))
            self.assertEqual(item["cursor_up"], term.cursor_up(req["up"]))
            self.assertEqual(item["cursor_right"], term.cursor_right(req["right_n"]))
            self.assertEqual(item["clear_screen"], th.clear_screen())
            self.assertEqual(item["stripped"], term.strip_ansi(req["ansi"]))


@unittest.skipUnless(DEBUG_RUST.is_file(), "Debug Rust binary is not built")
class TestInteractiveParity(unittest.TestCase):
    def _run_py_editor(self, req: dict) -> dict:
        th_spec = dict(req["theme"])
        lines = [req.get("lines", 24)]
        buf = io.StringIO()
        backtabs = [0]
        slash_items = [tui.Choice(**c) for c in req.get("slash_items", [])]
        mention_items = [tui.Choice(**c) for c in req.get("mention_items", [])]

        def complete(text: str, _cursor: int):
            if slash_items and text.startswith("/") and " " not in text:
                found = [c for c in slash_items if c.value.startswith(text)]
                return tui.Menu(0, found) if found else None
            if mention_items and "@" in text:
                pos = text.rfind("@")
                tail = text[pos:]
                if " " not in tail:
                    found = [c for c in mention_items if c.value.startswith(tail)]
                    return tui.Menu(pos, found) if found else None
            return None

        seq = []
        for step in req["keys"]:
            if isinstance(step, str):
                seq.append(step)
            elif isinstance(step, dict) and "resize" in step:
                w, h = step["resize"]

                def do_resize(w=w, h=h):
                    th_spec["width"] = w
                    lines[0] = h

                seq.append(do_resize)
                seq.append(tui.RESIZE)
        seq.extend([tui.CTRL_C, tui.CTRL_C])

        editor = tui.LineEditor(FakeKeys(*seq), buf, lambda: make_theme(th_spec), complete=complete)
        editor.history = list(req.get("history", []))
        status = tuple(req.get("status", ("status", "hint")))
        with patch("shutil.get_terminal_size", side_effect=lambda *_a, **_k: os.terminal_size((th_spec["width"], lines[0]))):
            res = editor.read(
                status=lambda: status,
                placeholder=req.get("placeholder", ""),
                on_backtab=lambda: backtabs.__setitem__(0, backtabs[0] + 1),
                remember=req.get("remember", True),
                text=req.get("initial", ""),
            )
        return {"result": res, "history": editor.history, "backtabs": backtabs[0], "stream": buf.getvalue()}

    def test_editor_handcrafted_and_200_random_sessions(self):
        slash = [{"value": "/mode"}, {"value": "/model"}, {"value": "/estimate", "more": True}]
        mentions = [{"value": "@app.py"}, {"value": "@añ.py"}]
        handcrafted = [
            # Long wrapping text + Unicode + emoji + combining marks
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 60}, "lines": 24,
             "keys": [*"several words ñandú 日本 😀 e\u0301 " * 4, tui.ENTER], "status": ["left", "right"], "placeholder": "ask"},
            # Resize mid-typing
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"typing a long prompt before resize ", {"resize": [36, 12]}, *"and after resize", {"resize": [90, 28]}, tui.ENTER],
             "status": ["st", "hint"]},
            # History up/down keeping draft
            {"theme": {"color_mode": "16", "unicode_ok": False, "width": 80}, "lines": 24,
             "history": ["first", "second"], "keys": [*"draft", tui.UP, tui.UP, tui.DOWN, tui.DOWN, tui.ENTER], "status": ["s", "h"]},
            # Menu completion, mention completion, Esc hiding menu, BackTab, Ctrl+L, Ctrl+C
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "slash_items": slash, "keys": [*"/m", tui.DOWN, tui.ENTER], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "slash_items": slash, "keys": [*"/est", tui.ENTER, *"hi", tui.ENTER], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "mention_items": mentions, "keys": [*"see @a", tui.ENTER, *"now", tui.ENTER], "status": ["s", "h"]},
            {"theme": {"color_mode": "none", "unicode_ok": False, "width": 70}, "lines": 24,
             "slash_items": slash, "keys": [*"/m", tui.ESC, tui.BACKTAB, tui.ENTER], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"abc", tui.CTRL_C, tui.CTRL_C], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"abc", tui.ESC, tui.ESC], "remember": False, "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [tui.CTRL_D], "status": ["s", "h"]},
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"abc", tui.CTRL_L], "status": ["s", "h"]},
            # Pasted multiline text does not submit until Enter
            {"theme": {"color_mode": "24", "unicode_ok": True, "width": 80}, "lines": 24,
             "keys": [*"line 1", tui.NEWLINE, *"line 2", tui.UP, tui.HOME, *"X", tui.ENTER], "status": ["s", "h"]},
        ]
        rng = random.Random(20270103)
        key_pool = [
            "a", " ", "ñ", "日", "😀", tui.NEWLINE, tui.BACKSPACE, tui.DELETE, tui.LEFT, tui.RIGHT,
            tui.UP, tui.DOWN, tui.HOME, tui.END, tui.CTRL_U, tui.CTRL_W, tui.WORD_LEFT, tui.WORD_RIGHT,
            tui.BACKTAB, tui.ESC, tui.TAB,
        ]
        for _ in range(200):
            seq = [rng.choice(key_pool) for _ in range(rng.randint(5, 25))]
            seq.extend(rng.choice([[tui.ENTER, tui.CTRL_C, tui.CTRL_C], [tui.CTRL_D, tui.CTRL_C, tui.CTRL_C], [tui.CTRL_L]]))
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
        for idx, (req, rust_res) in enumerate(zip(reqs, got, strict=True)):
            py_res = self._run_py_editor(req)
            self.assertEqual(rust_res["result"], py_res["result"], f"case {idx} result mismatch")
            self.assertEqual(rust_res["history"], py_res["history"], f"case {idx} history mismatch")
            self.assertEqual(rust_res["backtabs"], py_res["backtabs"], f"case {idx} backtabs mismatch")
            self.assertEqual(rust_res["stream"], py_res["stream"], f"case {idx} ANSI stream mismatch")

    def test_picker_parity_single_multi_filter_digits_and_escape(self):
        small = [{"value": f"v{n}", "label": f"Option {n}", "detail": f"det {n}"} for n in range(1, 4)]
        large = [{"value": f"v{n}", "label": f"Opción {n}", "detail": "tamaño" if n == 12 else "other"} for n in range(1, 25)]
        cases = [
            {"choices": small, "keys": [tui.DOWN, tui.ENTER]},
            {"choices": small, "keys": [tui.UP, tui.ENTER]},
            {"choices": small, "keys": ["2"]},
            {"choices": small, "keys": ["9", tui.ENTER]},
            {"choices": small, "keys": [tui.ENTER], "current": "v3"},
            {"choices": small, "keys": [tui.ESC]},
            {"choices": small, "keys": [" ", tui.DOWN, tui.DOWN, " ", tui.ENTER], "many": []},
            {"choices": small, "keys": [" ", tui.DOWN, tui.ENTER], "many": ["v1"]},
            {"choices": large, "keys": [*"12", tui.ENTER]},
            {"choices": large, "keys": [*"TAMA", tui.BACKSPACE, *"AÑO", tui.ENTER]},
            {"choices": large, "keys": [*"zzz", tui.BACKSPACE, tui.BACKSPACE, tui.BACKSPACE, tui.DOWN, tui.ENTER]},
            {"choices": large, "keys": [tui.CTRL_C], "theme": {"color_mode": "none", "unicode_ok": False, "width": 50}},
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
        for idx, (req, rust_res) in enumerate(zip(reqs, got, strict=True)):
            buf = io.StringIO()
            th = make_theme(req["theme"])
            choices = [tui.Choice(**c) for c in req["choices"]]
            with patch("shutil.get_terminal_size", return_value=os.terminal_size((req["theme"]["width"], req["lines"]))):
                py_val = tui.pick(
                    FakeKeys(*req["keys"], tui.CTRL_D), buf, th, req["title"], choices,
                    hint=req["hint"], current=req["current"], many=req["many"],
                )
            self.assertEqual(rust_res["result"], py_val, f"picker case {idx}")
            self.assertEqual(rust_res["stream"], buf.getvalue(), f"picker stream {idx}")

    def test_live_answer_random_chunking_matches_python_and_hides_memory(self):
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
            th = make_theme(th_spec)
            # Non-live Python reference.
            py_once = io.StringIO()
            once = tui.LiveAnswer(py_once, th, live=False)
            once.write(answer)
            once.finish()
            expected_plain = term.strip_ansi(py_once.getvalue()).rstrip()

            # Compare non-live Rust byte-for-byte with Python.
            rust_once = rust_tui({"op": "live_answer", "theme": th_spec, "live": False, "indent": 2, "lines": 24,
                                  "chunks": [{"chunk": answer, "status": ""}]})
            self.assertEqual(rust_once["stream"], py_once.getvalue(), f"non-live mismatch for {color_mode}/{unicode_ok}")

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
                    shown = render_screen(frame, width=80)
                    self.assertNotIn("hidden secret", shown, f"memory leaked at chunk in run {idx}")
                    self.assertNotIn("hidden bullet", shown, f"bullet memory leaked in run {idx}")
                self.assertEqual(render_screen(res["stream"], width=80), expected_plain, f"final screen mismatch in run {idx}")

        # Verify character-by-character MEMORIA(...) never flashes partial prefixes AND matches Python live stream.
        th_spec = {"color_mode": "24", "unicode_ok": True, "width": 80}
        th = make_theme(th_spec)
        prefix_chunks = ["Hello\n", "  - **M", "EM", "ORIA", "(", "next): secret\n", "World"]
        py_live_buf = io.StringIO()
        py_live = tui.LiveAnswer(py_live_buf, th, live=True)
        with patch("shutil.get_terminal_size", return_value=os.terminal_size((80, 24))):
            for piece in prefix_chunks:
                py_live.write(piece, "  working")
            py_live.finish()
        rust_live = rust_tui({
            "op": "live_answer",
            "theme": th_spec,
            "live": True,
            "indent": 2,
            "lines": 24,
            "chunks": [{"chunk": piece, "status": "  working"} for piece in prefix_chunks],
            "capture_frames": True,
        })
        self.assertEqual(rust_live["stream"], py_live_buf.getvalue(), "live ANSI stream mismatch with Python")
        for frame in rust_live["frames"]:
            shown = render_screen(frame, width=80)
            self.assertNotIn("MEM", shown, "partial MEMORIA prefix flashed during streaming")

        # Compare is_memory_line and may_be_memory directly across edge cases.
        probes = [
            "", "  ", "M", "ME", "MEM", "MEMORIA", "MEMORIA(", "MEMORIA (next", "MEMORIA(next): x",
            "  - **MEM", "  - **MEMORIA(decision)**: x", "Memoria RAM: 16 GB", "Hello world", "> `MEM",
        ]
        mem_got = rust_tui({"op": "batch", "items": [{"op": "memory_check", "line": p} for p in probes]})["results"]
        for probe, got_item in zip(probes, mem_got, strict=True):
            self.assertEqual(got_item["is_memory"], memory.is_memory_line(probe), f"is_memory mismatch for {probe!r}")
            self.assertEqual(got_item["may_be_memory"], tui._may_be_memory(probe), f"may_be_memory mismatch for {probe!r}")

        # Verify pure markdown without memory lines AND MarkdownView.preview inside fences/tables match Python.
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
        py_view = term.MarkdownView(th, indent=2)
        py_fed, py_prev = [], []
        for step in steps:
            if "feed" in step:
                py_fed.append(py_view.feed(step["feed"]))
            else:
                py_prev.append(py_view.preview(step["preview"]))
        py_closed = py_view.close()
        self.assertEqual(md_res["fed"], py_fed)
        self.assertEqual(md_res["previews"], py_prev)
        self.assertEqual(md_res["closed"], py_closed)
        self.assertEqual(md_res["render"], th.markdown(clean_md))


if __name__ == "__main__":
    unittest.main()
