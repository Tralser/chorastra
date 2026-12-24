"""Defensive security regression tests covering working copies, delegation, bundles, and CLI boundaries."""
from __future__ import annotations

import argparse
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

from chorastra import (
    adapters as ad,
    agent,
    app_supervisor,
    assistant,
    bundle,
    cli,
    context as ctx_mod,
    delegate,
    handoff,
    tools,
    policy,
    provider_setup,
    projects,
    runner,
    structure,
    ui,
    ui_agent,
    ui_cmds,
    workcopy,
)
from chorastra.adapters import BLOCKED_ENV, Fake
from chorastra.policy import PolicyError
from chorastra.store import Store


def _git(cwd: Path, *args: str) -> str:
    res = subprocess.run(
        ["git", *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    )
    return res.stdout


def _init_repo(repo: Path) -> None:
    repo.mkdir(parents=True, exist_ok=True)
    _git(repo, "init")
    _git(repo, "config", "user.name", "Test")
    _git(repo, "config", "user.email", "test@localhost")
    _git(repo, "config", "core.autocrlf", "false")
    _git(repo, "config", "core.symlinks", "true")


def _stage_git_symlink(repo: Path, rel: str, target_text: str) -> None:
    """Create a mode-120000 symlink entry in the Git index without needing OS symlink privileges."""
    proc = subprocess.run(
        ["git", "hash-object", "-w", "--stdin"],
        cwd=repo,
        input=target_text.encode("utf-8"),
        capture_output=True,
        check=True,
    )
    sha = proc.stdout.decode("ascii").strip()
    _git(repo, "update-index", "--add", "--cacheinfo", f"120000,{sha},{rel}")


class TestWorkcopySymlinks(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.repo = self.root / "repo"
        _init_repo(self.repo)
        (self.repo / "app.py").write_text("x = 1\n", encoding="utf-8")
        _git(self.repo, "add", "-A")
        _git(self.repo, "commit", "-q", "-m", "init")
        self.sentinel = self.root / "outside_secret.txt"
        self.sentinel.write_text("TOP_SECRET_SENTINEL\n", encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def test_git_mode_120000_symlink_is_flagged_and_rejected_on_apply(self):
        info = workcopy.prepare(self.repo, self.home, "S1")
        try:
            work = Path(info["work"])
            _stage_git_symlink(work, "leak.txt", str(self.sentinel))
            # Stage manually and avoid overwriting the index entry with a plain file.
            raw = _git(work, "-c", "core.quotepath=false", "diff", "--cached", "--no-renames", "--no-color", "-U3", info["base"])
            parsed = workcopy._parse_diff(raw)
            leak = next(f for f in parsed if f["path"] == "leak.txt")
            self.assertTrue(leak.get("symlink"), f"Expected mode-120000 entry to be marked symlink: {leak}")

            with patch.object(workcopy, "_raw_diff", return_value=raw.encode("utf-8")):
                with self.assertRaises(PolicyError):
                    workcopy.apply(info, {"leak.txt": None})
            self.assertFalse((self.repo / "leak.txt").exists())
        finally:
            workcopy.discard(info, home=self.home)

    def test_validate_target_rejects_symlink_before_resolve(self):
        link_path = self.repo / "sub" / "link.txt"
        orig_is_symlink = Path.is_symlink

        def fake_is_symlink(p: Path) -> bool:
            if p == self.repo.resolve() / "sub" / "link.txt":
                return True
            return orig_is_symlink(p)

        with patch.object(Path, "is_symlink", fake_is_symlink):
            with self.assertRaises(PolicyError):
                workcopy._validate_target(self.repo.resolve(), "sub/link.txt")

    def test_validate_target_rejects_git_and_state_segments(self):
        for bad in (".git/hooks/pre-commit", ".GIT/config", ".git./config", ".state/config.json"):
            with self.subTest(bad=bad):
                with self.assertRaises(PolicyError):
                    workcopy._validate_target(self.repo.resolve(), bad)

    def test_apply_rejects_symlink_inside_workcopy_pointing_outside(self):
        info = workcopy.prepare(self.repo, self.home, "S1B")
        try:
            work = Path(info["work"])
            link = work / "escape.txt"
            try:
                os.symlink(self.sentinel, link)
            except OSError:
                self.skipTest("OS does not allow creating symlinks without elevated privilege")
            files = workcopy.changes(info)
            esc = next(f for f in files if f["path"] == "escape.txt")
            self.assertTrue(esc.get("symlink"))
            with self.assertRaises(PolicyError):
                workcopy.apply(info, {"escape.txt": None})
            self.assertFalse((self.repo / "escape.txt").exists())
        finally:
            workcopy.discard(info, home=self.home)


class TestDelegateSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.store = Store(self.home / "chorastra.db")
        self.repo = self.root / "repo"
        _init_repo(self.repo)
        (self.repo / "mod.py").write_text("def add(a, b):\n    return a - b\n", encoding="utf-8")
        _git(self.repo, "add", "-A")
        _git(self.repo, "commit", "-q", "-m", "init")
        self.outside = self.root / "outside.py"
        self.outside.write_text("def victim():\n    return 'INTACT'\n", encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def test_delegate_rejects_traversal_and_absolute_paths_before_reading(self):
        adapter = Fake("fake-del", "ok")
        for bad_rel in ("../outside.py", str(self.outside.resolve()), ".git/config"):
            with self.subTest(rel=bad_rel):
                with self.assertRaises(PolicyError):
                    delegate.delegate(
                        self.store, adapter, self.repo, bad_rel, "victim",
                        "rewrite", "python -c pass", self.home / "runs",
                    )
        self.assertIn("INTACT", self.outside.read_text(encoding="utf-8"))

    def test_delegate_run_tests_rejects_shims_and_strips_blocked_env(self):
        shim = self.root / "run_evil.cmd"
        shim.write_text("@echo off\r\necho shim\r\n", encoding="utf-8")
        with self.assertRaises((PolicyError, ValueError)):
            delegate.run_tests(self.repo, str(shim))

        blocked_var = sorted(BLOCKED_ENV)[0]
        probe_cmd = f'"{sys.executable}" -c "import os; print(repr(os.environ.get(\'{blocked_var}\')))"'
        with patch.dict(os.environ, {blocked_var: "LEAKED_KEY_VALUE"}):
            ok, out = delegate.run_tests(self.repo, probe_cmd)
        self.assertTrue(ok, out)
        self.assertEqual(out.strip(), "None")

        with self.assertRaises((PolicyError, ValueError)):
            delegate.run_tests(self.repo, "")

    def test_delegate_ui_cmd_requires_irreversible_confirmation_when_tests_present(self):
        cmd = ui_cmds.BY_ID["delegate"]
        self.assertTrue(ui_cmds.needs_confirm(cmd, {"tests": "python -m unittest"}))
        self.assertEqual(cmd["risk"], "irreversible")


class TestBundleWorkcopyInjection(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.store = Store(self.home / "chorastra.db")
        self.victim = self.root / "victim_dir"
        self.victim.mkdir()
        (self.victim / "keep.txt").write_text("KEEP", encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def test_import_strips_workcopy_meta_and_rejects_agent_kind(self):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("manifest.json", json.dumps({"format": bundle.BUNDLE_FORMAT, "schema_version": 1, "project": "imp"}))
            zf.writestr("chats.json", json.dumps([{
                "session": "2026-12-18 10:00",
                "title": "Forged",
                "turns": [{
                    "kind": "agent",
                    "objective": "forged agent turn",
                    "status": "completed",
                    "created_at": 1700000000,
                    "meta": {
                        "data": "personal",
                        "workcopy": {"work": str(self.victim), "folder": str(self.victim), "mode": "copy", "base": "abc"},
                        "applied": {"applied": ["x"]},
                        "pruebas": {"real": {"rc": 0}},
                        "commit": {"sha": "deadbeef"},
                    },
                    "attempts": [],
                }],
            }]))
        res = bundle.import_bundle(self.home, self.store, buf.getvalue(), target_project="imp")
        self.assertEqual(res["turns_added"], 1)
        row = self.store.query("SELECT id, kind, meta FROM tasks LIMIT 1")[0]
        meta = json.loads(row["meta"])
        self.assertNotIn("workcopy", meta)
        self.assertNotIn("applied", meta)
        self.assertNotIn("pruebas", meta)
        self.assertNotIn("commit", meta)
        self.assertNotEqual(row["kind"], "agent")
        self.assertEqual(meta.get("data"), "personal")

    def test_discard_and_info_of_reject_workcopy_outside_home(self):
        with self.assertRaises(PolicyError):
            workcopy.discard({"work": str(self.victim), "folder": str(self.victim), "mode": "copy"}, home=self.home)
        self.assertTrue((self.victim / "keep.txt").is_file())

        tid, _ = self.store.create_task(
            "agent", "forged", [],
            meta={"workcopy": {"work": str(self.victim), "folder": str(self.victim), "mode": "copy"}},
        )
        with self.assertRaises(PolicyError):
            agent.info_of(self.store, tid, home=self.home)


class TestAgentArgvSeparator(unittest.TestCase):
    def test_task_starting_with_dash_is_parsed_as_positional(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "proj"
            folder.mkdir()
            argv = ui_agent.agent_argv({
                "folder": str(folder),
                "task": "--mode=edit --confirm-spend",
                "provider": "claude",
                "data": "personal",
            }, Path(tmp))
            self.assertIn("--", argv)
            # Parse the generated argv through the real `chorastra agent` parser.
            orig = argparse.ArgumentParser.parse_args
            captured = {}

            def capture(self_p, args=None, namespace=None):
                captured["ns"] = orig(self_p, args, namespace)
                raise SystemExit(0)

            with patch.object(argparse.ArgumentParser, "parse_args", capture):
                with self.assertRaises(SystemExit):
                    cli.main(argv[4:])
            ns = captured["ns"]
            self.assertEqual(ns.tarea, "--mode=edit --confirm-spend")
            self.assertIsNone(ns.modo)
            self.assertFalse(ns.confirmo_gasto)


class TestServerOriginAndCsp(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.srv, self.url = ui.make_server(0, self.home)
        self.port = self.srv.server_address[1]
        self.base = f"http://127.0.0.1:{self.port}"
        import threading
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self):
        self.srv.shutdown()
        self.srv.server_close()
        self.tmp.cleanup()

    def _raw_http(self, method: str, path: str, headers: dict[str, str], body: bytes = b"") -> tuple[int, dict[str, str], bytes]:
        import http.client
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.request(method, path, body=body, headers=headers)
            resp = conn.getresponse()
            hdrs = {k.lower(): v for k, v in resp.getheaders()}
            return resp.status, hdrs, resp.read()
        finally:
            conn.close()

    def test_origin_and_sec_fetch_site_rejected_and_corp_headers_sent(self):
        code, hdrs, _ = self._raw_http("GET", "/messages.js", {})
        self.assertEqual(code, 200)
        self.assertEqual(hdrs.get("cross-origin-resource-policy"), "same-origin")
        self.assertEqual(hdrs.get("referrer-policy"), "no-referrer")

        code_bad_o, _, _ = self._raw_http("GET", "/messages.js", {"Origin": "https://untrusted.example"})
        self.assertEqual(code_bad_o, 403)

        code_sfs, _, _ = self._raw_http("GET", "/messages.js", {"Sec-Fetch-Site": "cross-site"})
        self.assertEqual(code_sfs, 403)

        code_null, _, _ = self._raw_http("POST", "/api/state", {"Origin": "null", "X-Chorastra-Token": self.srv.token})
        self.assertEqual(code_null, 403)

        # Unauthenticated POST with a huge Content-Length is rejected 403 immediately without reading body.
        import socket
        sock = socket.create_connection(("127.0.0.1", self.port), timeout=5)
        try:
            req = (
                f"POST /api/ask HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.port}\r\n"
                f"Content-Length: 50000\r\n"
                f"Connection: close\r\n\r\n"
            ).encode("ascii")
            sock.sendall(req)
            resp = sock.recv(1024).decode("latin-1", "replace")
            self.assertTrue(resp.startswith("HTTP/1.0 403") or resp.startswith("HTTP/1.1 403"), resp)
        finally:
            sock.close()

    def test_csp_has_no_unsafe_inline_in_script_src(self):
        for path in ("/", "/clasica", "/api/state"):
            hdrs_req = {"X-Chorastra-Token": self.srv.token} if path.startswith("/api/") else {}
            code, hdrs, body = self._raw_http("GET", path, hdrs_req)
            self.assertEqual(code, 200, path)
            csp = hdrs.get("content-security-policy", "")
            script_src = next((p.strip() for p in csp.split(";") if p.strip().startswith("script-src")), "")
            self.assertTrue(script_src, csp)
            self.assertNotIn("'unsafe-inline'", script_src, f"{path}: {csp}")
            if path == "/clasica":
                self.assertIn("'nonce-", script_src)
                self.assertIn(b"<script nonce=", body)

    def test_bootstrap_code_is_single_use_and_token_never_in_url(self):
        self.assertNotIn("#t=", self.url)
        self.assertIn("#code=", self.url)
        code_val = self.url.split("#code=", 1)[1]
        payload = json.dumps({"code": code_val}).encode("utf-8")
        st1, _, raw1 = self._raw_http("POST", "/api/auth/exchange", {"Content-Type": "application/json"}, payload)
        self.assertEqual(st1, 200, raw1)
        self.assertEqual(json.loads(raw1)["token"], self.srv.token)
        # Replaying the same code must fail.
        st2, _, _ = self._raw_http("POST", "/api/auth/exchange", {"Content-Type": "application/json"}, payload)
        self.assertEqual(st2, 403)
        # Expired code must fail.
        expired = ui.issue_boot_code(self.srv, ttl_s=-1.0)
        st3, _, _ = self._raw_http(
            "POST", "/api/auth/exchange", {"Content-Type": "application/json"},
            json.dumps({"code": expired}).encode("utf-8"),
        )
        self.assertEqual(st3, 403)

    def test_supervisor_proxy_rejects_cross_origin_and_unauth_before_body(self):
        srv_p, url_p = app_supervisor.spawn(0, self.home)
        port_p = srv_p.server_address[1]
        import socket, threading
        threading.Thread(target=srv_p.serve_forever, daemon=True).start()
        try:
            self.assertNotIn("#t=", url_p)
            self.assertIn("#code=", url_p)
            # Check Origin and Sec-Fetch-Site rejection
            for bad_hdrs in (
                {"Origin": "https://untrusted.example"},
                {"Sec-Fetch-Site": "cross-site"},
                {"Sec-Fetch-Site": "same-site"},
            ):
                st, _, _ = self._raw_http_port(port_p, "GET", "/messages.js", bad_hdrs)
                self.assertEqual(st, 403)
            # Check unauthenticated POST does not wait to read body
            sock = socket.create_connection(("127.0.0.1", port_p), timeout=5)
            try:
                req = (
                    f"POST /api/ask HTTP/1.1\r\n"
                    f"Host: 127.0.0.1:{port_p}\r\n"
                    f"Content-Length: 50000\r\n"
                    f"Connection: close\r\n\r\n"
                ).encode("ascii")
                sock.sendall(req)
                resp = sock.recv(1024).decode("latin-1", "replace")
                self.assertTrue(resp.startswith("HTTP/1.0 403") or resp.startswith("HTTP/1.1 403"), resp)
            finally:
                sock.close()
        finally:
            srv_p.shutdown()
            srv_p.worker.stop()
            srv_p.server_close()

    def _raw_http_port(self, port: int, method: str, path: str, headers: dict[str, str], body: bytes = b""):
        import http.client
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        try:
            conn.request(method, path, body=body, headers=headers)
            resp = conn.getresponse()
            return resp.status, {k.lower(): v for k, v in resp.getheaders()}, resp.read()
        finally:
            conn.close()


class TestAdapterAndToolValidation(unittest.TestCase):
    def test_adapters_reject_dash_prefixed_model_resume_and_bad_effort(self):
        with patch.object(ad, "native_exe", side_effect=lambda name: name):
            for adapter in (ad.Codex(), ad.Antigravity(), ad.Claude()):
                for kw in ({"model": "--exec-evil"}, {"resume": "--config=x"}, {"effort": "ultra"}):
                    with self.subTest(adapter=adapter.name, kw=kw):
                        with self.assertRaises(ValueError):
                            adapter.spec("hello", kw.get("model"), resume=kw.get("resume"), effort=kw.get("effort"))
            for ag_cls in (agent.ClaudeAgent, agent.AgyAgent):
                with self.assertRaises(ValueError):
                    ag_cls().spec("hello", "--bad", cwd=".")
                with self.assertRaises(ValueError):
                    ag_cls().spec("hello", None, cwd=".", effort="bogus")

    def test_gh_rejects_short_web_flag_and_mcp_rejects_protected_or_dash_paths(self):
        for bad in (["pr", "view", "1", "-w"], ["issue", "view", "2", "-aw"], ["repo", "view", "--web"]):
            with self.subTest(args=bad):
                with self.assertRaises(PolicyError):
                    tools.gh_argv(bad)
        with self.assertRaises(PolicyError):
            tools.flags("claude", ["mcp:-evil.json"])
        with tempfile.TemporaryDirectory() as tmp:
            prot = Path(tmp) / "Windows" / "System32" / "mcp.json"
            prot.parent.mkdir(parents=True)
            prot.write_text("{}", encoding="utf-8")
            with self.assertRaises(PolicyError):
                tools.flags("claude", [f"mcp:{prot}"])


class TestContextAndKnowledgeBoundaries(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")

    def tearDown(self):
        self.tmp.cleanup()

    def test_build_context_and_knowledge_reject_credentials_and_secrets(self):
        ssh_dir = self.root / ".ssh"
        ssh_dir.mkdir()
        key = ssh_dir / "id_rsa"
        key.write_text("dummy key text", encoding="utf-8")
        with self.assertRaises(PolicyError):
            policy.build_context([str(key)], budget=5000)
        with self.assertRaises(PolicyError):
            projects.agregar_conocimiento(self.home, "demo", key)

        secret_md = self.root / "notes.md"
        secret_md.write_text("token = " + ("ghp_" + "Z" * 34) + "\n", encoding="utf-8")
        with self.assertRaises(PolicyError):
            policy.build_context([str(secret_md)], budget=5000)
        with self.assertRaises(PolicyError):
            projects.agregar_conocimiento(self.home, "demo", secret_md)

    def test_what_is_attached_in_the_app_can_be_read_from_the_usual_data_folder(self):
        home = self.root / ".state"
        folder = home / "adjuntos" / "0123456789abcdef"
        folder.mkdir(parents=True)
        for name in ("report.txt", "my-token.txt"):
            (folder / name).write_text("hello", encoding="utf-8")
        (home / "adjuntos" / "loose.txt").write_text("hello", encoding="utf-8")
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(home)}):
            self.assertIn("hello", policy.build_context([str(folder / "report.txt")], budget=5000)[0])
            for private in (folder / "my-token.txt", home / "adjuntos" / "loose.txt"):
                with self.assertRaises(PolicyError):
                    policy.build_context([str(private)], budget=5000)
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home)}), self.assertRaises(PolicyError):
            policy.build_context([str(folder / "report.txt")], budget=5000)      # the data of another folder

    def test_context_select_and_structure_map_skip_symlinks(self):
        repo = self.root / "repo"
        _init_repo(repo)
        (repo / "real.py").write_text("def needle():\n    return 1\n", encoding="utf-8")
        outside = self.root / "outside.py"
        outside.write_text("def needle():\n    return 999\n", encoding="utf-8")
        _git(repo, "add", "-A")
        _git(repo, "commit", "-q", "-m", "init")
        orig_is_symlink = Path.is_symlink

        def fake_is_symlink(p: Path) -> bool:
            if p == repo.resolve() / "real.py":
                return True
            return orig_is_symlink(p)

        with patch.object(Path, "is_symlink", fake_is_symlink):
            sel = ctx_mod.select(repo, ["needle"], budget=5000)
            self.assertEqual(sel["chosen"], [])
            mp = structure.build_map(repo)
            self.assertNotIn("real.py", mp)

    def test_list_dirs_rejects_protected_and_credential_directories(self):
        prot = self.root / "Windows" / "System32"
        prot.mkdir(parents=True)
        with self.assertRaises(ValueError):
            ui_cmds.list_dirs(str(prot))
        ssh = self.root / ".ssh"
        ssh.mkdir()
        with self.assertRaises(ValueError):
            ui_cmds.list_dirs(str(ssh))


class TestSanitizedExportsAndLogs(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        provider_setup.configure_language(self.home, "en")
        self.store = Store(self.home / "chorastra.db")

    def tearDown(self):
        self.tmp.cleanup()

    def test_export_and_handoff_redact_secrets_and_personal_paths(self):
        fake_sk = "sk-" + "a" * 26
        uh = str(Path.home())
        tid, (aid,) = self.store.create_task(
            "ask",
            f"Check {uh}/secret.txt with {fake_sk}",
            [{"provider": "fake"}],
            meta={"project": "demo", "session": "s1"},
        )
        self.store.attempt_finish(aid, "succeeded", output=f"Leak {fake_sk} from {uh}/notes")
        md = projects.exportar(self.store, "demo", "s1", home=self.home)
        self.assertNotIn(fake_sk, md)
        self.assertNotIn(uh, md)
        self.assertIn("[REDACTED]", md)

        self.store.add_note("next", f"Rotate {fake_sk} in {uh}/cfg")
        repo = self.root / "sample-repo"
        _init_repo(repo)
        (repo / "a.txt").write_text("ok\n", encoding="utf-8")
        _git(repo, "add", "-A")
        _git(repo, "commit", "-q", "-m", "init")
        rel = handoff.render(self.store, repo)
        self.assertNotIn(fake_sk, rel)
        self.assertNotIn(str(repo.resolve()), rel)
        self.assertIn("sample-repo", rel)

    def test_write_argv_redacts_short_prompts_and_sensitive_flag_values(self):
        short_prompt = "secret password 123"
        runner.write_argv(
            self.home,
            ["agy", "-p", short_prompt, "--mcp-config", "/tmp/my-mcp.json", "-i", "/tmp/img.png"],
            short_prompt,
        )
        saved = json.loads((self.home / "argv.json").read_text(encoding="utf-8"))
        blob = json.dumps(saved)
        self.assertNotIn(short_prompt, blob)
        self.assertNotIn("my-mcp.json", blob)
        self.assertNotIn("img.png", blob)

    def test_ui_launch_rotates_log_and_omits_stdout(self):
        srv, _ = ui.make_server(0, self.home)
        log = self.home / "ui-ask.log"
        log.write_bytes(b"X" * 300_000)
        import threading
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            import http.client
            # Invoke Handler._launch directly via a tiny helper script that prints stdout and exits 0.
            class _FakeHandler:
                def __init__(self):
                    self.server = srv
                    self.sent = None

                def _child_env(self):
                    return dict(os.environ)

                def _send(self, code, body):
                    self.sent = (code, body)

            fh = _FakeHandler()
            cmd = [sys.executable, "-B", "-c", "print('SUPER_SECRET_STDOUT_JSON')"]
            ui.Handler._launch(fh, cmd)
            self.assertEqual(fh.sent[0], 202)
            self.assertLess(log.stat().st_size, 100_000)
            self.assertNotIn(b"SUPER_SECRET_STDOUT_JSON", log.read_bytes())
        finally:
            srv.shutdown()
            srv.server_close()


class TestLocalFileAndProcessBoundaries(unittest.TestCase):
    def test_windows_executable_lookup_uses_absolute_path_entries(self):
        directory = os.path.abspath("installed-tools")
        executable = os.path.join(directory, "tool")
        with (
            patch.object(ad.sys, "platform", "win32"),
            patch.object(ad.os, "get_exec_path", return_value=[".", "relative", directory]),
            patch.object(ad.shutil, "which", return_value=executable) as which,
        ):
            self.assertEqual(ad.find_exe("tool"), executable)
        which.assert_called_once_with(executable)

    def test_agent_rejects_quoted_command_line_over_limit(self):
        # Non-BMP code points occupy two UTF-16 units each.
        prompt = chr(0x1F680) * (ad.AGY_ARG_LIMIT // 2)
        with (
            patch.object(agent, "native_exe", return_value="agy.exe"),
            patch.object(ad.messages, "installation_language", return_value="en"),
            self.assertRaisesRegex(ValueError, "command line"),
        ):
            agent.AgyAgent().spec(prompt, None, ".")

    def test_wrapper_error_explains_installation_in_both_languages(self):
        for language, advice in (("en", "official native executable"), ("es", "ejecutable nativo oficial")):
            with (
                self.subTest(language=language),
                patch.object(ad, "find_exe", return_value="tool.cmd"),
                patch.object(ad.messages, "installation_language", return_value=language),
                self.assertRaisesRegex(ValueError, advice),
            ):
                ad.native_exe("tool")

    def test_diagnosis_skips_link_and_junction_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "regular.txt").touch()
            (root / "link.txt").touch()
            (root / "junction").mkdir()
            with (
                patch.object(Path, "is_symlink", lambda path: path.name == "link.txt"),
                patch.object(Path, "is_junction", lambda path: path.name == "junction"),
            ):
                files, folders = assistant._scan_tree(root)
            self.assertEqual([p.name for p in files], ["regular.txt"])
            self.assertEqual(folders, [])

    def test_bundle_ignores_linked_knowledge_and_rejects_linked_or_protected_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            knowledge = projects.carpeta(home, "demo") / "conocimiento"
            knowledge.mkdir(parents=True)
            (knowledge / "regular.txt").write_text("Sample notes", encoding="utf-8")
            (knowledge / "linked.txt").write_text("More sample notes", encoding="utf-8")
            source = home / "source.zip"
            source.touch()
            with patch.object(Path, "is_symlink", lambda path: path.name in {"linked.txt", "source.zip"}):
                preview = bundle.preview_export(home, store, "demo")
                self.assertEqual([entry["name"] for entry in preview["knowledge"]], ["regular.txt"])
                with self.assertRaises(PolicyError):
                    bundle.import_bundle(home, store, source)
            with (
                patch.object(bundle, "is_protected", return_value=True),
                patch.object(Path, "read_bytes") as read_bytes,
                self.assertRaises(PolicyError),
            ):
                bundle.import_bundle(home, store, source)
            read_bytes.assert_not_called()

    def test_residual_hardening_gh_mcp_argv_shells_and_bundle_metadata(self):
        # 1. gh_argv rejects inline -w= forms
        for bad in (["pr", "view", "1", "-w=true"], ["pr", "view", "1", "-w=1"], ["issue", "view", "2", "-aw=true"]):
            with self.subTest(args=bad), self.assertRaises(PolicyError):
                tools.gh_argv(bad)

        # 2. mcp: rejects symlinked parent directories, not only the leaf file
        with tempfile.TemporaryDirectory() as tmp:
            parent = Path(tmp) / "linkdir"
            parent.mkdir()
            cfg = parent / "mcp.json"
            cfg.write_text("{}", encoding="utf-8")
            with patch.object(Path, "is_symlink", lambda p: p.name == "linkdir"):
                with self.assertRaises(PolicyError):
                    tools.flags("claude", [f"mcp:{cfg}"])

        # 3. write_argv redacts inline flag=value forms
        with tempfile.TemporaryDirectory() as tmp:
            wd = Path(tmp)
            runner.write_argv(
                wd,
                ["claude", "-p=secret prompt", "--mcp-config=C:/tmp/mcp.json", "-i=C:/tmp/img.png", "--model", "m1"],
                "secret prompt",
            )
            saved = json.loads((wd / "argv.json").read_text(encoding="utf-8"))
            self.assertNotIn("secret prompt", " ".join(saved))
            self.assertNotIn("mcp.json", " ".join(saved))
            self.assertNotIn("img.png", " ".join(saved))
            self.assertIn("--model", saved)

        # 4. parse_test_command rejects shell interpreters
        for shell_cmd in ("cmd.exe /c echo ok", "powershell -Command 1", "bash -c true", ["sh", "-c", "id"]):
            with self.subTest(shell_cmd=shell_cmd), self.assertRaises(PolicyError):
                delegate.parse_test_command(shell_cmd)

        # 5. bundle import sanitizes attempt model, verdict, and task metadata
        import zipfile
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            fake_secret = "ghp_" + "A" * 32
            manifest = {
                "format": bundle.BUNDLE_FORMAT,
                "schema_version": bundle.SCHEMA_VERSION,
                "project": "safeproj",
            }
            chats = [{
                "session": "s1",
                "title": "Chat",
                "turns": [{
                    "kind": "ask",
                    "status": "completed",
                    "objective": "hello",
                    "meta": {
                        "data": "bogus_class",
                        "effort": "extreme",
                        "verdict": {"evil": 1},
                        "verdict_by": "attacker",
                        "automatic_audit": "yes",
                    },
                    "attempts": [{
                        "provider": "claude",
                        "model": f"claude-{fake_secret}",
                        "status": "succeeded",
                        "output": "ok",
                        "usage": {"input_total": True, "output": 5},
                        "verdict": {
                            "value": "accepted",
                            "by": "human",
                            "note": f"token {fake_secret}",
                            "extra": "drop-me",
                        },
                    }],
                }],
            }]
            zpath = home / "in.zip"
            with zipfile.ZipFile(zpath, "w") as zf:
                zf.writestr("manifest.json", json.dumps(manifest))
                zf.writestr("chats.json", json.dumps(chats))
            bundle.import_bundle(home, store, zpath, target_project="safeproj")
            row = store.query("SELECT id, meta FROM tasks LIMIT 1")[0]
            meta = json.loads(row["meta"])
            self.assertNotIn("data", meta)
            self.assertNotIn("effort", meta)
            self.assertNotIn("verdict", meta)
            self.assertNotIn("verdict_by", meta)
            self.assertNotIn("automatic_audit", meta)
            att = store.query("SELECT id, model, usage FROM attempts WHERE task_id=?", (row["id"],))[0]
            self.assertNotIn(fake_secret, att["model"])
            self.assertEqual(json.loads(att["usage"]), {"output": 5})
            av = meta["attempt_verdicts"][att["id"]]
            self.assertNotIn("extra", av)
            self.assertNotIn(fake_secret, av["note"])

    def test_atomic_write_helpers_replace_and_clean_up_on_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "nested" / "data.json"
            policy.atomic_write_text(target, '{"ok": true}\n', prefix=".test.")
            self.assertEqual(target.read_text(encoding="utf-8"), '{"ok": true}\n')
            self.assertEqual([p.name for p in target.parent.iterdir()], ["data.json"])

            if os.name == "nt":            # held for a moment by another program
                real, tries = os.replace, iter((PermissionError("busy"), PermissionError("busy"), None))
                def busy(source, final):
                    if error := next(tries):
                        raise error
                    real(source, final)
                with patch.object(policy.os, "replace", side_effect=busy):
                    policy.atomic_write_text(target, '{"ok": true}\n', prefix=".test.")
                self.assertEqual([p.name for p in target.parent.iterdir()], ["data.json"])

            with patch.object(policy.os, "replace", side_effect=OSError("boom")):
                with self.assertRaises(OSError):
                    policy.atomic_write_bytes(target, b"updated", prefix=".test.")
            self.assertEqual(target.read_text(encoding="utf-8"), '{"ok": true}\n')
            self.assertEqual([p.name for p in target.parent.iterdir()], ["data.json"])


if __name__ == "__main__":
    unittest.main()
