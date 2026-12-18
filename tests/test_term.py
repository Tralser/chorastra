"""Tests for synodia.term: colors, symbols, bars, truncation, tables, and fallbacks."""
import io
import unittest

from synodia import term


class FakeStream(io.StringIO):
    def __init__(self, *, tty: bool = True, encoding: str = "utf-8"):
        super().__init__()
        self._tty = tty
        self._encoding = encoding

    @property
    def encoding(self):
        return self._encoding

    def isatty(self):
        return self._tty


class TestColorAndEncodingDetection(unittest.TestCase):
    def test_no_color_when_not_tty_unless_forced(self):
        pipe = FakeStream(tty=False)
        self.assertEqual(term.detect_color_mode(pipe, env={}), "none")
        self.assertEqual(term.detect_color_mode(pipe, env={"FORCE_COLOR": "1"}), "16")
        self.assertEqual(
            term.detect_color_mode(pipe, env={"FORCE_COLOR": "1", "COLORTERM": "truecolor"}),
            "24",
        )

    def test_no_color_and_plain_always_disable_color(self):
        tty = FakeStream(tty=True)
        env = {"COLORTERM": "truecolor", "FORCE_COLOR": "1", "NO_COLOR": "1"}
        self.assertEqual(term.detect_color_mode(tty, env=env, vt_enabler=lambda _: True), "none")
        env2 = {"COLORTERM": "truecolor", "FORCE_COLOR": "1"}
        self.assertEqual(term.detect_color_mode(tty, env=env2, plain=True, vt_enabler=lambda _: True), "none")

    def test_truecolor_vs_16color_and_windows_vt_fallback(self):
        tty = FakeStream(tty=True)
        self.assertEqual(
            term.detect_color_mode(tty, env={"WT_SESSION": "abc"}, vt_enabler=lambda _: True),
            "24",
        )
        self.assertEqual(
            term.detect_color_mode(tty, env={"TERM_PROGRAM": "vscode"}, vt_enabler=lambda _: True),
            "24",
        )
        self.assertEqual(
            term.detect_color_mode(tty, env={}, vt_enabler=lambda _: True),
            "16",
        )
        # If Windows VT cannot be enabled on a classic console without FORCE_COLOR, fall back to no color.
        if term.os.name == "nt":
            self.assertEqual(
                term.detect_color_mode(tty, env={}, vt_enabler=lambda _: False),
                "none",
            )

    def test_unicode_detection_and_ascii_fallback(self):
        self.assertTrue(term.supports_unicode(FakeStream(encoding="utf-8")))
        self.assertFalse(term.supports_unicode(FakeStream(encoding="cp1252")))
        self.assertFalse(term.supports_unicode(FakeStream(encoding="ascii")))
        self.assertFalse(term.supports_unicode(FakeStream(encoding="cp437")))


class TestThemeRendering(unittest.TestCase):
    def test_24bit_and_16color_ansi_codes(self):
        t24 = term.Theme(color_mode="24", unicode_ok=True, width=80)
        s24 = t24.style("Synodia", "brass_bright", bold=True)
        self.assertIn("\x1b[1;38;2;240;176;70m", s24)
        self.assertTrue(s24.endswith("\x1b[0m"))
        self.assertEqual(term.strip_ansi(s24), "Synodia")

        t16 = term.Theme(color_mode="16", unicode_ok=True, width=80)
        s16 = t16.style("ready", "cyan")
        self.assertEqual(s16, "\x1b[96mready\x1b[0m")

        t0 = term.Theme(color_mode="none", unicode_ok=True, width=80)
        self.assertEqual(t0.style("Synodia", "brass_bright", bold=True), "Synodia")

    def test_symbols_unicode_and_ascii(self):
        tu = term.Theme(color_mode="none", unicode_ok=True, width=80)
        self.assertEqual(
            (tu.sym("brand"), tu.sym("paid"), tu.sym("local"), tu.sym("warn"), tu.sym("off"), tu.sym("error"), tu.sym("summary")),
            ("◉", "●", "○", "◐", "◌", "✗", "✦"),
        )
        ta = term.Theme(color_mode="none", unicode_ok=False, width=80)
        self.assertEqual(
            (ta.sym("brand"), ta.sym("paid"), ta.sym("local"), ta.sym("warn"), ta.sym("off"), ta.sym("error"), ta.sym("summary")),
            ("*", "*", "o", "~", "-", "x", "*"),
        )

    def test_quota_bars_tones_and_ascii_fallback(self):
        tu = term.Theme(color_mode="24", unicode_ok=True, width=80)
        # Always 10 cells wide in Unicode
        for pct in (0, 3, 15, 48, 84, 96, 100):
            raw = term.strip_ansi(tu.quota_bar(pct))
            self.assertEqual(len(raw), 10, f"pct={pct}: {raw!r}")
        # Tone thresholds: <5 red, <=15 amber, >15 cyan
        self.assertEqual(tu.quota_tone(3, reserve=5), "error")
        self.assertEqual(tu.quota_tone(12, reserve=5), "warn")
        self.assertEqual(tu.quota_tone(48, reserve=5), "cyan")
        # Numeric percentage always accompanies bar in quota_meter
        meter = term.strip_ansi(tu.quota_meter(48))
        self.assertIn("48%", meter)
        self.assertIn("▐", meter)

        ta = term.Theme(color_mode="none", unicode_ok=False, width=80)
        self.assertEqual(ta.quota_bar(30), "[###-------]")
        self.assertEqual(ta.quota_meter(30), "[###-------]  30%")

    def test_truncation_respects_width_and_closes_ansi(self):
        t = term.Theme(color_mode="24", unicode_ok=True, width=80)
        styled = t.style("A very long line of text that must not wrap", "cyan")
        cut = t.truncate(styled, 15)
        self.assertEqual(term.visible_len(cut), 15)
        self.assertTrue(term.strip_ansi(cut).endswith("…"))
        # Closing reset must appear before ellipsis so color does not leak
        self.assertIn("\x1b[0m", cut)

        ta = term.Theme(color_mode="none", unicode_ok=False, width=80)
        self.assertEqual(ta.truncate("abcdefghijkl", 8), "abcde...")

    def test_header_section_item_summary_and_table_fit_80_and_120_cols(self):
        for width in (80, 120):
            t = term.Theme(color_mode="none", unicode_ok=True, width=width)
            lines = [
                t.header("health check", "0 tokens"),
                t.section("Paid plans"),
                t.item(t.icon("paid"), "Codex", t.quota_meter(48) + "  week · resets 20 Dec"),
                t.subitem(t.quota_meter(3) + "  5 h · resets 21:46"),
                t.summary("2 paid, 3 local ready · 1 warning"),
            ]
            lines.extend(
                t.table(
                    ["Provider", "Model", "Input", "Notes"],
                    [["codex", "gpt-5.4-codex", "12,340", "A very long note " * 8]],
                    aligns=["<", "<", ">", "<"],
                )
            )
            for line in lines:
                self.assertLessEqual(term.visible_len(line), width, f"Line exceeded {width}: {line!r}")

    def test_progress_clears_on_exit_and_is_silent_in_plain_or_pipe(self):
        tty = FakeStream(tty=True, encoding="utf-8")
        t = term.Theme(color_mode="24", unicode_ok=True, width=80, stream=tty)
        with term.Progress(t, stream=tty) as p:
            p.update("  ◐ Codex · working 3 s")
        out = tty.getvalue()
        self.assertIn("Codex", out)
        self.assertTrue(out.endswith("\r\x1b[2K"))

        pipe = FakeStream(tty=False, encoding="utf-8")
        tp = term.Theme(color_mode="none", unicode_ok=True, width=80, stream=pipe)
        with term.Progress(tp, stream=pipe) as p:
            p.update("  ◐ Codex · working 3 s")
        self.assertEqual(pipe.getvalue(), "")

        tty2 = FakeStream(tty=True, encoding="utf-8")
        tplain = term.Theme(color_mode="none", unicode_ok=True, width=80, stream=tty2, plain=True)
        with term.Progress(tplain, stream=tty2) as p:
            p.update("  ◐ Codex · working 3 s")
        self.assertEqual(tty2.getvalue(), "")


class TestCheckAndModelsPlanetarium(unittest.TestCase):
    def _seeded_store(self, temp_dir):
        import time
        from pathlib import Path
        from synodia.store import Store

        now = time.time()
        in_2h = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 7200))
        in_3d = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now + 3 * 86400))
        store = Store(Path(temp_dir) / "synodia.db")
        store.observe_quota("codex", "available", "codex app-server", window="Five Hour Limit Remaining", remaining=3.0, resets_at=in_2h)
        store.observe_quota("codex", "available", "codex app-server", window="Weekly Limit Remaining", remaining=48.0, resets_at=in_3d)
        store.observe_quota("agy", "available", "agy", scope="Gemini Models", window="Gemini Models / Five Hour Limit Remaining", remaining=96.0)
        store.observe_quota("agy", "available", "agy", scope="Gemini Models", window="Gemini Models / Weekly Limit Remaining", remaining=84.0, resets_at=in_3d)
        return store

    def test_check_and_models_fit_80_and_120_cols_plain_ascii_and_bilingual(self):
        import tempfile
        from synodia import health, models
        from synodia.policy import DEFAULT_CONFIG

        with tempfile.TemporaryDirectory() as tmp:
            store = self._seeded_store(tmp)
            for lang in ("en", "es"):
                cfg = {**DEFAULT_CONFIG, "language": lang}
                for width in (80, 120):
                    for unicode_ok in (True, False):
                        th = term.Theme(color_mode="none", unicode_ok=unicode_ok, width=width, plain=True)
                        chk, rc = health.render_check(store, cfg, inside=frozenset({"claude"}), theme=th)
                        self.assertEqual(rc, 0)
                        mod = models.render(models.overview(store, cfg), cfg, theme=th)
                        for out in (chk, mod):
                            self.assertNotIn("\x1b[", out)
                            self.assertNotIn("D13", out)
                            self.assertNotIn("Five Hour Limit Remaining", out)
                            self.assertNotIn("Weekly Limit Remaining", out)
                            self.assertNotIn("quick_check", out)
                            self.assertNotIn("AVISO", out)
                            if not unicode_ok:
                                out.encode("ascii" if lang == "en" else "cp1252")
                            for line in out.splitlines():
                                self.assertLessEqual(
                                    term.visible_len(line),
                                    width,
                                    f"lang={lang} width={width} unicode={unicode_ok} overflow: {line!r}",
                                )
                        if not unicode_ok:
                            self.assertIn("[", mod)
                        self.assertIn("3%", mod)
                        self.assertIn("48%", mod)
                        self.assertIn("96%", mod)
                        self.assertIn("84%", mod)
