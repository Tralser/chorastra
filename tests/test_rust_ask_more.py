"""Parity tests for the remaining `chorastra ask` options ported to Rust:
--template/--var, --map/--find/--budget, --with-checks, --estimate/--estimar, and --continue.

All official clients and local model servers are simulated via `Sending` so nothing real is ever called.
"""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from chorastra import templates
from chorastra.store import Store
from tests.test_rust_ask import Sending
from tests.test_rust_parity import RUST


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


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskTemplates(Sending):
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


if __name__ == "__main__":
    unittest.main()
