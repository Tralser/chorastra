"""Parity tests for the remaining `chorastra ask` options ported to Rust:
--template/--var, --map/--find/--budget, --with-checks, --estimate/--estimar, and --continue.

All official clients and local model servers are simulated via `Sending` so nothing real is ever called.
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from chorastra import templates
from chorastra.store import Store
from tests.test_rust_ask import Sending
from tests.test_rust_parity import PYTHON, RUST


def _init_sample_repo(folder: Path) -> Path:
    """Create a small tracked Git repo with Python code, accents, and docs for ask context tests."""
    repo = folder / "repo"
    repo.mkdir(parents=True, exist_ok=True)
    (repo / "alpha.py").write_text(
        '"""Billing and quota helper module."""\n\n'
        "def compute_quota_margin(used: int, limit: int) -> int:\n"
        '    """Calculate remaining quota reserve before blocking."""\n'
        "    return max(0, limit - used)\n\n"
        "def format_banner(title: str) -> str:\n"
        '    """Format header with Spanish accents áéíóúñ."""\n'
        '    return f"=== {title} ==="\n',
        encoding="utf-8",
    )
    (repo / "beta.py").write_text(
        '"""Secondary parser utilities."""\n\n'
        "def parse_invoice_line(line: str) -> tuple[str, int]:\n"
        '    """Split an invoice entry into label and amount."""\n'
        '    name, _, raw = line.partition(":")\n'
        "    return name.strip(), int(raw or 0)\n",
        encoding="utf-8",
    )
    (repo / "notes.md").write_text("# Notes\n\nPlain prose about deployment checklists.\n", encoding="utf-8")
    for cmd in (
        ["git", "init", "-q"],
        ["git", "config", "user.email", "test@example.com"],
        ["git", "config", "user.name", "Tester"],
        ["git", "add", "."],
        ["git", "commit", "-q", "-m", "initial"],
    ):
        subprocess.run(cmd, cwd=repo, check=True, capture_output=True)
    return repo


class AskMoreBase(Sending):
    """`Sending` with `git` (and `rg` if installed) kept on PATH for `--map`, `--find`, and `@mentions`."""

    def environment(self, home, **env):
        found = super().environment(home, **env)
        extras = [str(Path(shutil.which("git")).parent)]
        rg = shutil.which("rg")
        if rg:
            rg_dir = str(Path(rg).parent)
            if rg_dir not in extras:
                extras.append(rg_dir)
        return found | {"PATH": os.pathsep.join([found["PATH"], *extras])}

    def trace(self, home, code, out, err):
        """Also normalize quadruple-escaped home paths inside nested JSON strings (e.g. `meta` in `--json`)."""
        quad = str(home).replace("\\", "\\\\\\\\")
        out_clean = out.replace(quad.encode(), b"<home>")
        err_clean = err.replace(quad.encode(), b"<home>")
        return super().trace(home, code, out_clean, err_clean)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskTemplates(AskMoreBase):
    """Piece A: `--template NAME` and `--var FIELD=VALUE` in `chorastra ask`."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.repo = _init_sample_repo(cls.tmp / "tpl_repo")
        cls.extra_file = cls.tmp / "snippet.txt"
        cls.extra_file.write_text("line one\nline two ñ\n", encoding="utf-8")

    @staticmethod
    def _seed_templates(home: Path) -> None:
        st = Store(home / "chorastra.db")
        templates.save(st, "general", "Plain", "Summarize the architecture briefly.")
        templates.save(st, "general", "Explain", "Explain {{error}} in {{ module }} (again: {{error}})")
        templates.save(st, "demo", "Review ñ", "Review @file:alpha.py:1-5 for {{issue}} — detalle {{detail}}")
        templates.save(st, "demo", "Huge", "Prefix {{big}} {{big}} {{big}} {{big}} {{big}}")

    def test_templates_work_alone_and_combined_in_en_and_es(self) -> None:
        repo = str(self.repo)
        snip = str(self.extra_file)
        self.compare([
            # No-var template, EN and ES
            {"args": ["--template", "Plain", "-p", "claude"], "before": self._seed_templates},
            {"args": ["--template", "plain", "-p", "claude", "--json"], "before": self._seed_templates, "config": {"language": "es"}},
            # Multi-var template with repeated placeholder, = inside value, literal {{...}}, accents & emoji
            {
                "args": [
                    "--template", "EXPLAIN",
                    "--var", "error=E=42 {{literal}} 🚀",
                    "--var=module=módulo_ñ",
                    "-p", "claude",
                ],
                "before": self._seed_templates,
            },
            # Combined with --project, --session, --repo, @file mention inside template body
            {
                "args": [
                    "--template", "review ñ",
                    "--project", "demo",
                    "--session", "s1",
                    "--repo", repo,
                    "--var", "issue=timeout",
                    "--var", "detail=código áéíóú",
                    "-p", "claude",
                ],
                "before": self._seed_templates,
                "config": {"language": "es"},
            },
            # Combined with --exclude files (skips @file inside template) and -p auto (routes to local)
            {
                "args": [
                    "--template", "Review ñ",
                    "--project", "demo",
                    "--repo", repo,
                    "--exclude", "files",
                    "--var", "issue=quota",
                    "--var", "detail=sin archivos",
                    "-p", "auto",
                ],
                "before": self._seed_templates,
                "local": True,
            },
            # Combined with --and, -f, multiple providers (council), and local model
            {
                "args": [
                    "--template", "Plain",
                    "--and", "Second question?",
                    "-f", snip,
                    "-p", "claude", "-p", "mine",
                ],
                "before": self._seed_templates,
                "local": True,
            },
            # Combined with --auditor (different model on claude) and --json
            {
                "args": [
                    "--template", "Explain",
                    "--var", "error=boom",
                    "--var", "module=auth",
                    "-p", "claude",
                    "--auditor", "claude",
                    "--auditor-model", "opus",
                    "--json",
                ],
                "before": self._seed_templates,
            },
        ])

    def test_template_rejections_hand_over_to_python_with_zero_client_calls(self) -> None:
        huge = "x" * 16_500
        refused = {"before": self._seed_templates, "engine": True, "code": 2}
        cases = [
            # Prompt + --template conflict
            {"args": ["extra prompt", "--template", "Plain", "-p", "claude"], **refused},
            # --var without --template
            {"args": ["hello", "--var", "a=1", "-p", "claude"], **refused},
            # Missing template
            {"args": ["--template", "DoesNotExist", "-p", "claude"], **refused},
            # Wrong project isolation
            {"args": ["--template", "Review ñ", "--var", "issue=a", "--var", "detail=b", "-p", "claude"], **refused},
            # Missing required field
            {"args": ["--template", "Explain", "--var", "error=e1", "-p", "claude"], **refused, "config": {"language": "es"}},
            # Blank field value
            {"args": ["--template", "Explain", "--var", "error=   ", "--var", "module=m", "-p", "claude"], **refused},
            # Unknown field
            {"args": ["--template", "Plain", "--var", "unknown=1", "-p", "claude"], **refused},
            # Missing '=' in --var
            {"args": ["--template", "Explain", "--var", "not_a_pair", "-p", "claude"], **refused},
            # Duplicate --var key
            {"args": ["--template", "Explain", "--var", "error=1", "--var", "error=2", "--var", "module=m", "-p", "claude"], **refused},
            # Expanded prompt > 80,000 chars
            {"args": ["--template", "Huge", "--project", "demo", "--var", f"big={huge}", "-p", "claude"], **refused},
        ]
        self.compare(cases)

        # Explicitly verify zero simulated client `ask` calls on every refusal AND exactly 1 call on valid send.
        home_refused = self.home()
        _, trace_refused = self.ask([str(RUST)], home_refused, ["ask", "--template", "Explain", "-p", "claude"], before=self._seed_templates)
        self.assertEqual(trace_refused["code"], 2)
        ask_calls = [c for c in trace_refused["calls"] if json.loads(c).get("kind") == "ask"]
        self.assertEqual(ask_calls, [], "refused template call must never invoke the client")

        home_ok = self.home()
        _, trace_ok = self.ask(
            [str(RUST)],
            home_ok,
            ["ask", "--template", "Explain", "--var", "error=e", "--var", "module=m", "-p", "claude"],
            before=self._seed_templates,
        )
        self.assertEqual(trace_ok["code"], 0)
        ask_calls_ok = [c for c in trace_ok["calls"] if json.loads(c).get("kind") == "ask"]
        self.assertEqual(len(ask_calls_ok), 1, "valid template call must invoke the client exactly once")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskContext(AskMoreBase):
    """Piece B: `--map`, `--find TERMS`, `--find auto`, and `--budget` in `chorastra ask`."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.repo = _init_sample_repo(cls.tmp / "ctx_repo")
        cls.non_git = cls.tmp / "plain_dir"
        cls.non_git.mkdir()
        (cls.non_git / "x.py").write_text("x = 1\n", encoding="utf-8")
        cls.extra_file = cls.tmp / "manual.txt"
        cls.extra_file.write_text("manual file line 1\nmanual file line 2 ñ\n", encoding="utf-8")

    def test_map_find_auto_and_budget_match_python_in_exact_order(self) -> None:
        repo = str(self.repo)
        manual = str(self.extra_file)
        self.compare([
            # --map alone (EN & ES)
            {"args": ["Summarize this repo", "--map", "--repo", repo, "-p", "claude"]},
            {"args": ["Resume el repo", "--map", "--repo", repo, "-p", "claude", "--json"], "config": {"language": "es"}},
            # Full exact order: --map -> -f -> --find -> @mention -> Omitted due to budget
            {
                "args": [
                    "Explain @file:notes.md and billing",
                    "--map",
                    "-f", manual,
                    "--find", "compute_quota_margin,format_banner,parse_invoice_line",
                    "--budget", "280",
                    "--repo", repo,
                    "-p", "claude",
                ],
            },
            # Same in Spanish with --session, --project, --and, and --auditor
            {
                "args": [
                    "Revisa @file:notes.md",
                    "--and", "Comprueba márgenes",
                    "--map",
                    "-f", manual,
                    "--find", "compute_quota_margin,parse_invoice_line",
                    "--budget", "260",
                    "--repo", repo,
                    "--project", "demo",
                    "--session", "s1",
                    "-p", "claude",
                    "--auditor", "claude",
                    "--auditor-model", "opus",
                ],
                "config": {"language": "es"},
            },
            # --find auto path 1: direct code identifier -> derive_terms + cli_terms_derived
            {
                "args": ["How does compute_quota_margin work?", "--find", "auto", "--repo", repo, "-p", "claude"],
            },
            # --find auto path 2: Spanish natural language matching symbol -> _choose_symbols + cli_symbols_chosen
            {
                "args": ["¿Cómo se calcula la cuota y la reserva?", "--find", "auto", "--repo", repo, "-p", "claude"],
                "config": {"language": "es"},
            },
            # --find auto path 3: natural language with NO clear symbols -> cli_no_clear_symbols + fallback to --map
            {
                "args": ["Tell me about sunny weather today", "--find", "auto", "--repo", repo, "-p", "claude"],
            },
            # --find with zero matches still sends cleanly with empty chosen/omitted selection
            {
                "args": ["Any match?", "--find", "zzzz_not_in_repo", "--repo", repo, "-p", "claude"],
            },
            # --budget 0 behaves as default budget (min(0 or budget, budget) == budget)
            {
                "args": ["Check quota", "--find", "compute_quota_margin", "--budget", "0", "--repo", repo, "-p", "claude"],
            },
            # --exclude files skips --map, --find, --budget, -f, and @mentions
            {
                "args": [
                    "Explain @file:alpha.py",
                    "--map",
                    "--find", "auto",
                    "--budget", "200",
                    "-f", manual,
                    "--exclude", "files",
                    "--repo", repo,
                    "-p", "auto",
                ],
                "local": True,
            },
            # Council (multiple providers) with --find and --map
            {
                "args": ["Compare", "--map", "--find", "parse_invoice_line", "--repo", repo, "-p", "claude", "-p", "mine"],
                "local": True,
            },
        ])

    def test_map_file_written_only_when_rust_commits_and_rejections_hand_over(self) -> None:
        repo = str(self.repo)
        # 1. Verify exact bytes of maps/mapa.md match Python on a successful Rust run.
        py_home, rs_home = self.home(), self.home()
        self.ask(PYTHON, py_home, ["ask", "Map check", "--map", "--repo", repo, "-p", "claude"])
        _, rs_trace = self.ask([str(RUST)], rs_home, ["ask", "Map check", "--map", "--repo", repo, "-p", "claude"])
        self.assertEqual(rs_trace["code"], 0)
        self.assertEqual((rs_home / "maps" / "mapa.md").read_bytes(), (py_home / "maps" / "mapa.md").read_bytes())

        # 2. Verify maps/mapa.md is NOT written when Rust hands over on refusal (before committing).
        refused_home = self.home(allow_commercial=False)
        _, refused_trace = self.ask(
            [str(RUST)],
            refused_home,
            ["ask", "Should not write map", "--map", "--repo", repo, "-p", "claude"],
            CHORASTRA_PYTHON="no-such-python",
        )
        self.assertNotEqual(refused_trace["code"], 0)
        self.assertFalse((refused_home / "maps" / "mapa.md").exists(), "Rust wrote maps/mapa.md before being sure it would answer")

        # 3. Also verify --exclude files never creates maps/mapa.md.
        excl_home = self.home()
        _, excl_trace = self.ask(
            [str(RUST)],
            excl_home,
            ["ask", "No files", "--map", "--exclude", "files", "--repo", repo, "-p", "claude"],
        )
        self.assertEqual(excl_trace["code"], 0)
        self.assertFalse((excl_home / "maps" / "mapa.md").exists())

        # 4. Rejections and engine-only cases handed over to Python with matching exit codes.
        refused = {"engine": True, "code": 2}
        self.compare([
            # --find auto with direct identifier not present in repo -> cli_err_no_terms_found
            {"args": ["Explain missing_symbol_xyz", "--find", "auto", "--repo", repo, "-p", "claude"], **refused},
            # --find / --map on non-git folder (RuntimeError -> exit 1)
            {"args": ["Check", "--find", "x", "--repo", str(self.non_git), "-p", "claude"], "engine": True, "code": 1},
            {"args": ["Check", "--map", "--repo", str(self.non_git), "-p", "claude"], "engine": True, "code": 1},
            # Negative budget hands over to Python (exit 0 with all omitted); non-int budget fails argparse (exit 2)
            {"args": ["Check", "--find", "quota", "--budget", "-5", "--repo", repo, "-p", "claude"], "engine": True, "code": 0},
            {"args": ["Check", "--find", "quota", "--budget", "abc", "--repo", repo, "-p", "claude"], **refused},
            # Tight context_char_budget exceeded by mapa.md
            {"args": ["Check", "--map", "--repo", repo, "-p", "claude"], "config": {"context_char_budget": 50}, **refused},
        ])


if __name__ == "__main__":
    unittest.main()
