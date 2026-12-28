"""Parity tests for native Rust refusals across all 9 model-sending commands:
ask, agent, approve-plan, duel, delegate, plan, orchestrator, follow, and reassign.

Every refusal is verified in both English and Spanish with `CHORASTRA_PYTHON=no-such-python`
(proving Rust explains the refusal without invoking Python) and against isolated simulated
clients and a local HTTP test server (proving ZERO model calls are ever launched on refusal).
"""
from __future__ import annotations

import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from datetime import datetime, timedelta, timezone
from pathlib import Path

from chorastra import permissions
from chorastra.store import Store
from tests.test_rust_ask import LocalServer, Sending
from tests.test_rust_chats import compaction
from tests.test_rust_files import PNG
from tests.test_rust_parity import PYTHON, ROOT, RUST


def _git(repo: Path, *args: str) -> str:
    res = subprocess.run(
        ["git", "-C", str(repo), *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=True,
    )
    return res.stdout.strip()


def _make_git_repo(root: Path, files: dict[str, str], *, commit: bool = True) -> Path:
    root.mkdir(parents=True, exist_ok=True)
    _git(root, "init", "-q")
    _git(root, "config", "user.name", "tester")
    _git(root, "config", "user.email", "tester@localhost")
    _git(root, "config", "commit.gpgsign", "false")
    for rel, content in files.items():
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    if commit and files:
        _git(root, "add", "-A")
        _git(root, "commit", "-q", "-m", "initial")
    return root


def _seed_task(
    home: Path,
    tid: str,
    kind: str = "ask",
    *,
    objective: str = "Test task",
    status: str = "completed",
    meta: dict | None = None,
    attempts: list[dict] | None = None,
) -> None:
    with Store(home / "chorastra.db").tx() as c:
        c.execute(
            "INSERT INTO tasks(id,kind,objective,status,meta,created_at,updated_at) VALUES(?,?,?,?,?,1,1)",
            (tid, kind, objective, status, json.dumps(meta if meta is not None else {}, ensure_ascii=False)),
        )
        for att in attempts or ():
            c.execute(
                "INSERT INTO attempts(id,task_id,provider,model,simulated,status,native_id,superseded_by,"
                "output,error_class,error,prompt_sha,prompt_chars,started_at,ended_at,usage) "
                "VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,1,2,?)",
                (
                    att["id"],
                    tid,
                    att.get("provider", "claude"),
                    att.get("model"),
                    int(bool(att.get("simulated", False))),
                    att.get("status", "succeeded"),
                    att.get("native_id"),
                    att.get("superseded_by"),
                    att.get("output", ""),
                    att.get("error_class"),
                    att.get("error"),
                    att.get("prompt_sha", "0" * 16),
                    att.get("prompt_chars", 10),
                    json.dumps(att.get("usage", {}), ensure_ascii=False),
                ),
            )


class SendRefusalBase(Sending):
    """Strict refusal parity harness: compares Python vs Rust with CHORASTRA_PYTHON=no-such-python
    and proves zero model invocations across every stub client and the local HTTP server."""

    CLIENTS = ("claude", "agy", "codex")

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls.work_tmp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(cls.work_tmp.cleanup)
        cls.work = Path(cls.work_tmp.name).resolve()

        # Clean committed repo for mentions, delegate, agent, plan, duel
        cls.repo = _make_git_repo(
            cls.work / "repo",
            {
                "app.py": (
                    "def add(a, b):\n"
                    "    return a + b\n\n"
                    "def with_secret():\n"
                    f"    token = '{'sk'}-1234567890abcdefghijklmnop'\n"
                    "    return token\n"
                ),
                "broken.py": "def bad(:\n    pass\n",
                "notes.txt": "line one\nline two\nline three\n",
                "empty.txt": "",
                "binary.dat": "\x00",
                "secret_file.txt": "api_key = 'abcdef1234567890'\n",
                "test_app.py": "import unittest\nclass T(unittest.TestCase):\n    def test_ok(self): self.assertEqual(1, 1)\n",
            },
        )
        # Overwrite binary.dat with non-UTF-8 bytes (keep committed version clean via separate untracked file too)
        cls.non_utf8 = cls.work / "bad_utf8.txt"
        cls.non_utf8.write_bytes(b"\xff\xfe\xfd invalid utf8")
        cls.secret_txt = cls.work / "note_bearer.txt"
        cls.secret_txt.write_text("Bearer abcdefghijklmnopqrstuvwxyz123456\n", encoding="utf-8")
        cls.cred_env = cls.work / ".env"
        cls.cred_env.write_text("FOO=bar\n", encoding="utf-8")
        cls.big_file = cls.work / "huge.txt"
        cls.big_file.write_bytes(b"a" * (2_000_005))
        cls.good_txt = cls.work / "plain.txt"
        cls.good_txt.write_text("hello world\nsecond line\n", encoding="utf-8")
        cls.empty_txt = cls.work / "empty.txt"
        cls.empty_txt.write_text("", encoding="utf-8")
        cls.img_ok = cls.work / "pic.png"
        cls.img_ok.write_bytes(PNG)
        cls.img_bad = cls.work / "fake.png"
        cls.img_bad.write_bytes(b"not a valid image header")
        cls.img_big = cls.work / "big.png"
        cls.img_big.write_bytes(PNG + b"\x00" * 1024)
        cls.mcp_json = cls.work / "mcp.json"
        cls.mcp_json.write_text('{"mcpServers": {}}\n', encoding="utf-8")

        # Non-git dir, empty git repo (no commits), dirty git repo, untracked file repo
        cls.non_git = cls.work / "plain_dir"
        cls.non_git.mkdir()
        (cls.non_git / "readme.txt").write_text("hi\n", encoding="utf-8")
        cls.no_commits_repo = _make_git_repo(cls.work / "no_commits", {}, commit=False)
        cls.dirty_repo = _make_git_repo(cls.work / "dirty_repo", {"app.py": "def add(a, b):\n    return a + b\n"})
        (cls.dirty_repo / "app.py").write_text("def add(a, b):\n    return a - b\n", encoding="utf-8")
        cls.untracked_repo = _make_git_repo(cls.work / "untracked_repo", {"app.py": "def add(a, b):\n    return a + b\n"})
        (cls.untracked_repo / "extra.py").write_text("def extra():\n    return 1\n", encoding="utf-8")
        cls.repo_head = _git(cls.repo, "rev-parse", "HEAD")

        # Repo with non-UTF-8 file for @file mention tests
        cls.mention_repo = _make_git_repo(cls.work / "mention_repo", {"ok.txt": "alpha\nbeta\n"})
        (cls.mention_repo / "bin.txt").write_bytes(b"\xff\xfe\xfd")
        (cls.mention_repo / ".env").write_text("A=1\n", encoding="utf-8")
        (cls.mention_repo / "sec.txt").write_text("gh" + "p_123456789012345678901234567890123456\n", encoding="utf-8")
        cls.escape_symlink = None
        try:
            link = cls.mention_repo / "escape_link.txt"
            os.symlink(cls.good_txt, link)
            cls.escape_symlink = link
        except OSError:
            pass

        # Protected directory via protected_paths.json
        cls.protected_dir = cls.work / "vault_blocked"
        cls.protected_dir.mkdir()
        (cls.protected_dir / "doc.txt").write_text("restricted\n", encoding="utf-8")

    def home(self, language="en", account=True, **config) -> Path:
        home = super().home(language=language, account=account, **config)
        # Ensure codex is present in providers map when not overridden
        cfg_path = home / "config.json"
        cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
        cfg.setdefault("providers", {}).setdefault("codex", {"enabled": True, "data": ["personal", "public"]})
        if "providers" in config:
            for k, v in config["providers"].items():
                cfg["providers"][k] = v
        cfg_path.write_text(json.dumps(cfg), encoding="utf-8")
        # Add vault_blocked to protected_paths.json in this isolated test home
        (home / "protected_paths.json").write_text(json.dumps({"components": ["vault_blocked"]}), encoding="utf-8")
        return home

    def _run_one(self, cmd_prefix, home: Path, argv: list[str], *, before=None, env: dict | None = None, is_rust: bool):
        if before:
            before(home)
        extra_env = dict(env or {})
        if is_rust:
            extra_env.setdefault("CHORASTRA_PYTHON", "no-such-python")
        before_http = len(LocalServer.asked)
        proc = subprocess.Popen(
            [*cmd_prefix, *argv],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=ROOT,
            env=self.environment(home, **extra_env),
        )
        out, err = proc.communicate(b"", timeout=60)
        http_calls = LocalServer.asked[before_http:]
        notes = [json.loads(p.read_text(encoding="utf-8")) for p in sorted((home / "notes").iterdir())]
        ask_calls = [n for n in notes if n.get("kind") == "ask" or (n.get("name") == "codex" and n.get("told", {}).get("method") not in ("initialize", "initialized", "account/rateLimits/read"))]
        trace = self.trace(home, proc.returncode, out, err)
        trace["map_exists"] = (home / "maps" / "mapa.md").is_file()
        trace["orq_json"] = (home / "orquestacion.json").read_text(encoding="utf-8") if (home / "orquestacion.json").is_file() else None
        return trace, ask_calls, http_calls

    def environment(self, home, **env):
        base = super().environment(home, **env)
        if "PATH" not in env:
            parts = base["PATH"].split(os.pathsep)
            for extra in (shutil.which("git"), sys.executable):
                if extra:
                    parent = str(Path(extra).resolve().parent)
                    if parent not in parts:
                        parts.append(parent)
            base["PATH"] = os.pathsep.join(parts)
        return base

    def compare_refusals(self, cases: list[dict]) -> None:
        expanded = []
        for case in cases:
            for lang in case.get("langs", ("en", "es")):
                expanded.append((case, lang))

        def run_pair(item):
            case, lang = item
            cfg = {"language": lang, **(case.get("config") or {})}
            py_home = self.home(account=case.get("account", True), **cfg)
            rs_home = self.home(account=case.get("account", True), **cfg)
            py = self._run_one(PYTHON, py_home, case["argv"], before=case.get("before"), env=case.get("env"), is_rust=False)
            rs = self._run_one([str(RUST)], rs_home, case["argv"], before=case.get("before"), env=case.get("env"), is_rust=True)
            return case, lang, py, rs

        with ThreadPoolExecutor(6) as pool:
            for case, lang, (py_trace, py_sends, py_http), (rs_trace, rs_sends, rs_http) in pool.map(run_pair, expanded):
                argv = case["argv"]
                expected_code = case.get("expected_code", 2)
                expect_zero_sends = case.get("expect_zero_sends", True)
                with self.subTest(label=case.get("label") or " ".join(argv[:3]), lang=lang, argv=argv):
                    self.assertEqual(py_trace["code"], expected_code, f"Python unexpected code:\n{py_trace['err']}")
                    self.assertEqual(rs_trace["code"], expected_code, f"Rust unexpected code:\n{rs_trace['err']}")
                    if expect_zero_sends:
                        self.assertEqual(rs_sends, [], f"Rust invoked simulated client on refusal: {rs_sends}")
                        self.assertEqual(rs_http, [], f"Rust sent HTTP request to local server on refusal: {rs_http}")
                        self.assertEqual(py_sends, [], f"Python invoked simulated client on refusal: {py_sends}")
                    for blocked in case.get("no_send_providers", ()):
                        rs_blocked = [n for n in rs_sends if n.get("name") == blocked]
                        py_blocked = [n for n in py_sends if n.get("name") == blocked]
                        self.assertEqual(rs_blocked, [], f"Rust sent to refused provider {blocked}: {rs_blocked}")
                        self.assertEqual(py_blocked, [], f"Python sent to refused provider {blocked}: {py_blocked}")

                    for tr in (py_trace, rs_trace):
                        tr.pop("calls", None)
                        tr.pop("quota_obs", None)
                        for key in ("out", "err"):
                            tr[key] = re.sub(r"D-[0-9a-f]{10}", "<D>", tr[key])
                        tr["events"] = [
                            (tid, aid, etype, re.sub(r"D-[0-9a-f]{10}", "<D>", re.sub(r'"ts": \d+(?:\.\d+)?', '"ts": <t>', data or "")))
                            for tid, aid, etype, data in tr["events"]
                        ]
                        tr["tasks"] = [
                            (tid, kind, obj, status, parent, cancel, re.sub(r"D-[0-9a-f]{10}", "<D>", re.sub(r'"ts": \d+(?:\.\d+)?', '"ts": <t>', meta or "")))
                            for tid, kind, obj, status, parent, cancel, meta in tr["tasks"]
                        ]
                        tr["attempts"] = [row[:-1] for row in tr["attempts"]]
                        if argv and argv[0] == "duel":
                            # Python's duel runs agents in a ThreadPoolExecutor, so two parallel
                            # admission-failed rows can land in either order in SQLite.
                            tr["attempts"] = sorted(tr["attempts"], key=lambda r: (r[0].startswith("<A"), r[2], r[5], r[11] or "", r[12] or ""))
                            tr["attempts"] = [["<A>" if r[0].startswith("<A") else r[0], *r[1:]] for r in tr["attempts"]]
                            tr["events"] = sorted(tr["events"], key=lambda e: (e[0], e[2], e[3]))
                            tr["events"] = [(t, "<A>" if a and a.startswith("<A") else a, et, d) for t, a, et, d in tr["events"]]

                    self.maxDiff = 6000
                    for part in ("code", "out", "err", "tasks", "attempts", "events", "accounts", "notes", "files", "map_exists", "orq_json"):
                        self.assertEqual(py_trace[part], rs_trace[part], f"{part} mismatch for {argv} ({lang})")

    def assert_refused(
        self,
        argv: list[str],
        *,
        config: dict | None = None,
        env: dict | None = None,
        before=None,
        langs: tuple[str, ...] = ("en", "es"),
        expected_code: int = 2,
        expect_zero_sends: bool = True,
        no_send_providers: tuple[str, ...] = (),
        account: bool = True,
        label: str = "",
    ) -> None:
        self._pending_cases.append({
            "argv": argv,
            "config": config,
            "env": env,
            "before": before,
            "langs": langs,
            "expected_code": expected_code,
            "expect_zero_sends": expect_zero_sends,
            "no_send_providers": no_send_providers,
            "account": account,
            "label": label,
        })

    def setUp(self) -> None:
        self._pending_cases: list[dict] = []

    def tearDown(self) -> None:
        if self._pending_cases:
            cases, self._pending_cases = self._pending_cases, []
            self.compare_refusals(cases)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskDataQuotaAndGuards(SendRefusalBase):
    """Data classes, commercial permission, quota/reserve/account/spend/access/nesting/self-call guards."""

    def test_data_classes_and_commercial_matrix(self) -> None:
        # Unknown data class rejected across local and commercial providers
        for prov in ("mine", "claude", "agy", "codex"):
            self.assert_refused(["ask", "hello", "-p", prov, "--data", "confidential"], label=f"unknown-data-{prov}")
        # Work data disallowed on claude/agy/codex/mine when providers only allow personal+public
        for prov in ("mine", "claude", "agy", "codex"):
            self.assert_refused(["ask", "secret", "-p", prov, "--data", "work"], label=f"work-data-{prov}")
        # Synthetic data disallowed when only public is configured
        pub_only = {"providers": {"mine": {"enabled": True, "data": ["public"]}, "claude": {"enabled": True, "data": ["public"]}}}
        for data in ("synthetic", "personal", "work"):
            self.assert_refused(["ask", "hi", "-p", "mine", "--data", data], config=pub_only, label=f"mine-pub-only-{data}")
            self.assert_refused(["ask", "hi", "-p", "claude", "--data", data], config=pub_only, label=f"claude-pub-only-{data}")
        # Provider explicitly disabled
        disabled = {"providers": {"claude": {"enabled": False, "data": ["personal"]}, "mine": {"enabled": False, "data": ["personal"]}}}
        self.assert_refused(["ask", "hi", "-p", "claude"], config=disabled, label="claude-disabled")
        self.assert_refused(["ask", "hi", "-p", "mine"], config=disabled, label="mine-disabled")
        # Commercial usage off blocks claude, agy, agy-claude, codex (even for public data!)
        for prov in ("claude", "agy", "agy-claude", "codex"):
            self.assert_refused(["ask", "hi", "-p", prov, "--data", "public"], config={"allow_commercial": False}, label=f"commercial-off-{prov}")
        # --estimate allows allow_commercial=False, but STILL refuses disabled provider and disallowed data class
        self.assert_refused(["ask", "hi", "--estimate", "--data", "work", "-p", "claude"], config={"allow_commercial": False}, label="est-work")
        self.assert_refused(["ask", "hi", "--estimate", "-p", "claude"], config=disabled, label="est-disabled")

    def test_quota_reserve_account_spend_access_nesting_and_self_call(self) -> None:
        def unconfirmed(provider: str):
            def _seed(home: Path) -> None:
                with Store(home / "chorastra.db").tx() as c:
                    c.execute(
                        "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) "
                        "VALUES(?,'new','fp-new',0,'manual',?)",
                        (provider, time.time()),
                    )
            return _seed

        def busy(home: Path) -> None:
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE attempts SET started_at=?", (time.time(),))

        def exhausted_claude(home: Path) -> None:
            with Store(home / "chorastra.db").tx() as c:
                c.execute(
                    "INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at) "
                    "VALUES('claude','session','5h','%',0.0,'2030-01-01T00:00:00Z','exhausted','claude /usage',?)",
                    (time.time(),),
                )

        def stale_claude(home: Path) -> None:
            with Store(home / "chorastra.db").tx() as c:
                c.execute(
                    "INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at) "
                    "VALUES('claude','session','5h','%',50.0,'2030-01-01T00:00:00Z','ok','claude /usage',1)",
                )

        # Reserve guard (at/below reserve %) on claude and agy
        self.assert_refused(["ask", "hi", "-p", "claude"], env={"STUB_MODE": "low"}, label="claude-reserve")
        self.assert_refused(["ask", "hi", "-p", "agy"], env={"STUB_MODE": "low"}, label="agy-reserve")
        # Exhausted quota (0% remaining with reserve=0)
        self.assert_refused(
            ["ask", "hi", "-p", "claude"],
            config={"quota_reserve_pct": 0},
            before=exhausted_claude,
            label="claude-exhausted",
        )
        # Stale and unknown quota in -p auto (only claude configured, refresh fails)
        claude_only = {
            "auto_commercial": True,
            "local_models": {},
            "providers": {
                "claude": {"enabled": True, "data": ["personal", "public"]},
                "agy": {"enabled": False, "data": ["personal"]},
                "agy-claude": {"enabled": False, "data": ["personal"]},
                "codex": {"enabled": False, "data": ["personal"]},
            },
        }
        self.assert_refused(
            ["ask", "hi", "-p", "auto"],
            config=claude_only,
            before=stale_claude,
            env={"STUB_MODE": "usage-fails"},
            label="auto-stale-quota",
        )
        self.assert_refused(
            ["ask", "hi", "-p", "auto"],
            config=claude_only,
            env={"STUB_MODE": "usage-fails"},
            label="auto-unknown-quota",
        )
        # Multi-provider ask where one provider is refused blocks BOTH (0 sends to mine and claude)
        self.assert_refused(
            ["ask", "hi", "-p", "mine", "-p", "claude"],
            config={"allow_commercial": False},
            label="multi-provider-one-refused",
        )
        # Unconfirmed account blocks spend
        self.assert_refused(["ask", "hi", "-p", "claude"], before=unconfirmed("claude"), label="claude-unconfirmed-account")
        self.assert_refused(["ask", "hi", "-p", "agy"], before=unconfirmed("agy"), label="agy-unconfirmed-account")
        # agy usage check failure (fail-closed)
        self.assert_refused(["ask", "hi", "-p", "agy"], env={"STUB_MODE": "usage-fails"}, label="agy-usage-fails")
        # Signed out client
        self.assert_refused(["ask", "hi", "-p", "claude"], env={"STUB_MODE": "signed-out"}, label="claude-signed-out")
        self.assert_refused(["ask", "hi", "-p", "agy"], env={"STUB_MODE": "signed-out"}, label="agy-signed-out")
        # Missing client binary on PATH
        empty_bin = self.work / "empty_bin"
        empty_bin.mkdir(exist_ok=True)
        system = [p for p in os.environ["PATH"].split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
        no_client_path = os.pathsep.join([str(empty_bin), *system])
        self.assert_refused(["ask", "hi", "-p", "agy"], env={"PATH": no_client_path}, label="agy-missing-client")
        # Burst limit & daily input budget
        self.assert_refused(["ask", "hi", "-p", "claude"], config={"burst_max_commercial": 3}, before=busy, label="burst-limit")
        self.assert_refused(["ask", "hi", "-p", "claude"], config={"daily_input_budget": {"claude": 40_000}}, before=busy, label="daily-budget")
        # Nesting guard
        self.assert_refused(["ask", "hi", "-p", "mine"], env={"CHORASTRA_DEPTH": "1"}, label="nesting-depth-1")
        self.assert_refused(["ask", "hi", "-p", "mine"], env={"CHORASTRA_DEPTH": "bad"}, label="nesting-depth-nonint")
        # Claude, Antigravity and Codex self-call guards + non-TTY --allow-self refusal
        self.assert_refused(["ask", "hi", "-p", "claude"], env={"CLAUDECODE": "1"}, label="claude-self-call")
        self.assert_refused(["ask", "hi", "-p", "claude", "--allow-self"], env={"CLAUDECODE": "1"}, label="claude-allow-self-nontty")
        self.assert_refused(["ask", "hi", "-p", "agy"], env={"ANTIGRAVITY_AGENT": "1"}, label="agy-self-call")
        self.assert_refused(["ask", "hi", "-p", "codex"], env={"CODEX_SANDBOX": "1"}, label="codex-self-call")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAskOptionsTemplatesFilesAndAuditor(SendRefusalBase):
    """Providers, auto-routing, templates, --continue, files, mentions, images, checks, tools, session, auditor."""

    def test_providers_routing_launchers_and_models(self) -> None:
        # Missing provider, duplicate provider, unknown provider, ollama hint
        self.assert_refused(["ask", "hi"], label="no-provider")
        self.assert_refused(["ask", "hi", "-p", "claude", "-p", "claude"], label="dup-provider")
        self.assert_refused(["ask", "hi", "-p", "nobody"], label="unknown-provider")
        self.assert_refused(["ask", "hi", "-p", "ollama"], label="ollama-existing-hint")
        # -p auto with no admissible provider (commercial preferred while auto_commercial=False, or work data)
        self.assert_refused(["ask", "hi", "-p", "auto", "--prefer", "commercial"], label="auto-no-commercial")
        self.assert_refused(["ask", "hi", "-p", "auto", "--data", "work"], label="auto-no-work")
        # Multiple providers with -m
        self.assert_refused(["ask", "hi", "-p", "claude", "-p", "mine", "-m", "opus"], label="multi-provider-model")
        # agy-claude non-claude model
        self.assert_refused(["ask", "hi", "-p", "agy-claude", "-m", "gemini-4-hydrogen"], label="agy-claude-bad-model")
        # Local launcher schema and offline/conflict refusals
        self.assert_refused(["ask", "hi", "-p", "down"], config={"local_launchers": "bad"}, label="launchers-map")
        self.assert_refused(["ask", "hi", "-p", "down"], config={"local_launchers": {"down": "bad"}}, label="launcher-config")
        self.assert_refused(["ask", "hi", "-p", "down"], config={"local_launchers": {"down": {"script": ""}}}, label="launcher-fields")
        self.assert_refused(
            ["ask", "hi", "-p", "down"],
            config={"local_launchers": {"down": {"script": str(self.protected_dir / "run.ps1"), "profile": "p"}}},
            label="launcher-protected",
        )
        self.assert_refused(
            ["ask", "hi", "-p", "down"],
            config={"local_launchers": {"down": {"script": str(self.work / "no_such_launcher.ps1"), "profile": "p"}}},
            label="launcher-offline",
        )
        self.assert_refused(
            ["ask", "hi", "-p", "down", "-p", "mine"],
            config={
                "local_launchers": {
                    "down": {"script": str(self.work / "a.ps1"), "profile": "p1"},
                    "mine": {"script": str(self.work / "b.ps1"), "profile": "p2"},
                }
            },
            label="launcher-conflict",
        )

    def test_templates_prompt_continue_and_session(self) -> None:
        def seed_templates(home: Path) -> None:
            with Store(home / "chorastra.db").tx() as c:
                c.execute(
                    "INSERT INTO project_templates(project,name_key,name,body) "
                    "VALUES('demo','greet','Greet','Hello {{who}}!')"
                )
                c.execute(
                    "INSERT INTO project_templates(project,name_key,name,body) "
                    "VALUES('demo','repeat','Repeat',?)",
                    (" ".join(["{{who}}"] * 12),),
                )

        def seed_continue(home: Path) -> None:
            _seed_task(home, "T-c1", attempts=[{"id": "A-no-native", "provider": "claude", "status": "succeeded", "native_id": None}])
            _seed_task(home, "T-c2", attempts=[{"id": "A-claude-ok", "provider": "claude", "status": "succeeded", "native_id": "sess-1"}])

        # Prompt & template refusals
        self.assert_refused(["ask", "   ", "-p", "fake"], label="empty-prompt")
        self.assert_refused(["ask", "hi", "--template", "Greet", "-p", "fake"], before=seed_templates, label="template-conflict")
        self.assert_refused(["ask", "hi", "--var", "who=x", "-p", "fake"], label="var-without-template")
        self.assert_refused(["ask", "--template", "Greet", "--project", "demo", "--var", "badvar", "-p", "fake"], before=seed_templates, label="var-no-eq")
        self.assert_refused(["ask", "--template", "Greet", "--project", "demo", "--var", "who=a", "--var", "who=b", "-p", "fake"], before=seed_templates, label="var-dup")
        self.assert_refused(["ask", "--template", "Greet", "--project", "../bad", "-p", "fake"], label="tpl-bad-project")
        self.assert_refused(["ask", "--template", "", "--project", "demo", "-p", "fake"], label="tpl-empty-name")
        self.assert_refused(["ask", "--template", "Missing", "--project", "demo", "-p", "fake"], before=seed_templates, label="tpl-not-found")
        self.assert_refused(["ask", "--template", "Greet", "--project", "demo", "--var", "who=a", "--var", "extra=b", "-p", "fake"], before=seed_templates, label="tpl-unknown-field")
        self.assert_refused(["ask", "--template", "Greet", "--project", "demo", "-p", "fake"], before=seed_templates, label="tpl-missing-field")
        self.assert_refused(
            ["ask", "--template", "Repeat", "--project", "demo", "--var", f"who={'x' * 7_500}", "-p", "fake"],
            before=seed_templates,
            label="tpl-oversized",
        )
        # --continue refusals
        self.assert_refused(["ask", "next", "--continue", "A-missing"], label="cont-missing")
        self.assert_refused(["ask", "next", "--continue", "A-no-native"], before=seed_continue, label="cont-no-native")
        self.assert_refused(["ask", "next", "--continue", "A-claude-ok", "-p", "mine"], before=seed_continue, label="cont-wrong-provider")
        self.assert_refused(["ask", "next", "--continue", "A-claude-ok", "-p", "claude", "-p", "mine"], before=seed_continue, label="cont-multi-provider")
        # --session invalid name & compaction data class mismatch
        self.assert_refused(["ask", "hi", "-p", "fake", "--session", ".bad"], label="bad-session")
        self.assert_refused(["ask", "hi", "-p", "fake", "--session", "ok", "--project", "a/b"], label="bad-project-session")
        self.assert_refused(
            ["ask", "hi", "-p", "claude", "--session", "s", "--project", "general", "--data", "public"],
            before=compaction(data="work"),
            label="compaction-data-mismatch",
        )

    def test_files_mentions_images_find_checks_and_tools(self) -> None:
        # -f refusals
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.work / "nope.txt")], label="file-missing")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.non_git)], label="file-is-dir")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.protected_dir / "doc.txt")], label="file-protected")
        self.assert_refused(["ask", "hi", "-p", "claude", "-f", str(self.cred_env)], label="file-credential")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.big_file)], label="file-too-big")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.non_utf8)], label="file-not-utf8")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", f"{self.good_txt}:1-99"], label="file-bad-range")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.empty_txt)], label="file-empty-range")
        self.assert_refused(["ask", "hi", "-p", "claude", "-f", str(self.secret_txt)], label="file-secret")
        self.assert_refused(["ask", "hi", "-p", "fake", "-f", str(self.good_txt)], config={"context_char_budget": 10}, label="file-over-budget")
        # @mentions refusals
        self.assert_refused(["ask", "see @file:missing.txt", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-missing")
        self.assert_refused(["ask", "see @file:../plain.txt", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-parent")
        self.assert_refused(["ask", "see @file:.git/config", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-reserved")
        self.assert_refused(["ask", "see @file:.env", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-credential")
        self.assert_refused(["ask", "see @file:bin.txt", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-not-utf8")
        self.assert_refused(["ask", "see @file:ok.txt:1-99", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-bad-range")
        self.assert_refused(["ask", "see @file:sec.txt", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-secret")
        self.assert_refused(["ask", "see @file:ok.txt", "-p", "fake", "--repo", str(self.mention_repo)], config={"context_char_budget": 5}, label="mention-budget")
        self.assert_refused(["ask", "see @diff", "-p", "fake", "--repo", str(self.non_git)], label="mention-diff-no-git")
        self.assert_refused(["ask", "see @diff", "-p", "fake", "--repo", str(self.work / "no_repo")], label="mention-no-repo")
        self.assert_refused(["ask", "see @map:ok.txt", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-map-not-dir")
        if self.escape_symlink is not None:
            self.assert_refused(["ask", "see @file:escape_link.txt", "-p", "fake", "--repo", str(self.mention_repo)], label="mention-symlink-escape")
        # --image refusals
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.work / "no.png")], label="img-missing")
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.protected_dir / "doc.txt")], label="img-protected")
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.cred_env)], label="img-credential")
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.img_bad)], label="img-bad-magic")
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.img_big)], config={"image_max_bytes": 100}, label="img-too-big")
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.img_ok), "--image", str(self.img_ok)], label="img-duplicate")
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.img_ok)], config={"image_max_count": 0}, label="img-too-many")
        self.assert_refused(["ask", "hi", "-p", "agy", "--image", str(self.img_ok)], label="img-no-vision-agy")
        self.assert_refused(["ask", "hi", "-p", "mine", "--image", str(self.img_ok)], label="img-no-vision-local")
        # --find auto no terms & --with-checks bad folder
        self.assert_refused(["ask", "Check 'zzz_nonexistent_token'", "--find", "auto", "--repo", str(self.repo), "-p", "fake"], label="find-no-terms")
        self.assert_refused(["ask", "hi", "--with-checks", "--repo", str(self.work / "no_repo"), "-p", "fake"], label="checks-bad-folder")
        self.assert_refused(["ask", "hi", "--with-checks", "--repo", str(self.protected_dir), "-p", "fake"], label="checks-protected-folder")
        # --tool refusals
        self.assert_refused(["ask", "hi", "-p", "agy", "--tool", "web"], label="tool-bad-provider")
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", "shell"], label="tool-unknown")
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", "web", "--tool", "web"], label="tool-dup-web")
        self.assert_refused(["ask", "hi", "-p", "codex", "--tool", f"mcp:{self.mcp_json}"], label="tool-mcp-codex")
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", f"mcp:{self.mcp_json}", "--tool", f"mcp:{self.mcp_json}"], label="tool-dup-mcp")
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", "mcp:bad.txt"], label="tool-mcp-ext")
        self.assert_refused(["ask", "hi", "-p", "claude", "--tool", f"mcp:{self.work / 'missing.json'}"], label="tool-mcp-missing")

    def test_auditor_pre_send_and_post_task_refusals(self) -> None:
        self.assert_refused(["ask", "hi", "-p", "claude", "--auditor-model", "opus"], label="auditor-model-only")
        self.assert_refused(["ask", "hi", "-p", "auto", "--auditor", "claude"], label="auditor-with-auto")
        self.assert_refused(["ask", "hi", "-p", "claude", "-p", "mine", "--auditor", "agy"], label="auditor-multi-provider")
        self.assert_refused(["ask", "hi", "-p", "claude", "--auditor", "nobody"], label="auditor-unknown")
        self.assert_refused(["ask", "hi", "-p", "claude", "--auditor", "agy", "--image", str(self.img_ok)], label="auditor-no-vision")
        self.assert_refused(["ask", "hi", "-p", "mine", "--auditor", "claude"], config={"allow_commercial": False}, label="auditor-commercial-off")
        self.assert_refused(["ask", "hi", "-p", "mine", "--auditor", "claude"], env={"STUB_MODE": "low"}, label="auditor-low-quota")
        self.assert_refused(["ask", "hi", "-p", "claude", "--auditor", "claude"], label="auditor-same-model")
        # Post-task auditor refusal: primary claude runs, auditor agy hits burst_max_commercial=1 -> exit 3, 0 auditor calls
        self.assert_refused(
            ["ask", "hi", "-p", "claude", "--auditor", "agy"],
            config={"burst_max_commercial": 1},
            expected_code=3,
            expect_zero_sends=False,
            no_send_providers=("agy",),
            label="auditor-post-task-burst",
        )


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestAgentPlanDuelDelegateFollowReassignRefusals(SendRefusalBase):
    """Refusal parity and zero client calls for agent, approve-plan, orchestrator, plan, duel, delegate, follow, reassign."""

    def test_agent_and_approve_plan_refusals(self) -> None:
        def set_codex_tools(home: Path) -> None:
            permissions.set_(home, "p1", modo="edicion", herramientas=["Read"])

        def set_bad_mode(home: Path) -> None:
            (home / "permisos.json").write_text(json.dumps({"p1": {"modo": "bogus"}}), encoding="utf-8")

        def seed_continue_cases(home: Path) -> None:
            _seed_task(home, "T-ask1", kind="ask")
            _seed_task(home, "T-disc", kind="agent", meta={"discarded": True, "workcopy": {"work": str(home / "work" / "T-disc"), "folder": str(self.repo)}})
            _seed_task(home, "T-app", kind="agent", meta={"applied": {"applied": ["a.py"]}, "workcopy": {"work": str(home / "work" / "T-app"), "folder": str(self.repo)}})
            _seed_task(home, "T-out", kind="agent", meta={"workcopy": {"work": str(self.work / "escape"), "folder": str(self.repo)}})
            _seed_task(home, "T-other", kind="agent", meta={"workcopy": {"work": str(home / "work" / "T-other"), "folder": str(self.non_git)}})
            _seed_task(home, "T-gone", kind="agent", meta={"workcopy": {"work": str(home / "work" / "T-gone"), "folder": str(self.repo)}})

        def seed_approve_cases(home: Path) -> None:
            _seed_task(home, "T-edit", kind="agent", meta={"modo": "edicion", "mode": "edit"})
            _seed_task(home, "T-failplan", kind="agent", meta={"modo": "preguntar"}, attempts=[{"id": "A-fp", "provider": "claude", "status": "failed"}])
            _seed_task(
                home,
                "T-okplan",
                kind="agent",
                meta={"modo": "preguntar", "project": "general", "workcopy": {"work": str(home / "work" / "T-okplan"), "folder": str(self.repo), "rel": "", "mode": "copy", "base": "0" * 40}},
                attempts=[{"id": "A-okp", "provider": "claude", "status": "succeeded", "output": "Plan step 1"}],
            )
            (home / "work" / "T-okplan").mkdir(parents=True, exist_ok=True)
            _seed_task(
                home,
                "T-outplan",
                kind="agent",
                meta={"modo": "preguntar", "workcopy": {"work": str(self.work / "escape"), "folder": str(self.repo)}},
                attempts=[{"id": "A-outp", "provider": "claude", "status": "succeeded", "output": "Plan"}],
            )

        self.assert_refused(["agent", str(self.repo), "fix", "--session", ".bad"], label="agent-bad-session")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "nobody"], label="agent-unknown-provider")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "claude"], config={"allow_commercial": False}, label="agent-commercial-off")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "claude", "--data", "work"], label="agent-work-data")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "codex", "--confirm-spend"], env={"CODEX_SANDBOX": "1"}, label="agent-codex-self")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "claude", "--project", "bad/proj"], label="agent-bad-project")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "claude", "--project", "p1"], before=set_bad_mode, label="agent-bad-mode")
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "codex", "--project", "p1"], before=set_codex_tools, label="agent-codex-tools")
        # Spend threshold refusal (agy has unmeasured fixed cost; claude has fixed cost ~12346 > 100)
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "agy"], label="agent-spend-unmeasured")
        self.assert_refused(
            ["agent", str(self.repo), "fix", "-p", "claude", "--project", "tight"],
            before=lambda h: permissions.set_(h, "tight", umbral_tokens=100),
            label="agent-spend-over",
        )
        # --continue-copy refusals
        for tid, lbl in (
            ("T-missing", "cc-missing"),
            ("T-ask1", "cc-not-agent"),
            ("T-disc", "cc-discarded"),
            ("T-app", "cc-applied"),
            ("T-out", "cc-outside"),
            ("T-other", "cc-other-folder"),
            ("T-gone", "cc-gone"),
        ):
            self.assert_refused(["agent", str(self.repo), "fix", "-p", "mine", "--continue-copy", tid], before=seed_continue_cases, label=lbl)
        # Invalid scope pattern
        self.assert_refused(["agent", str(self.repo), "fix", "-p", "mine", "--allow-path", "../escape/**"], label="agent-bad-scope")
        # workcopy.prepare refusals (also verifies exact DB admission-failed task parity!)
        self.assert_refused(["agent", str(self.work / "no_dir"), "fix", "-p", "mine"], label="agent-missing-folder")
        self.assert_refused(["agent", str(self.protected_dir), "fix", "-p", "mine"], label="agent-protected-folder")
        self.assert_refused(["agent", str(self.no_commits_repo), "fix", "-p", "mine"], label="agent-no-commits")
        # approve-plan refusals
        self.assert_refused(["approve-plan", "T-missing"], label="approve-missing")
        self.assert_refused(["approve-plan", "T-edit"], before=seed_approve_cases, label="approve-already-edit")
        self.assert_refused(["approve-plan", "T-failplan"], before=seed_approve_cases, label="approve-failed-plan")
        self.assert_refused(["approve-plan", "T-outplan"], before=seed_approve_cases, label="approve-outside-home")
        self.assert_refused(
            ["approve-plan", "T-okplan"],
            before=lambda h: (seed_approve_cases(h), permissions.set_(h, "general", umbral_tokens=100)),
            label="approve-spend-over",
        )

    def test_orchestrator_and_plan_refusals(self) -> None:
        def seed_plans(home: Path) -> None:
            _seed_task(home, "T-ask", kind="ask")
            _seed_task(home, "T-empty", kind="plan", meta={"plan": {"pasos": []}, "project": "general"})
            _seed_task(
                home,
                "T-inv",
                kind="plan",
                meta={
                    "project": "general",
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "fake", "tipo": "text", "tarea": "Do A", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "bad", "tipo": "text", "tarea": "Do B", "valido": False, "motivo": "disallowed executor: bad"},
                        ]
                    },
                },
            )
            _seed_task(
                home,
                "T-spend",
                kind="plan",
                meta={
                    "project": "tight",
                    "plan": {
                        "pasos": [{"n": 1, "ejecutor": "claude", "tipo": "text", "tarea": "Expensive step", "valido": True, "motivo": None}]
                    },
                },
            )
            permissions.set_(home, "tight", umbral_tokens=100)

        # orchestrator refusals
        self.assert_refused(["orchestrator", "../bad"], label="orq-bad-project")
        self.assert_refused(["orchestrator", "web", "--chain", ","], label="orq-empty-chain")
        self.assert_refused(["orchestrator", "web", "--chain", "a,b,c,d,e,f,g,h,i"], label="orq-too-many")
        self.assert_refused(["orchestrator", "web", "--chain", "BadName"], label="orq-invalid-name")
        self.assert_refused(["orchestrator", "web", "--chain", "claude,claude"], label="orq-dup-name")
        self.assert_refused(["orchestrator", "web", "--chain", "nobody"], label="orq-unknown-name")
        self.assert_refused(
            ["orchestrator", "web"],
            before=lambda h: (h / "orquestacion.json").write_text("[]", encoding="utf-8"),
            label="orq-bad-json-obj",
        )
        self.assert_refused(
            ["orchestrator", "web"],
            before=lambda h: (h / "orquestacion.json").write_text('{"web": 123}', encoding="utf-8"),
            label="orq-bad-entry",
        )
        # plan request refusals
        self.assert_refused(["plan", "   "], label="plan-blank-obj")
        self.assert_refused(["plan", "Build app", "--project", "bad/p"], label="plan-bad-project")
        self.assert_refused(["plan", "Build app", "--session", ".bad"], label="plan-bad-session")
        self.assert_refused(["plan", "Build app", "--chain", "nobody"], label="plan-none-available")
        self.assert_refused(["plan", "Build app", "--chain", "claude", "--data", "work"], label="plan-none-data")
        self.assert_refused(
            ["plan", "Build app", "--chain", "fake", "--executors", "claude"],
            env={"STUB_MODE": "signed-out"},
            label="plan-no-executors",
        )
        self.assert_refused(["plan", "Build app", "--chain", "fake", "--folder", str(self.work / "no_dir")], label="plan-bad-folder")
        self.assert_refused(
            ["plan", "Build app", "--chain", "claude", "--session", "s", "--project", "general", "--data", "public"],
            before=compaction(data="work"),
            label="plan-compaction-data",
        )
        def busy(home: Path) -> None:
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE attempts SET started_at=?", (time.time(),))

        # In-chain policy refusal: claude hits burst limit (policy), no fallback -> cli_orq_no_fallback, 0 sends!
        self.assert_refused(
            ["plan", "Build app", "--chain", "claude", "--executors", "mine"],
            config={"burst_max_commercial": 3},
            before=busy,
            label="plan-in-chain-policy-no-fallback",
        )
        # plan run refusals (including exact stdout header parity!)
        self.assert_refused(["plan", "run"], label="plan-run-usage-short")
        self.assert_refused(["plan", "run", "T-1", "extra"], label="plan-run-usage-long")
        self.assert_refused(["plan", "run", "T-missing"], label="plan-run-missing")
        self.assert_refused(["plan", "run", "T-ask"], before=seed_plans, label="plan-run-not-plan")
        self.assert_refused(["plan", "run", "T-empty"], before=seed_plans, label="plan-run-no-steps")
        self.assert_refused(["plan", "run", "T-inv", "--yes", "--folder", str(self.work / "no_dir")], before=seed_plans, label="plan-run-bad-folder")
        self.assert_refused(["plan", "run", "T-inv", "--yes"], before=seed_plans, label="plan-run-invalid-steps")
        self.assert_refused(["plan", "run", "T-spend", "--yes"], before=seed_plans, label="plan-run-spend-stopped")

    def test_duel_delegate_follow_and_reassign_refusals(self) -> None:
        # duel refusals
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "mine", "--project", "bad/p"], label="duel-bad-project")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "mine", "--session", ".bad"], label="duel-bad-session")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude"], label="duel-count-1")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "claude"], label="duel-dup-count-1")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "a", "-p", "b", "-p", "c", "-p", "d"], label="duel-count-4")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "nobody"], label="duel-unknown")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "mine"], config={"allow_commercial": False}, label="duel-commercial-off")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "mine", "--data", "work"], label="duel-work-data")
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "claude", "-p", "mine"], env={"STUB_MODE": "signed-out"}, label="duel-signed-out")
        self.assert_refused(["duel", str(self.work / "no_dir"), "fix", "-p", "mine", "-p", "other"], label="duel-all-missing-folder")
        # Partial duel refusal: agy refused by spend threshold (0 agy calls), claude runs -> identical output & DB
        self.assert_refused(
            ["duel", str(self.repo), "fix", "-p", "claude", "-p", "agy"],
            expected_code=1,
            expect_zero_sends=False,
            no_send_providers=("agy",),
            label="duel-partial-agy-spend-refused",
        )

        # delegate refusals
        base_del = ["delegate", "--repo", str(self.repo), "--file", "app.py", "--function", "add", "--instruction", "fix", "--tests", "python -m unittest"]
        self.assert_refused([*base_del, "-p", "fake"], env={"CHORASTRA_DEPTH": "1"}, label="del-nesting")
        self.assert_refused([*base_del, "-p", "nobody"], label="del-unknown")
        self.assert_refused([*base_del, "-p", "auto", "--data", "work"], label="del-auto-none")
        self.assert_refused([*base_del, "-p", "claude"], config={"allow_commercial": False}, label="del-commercial-off")
        self.assert_refused([*base_del, "-p", "claude", "--data", "work"], label="del-work-data")
        self.assert_refused([*base_del, "-p", "claude"], env={"STUB_MODE": "low"}, label="del-low-quota")
        self.assert_refused([*base_del, "-p", "claude"], env={"CLAUDECODE": "1"}, label="del-self-call")
        self.assert_refused([*base_del, "-p", "fake", "--test-hint", str(self.cred_env)], label="del-hint-cred")
        self.assert_refused([*base_del, "-p", "fake", "--test-hint", str(self.work / "no_hint.py")], label="del-hint-missing")
        self.assert_refused([*base_del, "-p", "fake", "--test-hint", str(self.non_utf8)], label="del-hint-not-utf8")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "../plain.txt", "--function", "add", "--instruction", "fix", "--tests", "python -m unittest", "-p", "fake"], label="del-target-parent")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", ".git/config", "--function", "add", "--instruction", "fix", "--tests", "python -m unittest", "-p", "fake"], label="del-target-reserved")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "app.py", "--function", "add", "--instruction", "fix", "--tests", "bash -c true", "-p", "fake"], label="del-shell-cmd")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "app.py", "--function", "add", "--instruction", "fix", "--tests", "python 'unclosed", "-p", "fake"], label="del-unclosed-quote")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "app.py", "--function", "add", "--instruction", "fix", "--tests", "no_such_bin_xyz -q", "-p", "fake"], label="del-missing-exe")
        self.assert_refused(["delegate", "--repo", str(self.untracked_repo), "--file", "extra.py", "--function", "extra", "--instruction", "fix", "--tests", "python -m unittest", "-p", "fake"], label="del-untracked")
        self.assert_refused([*base_del, "-p", "fake", "--base", "deadbeef"], label="del-wrong-base")
        self.assert_refused(["delegate", "--repo", str(self.dirty_repo), "--file", "app.py", "--function", "add", "--instruction", "fix", "--tests", "python -m unittest", "-p", "fake"], label="del-dirty")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "broken.py", "--function", "bad", "--instruction", "fix", "--tests", "python -m unittest", "-p", "fake"], label="del-syntax-err")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "app.py", "--function", "no_such_fn", "--instruction", "fix", "--tests", "python -m unittest", "-p", "fake"], label="del-missing-fn")
        self.assert_refused(["delegate", "--repo", str(self.repo), "--file", "app.py", "--function", "with_secret", "--instruction", "fix", "--tests", "python -m unittest", "-p", "claude"], label="del-secret-paid")

        # follow refusals
        def seed_follow(home: Path) -> None:
            _seed_task(home, "T-none", meta={"data": "personal", "prompt": "Q"}, attempts=[{"id": "A-f1", "status": "failed"}])
            _seed_task(home, "T-one", meta={"data": "personal", "prompt": "Q"}, attempts=[{"id": "A-o1", "status": "succeeded", "output": "Ans 1"}])
            _seed_task(home, "T-work", meta={"data": "work", "prompt": "Q"}, attempts=[{"id": "A-w1", "status": "succeeded", "output": "Ans W"}])

        self.assert_refused(["follow", "T-one", "--op", "critique", "--by", "fake"], before=seed_follow, env={"CHORASTRA_DEPTH": "1"}, label="follow-nesting")
        self.assert_refused(["follow", "T-missing", "--op", "compare"], label="follow-missing-compare")
        self.assert_refused(["follow", "T-missing", "--op", "critique", "--by", "fake"], label="follow-missing-critique")
        self.assert_refused(["follow", "T-one", "--op", "critique"], before=seed_follow, label="follow-no-by")
        self.assert_refused(["follow", "T-one", "--op", "critique", "--by", "nobody"], before=seed_follow, label="follow-unknown-by")
        self.assert_refused(["follow", "T-work", "--op", "critique", "--by", "claude"], before=seed_follow, label="follow-work-data")
        self.assert_refused(["follow", "T-one", "--op", "critique", "--by", "claude"], before=seed_follow, config={"allow_commercial": False}, label="follow-commercial-off")
        self.assert_refused(["follow", "T-one", "--op", "critique", "--by", "claude"], before=seed_follow, env={"STUB_MODE": "low"}, label="follow-low-quota")
        self.assert_refused(["follow", "T-one", "--op", "critique", "--by", "claude"], before=seed_follow, env={"CLAUDECODE": "1"}, label="follow-self-call")
        self.assert_refused(["follow", "T-none", "--op", "critique", "--by", "fake"], before=seed_follow, label="follow-no-answers")
        self.assert_refused(["follow", "T-one", "--op", "synthesize", "--by", "fake"], before=seed_follow, label="follow-synth-count")

        # reassign refusals
        def seed_reassign(home: Path) -> None:
            _seed_task(home, "T-noprompt", meta={"data": "personal"}, attempts=[{"id": "A-np", "status": "failed"}])
            _seed_task(home, "T-zero", meta={"data": "personal", "prompt": "Q"}, attempts=[{"id": "A-ok", "status": "succeeded", "output": "ok"}])
            _seed_task(
                home,
                "T-two",
                meta={"data": "personal", "prompt": "Q"},
                attempts=[{"id": "A-fail1", "status": "failed"}, {"id": "A-fail2", "status": "failed"}],
            )
            _seed_task(
                home,
                "T-run",
                meta={"data": "personal", "prompt": "Q"},
                attempts=[{"id": "A-running", "status": "running"}],
            )
            _seed_task(
                home,
                "T-sup",
                meta={"data": "personal", "prompt": "Q"},
                attempts=[{"id": "A-sup", "status": "failed", "superseded_by": "A-other"}],
            )
            _seed_task(
                home,
                "T-img",
                meta={"data": "personal", "prompt": "Q", "images": [{"path": str(self.img_ok), "sha256_16": "0" * 16}]},
                attempts=[{"id": "A-imf", "status": "failed"}],
            )
            _seed_task(home, "T-workr", meta={"data": "work", "prompt": "Q"}, attempts=[{"id": "A-wr", "status": "failed"}])

        self.assert_refused(["reassign", "T-zero", "--to", "fake"], before=seed_reassign, env={"CHORASTRA_DEPTH": "1"}, label="reas-nesting")
        self.assert_refused(["reassign", "T-missing", "--to", "fake"], label="reas-missing")
        self.assert_refused(["reassign", "T-noprompt", "--to", "fake"], before=seed_reassign, label="reas-no-prompt")
        self.assert_refused(["reassign", "T-zero", "--to", "nobody"], before=seed_reassign, label="reas-unknown-to")
        self.assert_refused(["reassign", "T-img", "--to", "agy"], before=seed_reassign, label="reas-no-vision")
        self.assert_refused(["reassign", "T-workr", "--to", "claude"], before=seed_reassign, label="reas-work-data")
        self.assert_refused(["reassign", "T-zero", "--to", "claude"], before=seed_reassign, config={"allow_commercial": False}, label="reas-commercial-off")
        self.assert_refused(["reassign", "T-zero", "--to", "claude"], before=seed_reassign, env={"CLAUDECODE": "1"}, label="reas-self-call")
        self.assert_refused(["reassign", "T-zero", "--to", "fake"], before=seed_reassign, label="reas-choose-0")
        self.assert_refused(["reassign", "T-two", "--to", "fake"], before=seed_reassign, label="reas-choose-2")
        self.assert_refused(["reassign", "T-zero", "--to", "fake", "--attempt", "A-ok"], before=seed_reassign, label="reas-state-succeeded")
        self.assert_refused(["reassign", "T-run", "--to", "fake", "--attempt", "A-running"], before=seed_reassign, label="reas-state-running")
        self.assert_refused(["reassign", "T-sup", "--to", "fake", "--attempt", "A-sup"], before=seed_reassign, label="reas-state-superseded")


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestMultiReasonOrdering(SendRefusalBase):
    """Two or more simultaneous refusal causes verify exact Python check ordering."""

    def test_ordering_pairs(self) -> None:
        # ask: nesting before empty prompt
        self.assert_refused(["ask", "   ", "-p", "fake"], env={"CHORASTRA_DEPTH": "1"}, label="ord-ask-nesting-empty")
        # ask: template conflict before missing provider
        self.assert_refused(["ask", "hi", "--template", "X"], label="ord-ask-tpl-no-provider")
        # ask: missing provider before missing image
        self.assert_refused(["ask", "hi", "--image", str(self.work / "no.png")], label="ord-ask-no-prov-bad-img")
        # ask: bad image before auditor-model-without-auditor
        self.assert_refused(["ask", "hi", "-p", "claude", "--image", str(self.work / "no.png"), "--auditor-model", "opus"], label="ord-ask-img-audmodel")
        # ask: commercial off before missing -f file (admit before gather)
        self.assert_refused(["ask", "hi", "-p", "claude", "-f", str(self.work / "no.txt")], config={"allow_commercial": False}, label="ord-comm-missing-file")
        # ask: reserve guard before missing -f file (pre_send before gather)
        self.assert_refused(["ask", "hi", "-p", "claude", "-f", str(self.work / "no.txt")], env={"STUB_MODE": "low"}, label="ord-reserve-missing-file")
        # ask: bad data before -m with 2 providers
        self.assert_refused(["ask", "hi", "-p", "claude", "-p", "mine", "-m", "opus", "--data", "work"], label="ord-ask-data-multi-model")
        # ask: --continue missing before missing -p
        self.assert_refused(["ask", "hi", "--continue", "A-missing"], label="ord-ask-cont-no-prov")
        # agent: invalid session before unknown provider
        self.assert_refused(["agent", str(self.work / "no_dir"), "fix", "-p", "nobody", "--session", ".bad"], label="ord-agent-sess-unknown")
        # agent: unknown provider before missing folder
        self.assert_refused(["agent", str(self.work / "no_dir"), "fix", "-p", "nobody"], label="ord-agent-unknown-folder")
        # agent: commercial-off before missing folder
        self.assert_refused(["agent", str(self.work / "no_dir"), "fix", "-p", "claude"], config={"allow_commercial": False}, label="ord-agent-comm-folder")
        # agent: spend threshold before missing folder
        self.assert_refused(["agent", str(self.work / "no_dir"), "fix", "-p", "agy"], label="ord-agent-spend-folder")
        # plan: nesting before plan run usage error
        self.assert_refused(["plan", "run"], env={"CHORASTRA_DEPTH": "1"}, label="ord-plan-nest-exec-usage")
        # plan: none available before bad folder
        self.assert_refused(["plan", "Build", "--chain", "nobody", "--folder", str(self.work / "no_dir")], label="ord-plan-none-folder")
        # duel: invalid project before count=1
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "nobody", "--project", "bad/p"], label="ord-duel-proj-count")
        # duel: count=1 before unknown provider
        self.assert_refused(["duel", str(self.repo), "fix", "-p", "nobody"], label="ord-duel-count-unknown")
        # delegate: commercial-off before shell test command & dirty repo
        self.assert_refused(
            ["delegate", "--repo", str(self.dirty_repo), "--file", "app.py", "--function", "add", "--instruction", "fix", "--tests", "bash -c x", "-p", "claude"],
            config={"allow_commercial": False},
            label="ord-del-comm-shell-dirty",
        )
        # follow: missing task before missing --by
        self.assert_refused(["follow", "T-missing", "--op", "critique"], label="ord-follow-task-by")
        # reassign: no prompt before unknown --to
        self.assert_refused(
            ["reassign", "T-np", "--to", "nobody"],
            before=lambda h: _seed_task(h, "T-np", meta={"data": "personal"}),
            label="ord-reas-noprompt-unknown",
        )
        # reassign: vision mismatch before wrong attempt count (0 pending)
        self.assert_refused(
            ["reassign", "T-iv", "--to", "agy"],
            before=lambda h: _seed_task(
                h,
                "T-iv",
                meta={"data": "personal", "prompt": "Q", "images": [{"path": str(self.img_ok), "sha256_16": "0" * 16}]},
                attempts=[{"id": "A-ok", "status": "succeeded"}],
            ),
            label="ord-reas-vision-count",
        )


if __name__ == "__main__":
    unittest.main()
