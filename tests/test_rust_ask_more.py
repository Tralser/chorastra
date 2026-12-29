"""Parity tests for the remaining `chorastra ask` options ported to Rust:
--template/--var, --map/--find/--budget, --with-checks, --estimate/--estimar, and --continue.

All official clients and local model servers are simulated via `Sending` so nothing real is ever called.
"""
from __future__ import annotations

import json
import os
import random
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

from chorastra import guard, permissions, projects, templates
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
        extras = [str(Path(shutil.which("git")).parent), str(Path(sys.executable).parent)]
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


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskWithChecks(AskMoreBase):
    """Piece C: `--with-checks` in `chorastra ask`."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.repo = _init_sample_repo(cls.tmp / "chk_repo")
        cls.protected_repo = cls.tmp / "secret_chk_repo"
        cls.protected_repo.mkdir()
        cls.extra_file = cls.tmp / "extra_chk.txt"
        cls.extra_file.write_text("extra check note\n", encoding="utf-8")
        cls.fake_secret = "ghp_" + "Z" * 34
        (cls.repo / "run_fail.py").write_text(
            "import os, sys\n"
            "home = os.environ.get('CHORASTRA_HOME', '')\n"
            "print('FAIL: test_acento (tests.T)')\n"
            "print('Traceback (most recent call last):')\n"
            "print('  File \"módulo.py\", line 4')\n"
            f"print('AssertionError: secret={cls.fake_secret} at ' + home + '/x')\n"
            "sys.exit(2)\n",
            encoding="utf-8",
        )

    @staticmethod
    def _seed_checks(home: Path) -> None:
        (home / "protected_paths.json").write_text(json.dumps({"components": ["secret_chk_repo"]}), encoding="utf-8")
        permissions.set_(home, "pok", pruebas=["python", "-c", "print('all green')"], pruebas_timeout_s=30)
        permissions.set_(home, "pfail", pruebas=["python", "run_fail.py"], pruebas_timeout_s=30)
        raw = json.loads((home / "permisos.json").read_text(encoding="utf-8"))
        raw["pempty"] = {"modo": "preguntar", "pruebas": [], "pruebas_timeout_s": 30}
        raw["pbadto"] = {"modo": "preguntar", "pruebas": None, "pruebas_timeout_s": 0}
        (home / "permisos.json").write_text(json.dumps(raw, indent=2), encoding="utf-8")

    def test_with_checks_unconfigured_pass_fail_redacted_and_combined(self) -> None:
        repo = str(self.repo)
        extra = str(self.extra_file)
        self.compare([
            # Unconfigured project (EN & ES)
            {"args": ["Fix bug", "--with-checks", "--project", "pnone", "--repo", repo, "-p", "claude"], "before": self._seed_checks},
            {"args": ["Arregla", "--with-checks", "--project", "pnone", "--repo", repo, "-p", "claude"], "before": self._seed_checks, "config": {"language": "es"}},
            # Passing approved command (EN & ES)
            {"args": ["Check status", "--with-checks", "--project", "pok", "--repo", repo, "-p", "claude"], "before": self._seed_checks},
            {"args": ["Estado", "--with-checks", "--project", "pok", "--repo", repo, "-p", "claude", "--json"], "before": self._seed_checks, "config": {"language": "es"}},
            # Failing approved command with secret + home path redaction
            {"args": ["Fix failure", "--with-checks", "--project", "pfail", "--repo", repo, "-p", "claude"], "before": self._seed_checks},
            # Combined order: --map -> -f -> --find -> @mention -> --with-checks -> Omitted due to budget
            {
                "args": [
                    "Fix @file:notes.md",
                    "--and", "Explain root cause",
                    "--map",
                    "-f", extra,
                    "--find", "compute_quota_margin,parse_invoice_line",
                    "--budget", "250",
                    "--with-checks",
                    "--project", "pfail",
                    "--session", "s1",
                    "--repo", repo,
                    "-p", "claude",
                    "--auditor", "claude",
                    "--auditor-model", "opus",
                ],
                "before": self._seed_checks,
                "config": {"language": "es"},
            },
            # --with-checks with -p auto
            {
                "args": ["Fix failure", "--with-checks", "--project", "pfail", "--repo", repo, "-p", "auto"],
                "before": self._seed_checks,
                "local": True,
            },
        ])

        # Verify secret & home path were actually scrubbed from what reached the simulated client.
        home = self.home()
        _, trace = self.ask(
            [str(RUST)],
            home,
            ["ask", "Fix failure", "--with-checks", "--project", "pfail", "--repo", repo, "-p", "claude"],
            before=self._seed_checks,
        )
        self.assertEqual(trace["code"], 0)
        ask_calls = [json.loads(c) for c in trace["calls"] if json.loads(c).get("kind") == "ask"]
        self.assertEqual(len(ask_calls), 1)
        sent = ask_calls[0]["input"]
        self.assertIn("## Current check failures (python run_fail.py, exit 2)", sent)
        self.assertIn("[REDACTED]", sent)
        self.assertNotIn(self.fake_secret, sent)
        self.assertIn("<CHORASTRA_HOME>", sent)

    def test_with_checks_skipped_on_exclude_files_and_rejections_hand_over(self) -> None:
        repo = str(self.repo)
        sentinel = self.tmp / "should_not_run.flag"

        def seed_sentinel(home: Path) -> None:
            self._seed_checks(home)
            permissions.set_(
                home,
                "psent",
                pruebas=["python", "-c", f"from pathlib import Path; Path({str(sentinel)!r}).write_text('ran')"],
                pruebas_timeout_s=30,
            )

        home = self.home()
        _, trace = self.ask(
            [str(RUST)],
            home,
            ["ask", "Skip checks", "--with-checks", "--exclude", "files", "--project", "psent", "--repo", repo, "-p", "claude"],
            before=seed_sentinel,
        )
        self.assertEqual(trace["code"], 0)
        self.assertFalse(sentinel.exists(), "--with-checks must not run when --exclude files is active")

        refused = {"before": self._seed_checks, "engine": True, "code": 2}
        self.compare([
            # Protected repo
            {"args": ["Fix", "--with-checks", "--project", "pok", "--repo", str(self.protected_repo), "-p", "claude"], **refused},
            # Missing repo
            {"args": ["Fix", "--with-checks", "--project", "pok", "--repo", str(self.tmp / "missing_repo"), "-p", "claude"], **refused},
            # Invalid project name for permissions
            {"args": ["Fix", "--with-checks", "--project", "bad project", "--repo", repo, "-p", "claude"], **refused},
            # Invalid raw permisos entries (`pruebas: []` and `pruebas_timeout_s: 0` with `pruebas: null`)
            {"args": ["Fix", "--with-checks", "--project", "pempty", "--repo", repo, "-p", "claude"], **refused},
            {"args": ["Fix", "--with-checks", "--project", "pbadto", "--repo", repo, "-p", "claude"], **refused},
            # Tight context_char_budget where checks_block leaves no room for `-f`
            {"args": ["Fix", "--with-checks", "-f", str(self.extra_file), "--project", "pfail", "--repo", repo, "-p", "claude"], "config": {"context_char_budget": 100}, **refused},
        ])


def _snapshot_home(home: Path) -> tuple[dict[str, bytes], dict[str, list[tuple]]]:
    """Capture every file byte and every SQLite table row under `home` to prove dry-run immutability."""
    files = {
        path.relative_to(home).as_posix(): path.read_bytes()
        for path in sorted(home.rglob("*"))
        if path.is_file() and path.name != "chorastra.db" and not path.name.startswith("chorastra.db-")
    }
    tables: dict[str, list[tuple]] = {}
    with closing(sqlite3.connect(home / "chorastra.db")) as conn:
        names = [row[0] for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
        for name in names:
            tables[name] = conn.execute(f'SELECT * FROM "{name}" ORDER BY rowid').fetchall()
    return files, tables


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskEstimate(AskMoreBase):
    """Piece D: `--estimate` and `--estimar` dry-run cost & context breakdown in `chorastra ask`."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.repo = _init_sample_repo(cls.tmp / "est_repo")
        cls.extra_file = cls.tmp / "est_extra.txt"
        cls.extra_file.write_text("alpha billing context line\n" * 45, encoding="utf-8")
        cls.big_prompt = "Explain billing margins and quota reserves in detail. " * 25
        cls.tiny_png = cls.tmp / "tiny.png"
        cls.tiny_png.write_bytes(
            b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89"
            b"\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82"
        )

    @staticmethod
    def _seed_rich_project(home: Path) -> None:
        store = Store(home / "chorastra.db")
        pdir = projects.carpeta(home, "estproj")
        (pdir / "conocimiento").mkdir(parents=True, exist_ok=True)
        (pdir / "instrucciones.md").write_text("Follow strict billing audit rules and keep responses short.\n", encoding="utf-8")
        (pdir / "ficha.md").write_text("Current objective: verify billing margins and invoice parsing.\n", encoding="utf-8")
        (pdir / "conocimiento" / "billing.md").write_text(
            "Billing margins use compute_quota_margin and quota reserves stay above five percent.\n" * 8,
            encoding="utf-8",
        )
        store.add_note("estproj", "decision", "Always check quota reserves before billing exports.")
        store.add_note("chorastra", "next", "Keep billing estimator strictly read-only.")
        templates.save(store, "estproj", "Audit", "Review {{topic}} billing margins and quota reserves.")
        permissions.set_(home, "estproj", pruebas=["python", "-c", "import sys; print('FAILED billing_check'); sys.exit(1)"], pruebas_timeout_s=30)
        # Seed 5 completed turns in session `fold` so `--history-budget economic` (2+2=4) triggers folding in dry-run!
        for n in range(1, 6):
            tid, aids = store.create_task(
                "ask",
                f"Turn {n} about billing margins and quota reserves",
                [{"provider": "claude", "model": "sonnet", "simulated": False, "prompt_sha": f"sha{n}", "prompt_chars": 50}],
                meta={"project": "estproj", "session": "fold", "data": "personal"},
            )
            with store.tx() as c:
                c.execute(
                    "UPDATE attempts SET status='succeeded', output=?, started_at=?, ended_at=? WHERE id=?",
                    (f"Verified billing margin rule {n}.", 1_760_000_000.0 + n * 10, 1_760_000_005.0 + n * 10, aids[0]),
                )
                c.execute("UPDATE tasks SET status='completed' WHERE id=?", (tid,))

    def test_estimate_parity_en_es_disabled_paid_and_full_breakdown(self) -> None:
        repo = str(self.repo)
        extra = str(self.extra_file)
        dry = {"owned": False}
        self.compare([
            # Basic --estimate & --estimar (EN & ES) with allow_commercial=True
            {"args": ["Short billing question", "--estimate", "-p", "claude"], **dry},
            {"args": ["Pregunta corta de facturación", "--estimar", "-p", "claude", "--json"], "config": {"language": "es"}, **dry},
            # Paid provider with allow_commercial=False emits warning and still estimates (no send)
            {"args": ["Check paid disabled", "--estimate", "-p", "claude"], "config": {"allow_commercial": False}, **dry},
            {
                "args": ["Revisar pago desactivado", "--estimar", "-p", "agy", "--auditor", "claude"],
                "config": {"allow_commercial": False, "language": "es"},
                **dry,
            },
            # Paid + auditor with allow_commercial=True (same provider different model + cross-provider)
            {"args": ["Audit estimate", "--estimate", "-p", "claude", "--auditor", "claude", "--auditor-model", "opus"], **dry},
            {"args": ["Audit agy", "--estimate", "-p", "claude", "--auditor", "agy"], **dry},
            # Council (multiple paid + local), simulated-only, and -p auto (local)
            {"args": ["Council estimate", "--estimate", "-p", "claude", "-p", "agy", "-p", "mine"], "local": True, **dry},
            {"args": ["Simulated only", "--estimate", "-p", "fake"], **dry},
            {"args": ["Auto estimate", "--estimate", "-p", "auto"], "local": True, **dry},
            # Full 6-part breakdown (>1000 chars) in EN and ES, with folding history + template + --and + --map + -f + --find + @mention + --with-checks
            {
                "args": [
                    self.big_prompt + " @file:notes.md",
                    "--and", "Check parse_invoice_line too",
                    "--estimate",
                    "--project", "estproj",
                    "--session", "fold",
                    "--history-budget", "economic",
                    "--memory", "chorastra",
                    "--map",
                    "-f", extra,
                    "--find", "compute_quota_margin,parse_invoice_line",
                    "--budget", "280",
                    "--with-checks",
                    "--repo", repo,
                    "-p", "claude",
                ],
                "before": self._seed_rich_project,
                **dry,
            },
            {
                "args": [
                    "--template", "Audit",
                    "--var", "topic=" + ("márgenes de facturación " * 50),
                    "--estimar",
                    "--project", "estproj",
                    "--session", "fold",
                    "--history-budget", "economic",
                    "--memory", "chorastra",
                    "--map",
                    "-f", extra,
                    "--find", "compute_quota_margin",
                    "--with-checks",
                    "--repo", repo,
                    "-p", "claude",
                ],
                "before": self._seed_rich_project,
                "config": {"language": "es"},
                **dry,
            },
            # All optional parts excluded -> excluded rows rendered cleanly in EN & ES
            {
                "args": [
                    "Only prompt remains",
                    "--estimate",
                    "--project", "estproj",
                    "--session", "fold",
                    "--memory", "chorastra",
                    "--exclude", "instructions",
                    "--exclude", "memory",
                    "--exclude", "knowledge",
                    "--exclude", "history",
                    "--exclude", "files",
                    "-p", "claude",
                ],
                "before": self._seed_rich_project,
                **dry,
            },
            {
                "args": [
                    "Solo queda el mensaje",
                    "--estimar",
                    "--project", "estproj",
                    "--session", "fold",
                    "--exclude", "instrucciones",
                    "--exclude", "memoria",
                    "--exclude", "conocimiento",
                    "--exclude", "historial",
                    "--exclude", "archivos",
                    "-p", "claude",
                ],
                "before": self._seed_rich_project,
                "config": {"language": "es", "allow_commercial": False},
                **dry,
            },
        ])

    def test_estimate_writes_nothing_to_db_or_home_and_hands_over_rejections(self) -> None:
        repo = str(self.repo)
        # Prove Rust writes ZERO DB rows (not even session_summary), ZERO files (not even maps/mapa.md), and ZERO client calls!
        home = self.home(allow_commercial=False)
        self._seed_rich_project(home)
        files_before, tables_before = _snapshot_home(home)

        _, trace = self.ask(
            [str(RUST)],
            home,
            [
                "ask",
                "Check billing margins @file:notes.md",
                "--estimate",
                "--project", "estproj",
                "--session", "fold",
                "--history-budget", "economic",
                "--memory", "chorastra",
                "--map",
                "--find", "compute_quota_margin",
                "--with-checks",
                "--repo", repo,
                "-p", "claude",
                "--auditor", "agy",
            ],
            CHORASTRA_PYTHON="no-such-python",
        )
        files_after, tables_after = _snapshot_home(home)

        self.assertEqual(trace["code"], 0, trace["err"])
        self.assertEqual(trace["out"], "")
        self.assertEqual(trace["calls"], [], "--estimate must never invoke any client")
        self.assertEqual(tables_before, tables_after, "--estimate mutated chorastra.db (e.g. tasks or session_summary)")
        self.assertEqual(files_before, files_after, "--estimate wrote files into CHORASTRA_HOME")
        self.assertFalse((home / "maps" / "mapa.md").exists(), "--estimate must not write maps/mapa.md")

        # Rejections with --estimate still hand over to Python with matching exit code and zero client sends.
        refused = {"engine": True, "code": 2}
        self.compare([
            # Disallowed data class (work is not allowed on claude even with --estimate)
            {"args": ["Work secret", "--estimate", "--data", "work", "-p", "claude"], "config": {"allow_commercial": False}, **refused},
            # Provider explicitly disabled in providers map
            {
                "args": ["Disabled provider", "--estimate", "-p", "claude"],
                "config": {"providers": {"claude": {"enabled": False, "data": ["personal"]}}},
                **refused,
            },
            # Non-vision provider with --image
            {"args": ["See image", "--estimate", "--image", str(self.tiny_png), "-p", "agy"], **refused},
            # Same provider + same model auditor
            {"args": ["Bad audit", "--estimate", "-p", "claude", "--auditor", "claude"], **refused},
            # Unknown provider
            {"args": ["Unknown", "--estimate", "-p", "nonexistent"], **refused},
        ])


def _insert_old_attempt(
    home: Path,
    aid: str,
    provider: str,
    *,
    status: str = "succeeded",
    native_id: str | None = "sess-ok",
    usage: dict | None = None,
) -> None:
    """Insert a seeded historical attempt (`A-old-...` so `Sending.owner` ignores it)."""
    tid = aid.replace("A-", "T-", 1)
    with Store(home / "chorastra.db").tx() as c:
        c.execute(
            "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
            (tid, "ask", f"prior {aid}", "completed" if status == "succeeded" else "failed", 1_760_000_000.0, 1_760_000_005.0, '{"data":"personal"}'),
        )
        c.execute(
            "INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars,native_id,"
            "started_at,ended_at,duration_s,output,usage,pid,owner_pid) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (
                aid,
                tid,
                provider,
                "sonnet" if provider == "claude" else None,
                int(provider.startswith("fake")),
                status,
                "sha000",
                20,
                native_id,
                1_760_000_000.0,
                1_760_000_005.0,
                5.0,
                "prior answer" if status == "succeeded" else "",
                json.dumps(usage or {"input_total": 100, "output": 10}, ensure_ascii=False),
                1234,
                1234,
            ),
        )


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskContinue(AskMoreBase):
    """Piece E: `--continue ATTEMPT` native session resume and cumulative usage delta."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.repo = _init_sample_repo(cls.tmp / "cont_repo")

    @staticmethod
    def _seed_attempts(home: Path) -> None:
        _insert_old_attempt(home, "A-old-claude-ok", "claude", native_id="sess-claude-01")
        _insert_old_attempt(home, "A-old-fake-ok", "fake", native_id="fake-native")
        _insert_old_attempt(
            home,
            "A-old-agy-ok",
            "agy",
            native_id="conv-agy-01",
            usage={
                "input_total": 1000,
                "input_cached": 200,
                "input_uncached": 800,
                "output": 30,
                "reasoning": 2,
                "coverage": "native",
                "raw": {"input_tokens": 800, "cache_read_tokens": 200, "output_tokens": 30, "thinking_tokens": 2},
            },
        )
        _insert_old_attempt(
            home,
            "A-old-agy-delta",
            "agy",
            native_id="conv-agy-02",
            usage={
                "input_total": 250,
                "input_cached": 50,
                "input_uncached": 200,
                "output": 10,
                "reasoning": 1,
                "coverage": "native-delta",
                "raw": {"input_tokens": 200, "cache_read_tokens": 50, "output_tokens": 10, "thinking_tokens": 1},
                "raw_cumulative": {"input_tokens": 1000, "cache_read_tokens": 250, "output_tokens": 40, "thinking_tokens": 3},
            },
        )
        _insert_old_attempt(home, "A-old-agy-claude-ok", "agy-claude", native_id="conv-ac-01")
        _insert_old_attempt(home, "A-old-no-native", "claude", native_id=None)
        _insert_old_attempt(home, "A-old-failed-none", "claude", status="failed", native_id=None)
        _insert_old_attempt(home, "A-old-failed-id", "claude", status="failed", native_id="sess-failed-01")
        _insert_old_attempt(home, "A-old-bad-token", "claude", native_id="-evil-flag")
        _insert_old_attempt(home, "A-old-codex-ok", "codex", native_id="thread-codex-1")
        store = Store(home / "chorastra.db")
        templates.save(store, "contproj", "Follow", "Continue checking {{item}}.")
        permissions.set_(home, "contproj", pruebas=["python", "-c", "print('ok')"], pruebas_timeout_s=30)

    def test_continue_claude_fake_and_agy_estimate_parity(self) -> None:
        repo = str(self.repo)
        self.compare([
            # Resume claude without -p (EN & ES)
            {"args": ["Follow up question", "--continue", "A-old-claude-ok"], "before": self._seed_attempts},
            {"args": ["Siguiente pregunta", "--continue", "A-old-claude-ok", "--json"], "before": self._seed_attempts, "config": {"language": "es"}},
            # Resume claude with explicit matching -p, --effort, --and, --session, --map, --find, --with-checks
            {
                "args": [
                    "Check @file:notes.md",
                    "--and", "Confirm margin",
                    "--continue", "A-old-claude-ok",
                    "-p", "claude",
                    "--effort", "high",
                    "--project", "contproj",
                    "--session", "s1",
                    "--map",
                    "--find", "compute_quota_margin",
                    "--with-checks",
                    "--repo", repo,
                ],
                "before": self._seed_attempts,
            },
            # Resume with --template and --var
            {
                "args": ["--template", "Follow", "--var", "item=billing", "--project", "contproj", "--continue", "A-old-claude-ok"],
                "before": self._seed_attempts,
                "config": {"language": "es"},
            },
            # Resume simulated fake provider
            {"args": ["Continue fake", "--continue", "A-old-fake-ok"], "before": self._seed_attempts},
            # Resume agy and agy-claude with --estimate (emits cli_warn_agy_resume, works everywhere including inside agy)
            {"args": ["Continue agy estimate", "--continue", "A-old-agy-ok", "--estimate"], "before": self._seed_attempts, "owned": False},
            {
                "args": ["Seguir agy-claude", "--continue", "A-old-agy-claude-ok", "--estimar"],
                "before": self._seed_attempts,
                "config": {"language": "es", "allow_commercial": False},
                "owned": False,
            },
        ])

        # Verify exact --resume flag placement, recorded metadata, and single client call (zero double-send).
        home = self.home()
        _, trace = self.ask(
            [str(RUST)],
            home,
            ["ask", "Single call verify", "--continue", "A-old-claude-ok", "--effort", "high"],
            before=self._seed_attempts,
        )
        self.assertEqual(trace["code"], 0, trace["err"])
        ask_calls = [json.loads(c) for c in trace["calls"] if json.loads(c).get("kind") == "ask"]
        self.assertEqual(len(ask_calls), 1, f"Expected exactly 1 ask call, got {len(ask_calls)}")
        argv = ask_calls[0]["args"]
        self.assertIn("--resume", argv)
        idx_effort = argv.index("--effort")
        idx_resume = argv.index("--resume")
        idx_lean = argv.index("--disable-slash-commands")
        self.assertTrue(idx_effort < idx_resume < idx_lean, argv)
        self.assertEqual(argv[idx_resume + 1], "sess-claude-01")
        with closing(sqlite3.connect(home / "chorastra.db")) as conn:
            meta = json.loads(conn.execute("SELECT meta FROM tasks WHERE id NOT LIKE 'T-old%'").fetchone()[0])
        self.assertEqual(meta["resumed_native"], "sess-claude-01")
        self.assertEqual(meta["continue_from"], "A-old-claude-ok")

    def test_continue_agy_end_to_end_when_outside_agy(self) -> None:
        if "agy" in guard.running_inside():
            self.skipTest("Running inside Antigravity; self-call guard intentionally blocks live -p agy sends")
        self.compare([
            {"args": ["Follow up on agy", "--continue", "A-old-agy-ok"], "before": self._seed_attempts},
            {"args": ["Chained agy delta", "--continue", "A-old-agy-delta", "--json"], "before": self._seed_attempts, "config": {"language": "es"}},
        ])

    def test_continue_invalid_failed_and_mismatched_hand_over_to_python(self) -> None:
        self.compare([
            # Missing attempt
            {"args": ["Hi", "--continue", "A-missing"], "before": self._seed_attempts, "engine": True, "code": 2},
            # Attempt without native_id
            {"args": ["Hi", "--continue", "A-old-no-native"], "before": self._seed_attempts, "engine": True, "code": 2},
            # Failed attempt without native_id
            {"args": ["Hi", "--continue", "A-old-failed-none"], "before": self._seed_attempts, "engine": True, "code": 2},
            # Failed attempt WITH native_id: Rust still hands over to Python as required
            {"args": ["Hi", "--continue", "A-old-failed-id"], "before": self._seed_attempts, "engine": True, "code": 0},
            # Wrong provider
            {"args": ["Hi", "--continue", "A-old-claude-ok", "-p", "mine"], "before": self._seed_attempts, "engine": True, "code": 2},
            # Multiple providers with --continue
            {"args": ["Hi", "--continue", "A-old-claude-ok", "-p", "claude", "-p", "mine"], "before": self._seed_attempts, "engine": True, "code": 2},
            # Auditor with --continue (both without -p and with explicit -p)
            {"args": ["Hi", "--continue", "A-old-claude-ok", "--auditor", "claude", "--auditor-model", "opus"], "before": self._seed_attempts, "engine": True, "code": 2},
            {"args": ["Hi", "--continue", "A-old-claude-ok", "-p", "claude", "--auditor", "claude", "--auditor-model", "opus"], "before": self._seed_attempts, "engine": True, "code": 2},
            # Unsafe native_id starting with '-' (runner marks attempt failed -> exit 3, Rust hands over before task creation)
            {"args": ["Hi", "--continue", "A-old-bad-token"], "before": self._seed_attempts, "engine": True, "code": 3},
            # Failed attempt with native_id and Codex --estimate now run natively without Python
            {
                "args": ["Hi", "--continue", "A-old-codex-ok", "--estimate"],
                "before": self._seed_attempts,
                "config": {"providers": {"codex": {"enabled": True, "data": ["personal"]}}},
                "owned": False,
                "code": 0,
            },
        ])

        # Explicitly verify Rust handles failed-attempt --continue and Codex --estimate natively without Python.
        for argv, cfg, expect_zero_calls in (
            (["ask", "Hi", "--continue", "A-old-failed-id"], {}, False),
            (["ask", "Hi", "--continue", "A-old-codex-ok", "--estimate"], {"providers": {"codex": {"enabled": True, "data": ["personal"]}}}, True),
        ):
            home = self.home(**cfg)
            _, trace = self.ask([str(RUST)], home, argv, before=self._seed_attempts, CHORASTRA_PYTHON="no-such-python")
            self.assertEqual(trace["code"], 0, f"Rust should have handled {argv} natively: {trace['err']}")
            if expect_zero_calls:
                self.assertEqual(trace["calls"], [], f"--estimate must never call a client for {argv}")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskRandomCombinations(AskMoreBase):
    """64 fixed-seed random combinations across all 5 ask pieces + explicit no-double-send call counts."""

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.repo = _init_sample_repo(cls.tmp / "rand_repo")
        cls.extra_file = cls.tmp / "rand_extra.txt"
        cls.extra_file.write_text("random extra file line for parity\n" * 4, encoding="utf-8")

    @staticmethod
    def _seed_world(home: Path) -> None:
        store = Store(home / "chorastra.db")
        for proj in ("pok", "pfail", "pnone"):
            templates.save(store, proj, "Brief", "Summarize {{topic}} with focus on {{detail}}.")
            pdir = projects.carpeta(home, proj)
            (pdir / "conocimiento").mkdir(parents=True, exist_ok=True)
            (pdir / "instrucciones.md").write_text(f"Rules for {proj}: keep answers concise.\n", encoding="utf-8")
            (pdir / "ficha.md").write_text(f"State of {proj}: billing and quota active.\n", encoding="utf-8")
        permissions.set_(home, "pok", pruebas=["python", "-c", "print('ok')"], pruebas_timeout_s=30)
        permissions.set_(home, "pfail", pruebas=["python", "-c", "import sys; print('FAILED check_rand'); sys.exit(1)"], pruebas_timeout_s=30)
        _insert_old_attempt(home, "A-old-claude-ok", "claude", native_id="sess-rand-01")
        _insert_old_attempt(home, "A-old-agy-ok", "agy", native_id="conv-rand-01")

    def test_64_seeded_random_combinations_match_python(self) -> None:
        rng = random.Random(20261228)
        repo = str(self.repo)
        extra = str(self.extra_file)
        prompts = [
            "Explain compute_quota_margin briefly",
            "Explain @file:notes.md and billing",
            "Tell me about sunny weather today",
            "¿Cómo se calcula la cuota y la reserva?",
            "Review parse_invoice_line formatting",
        ]
        cases = []
        for idx in range(64):
            lang = rng.choice(("en", "es"))
            proj = rng.choice(("pok", "pfail", "pnone"))
            use_template = rng.random() < 0.35
            use_estimate = rng.random() < 0.30
            use_session = rng.random() < 0.45
            use_and = rng.random() < 0.30
            use_json = rng.random() < 0.25
            exclude_files = rng.random() < 0.20
            use_map = rng.random() < 0.35
            find_mode = rng.choice((None, None, "terms", "auto"))
            use_file = rng.random() < 0.30
            use_checks = rng.random() < 0.35

            mode = rng.choice(("claude", "mine", "council", "auto", "auditor", "continue_claude", "continue_agy_est"))
            if mode == "continue_agy_est":
                use_estimate = True

            args: list[str] = []
            if use_template:
                args += [
                    "--template", "Brief",
                    "--var", f"topic={rng.choice(('billing', 'compute_quota_margin', 'quota'))}",
                    "--var", f"detail=margin={idx % 5}",
                ]
            else:
                args.append(rng.choice(prompts))
            if use_and:
                args += [rng.choice(("--and", "--y")), f"Extra question {idx}"]

            local = False
            if mode == "claude":
                args += ["-p", "claude"]
            elif mode == "mine":
                args += ["-p", "mine"]
                local = True
            elif mode == "council":
                args += ["-p", "claude", "-p", "mine"]
                local = True
            elif mode == "auto":
                args += ["-p", "auto"]
                local = True
            elif mode == "auditor":
                args += ["-p", "claude", "--auditor", "claude", "--auditor-model", "opus"]
            elif mode == "continue_claude":
                args += ["--continue", "A-old-claude-ok"]
                if rng.random() < 0.5:
                    args += ["-p", "claude"]
            elif mode == "continue_agy_est":
                args += ["--continue", "A-old-agy-ok"]

            args += ["--project", proj, "--repo", repo]
            if use_session:
                args += ["--session", "s1"]
                if rng.random() < 0.3:
                    args += ["--exclude", rng.choice(("history", "memory", "instructions"))]
            if exclude_files:
                args += ["--exclude", "files"]
            if use_map:
                args.append("--map")
            if find_mode == "terms":
                args += ["--find", "compute_quota_margin,parse_invoice_line"]
                if rng.random() < 0.5:
                    args += ["--budget", str(rng.choice((240, 320, 900)))]
            elif find_mode == "auto":
                # Keep --find auto on prompts guaranteed to succeed (skip non-matching identifiers)
                args += ["--find", "auto"]
                if use_template:
                    # Template expansion has no direct code identifiers -> deterministic map fallback
                    pass
                elif rng.random() < 0.5:
                    args += ["--budget", "400"]
            if use_file:
                args += ["-f", extra]
            if use_checks:
                args.append("--with-checks")
            if use_json:
                args.append("--json")
            if use_estimate:
                args.append("--estimar" if lang == "es" and rng.random() < 0.5 else "--estimate")

            cfg: dict = {"language": lang}
            if use_estimate and rng.random() < 0.5:
                cfg["allow_commercial"] = False
            case: dict = {"args": args, "before": self._seed_world, "config": cfg}
            if local:
                case["local"] = True
            if use_estimate:
                case["owned"] = False
            cases.append(case)

        self.assertGreaterEqual(len(cases), 60)
        self.compare(cases)

    def test_simulated_client_call_counts_never_double_send(self) -> None:
        repo = str(self.repo)
        extra = str(self.extra_file)
        scenarios = [
            # Single send across all new options -> exactly 1 ask call
            (["ask", "--template", "Brief", "--var", "topic=a", "--var", "detail=b", "--project", "pok", "-p", "claude"], {}, 1, 0),
            (["ask", "Check billing", "--map", "--find", "compute_quota_margin", "--with-checks", "--project", "pfail", "--repo", repo, "-p", "claude"], {}, 1, 0),
            (["ask", "Follow up", "--continue", "A-old-claude-ok", "-f", extra, "--repo", repo], {}, 1, 0),
            # Audited send -> 1 primary ask + 1 audit critique = 2 ask calls
            (["ask", "Audit this", "--map", "--repo", repo, "-p", "claude", "--auditor", "claude", "--auditor-model", "opus"], {}, 2, 0),
            # Dry-run estimate -> 0 ask calls
            (["ask", "Dry run", "--estimate", "--map", "--find", "compute_quota_margin", "--with-checks", "--project", "pfail", "--repo", repo, "-p", "claude"], {"allow_commercial": False}, 0, 0),
            # Rejections handed over to Python -> 0 ask calls (never sent once in Rust then again in Python!)
            (["ask", "Conflict", "--template", "Brief", "--project", "pok", "-p", "claude"], {}, 0, 2),
            (["ask", "Wrong prov", "--continue", "A-old-claude-ok", "-p", "mine"], {}, 0, 2),
            (["ask", "Paid off", "--map", "--repo", repo, "-p", "claude"], {"allow_commercial": False}, 0, 2),
            (["ask", "Bad budget", "--map", "--repo", repo, "-p", "claude"], {"context_char_budget": 40}, 0, 2),
        ]
        for argv, cfg, expected_asks, expected_code in scenarios:
            with self.subTest(argv=argv, cfg=cfg):
                home = self.home(**cfg)
                _, trace = self.ask([str(RUST)], home, argv, before=self._seed_world)
                self.assertEqual(trace["code"], expected_code, trace["err"])
                ask_calls = [json.loads(c) for c in trace["calls"] if json.loads(c).get("kind") == "ask"]
                self.assertEqual(len(ask_calls), expected_asks, f"Unexpected ask call count for {argv}: {ask_calls}")


if __name__ == "__main__":
    unittest.main()
