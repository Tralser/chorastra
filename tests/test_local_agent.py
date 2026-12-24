"""Tests for local-model agent mode over isolated working copies (simulated=True)."""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import agent, local_agent, messages, permissions, ui, ui_agent, ui_cmds, workcopy
from chorastra.adapters import Adapter, Spec
from chorastra.policy import is_credential_path, load_config
from chorastra.store import Store


def _init_repo(path: Path, files: dict[str, bytes]) -> None:
    path.mkdir(parents=True, exist_ok=True)
    for rel, content in files.items():
        dst = path / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(content)
    subprocess.run(["git", "init", "-q"], cwd=path, check=True)
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "add", "-A"], cwd=path, check=True)
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false",
         "commit", "-q", "-m", "init"],
        cwd=path, check=True,
    )


class _FakeLocalModel(Adapter):
    name = "local-sim"
    commercial = False
    simulated = True
    account_key = "local-sim"
    family = "local"
    data_classes = frozenset({"personal", "public", "synthetic", "work"})

    def available(self) -> bool:
        return True

    def spec(self, prompt: str, model: str | None, resume=None, effort=None) -> Spec:
        return Spec(["fake"], prompt, {}, live=False)


class LocalAgentTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        _init_repo(self.repo, {
            "app.py": b"def greet():\n    return 'hi'\n",
            "old.txt": b"remove me\n",
            ".env": b"SECRET=123\n",
        })
        cfg = {
            "language": "en",
            "allow_commercial": False,
            "auto_commercial": False,
            "local_models": [
                {"name": "local-sim", "model": "qwen3.5:4b", "url": "http://127.0.0.1:11434", "style": "ollama", "vision": False},
            ],
        }
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        self.store = Store(self.home / "chorastra.db")
        permissions.set_(self.home, "general", modo="edicion", umbral_tokens=None)

    def tearDown(self):
        self.tmp.cleanup()

    def test_build_prompt_skips_credentials_and_includes_safe_files(self):
        prompt = local_agent.build_local_prompt_info(self.repo, "update greet in app.py", writes=True)[0]
        self.assertIn("app.py", prompt)
        self.assertNotIn(".env", prompt)
        self.assertIn("<<<<<<< SEARCH", prompt)

    def test_build_prompt_attaches_named_files_and_all_files_for_small_repo(self):
        (self.repo / "notes.md").write_text("special marker alpha\n", encoding="utf-8")
        (self.repo / "sub").mkdir()
        (self.repo / "sub" / "extra.py").write_text("VALUE = 42\n", encoding="utf-8")
        # Small repo attaches every safe file even when the task names none of them.
        prompt_small, full_small = local_agent.build_local_prompt_info(
            self.repo, "clean up formatting", writes=True,
        )
        self.assertIn("special marker alpha", prompt_small)
        self.assertIn("VALUE = 42", prompt_small)
        self.assertIn("app.py", full_small)
        self.assertIn("notes.md", full_small)
        self.assertIn("sub/extra.py", full_small)
        self.assertNotIn(".env", full_small)

        # Larger repo (>20 files) still attaches any file named explicitly in the task.
        many_dir = self.repo / "many"
        many_dir.mkdir()
        for idx in range(22):
            (many_dir / f"item_{idx:02d}.txt").write_text(f"filler {idx}\n", encoding="utf-8")
        (self.repo / "target_doc.txt").write_text("explicitly requested body\n", encoding="utf-8")
        prompt_big, full_big = local_agent.build_local_prompt_info(
            self.repo, "please inspect target_doc.txt and summarize", writes=True,
        )
        self.assertIn("explicitly requested body", prompt_big)
        self.assertIn("target_doc.txt", full_big)

    def test_a_named_file_is_found_among_many(self):
        for idx in range(130):
            (self.repo / f"a_{idx:03d}.txt").write_text("filler\n", encoding="utf-8")
        prompt, full = local_agent.build_direct_prompt(self.repo, "Change greet in app.py")
        self.assertIn("app.py", full)
        self.assertNotIn("a_125.txt", prompt)

    def test_a_long_file_is_sent_by_the_lines_that_the_task_needs(self):
        subprocess.run(["git", "init", "-q"], cwd=self.repo, check=True)
        source = "x = 1\n" * 3000 + "def total_price():\n    return 41\n" + "y = 2\n" * 3000
        (self.repo / "big.py").write_text(source, encoding="utf-8")
        subprocess.run(["git", "add", "."], cwd=self.repo, check=True, capture_output=True)
        prompt, full = local_agent.build_local_prompt_info(self.repo, "Fix total_price in big.py", writes=True)
        self.assertIn("[lines 3001-3002]\ndef total_price():\n    return 41\n# ... [excerpt", prompt)
        self.assertNotIn("big.py", full)

    def test_the_copy_of_an_agent_is_not_a_credential_where_the_data_is_private(self):
        home = Path(self.tmp.name).resolve() / "app" / ".state"
        cwd = home / "work" / "T-1"
        for name in ("app.py", "secrets/a.txt", ".env"):
            (cwd / name).parent.mkdir(parents=True, exist_ok=True)
            (cwd / name).write_text("x = 1\n", encoding="utf-8")
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(home)}):
            self.assertEqual(local_agent.list_safe_files(cwd), ["app.py"])
            self.assertTrue(local_agent.build_direct_prompt(cwd, "Change x in app.py"))
            edits = [{"op": "write", "path": path, "content": "x = 2\n"} for path in ("app.py", "secrets/a.txt")]
            result = local_agent.apply_edit_blocks(cwd, edits)
            self.assertEqual((result["written"], [b["path"] for b in result["blocked"]]), (["app.py"], ["secrets/a.txt"]))
            self.assertTrue(is_credential_path(home / "a.txt") and is_credential_path(home / "work"))

    def test_file_block_rejected_for_existing_file_not_sent_in_full(self):
        res = local_agent.apply_edit_blocks(
            self.repo,
            [
                {"op": "write", "path": "app.py", "content": "def greet():\n    return 'clobbered'\n"},
                {"op": "write", "path": "brand_new.py", "content": "OK = True\n"},
                {"op": "patch", "path": "app.py", "search": "'hi'", "replace": "'patched'"},
            ],
            full_files=[],
        )
        self.assertEqual(res["written"], ["brand_new.py", "app.py"])
        self.assertEqual((self.repo / "brand_new.py").read_text(encoding="utf-8"), "OK = True\n")
        self.assertEqual((self.repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'patched'\n")
        self.assertEqual(len(res["blocked"]), 1)
        self.assertEqual(res["blocked"][0]["path"], "app.py")
        self.assertEqual(res["blocked"][0]["reason"], messages.text("edit_not_full"))

    def test_edit_mode_without_changes_fails_with_explanation(self):
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()

        def _no_blocks(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(aid, "succeeded", output="I would edit app.py to say hello.", usage={})

        with patch.object(agent, "run_attempt", side_effect=_no_blocks):
            tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "change greet in app.py", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        task, atts = self.store.task(tid)
        self.assertEqual(task["status"], "failed")
        self.assertEqual(atts[0]["status"], "failed")
        self.assertEqual(atts[0]["error_class"], "no_changes")
        self.assertIn("no changes", (atts[0]["error"] or "").lower())

    def test_edit_mode_with_blocked_file_block_on_trimmed_file_fails(self):
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()
        big_file = self.repo / "big.py"
        big_file.write_text("# header\n" + ("value = 1\n" * 900), encoding="utf-8")
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "add", "big.py"], cwd=self.repo, check=True)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "big"], cwd=self.repo, check=True)

        def _clobber_big(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(
                aid, "succeeded",
                output="<<<FILE: big.py>>>\n# truncated rewrite\n<<<END>>>\n",
                usage={},
            )

        with patch.object(agent, "run_attempt", side_effect=_clobber_big):
            tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "rewrite big.py", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        task, atts = self.store.task(tid)
        info = agent.info_of(self.store, tid, cfg, home=self.home)
        self.assertEqual(task["status"], "failed")
        self.assertEqual(atts[0]["error_class"], "no_changes")
        self.assertIn("big.py", atts[0]["error"])
        self.assertIn("value = 1", (Path(info["cwd"]) / "big.py").read_text(encoding="utf-8"))

    def test_dot_prefixed_full_file_path_is_normalized_without_losing_dot(self):
        gh_dir = self.repo / ".github"
        gh_dir.mkdir()
        ci = gh_dir / "ci.yml"
        ci.write_text("name: old\n", encoding="utf-8")
        res = local_agent.apply_edit_blocks(
            self.repo,
            [{"op": "write", "path": "./.github/ci.yml", "content": "name: new\n"}],
            full_files=[".github/ci.yml"],
        )
        self.assertEqual(res["written"], [".github/ci.yml"])
        self.assertEqual(res["blocked"], [])
        self.assertEqual(ci.read_text(encoding="utf-8"), "name: new\n")

    def test_identical_rewrite_and_noop_patch_fail_as_no_changes(self):
        # Direct block check: identical FILE and no-op PATCH both leave content unchanged.
        res = local_agent.apply_edit_blocks(
            self.repo,
            [
                {"op": "write", "path": "app.py", "content": "def greet():\n    return 'hi'\n"},
                {"op": "patch", "path": "app.py", "search": "'hi'", "replace": "'hi'"},
            ],
            full_files=["app.py"],
        )
        self.assertEqual(res["written"], [])
        self.assertEqual(res["unchanged"], ["app.py"])

        # End-to-end edit-mode run: identical rewrite is no_changes, not success.
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()

        def _same_file(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(
                aid, "succeeded",
                output="<<<FILE: app.py>>>\ndef greet():\n    return 'hi'\n<<<END>>>\n",
                usage={},
            )

        with patch.object(agent, "run_attempt", side_effect=_same_file):
            tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "rewrite app.py identically", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        task, atts = self.store.task(tid)
        self.assertEqual(task["status"], "failed")
        self.assertEqual(atts[0]["error_class"], "no_changes")
        self.assertIn("app.py", atts[0]["error"])

    def test_agent_cli_ask_mode_prints_answer_instead_of_no_changes(self):
        import io
        from contextlib import redirect_stdout
        from types import SimpleNamespace
        from chorastra import agent_cli

        tid, (aid,) = self.store.create_task(
            "agent", "explain greet",
            [{"provider": "local-sim", "model": "qwen3.5:4b", "simulated": True, "prompt_sha": "a", "prompt_chars": 5}],
            meta={"project": "general", "mode": "ask", "modo": "preguntar"},
        )
        self.store.attempt_running(aid, 1)
        self.store.attempt_finish(
            aid, "succeeded",
            output="greet returns the string hi.\nMEMORIA(next): hidden line\n",
            usage={"input_total": 5, "input_cached": 0, "output": 6},
        )
        info = workcopy.prepare(self.repo, self.home, tid)
        self.store.set_meta(tid, "agent.workcopy", workcopy=info)
        args = SimpleNamespace(
            carpeta=str(self.repo), tarea="explain greet", provider="local-sim", model=None,
            effort=None, data="work", timeout=60, proyecto="general", modo="preguntar",
            confirmo_gasto=False, session=None, allow_path=[], deny_path=[], continue_copy=None,
        )
        out = io.StringIO()
        with patch.object(agent_cli, "_cli_env", return_value=(self.store, load_config(self.home), self.home)), \
                patch.object(agent, "run_agent", return_value=tid), \
                redirect_stdout(out):
            rc = agent_cli._cmd_agente(args)
        self.assertEqual(rc, 0)
        text = out.getvalue()
        self.assertIn("greet returns the string hi.", text)
        self.assertNotIn("hidden line", text)
        self.assertNotIn("no changes", text.lower())
        self.assertNotIn("sin cambios", text.lower())

    def test_parse_and_apply_blocks_enforces_boundaries_and_scope(self):
        reply = (
            "<<<FILE: app.py>>>\n"
            "def greet():\n"
            "    return 'hello'\n"
            "<<<END>>>\n"
            "<<<FILE: ../escape.py>>>\n"
            "nope\n"
            "<<<END>>>\n"
            "<<<FILE: .env>>>\n"
            "nope\n"
            "<<<END>>>\n"
            "<<<DELETE: old.txt>>>\n"
            "Updated greet and removed old.txt."
        )
        blocks = local_agent.parse_edit_blocks(reply)
        self.assertEqual(len(blocks), 4)
        res = local_agent.apply_edit_blocks(self.repo, blocks, deny=[".github/**"])
        self.assertEqual(res["written"], ["app.py"])
        self.assertEqual(res["deleted"], ["old.txt"])
        self.assertEqual({b["path"] for b in res["blocked"]}, {"../escape.py", ".env"})
        self.assertEqual((self.repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hello'\n")
        self.assertFalse((self.repo / "old.txt").exists())

    def test_conflict_marker_blocks_are_understood_in_the_shapes_models_write(self):
        edit = "<<<<<<< SEARCH\n    return 'hi'\n=======\n    return 'hey'\n>>>>>>> REPLACE\n"
        for heading in ("app.py\n", "--- app.py ---\n", "**app.py**\n\n```python\n", "```app.py\n", "<<<PATCH: app.py>>>\n",
                        "Here is the change.\n\n`app.py`\n"):
            with self.subTest(heading=heading):
                self.assertEqual(local_agent.parse_edit_blocks(heading + edit), [
                    {"op": "patch", "path": "app.py", "search": "    return 'hi'", "replace": "    return 'hey'"}])
        both = local_agent.parse_edit_blocks("app.py\n" + edit + "\n" + edit)          # the path is written once
        self.assertEqual([b["path"] for b in both], ["app.py", "app.py"])
        self.assertEqual(local_agent.parse_edit_blocks("No path anywhere, sorry.\n" + edit), [])
        self.assertEqual(local_agent.parse_edit_blocks("docs/new.md\n<<<<<<< SEARCH\n=======\n# New\n>>>>>>> REPLACE\n"),
                         [{"op": "write", "path": "docs/new.md", "content": "# New\n"}])

    def test_blank_lines_around_a_block_do_not_matter(self):
        reply = "app.py\n<<<<<<< SEARCH\n\n    return 'hi'\n\n\n=======\n\n    return 'hey'\n\n\n>>>>>>> REPLACE\n"
        res = local_agent.apply_edit_blocks(self.repo, local_agent.parse_edit_blocks(reply))
        self.assertEqual(res["written"], ["app.py"])
        self.assertEqual((self.repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'hey'\n")

    def test_an_edit_changes_nothing_else_of_the_file(self):
        for name, before, expected in (("windows.txt", b"one\r\ntwo\r\n", b"one\r\n2\r\nmore\r\n"),
                                       ("latin.txt", b"caf\xe9\ntwo\n", b"caf\xe9\n2\nmore\n"),
                                       ("mixed.txt", b"one\r\ntwo\n", b"one\n2\nmore\n")):
            with self.subTest(name=name):
                (self.repo / name).write_bytes(before)
                patch = {"op": "patch", "path": name, "search": "two", "replace": "2\nmore"}
                self.assertEqual(local_agent.apply_edit_blocks(self.repo, [patch])["written"], [name])
                self.assertEqual((self.repo / name).read_bytes(), expected)
        whole = {"op": "write", "path": "windows.txt", "content": "new\nfile\n"}
        local_agent.apply_edit_blocks(self.repo, [whole], full_files=["windows.txt"])
        self.assertEqual((self.repo / "windows.txt").read_bytes(), b"new\r\nfile\r\n")

    def test_the_git_pointer_of_a_working_copy_stays_private(self):
        copy = Path(self.tmp.name) / "copy"
        copy.mkdir()
        (copy / ".git").write_text("gitdir: C:/somewhere/private\n", encoding="utf-8")
        (copy / "app.py").write_text("x = 1\n", encoding="utf-8")
        self.assertEqual(local_agent.list_safe_files(copy), ["app.py"])
        res = local_agent.apply_edit_blocks(copy, [{"op": "write", "path": ".git", "content": "gitdir: elsewhere\n"},
                                                   {"op": "delete", "path": ".git"}])
        self.assertEqual((res["written"], res["deleted"], len(res["blocked"])), ([], [], 2))
        self.assertTrue((copy / ".git").exists())

    def test_patch_block_requires_unique_match_and_respects_scope(self):
        (self.repo / "dup.py").write_text("x = 1\nx = 1\n", encoding="utf-8")
        reply = (
            "<<<PATCH: app.py>>>\n"
            "<<<SEARCH>>>\n"
            "    return 'hi'\n"
            "<<<REPLACE>>>\n"
            "    return 'patched'\n"
            "<<<END>>>\n"
            "<<<PATCH: dup.py>>>\n"
            "<<<SEARCH>>>\n"
            "x = 1\n"
            "<<<REPLACE>>>\n"
            "x = 2\n"
            "<<<END>>>\n"
            "<<<PATCH: app.py>>>\n"
            "<<<SEARCH>>>\n"
            "does_not_exist()\n"
            "<<<REPLACE>>>\n"
            "noop()\n"
            "<<<END>>>\n"
            "<<<PATCH: ../outside.py>>>\n"
            "<<<SEARCH>>>\n"
            "a\n"
            "<<<REPLACE>>>\n"
            "b\n"
            "<<<END>>>\n"
        )
        blocks = local_agent.parse_edit_blocks(reply)
        self.assertEqual(len(blocks), 4)
        res = local_agent.apply_edit_blocks(self.repo, blocks)
        self.assertEqual(res["written"], ["app.py"])
        self.assertEqual((self.repo / "app.py").read_text(encoding="utf-8"), "def greet():\n    return 'patched'\n")
        self.assertEqual((self.repo / "dup.py").read_text(encoding="utf-8"), "x = 1\nx = 1\n")
        reasons = {b["path"]: b["reason"] for b in res["blocked"]}
        self.assertEqual(reasons["dup.py"], messages.text("edit_repeated", count=2))
        self.assertEqual(reasons["app.py"], messages.text("edit_not_found"))
        self.assertIn("../outside.py", reasons)

    def test_run_agent_with_local_model_edits_isolated_copy_and_allows_work_data(self):
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()
        reply = (
            "<<<FILE: app.py>>>\n"
            "def greet():\n"
            "    return 'work-safe'\n"
            "<<<END>>>\n"
            "Done."
        )

        def _fake_attempt(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            self.assertIsNone(opts)
            self.assertIn("<<<<<<< SEARCH", prompt)
            self.assertNotIn("gitdir", prompt)
            store.attempt_running(aid, 1)
            store.attempt_finish(aid, "succeeded", output=reply, usage={"input_total": 10, "input_cached": 0, "output": 8})

        with patch.object(agent, "run_attempt", side_effect=_fake_attempt):
            tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "change greet in app.py", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        # Real folder is untouched until explicit apply.
        self.assertEqual((self.repo / "app.py").read_bytes(), b"def greet():\n    return 'hi'\n")
        info = agent.info_of(self.store, tid, cfg, home=self.home)
        changes = workcopy.changes(info)
        self.assertEqual([c["path"] for c in changes], ["app.py"])
        task, _ = self.store.task(tid)
        meta = json.loads(task["meta"])
        self.assertTrue(meta["local_agent"])
        self.assertEqual(meta["local_agent_edits"]["written"], ["app.py"])

    def _direct_run(self, reply: str, task: str, modo: str = "edicion", **kw):
        """Run Claude with a fake text client and tell whether the full agent would have been started."""
        text_client, full = _FakeLocalModel(), []
        text_client.name = "claude"

        def attempt(store, tid, aid, adapter, prompt, model, run_dir, timeout_s, opts):
            if isinstance(adapter, agent.ClaudeAgent):
                full.append(opts["cwd"])
                store.attempt_finish(aid, "succeeded", output="done")
            else:
                self.assertEqual(opts, {"effort": None})
                self.prompt = prompt
                store.attempt_finish(aid, "succeeded", output=reply)

        cfg = {**load_config(self.home), "allow_commercial": True}
        with patch("chorastra.adapters.registry", return_value={"claude": text_client}), \
                patch.object(agent, "run_attempt", side_effect=attempt), patch.object(agent, "admit"):
            tid = agent.run_agent(self.store, cfg, self.home, self.repo, task, "claude", modo=modo,
                                  progress=False, auto_verify=False, **kw)
        return self.store.task(tid)[1][0], bool(full)

    def test_paid_client_edits_directly_when_the_files_fit(self):
        edit = "app.py\n<<<<<<< SEARCH\n    return 'hi'\n=======\n    return 'hello'\n>>>>>>> REPLACE\nDone."
        attempt, full = self._direct_run(edit, "Say hello in app.py")
        self.assertEqual((attempt["status"], full), ("succeeded", False), attempt["error"])
        self.assertIn("return 'hi'", self.prompt)
        self.assertIn("NEED:", self.prompt)
        self.assertTrue(self._direct_run(edit, "Say hello in app.py", full_agent=True)[1])

    def test_a_direct_edit_that_fails_goes_to_the_full_agent_next_time(self):
        attempt, full = self._direct_run("NEED: rates.py", "Fix the rate in app.py")
        self.assertEqual((attempt["status"], attempt["error_class"], full), ("failed", "no_changes", False))
        self.assertIn("rates.py", attempt["error"])
        self.assertEqual(self._direct_run("", "Fix the rate in app.py")[1], True)

    def test_plans_are_direct_too(self):
        attempt, full = self._direct_run("1. Change app.py", "Plan a new greeting in app.py", modo="preguntar")
        self.assertEqual((attempt["status"], full), ("succeeded", False))
        self.assertNotIn("SEARCH", self.prompt)
        attempt, full = self._direct_run("NEED: rates.py", "Plan the rates of app.py", modo="preguntar")
        self.assertEqual((attempt["status"], attempt["error_class"], full), ("failed", "no_changes", False))

    def test_files_that_do_not_fit_need_the_full_agent(self):
        (self.repo / "big.py").write_text("x = 1\n" * 10_000, encoding="utf-8")
        self.assertIsNone(local_agent.build_direct_prompt(self.repo, "Change x in big.py"))
        (self.repo / "big.py").write_text("x = 1\n" * 4_000, encoding="utf-8")
        self.assertTrue(local_agent.build_direct_prompt(self.repo, "Change x in big.py"))
        self.assertIsNone(local_agent.build_direct_prompt(self.repo, "Change x in big.py", max_chars=24_000))

    def test_continue_copy_reuses_working_copy_and_large_file_is_trimmed(self):
        cfg = load_config(self.home)
        adapter = _FakeLocalModel()
        big_file = self.repo / "big.py"
        big_file.write_text("# header\n" + ("value = 1\n" * 900), encoding="utf-8")
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "add", "big.py"], cwd=self.repo, check=True)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "big"], cwd=self.repo, check=True)
        prompt_big = local_agent.build_local_prompt_info(self.repo, "inspect header in big.py", writes=True)[0]
        self.assertIn("trimmed to save tokens", prompt_big)

        def _fake_round1(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(
                aid, "succeeded",
                output="<<<FILE: app.py>>>\ndef greet():\n    return 'round1'\n<<<END>>>\n",
                usage={},
            )

        def _fake_round2(store, tid, aid, adp, prompt, model, run_dir, timeout_s, opts=None):
            store.attempt_running(aid, 1)
            store.attempt_finish(
                aid, "succeeded",
                output="<<<PATCH: app.py>>>\n<<<SEARCH>>>\nround1\n<<<REPLACE>>>\nround2\n<<<END>>>\n",
                usage={},
            )

        with patch.object(agent, "run_attempt", side_effect=_fake_round1):
            tid1 = agent.run_agent(
                self.store, cfg, self.home, self.repo, "round 1 greet", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
            )
        info1 = agent.info_of(self.store, tid1, cfg, home=self.home)
        with patch.object(agent, "run_attempt", side_effect=_fake_round2):
            tid2 = agent.run_agent(
                self.store, cfg, self.home, self.repo, "fix greet", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
                continue_from=tid1,
            )
        info2 = agent.info_of(self.store, tid2, cfg, home=self.home)
        self.assertEqual(info1["work"], info2["work"])
        self.assertEqual(info2["continued_from"], tid1)
        self.assertIn("round2", (Path(info2["cwd"]) / "app.py").read_text(encoding="utf-8"))
        # Real repo stays untouched.
        self.assertEqual((self.repo / "app.py").read_bytes(), b"def greet():\n    return 'hi'\n")
        # Different folder is rejected cleanly.
        other = Path(self.tmp.name) / "other"
        other.mkdir()
        with self.assertRaises(agent.PolicyError):
            agent.run_agent(
                self.store, cfg, self.home, other, "nope", "local-sim",
                data="work", adapter=adapter, modo="edicion", progress=False, auto_verify=False,
                continue_from=tid1,
            )

    def test_ui_agent_argv_and_cmds_allow_configured_local_profile(self):
        argv = ui_agent.agent_argv(
            {"folder": str(self.repo), "task": "edit", "provider": "local-sim", "data": "work"},
            home=self.home,
        )
        self.assertIn("local-sim", argv)
        built = ui_cmds.build(
            "agent",
            {"carpeta": str(self.repo), "tarea_txt": "edit", "provider": "local-sim", "data": "work"},
            {"claude", "agy", "codex", "local-sim"},
            True,
        )
        self.assertIn("--provider=local-sim", built)

    def test_js_syntax_clean(self):
        for name in ("ui_chat.js", "ui_panels.js", "ui_model_preferences.js"):
            path = Path(ui.__file__).with_name(name)
            res = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, f"{name}: {res.stderr}")


if __name__ == "__main__":
    unittest.main()
