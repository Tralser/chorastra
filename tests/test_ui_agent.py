"""Backend, HTTP routes, and static asset tests for agent review in the UI."""
from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from chorastra import ui, ui_agent, workcopy  # noqa: E402
from chorastra.store import Store  # noqa: E402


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


def _req(url: str, method: str = "GET", token: str | None = None, body: dict | None = None) -> tuple[int, bytes, str]:
    headers: dict[str, str] = {}
    if token is not None:
        headers["X-Chorastra-Token"] = token
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, resp.read(), resp.headers.get("Content-Type", "")
    except urllib.error.HTTPError as e:
        return e.code, e.read(), e.headers.get("Content-Type", "")


class TestUiAgent(unittest.TestCase):
    def _start_server(self, home: Path):
        srv, url = ui.make_server(0, home)
        th = threading.Thread(target=srv.serve_forever, daemon=True)
        th.start()
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        base, token = url.split("/#")[0], srv.token
        return srv, base, token

    def test_changes_apply_hunk_stream_and_discard(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            home.mkdir()
            repo = root / "repo"
            _init_repo(repo)
            base_lines = [f"linea {i}\n" for i in range(1, 21)]
            (repo / "multi.txt").write_text("".join(base_lines), encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            store = Store(home / "chorastra.db")
            tid, [aid] = store.create_task("agent", "Editar dos bloques", [{"provider": "claude"}])
            ask_tid, _ = store.create_task("ask", "Pregunta normal", [{"provider": "claude"}])
            info = workcopy.prepare(repo, home, tid)
            self.addCleanup(lambda: workcopy.discard(info, home=home))
            store.set_meta(tid, "agent.workcopy", workcopy=info)

            edited = list(base_lines)
            edited[1] = "linea 2 CAMBIO0\n"
            edited[18] = "linea 19 CAMBIO1\n"
            (Path(info["work"]) / "multi.txt").write_text("".join(edited), encoding="utf-8")

            _, base, token = self._start_server(home)

            # Missing token -> 403
            code, _, _ = _req(f"{base}/api/changes?task={tid}")
            self.assertEqual(code, 403)

            # Not an agent task -> 404
            code, _, _ = _req(f"{base}/api/changes?task={ask_tid}", token=token)
            self.assertEqual(code, 404)
            code, _, _ = _req(f"{base}/api/changes?task=T-NOEXISTE", token=token)
            self.assertEqual(code, 404)

            # With token -> 200 and two hunks
            code, raw, _ = _req(f"{base}/api/changes?task={tid}", token=token)
            self.assertEqual(code, 200)
            data = json.loads(raw.decode("utf-8"))
            self.assertEqual(data["task"], tid)
            self.assertEqual(data["mode"], "worktree")
            self.assertEqual(Path(data["folder"]).resolve(), repo.resolve())
            self.assertFalse(data["discarded"])
            self.assertIsNone(data["applied"])
            self.assertEqual(len(data["files"]), 1)
            self.assertEqual(len(data["files"][0]["hunks"]), 2)

            # Stream while the attempt is live and after it finishes
            run_dir = home / "runs" / aid
            run_dir.mkdir(parents=True)
            (run_dir / "stream.jsonl").write_text(
                json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": "probando"}]}}) + "\n",
                encoding="utf-8",
            )
            store.attempt_running(aid, 12345)
            code, raw, _ = _req(f"{base}/api/agent/stream?task={tid}&offset=0", token=token)
            self.assertEqual(code, 200)
            s1 = json.loads(raw.decode("utf-8"))
            self.assertTrue(s1["live"])
            self.assertEqual(s1["lines"], ["💬 probando"])
            self.assertGreater(s1["offset"], 0)

            store.attempt_finish(aid, "succeeded")
            code, raw, _ = _req(f"{base}/api/agent/stream?task={tid}&offset={s1['offset']}", token=token)
            self.assertEqual(code, 200)
            s2 = json.loads(raw.decode("utf-8"))
            self.assertFalse(s2["live"])
            self.assertEqual(s2["lines"], [])

            # Apply only the second hunk (id=1)
            code, raw, _ = _req(
                f"{base}/api/apply",
                method="POST",
                token=token,
                body={"task": tid, "selection": {"multi.txt": [1]}},
            )
            self.assertEqual(code, 200)
            res = json.loads(raw.decode("utf-8"))
            self.assertEqual(res["applied"], ["multi.txt"])
            self.assertEqual(res["conflicts"], [])

            after = (repo / "multi.txt").read_text(encoding="utf-8").splitlines()
            self.assertEqual(after[1], "linea 2")
            self.assertEqual(after[18], "linea 19 CAMBIO1")

            # Discard working copy
            code, _, _ = _req(f"{base}/api/discard", method="POST", token=token, body={"task": tid})
            self.assertEqual(code, 200)
            self.assertFalse(Path(info["work"]).exists())

            code, raw, _ = _req(f"{base}/api/changes?task={tid}", token=token)
            self.assertEqual(code, 200)
            after_disc = json.loads(raw.decode("utf-8"))
            self.assertTrue(after_disc["discarded"])
            self.assertEqual(after_disc["files"], [])

    def test_agent_invalid_provider_returns_400_without_spawning(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            home.mkdir()
            folder = root / "proj"
            folder.mkdir()
            _, base, token = self._start_server(home)

            with mock.patch("chorastra.ui.subprocess.Popen") as popen:
                code, raw, _ = _req(
                    f"{base}/api/agent",
                    method="POST",
                    token=token,
                    body={"folder": str(folder), "task": "haz algo", "provider": "desconocido", "data": "personal"},
                )
                self.assertEqual(code, 400)
                self.assertRegex(json.loads(raw.decode("utf-8"))["error"].lower(), "provider|proveedor")
                popen.assert_not_called()

    def test_agent_argv_validation(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "proj"
            folder.mkdir()
            argv = ui_agent.agent_argv({
                "folder": str(folder),
                "task": "arregla el bug",
                "provider": "agy",
                "data": "public",
                "effort": "high",
            }, Path(tmp))
            self.assertEqual(
                argv,
                [
                    sys.executable, "-B", "-m", "chorastra", "agent",
                    "-p", "agy", "--data", "public", "--effort", "high",
                    "--", str(folder.resolve()), "arregla el bug",
                ],
            )
            for bad in [
                {"folder": "", "task": "x", "provider": "claude"},
                {"folder": str(folder / "noexiste"), "task": "x", "provider": "claude"},
                {"folder": str(folder), "task": "   ", "provider": "claude"},
                {"folder": str(folder), "task": "x" * 20001, "provider": "claude"},
                {"folder": str(folder), "task": "x", "provider": "claude", "data": "secret"},
                {"folder": str(folder), "task": "x", "provider": "claude", "effort": "max"},
            ]:
                with self.assertRaises(ValueError):
                    ui_agent.agent_argv(bad, Path(tmp))

    def test_review_js_served_without_token_and_valid_syntax(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "home"
            home.mkdir()
            _, base, _ = self._start_server(home)

            code, raw, ctype = _req(f"{base}/review.js")
            self.assertEqual(code, 200)
            self.assertTrue(ctype.startswith("text/javascript"))
            js = raw.decode("utf-8")
            self.assertIn("window.Review", js)
            self.assertNotIn("innerHTML", js)

            html = (ROOT / "chorastra" / "ui_page.html").read_text(encoding="utf-8")
            self.assertNotIn(".innerHTML =", html)                 # same guard as test_core
            self.assertIn('<script src="/review.js"></script>', html)
            self.assertIn("Review.open", html)
            self.assertIn("Review.agentForm", html)
            self.assertIn('agent: "kind_agent"', html)

            node = shutil.which("node")
            if not node:
                self.skipTest("node no disponible")
            res = subprocess.run(
                [node, "--check", str(ROOT / "chorastra" / "ui_review.js")],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            self.assertEqual(res.returncode, 0, res.stderr)


if __name__ == "__main__":
    unittest.main()
