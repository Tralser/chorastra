"""Parity tests for Codex adapter, per-call `--tool`, stdin `ask -`, native `fake` behaviors,
post-create admission failures, and Codex compaction — all with simulated stubs and `CHORASTRA_PYTHON=no-such-python`."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import os
import sqlite3
import subprocess
import tempfile
import time
import unittest
from contextlib import closing
from pathlib import Path

from chorastra.store import Store
from tests import test_rust_agent, test_rust_plans, test_rust_tasks
from tests.test_rust_ask import Sending, is_running
from tests.test_rust_files import PNG
from tests.test_rust_parity import ROOT, RUST
from tests.test_rust_server import NO_ENGINE, RustServerCase, http_request


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCodexAndToolsAsk(Sending):
    CLIENTS = ("claude", "agy", "codex")

    def test_codex_ask_tools_stdin_continue_and_estimate(self):
        img = self.tmp / "sample.png"
        img.write_bytes(PNG)
        mcp = self.tmp / "mcp_cfg.json"
        mcp.write_text('{"mcpServers": {}}\n', encoding="utf-8")

        def prev_codex_attempt(status="succeeded", native_id="thr-prev"):
            def setup(home: Path):
                with Store(home / "chorastra.db").tx() as c:
                    c.execute(
                        "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-old-c','ask','prev','completed',1,1,'{\"prompt\": \"prev\"}')"
                    )
                    c.execute(
                        "INSERT INTO attempts(id,task_id,provider,status,native_id,started_at,ended_at) VALUES('A-old-c','T-old-c','codex',?,?,1,2)",
                        (status, native_id),
                    )
            return setup

        def with_changed_image(home: Path):
            local_img = home / "changed.png"
            local_img.write_bytes(PNG)
            meta = {
                "data": "personal",
                "prompt": "Describe this image",
                "images": [{"path": str(local_img), "name": "changed.png", "mime": "image/png", "bytes": len(PNG), "sha256_16": "0000000000000000"}],
            }
            with Store(home / "chorastra.db").tx() as c:
                c.execute(
                    "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-old-img','ask','img','failed',1,1,?)",
                    (json.dumps(meta),),
                )
                c.execute(
                    "INSERT INTO attempts(id,task_id,provider,status,started_at,ended_at) VALUES('A-old-img','T-old-img','codex','failed',1,2)"
                )

        codex_cfg = {
            "providers": {
                "codex": {"enabled": True, "data": ["public", "synthetic", "personal"]},
                "claude": {"enabled": True, "data": ["public", "synthetic", "personal"]},
                "agy": {"enabled": True, "data": ["public", "synthetic", "personal"]},
            }
        }
        self.compare([
            # Codex basic, model, efforts, lean=False, EN & ES
            {"args": ["¿Qué hace Codex?", "-p", "codex"], "config": codex_cfg},
            {"args": ["hola codex", "-p", "codex", "-m", "gpt-5.4", "--effort", "max", "--json"], "config": codex_cfg | {"language": "es"}},
            {"args": ["lean off", "-p", "codex", "--effort", "none"], "config": codex_cfg | {"codex_lean": False}},
            # Codex with --tool web, --image, --continue (succeeded and failed with native_id), and --continue + --image admission failure
            {"args": ["busca web", "-p", "codex", "--tool", "web"], "config": codex_cfg},
            {"args": ["busca web es", "-p", "codex", "--tool", "web"], "config": codex_cfg | {"language": "es"}},
            {"args": ["mira imagen", "-p", "codex", "--image", str(img)], "config": codex_cfg},
            {"args": ["sigue", "--continue", "A-old-c"], "before": prev_codex_attempt("succeeded"), "config": codex_cfg},
            {"args": ["sigue fallido", "--continue", "A-old-c"], "before": prev_codex_attempt("failed"), "config": codex_cfg},
            {"args": ["sigue img", "--continue", "A-old-c", "--image", str(img)], "before": prev_codex_attempt("succeeded"), "config": codex_cfg, "code": 3},
            # Codex failure parsing (turn.failed and missing turn.completed)
            {"args": ["falla codex", "-p", "codex"], "config": codex_cfg, "env": {"STUB_MODE": "codex-fail"}, "code": 3},
            {"args": ["vacio codex", "-p", "codex"], "config": codex_cfg, "env": {"STUB_MODE": "codex-empty"}, "code": 3},
            # --estimate with codex and with --tool web / mcp
            {"args": ["estima codex", "-p", "codex", "--estimate"], "config": codex_cfg, "owned": False},
            {"args": ["estima web", "-p", "codex", "--tool", "web", "--estimate"], "config": codex_cfg | {"language": "es"}, "owned": False},
            {"args": ["estima claude mcp", "-p", "claude", "--tool", f"mcp:{mcp}", "--estimate"], "config": codex_cfg, "owned": False},
            # Claude --tool web, --tool mcp:PATH, and combined
            {"args": ["busca claude", "-p", "claude", "--tool", "web"], "config": codex_cfg},
            {"args": ["usa mcp", "-p", "claude", "--tool", f"mcp:{mcp}"], "config": codex_cfg},
            {"args": ["usa ambos", "-p", "claude", "--tool", "web", "--tool", f"mcp:{mcp}"], "config": codex_cfg | {"language": "es"}},
            # ask - (stdin) and ask --memory ""
            {"args": ["-", "-p", "fake"], "stdin": "hola desde stdin\nsegunda linea\n"},
            {"args": ["-", "-p", "fake"], "stdin": "   \n  ", "owned": False, "code": 2},
            {"args": ["hola sin memoria", "-p", "fake", "--memory="]},
            # Partial council admission failure: claude succeeds while agy exceeds command limit
            {"args": ["x" * 30_100, "-p", "claude", "-p", "agy"], "config": codex_cfg, "code": 3},
            # follow & reassign with codex, and reassign with modified stored image (admission failure)
            {"command": ["reassign", "T-old-img", "--to", "codex"], "args": [], "before": with_changed_image, "config": codex_cfg, "code": 3},
            {"command": ["reassign", "T-old-c", "--to", "codex"], "args": [], "before": prev_codex_attempt("failed", None), "config": codex_cfg},
        ])

    def test_native_fake_special_behaviors_run_without_python(self):
        for behavior, expected in (
            ("nest", "rc=2"),
            ("nest-plan", "rc=2"),
        ):
            with self.subTest(behavior=behavior):
                home = self.home()
                env = self.environment(home, CHORASTRA_PYTHON="no-such-python")
                res = subprocess.run(
                    [str(RUST), "ask", "hola", "-p", f"fake:{behavior}"],
                    capture_output=True, text=True, encoding="utf-8", cwd=ROOT, env=env, timeout=30,
                )
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertIn(expected, res.stdout)
                self.assertNotIn("Python", res.stdout + res.stderr)

        # fake:orphan leaves a grandchild holding inherited pipes; cancelling kills the grandchild too.
        home = self.home()
        env = self.environment(home, CHORASTRA_PYTHON="no-such-python")
        console = {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {}
        proc = subprocess.Popen(
            [str(RUST), "ask", "hola", "-p", "fake:orphan", "--timeout", "1.5"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=ROOT, env=env, **console,
        )
        out, err = proc.communicate(timeout=30)
        self.assertEqual(proc.returncode, 3, err.decode("utf-8", errors="replace"))
        pid_files = list((home / "runs").rglob("nieto.pid"))
        self.assertEqual(len(pid_files), 1, f"expected nieto.pid, stderr={err!r}")
        grandchild_pid = int(pid_files[0].read_text(encoding="utf-8").strip())
        time.sleep(0.3)
        self.assertFalse(is_running(grandchild_pid), "orphaned grandchild survived timeout")

        # fake:nest-orphan clears CHORASTRA_* behind an exited intermediate parent; Windows Job Object still blocks it.
        if os.name == "nt":
            home = self.home()
            env = self.environment(home, CHORASTRA_PYTHON="no-such-python")
            res = subprocess.run(
                [str(RUST), "ask", "hola", "-p", "fake:nest-orphan", "--timeout", "25"],
                capture_output=True, text=True, encoding="utf-8", cwd=ROOT, env=env, timeout=40,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertTrue("rejected" in res.stdout.lower() or "rechazado" in res.stdout.lower(), res.stdout)


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCodexAgentAndPlan(test_rust_plans.Measured):
    CLIENTS = ("claude", "agy", "codex")

    def test_codex_agent_and_plan_match_python(self):
        every = {"enabled": True, "data": ["personal", "public"]}
        codex_cfg = {"providers": {name: every for name in ("claude", "agy", "codex", "mine")}}
        codex_account = "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('codex','main',NULL,1,'test',1)"
        self.compare(
            {"steps": [["agent", "@/", "Round total_price", "-p", "codex", "--project", "web"]], "config": codex_cfg, "sql": [codex_account], "env": {"STUB_ANSWER": test_rust_agent.CHANGE}},
            {"steps": [["agent", "@/", "Inspect shop", "-p", "codex", "--project", "web", "--full-agent", "--mode", "read"]], "config": codex_cfg, "sql": [codex_account]},
            {"steps": [["plan", "Improve the shop", "--project", "web", "--chain", "codex"]], "config": codex_cfg, "sql": [codex_account]},
        )


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCodexDuel(test_rust_plans.Measured):
    CLIENTS = ("claude", "agy", "codex")

    def names(self, home):
        with closing(sqlite3.connect(home / "chorastra.db")) as c:
            rows = c.execute("SELECT task_id, id, provider FROM attempts WHERE task_id NOT LIKE '%old%'").fetchall()
        return {task: f"<T {provider}>" for task, _, provider in rows} | {attempt: f"<A {provider}>" for _, attempt, provider in rows}

    def left(self, home, repo, said, key):
        found = super().left(home, repo, said, key)
        for part in ("tasks", "attempts", "events", "calls"):
            found[part] = sorted(found[part], key=lambda item: json.dumps(item, sort_keys=True))
        for answer in found["said"]:
            if answer[1].startswith("{"):
                data = json.loads(answer[1].replace("<n>", "0"))
                self.assertEqual(list(data), ["duel", "live", "rows", "tested", "suggested", "failed"])
                answer[1] = data | {"rows": sorted(data["rows"], key=lambda row: row["provider"])}
            else:
                answer[1] = sorted(answer[1].splitlines())
        return found

    def test_codex_duel_matches_python(self):
        every = {"enabled": True, "data": ["personal", "public"]}
        codex_cfg = {"providers": {name: every for name in ("claude", "agy", "codex", "mine")}}
        codex_account = "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('codex','main',NULL,1,'test',1)"
        good = {"rules": {"pruebas": ["python", "-c", "import main; print(main.total_price([1.234]))"]}}
        self.compare(
            {
                "steps": [
                    ["duel", "@/", "Round total_price", "-p", "codex", "-p", "claude", "--project", "web"],
                    ["duel", "@/", "Round total_price", "-p", "codex", "-p", "claude", "--project", "web", "--json"],
                ],
                "config": codex_cfg,
                "sql": [codex_account],
                "env": {"STUB_ANSWER": test_rust_agent.CHANGE},
                **good,
            },
        )


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestCodexCompaction(RustServerCase):
    def test_codex_compaction_preview_and_generate_without_engine(self):
        tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(lambda: __import__("shutil").rmtree(tmp, ignore_errors=True))
        clients = tmp / "clients"
        from tests import test_rust_ask
        if not test_rust_ask.install_clients(clients, ("claude", "agy", "codex")):
            self.skipTest("No client stub launcher available")
        home = tmp / "home"
        (home / "notes").mkdir(parents=True)
        cfg = {
            "language": "en",
            "allow_commercial": True,
            "quota_auto_s": 0,
            "providers": {"codex": {"enabled": True, "data": ["personal", "public"]}},
        }
        (home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        with Store(home / "chorastra.db").tx() as c:
            c.execute("INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('codex','main',NULL,1,'test',1)")
            c.execute("INSERT INTO quota_obs(provider,window,unit,remaining,state,source,observed_at) VALUES('codex','semanal','%',80,'available','codex app-server',?)", (time.time(),))
            for n in range(1, 4):
                meta = json.dumps({"project": "web", "session": "s", "data": "personal"})
                c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask',?,'completed',?,?,?)", (f"T-c{n}", f"Question {n} " + "word " * 120, n * 10, n * 10, meta))
                c.execute("INSERT INTO attempts(id,task_id,provider,status,output,started_at,ended_at) VALUES(?,?,'codex','succeeded',?,?,?)", (f"A-c{n}", f"T-c{n}", f"Answer {n} " + "examples " * 90, n * 10, n * 10 + 1))

        system = [p for p in os.environ["PATH"].split(os.pathsep) if "system32" in p.lower()] if os.name == "nt" else ["/usr/bin", "/bin"]
        env = {
            "PATH": os.pathsep.join([str(clients), *system]),
            "STUB_NOTES": str(home / "notes"),
            "STUB_RESET": "11pm",
            "STUB_REVIEW": "Summary of the chat.",
        }
        from unittest import mock
        with mock.patch.dict(os.environ, env):
            server = self.start(home, rust=True, engine=NO_ENGINE)
        status, raw, _ = http_request(server[1], "/api/compaction", token=server[2], body={"action": "preview", "project": "web", "session": "s", "budget": "normal"}, timeout=30)
        self.assertEqual(status, 200, raw)
        preview = json.loads(raw)
        codex_opt = next((o for o in preview["options"] if o["provider"] == "codex"), None)
        self.assertIsNotNone(codex_opt, preview)
        status, raw, _ = http_request(
            server[1], "/api/compaction", token=server[2],
            body={"action": "generate", "project": "web", "session": "s", "confirm": True, "ticket": codex_opt["ticket"]},
            timeout=30,
        )
        self.assertEqual(status, 200, raw)
        gen = json.loads(raw)
        self.assertIn("Codex", gen["text"])


if __name__ == "__main__":
    unittest.main()
