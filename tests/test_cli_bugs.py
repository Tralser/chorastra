"""Regression tests for clean-install CLI bugs, localization, and settings command."""
from __future__ import annotations

import contextlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / "tests"))

from support_env import override_env

from chorastra import app, assistant, cli, handoff, health, memory, messages, models, orchestration, policy, term
from chorastra.store import Store


def _write_cfg(home: Path, lang: str = "en", **extra) -> dict:
    cfg = json.loads(json.dumps(policy.DEFAULT_CONFIG))
    cfg["language"] = lang
    cfg.update(extra)
    (home / "config.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")
    return cfg


def _run_cli(home: Path, argv: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with override_env("CHORASTRA_HOME", str(home)), \
            contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = cli.main(argv)
    return rc, out.getvalue(), err.getvalue()


class TestCliBugsRegression(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.home = Path(self._tmp.name)

    def test_01_partial_config_fills_safe_defaults_and_rejects_bad_types(self) -> None:
        (self.home / "config.json").write_text(
            json.dumps({
                "language": "en",
                "local_models": [
                    {"name": "ollama", "url": "http://127.0.0.1:11434", "model": "qwen3.5:9b", "style": "ollama", "vision": True}
                ],
            }),
            encoding="utf-8",
        )
        cfg = policy.load_config(self.home)
        self.assertIs(cfg["allow_commercial"], False)
        self.assertIs(cfg["auto_commercial"], False)
        self.assertIn("ollama", cfg["providers"])
        self.assertIn("codex", cfg["providers"])

        (self.home / "config.json").write_text("{broken", encoding="utf-8")
        with self.assertRaises(policy.PolicyError):
            policy.load_config(self.home)

    def test_02_estimate_works_when_paid_disabled_but_blocks_work_data(self) -> None:
        cases = (
            ("en", "paid usage is disabled", "estimated:", "unmeasured fixed cost", "does not allow 'work' data"),
            ("es", "el uso de pago está desactivado", "previsto:", "fijo sin medir", "no admite datos 'work'"),
        )
        for lang, disabled_msg, prefix, fixed_msg, work_msg in cases:
            with self.subTest(lang=lang):
                _write_cfg(self.home, lang, allow_commercial=False)
                rc, _, err = _run_cli(self.home, ["ask", "Explain Git worktrees", "-p", "codex", "--estimate"])
                flat = " ".join(err.split())
                self.assertEqual(rc, 0, err)
                self.assertIn(disabled_msg, flat.lower())
                self.assertIn(prefix, flat)
                self.assertIn("codex:", flat)
                self.assertIn(fixed_msg, flat)
                self.assertEqual(Store(self.home / "chorastra.db").query("SELECT count(*) n FROM tasks")[0]["n"], 0)

                rc_work, _, err_work = _run_cli(self.home, ["ask", "Internal doc", "-p", "codex", "--data", "work", "--estimate"])
                self.assertEqual(rc_work, 2)
                self.assertIn(work_msg, " ".join(err_work.split()))

    def test_03_context_accepts_find_flag_and_positional(self) -> None:
        _write_cfg(self.home, "en")
        repo = self.home / "repo"
        repo.mkdir()
        (repo / "sample.py").write_text("def alpha_beta():\n    return 1\n", encoding="utf-8")
        for args in (["init", "-q"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]):
            subprocess.run(["git", "-C", str(repo), *args], check=True, stdin=subprocess.DEVNULL)

        rc1, out1, err1 = _run_cli(self.home, ["context", "--find", "alpha_beta", "--repo", str(repo)])
        self.assertEqual(rc1, 0, err1)
        self.assertIn("sample.py:1-2", out1)

        rc2, out2, err2 = _run_cli(self.home, ["context", "alpha_beta", "--repo", str(repo)])
        self.assertEqual(rc2, 0, err2)
        self.assertIn("sample.py:1-2", out2)

        rc3, _, err3 = _run_cli(self.home, ["context", "--repo", str(repo)])
        self.assertEqual(rc3, 2)
        self.assertIn("chorastra context auto", err3)

    def test_04_cancel_missing_task_returns_nonzero(self) -> None:
        _write_cfg(self.home, "en")
        rc, out, _ = _run_cli(self.home, ["cancel", "T-nonexistent"])
        self.assertEqual(rc, 2)
        self.assertIn("task not found", out)

    def test_05_and_06_models_and_check_coherence_alignment_and_80_cols(self) -> None:
        cfg_en = _write_cfg(self.home, "en", allow_commercial=False)
        rows = [
            {"provider": "codex", "family": "codex", "installed": True, "default_model": "elección del cliente", "windows": [], "note": None, "fixed": None},
            {"provider": "claude", "family": "claude", "installed": True, "default_model": "sonnet", "windows": [], "note": None, "fixed": None},
        ]
        th80 = term.Theme(color_mode="none", unicode_ok=True, width=80)
        rendered_en = models.render(rows, cfg_en, theme=th80)
        self.assertIn("◐", rendered_en)
        self.assertIn("paid usage disabled", rendered_en)
        self.assertNotIn("●", rendered_en)

        cfg_es = _write_cfg(self.home, "es", allow_commercial=False)
        rendered_es = models.render(rows, cfg_es, theme=th80)
        self.assertNotIn("…", rendered_es)
        for line in rendered_es.splitlines():
            self.assertLessEqual(len(line), 80, line)

        st = Store(self.home / "chorastra.db")
        # Exercise real models.overview() output deterministically (regardless of installed clients on CI).
        with (
            mock.patch("chorastra.adapters.Codex.available", return_value=True),
            mock.patch("chorastra.adapters.Claude.available", return_value=True),
            mock.patch("chorastra.adapters.Antigravity.available", return_value=True),
        ):
            real_rows = models.overview(st, cfg_en)
            rendered_real_en = models.render(real_rows, cfg_en, theme=th80)
            self.assertIn("paid usage disabled", rendered_real_en)
            self.assertNotIn("elección del cliente", rendered_real_en)
            rendered_real_es = models.render(models.overview(st, cfg_es), cfg_es, theme=th80)
            self.assertIn("uso de pago desactivado", rendered_real_es)
            for line in rendered_real_es.splitlines():
                self.assertLessEqual(term.visible_len(line), 80, line)
        check_es, _ = health.render_check(st, cfg_es, theme=th80)
        sys_lines = [ln for ln in check_es.splitlines() if ln.strip().startswith("○ ")]
        detail_cols = set()
        for ln in sys_lines:
            # Find start of detail text after at least two spaces following the label.
            after_icon = ln.split("○ ", 1)[1]
            label, sep, _ = after_icon.partition("  ")
            if sep:
                idx = ln.find(label) + len(label)
                while idx < len(ln) and ln[idx] == " ":
                    idx += 1
                detail_cols.add(idx)
        self.assertEqual(len(detail_cols), 1, f"Misaligned System columns in ES check:\n{check_es}")

    def test_07_to_15_english_localization_across_cli_modules(self) -> None:
        cfg_en = _write_cfg(self.home, "en", allow_commercial=False)

        # #7 policy.py
        rc, _, err = _run_cli(self.home, ["ask", "Review", "-p", "codex"])
        self.assertEqual(rc, 2)
        self.assertIn("paid provider and config.allow_commercial is not true", err)

        # #8 router.py
        rc, _, err = _run_cli(self.home, ["ask", "Review", "-p", "auto"])
        self.assertEqual(rc, 2)
        self.assertIn("No eligible provider", err)

        # #9 orchestration.py skip reasons
        usables, skipped = orchestration.disponibles(
            ["a", "b", "c"],
            {"a": {"instalado": True, "habilitado": False, "admite_datos": True, "reserva": False}},
            0.0,
            cfg=cfg_en,
        )
        self.assertEqual(usables, [])
        self.assertEqual(skipped[0], ("a", "disabled"))
        self.assertEqual(skipped[1], ("b", "no status"))

        # #10 assistant.py (`chorastra init`)
        empty_dir = self.home / "proj"
        empty_dir.mkdir()
        rc, out, err = _run_cli(self.home, ["init", str(empty_dir)])
        self.assertEqual(rc, 0, err)
        self.assertIn("Status: new", out)
        self.assertIn("Missing AGENTS.md at project root.", out)
        self.assertNotIn("Falta AGENTS.md", out)

        # #11 memory.py brief()
        st = Store(self.home / "chorastra.db")
        st.add_note("decision", "Keep core dependency-free", project="demo")
        st.add_note("next", "pending item", project="demo", state="proposed")
        bundle = memory.brief(st, "demo", "other", cfg=cfg_en)
        self.assertIn("# Memory for demo (Chorastra)", bundle["text"])
        self.assertIn("Not included", bundle["text"])
        self.assertIn("Unaccepted agent proposals: 1", bundle["text"])

        # #12 handoff.py
        md = handoff.render(st, ROOT, cfg=cfg_en)
        self.assertIn("# Handoff", md)
        self.assertIn("## Repository", md)
        self.assertIn("## Observed quota", md)
        self.assertNotIn("# Relevo", md)

        # #13 agent.info_of (`changes` and `commit-task`)
        for cmd in ("changes", "commit-task"):
            rc, _, err = _run_cli(self.home, [cmd, "T-nonexistent"])
            self.assertEqual(rc, 2)
            self.assertIn("Task T-nonexistent does not exist", err)

        # #14 account note translation
        st.record_account("agy", "", "fp-1", False, "primera observación: falta declarar la cuenta")
        rc, out, _ = _run_cli(self.home, ["account"])
        self.assertEqual(rc, 0)
        self.assertIn("first observation: account label not declared", out)
        self.assertNotIn("primera observación", out)

        # #15 app.py error messages
        with self.assertRaises(SystemExit) as cm:
            app.create_shortcut(self.home / "does-not-exist", self.home)
        self.assertIn("Folder does not exist", str(cm.exception))
        with self.assertRaises(SystemExit) as cm_os:
            app.create_shortcut(self.home, self.home, platform="freebsd")
        self.assertIn("Desktop launchers are supported on Windows", str(cm_os.exception))

        # #16 minor items: permissions mode EN, note show ES, quota state ES
        rc, out, _ = _run_cli(self.home, ["permissions", "demo"])
        self.assertEqual(rc, 0)
        self.assertIn("ask", out)
        self.assertNotIn("preguntar", out)

        _write_cfg(self.home, "es")
        nid = st.add_note("decision", "nota es", project="chorastra")
        rc, out, _ = _run_cli(self.home, ["note", "show", str(nid)])
        self.assertEqual(rc, 0)
        self.assertIn("activa", out)
        self.assertNotIn("active", out)

    def test_17_ollama_unconfigured_explains_how_to_add_profile(self) -> None:
        cases = (
            ("en", "local-models --discover", "Settings -> Models"),
            ("es", "local-models --discover", "Ajustes -> Modelos"),
        )
        for lang, cmd_hint, settings_hint in cases:
            with self.subTest(lang=lang):
                _write_cfg(self.home, lang)
                rc, _, err = _run_cli(self.home, ["ask", "Explain Git", "-p", "ollama"])
                flat = " ".join(err.split())
                self.assertEqual(rc, 2)
                self.assertIn(cmd_hint, flat)
                self.assertIn(settings_hint, flat)

    def test_18_empty_listings_print_explicit_empty_state(self) -> None:
        _write_cfg(self.home, "en")
        for argv in (["list"], ["sessions"], ["note", "list"], ["search", "hello"]):
            rc, out, _ = _run_cli(self.home, argv)
            self.assertEqual(rc, 0)
            self.assertTrue(out.strip(), argv)

    def test_19_settings_command_reads_and_updates_language(self) -> None:
        _write_cfg(self.home, "es")
        rc, out, err = _run_cli(self.home, ["settings"])
        self.assertEqual(rc, 0, err)
        self.assertIn("Idioma", out)
        self.assertIn("es", out)

        rc, out, err = _run_cli(self.home, ["settings", "language", "en"])
        self.assertEqual(rc, 0, err)
        self.assertIn("Language set to en.", out)
        self.assertEqual(policy.load_config(self.home)["language"], "en")

        rc, out, err = _run_cli(self.home, ["ajustes", "language", "es"])
        self.assertEqual(rc, 0, err)
        self.assertIn("Idioma cambiado a es.", out)
        self.assertEqual(policy.load_config(self.home)["language"], "es")

        rc_bad, _, err_bad = _run_cli(self.home, ["settings", "language", "fr"])
        self.assertEqual(rc_bad, 2)
        self.assertIn("fr", err_bad)

        rc_unk, _, err_unk = _run_cli(self.home, ["settings", "unknown_key"])
        self.assertEqual(rc_unk, 2)
        self.assertIn("unknown_key", err_unk)

    def test_a_comparison_shows_the_answers_and_what_each_one_names(self) -> None:
        _write_cfg(self.home)
        store = Store(self.home / "chorastra.db")
        task, attempts = store.create_task("ask", "x", [{"provider": "claude"}, {"provider": "agy"}])
        with store.tx() as c:
            for attempt, text in zip(attempts, ("See a.py:1 and b.py:2", "See a.py:1")):
                c.execute("UPDATE attempts SET status='succeeded', output=? WHERE id=?", (text, attempt))
        code, out, _ = _run_cli(self.home, ["follow", task, "--op", "compare"])
        self.assertEqual(code, 0)
        for shown in ("Claude", "Gemini", "a.py:1", "b.py:2", "%"):
            self.assertIn(shown, out)

    def test_another_provider_answers_with_the_effort_of_the_task(self) -> None:
        _write_cfg(self.home)
        store = Store(self.home / "chorastra.db")
        task, (attempt,) = store.create_task("ask", "x", [{"provider": "claude"}], {"prompt": "x", "effort": "high"})
        with store.tx() as c:
            c.execute("UPDATE attempts SET status='failed' WHERE id=?", (attempt,))
        with mock.patch("chorastra.runner.run_attempt") as run:
            _run_cli(self.home, ["reassign", task, "--to", "fake"])
        self.assertEqual(run.call_args.kwargs["opts"]["effort"], "high")


if __name__ == "__main__":
    unittest.main()
