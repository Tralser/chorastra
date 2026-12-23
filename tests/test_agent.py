"""Working copy, change review and application, and simulated agent. No real services."""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from dataclasses import replace
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import override_env

from chorastra import adapters, agent, messages, task_commit, permissions, project_tests, workcopy  # noqa: E402
from chorastra.adapters import Adapter, Claude, Spec  # noqa: E402
from chorastra.policy import PolicyError  # noqa: E402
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


def _init_repo(repo: Path, autocrlf: bool = False) -> None:
    repo.mkdir(parents=True, exist_ok=True)
    _git(repo, "init")
    _git(repo, "config", "user.name", "Test")
    _git(repo, "config", "user.email", "test@localhost")
    _git(repo, "config", "core.autocrlf", "true" if autocrlf else "false")


class FakeAgentAdapter(Adapter):
    name = "fake"
    commercial = False
    vision = False
    simulated = True

    calls: list = []

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None, **kw) -> Spec:
        FakeAgentAdapter.calls.append({"prompt": prompt, **kw})
        script = (
            "import json, pathlib\n"
            "pathlib.Path('hola.txt').write_text('hola mundo\\n', encoding='utf-8')\n"
            "print(json.dumps({'type': 'assistant', 'message': {'content': "
            "[{'type': 'tool_use', 'name': 'Write', 'input': {'file_path': 'hola.txt'}}]}}), flush=True)\n"
            "print(json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, "
            "'result': 'ok', 'usage': {'input_tokens': 10, 'output_tokens': 5}}), flush=True)\n"
        )
        return Spec([sys.executable, "-c", script], None, {}, cwd=cwd, live=True)

    def parse(self, out: str, err: str, rc: int):
        return Claude().parse(out, err, rc)


class TestWorkcopyAndAgent(unittest.TestCase):
    def test_commit_task_preserves_unrelated_staging_and_worktree(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo, home = root / "repo", root / "state"
            home.mkdir()
            _init_repo(repo)
            for name in ("aplicado.txt", "ajeno.txt"):
                (repo / name).write_text("base\n", encoding="utf-8")
            _git(repo, "add", "--", "aplicado.txt", "ajeno.txt")
            _git(repo, "commit", "-m", "init")
            (repo / "aplicado.txt").write_text("agente\n", encoding="utf-8")
            (repo / "ajeno.txt").write_text("preparado\n", encoding="utf-8")
            _git(repo, "add", "--", "ajeno.txt")
            (repo / "ajeno.txt").write_text("borrador\n", encoding="utf-8")
            store = Store(home / "chorastra.db")
            tid, (aid,) = store.create_task("agent", "Ajusta el archivo", [{"provider": "codex", "simulated": True}],
                                            meta={"workcopy": {"work": str(home / "work" / "copy"), "folder": str(repo),
                                                               "mode": "worktree"},
                                                  "applied": {"applied": ["aplicado.txt"]}})
            store.claim(aid)
            store.attempt_finish(aid, "succeeded", output="ok")
            status_before = _git(repo, "status", "--porcelain")
            from chorastra import messages
            expected_tests = messages.text("cli_commit_tests", tests=messages.text("cli_commit_tests_none"))
            self.assertIn(expected_tests, task_commit.commit(store, tid, None, False))
            self.assertEqual(_git(repo, "status", "--porcelain"), status_before)
            self.assertIn(messages.text("cli_commit_saved", sha="").split()[0], task_commit.commit(store, tid, "Ajusta el archivo", True))
            self.assertEqual(_git(repo, "show", "--format=", "--name-only", "HEAD").strip(), "aplicado.txt")
            self.assertIn("Co-Authored-By: Codex <noreply@openai.com>", _git(repo, "log", "-1", "--format=%B"))
            self.assertEqual(_git(repo, "status", "--porcelain").strip(), "MM ajeno.txt")
            self.assertEqual(_git(repo, "show", ":ajeno.txt").strip(), "preparado")
            self.assertEqual((repo / "ajeno.txt").read_text(encoding="utf-8").strip(), "borrador")

    def test_project_tests_are_explicit_and_record_both_scopes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo, home = root / "real", root / "state"
            copy = home / "work" / "copia"
            for folder in (repo, copy, home):
                folder.mkdir(parents=True, exist_ok=True)
            (copy / "tests").mkdir()
            (copy / "app.py").write_text("", encoding="utf-8")
            store = Store(home / "chorastra.db")
            tid, _ = store.create_task("agent", "Salida sospechosa", [],
                                       meta={"project": "demo", "workcopy": {"work": str(copy),
                                             "cwd": str(copy), "folder": str(repo), "rel": ""}})
            store.set_task_status(tid, "completed")
            self.assertEqual(project_tests.task_tests(store, home, tid, "copia")["sugerencia"], project_tests.DEFAULT)
            self.assertIsNone(permissions.get(home, "demo").get("pruebas"))
            with self.assertRaises(PolicyError):
                project_tests.task_tests(store, home, tid, "real")
            argv = ["python", "-c", "from pathlib import Path; print(Path.cwd().name); print('fin')"]
            permissions.set_(home, "demo", pruebas=argv, pruebas_timeout_s=20)
            result = project_tests.task_tests(store, home, tid, "copia")["resultado"]
            self.assertEqual((result["rc"], result["salida"]), (0, "copia\nfin"))
            store.set_meta(tid, "agent.applied", applied={"applied": ["app.py"]})
            result = project_tests.task_tests(store, home, tid, "real")["resultado"]
            self.assertEqual((result["rc"], result["salida"]), (0, "real\nfin"))
            meta = json.loads(store.task(tid)[0]["meta"])
            self.assertEqual(meta["pruebas"]["copia"]["argv"], argv)
            self.assertEqual(meta["pruebas"]["real"]["rc"], 0)

    def test_codex_agent_in_copy_and_modes_without_live_provider(self):
        class FakeCodex(agent.CodexAgent):
            simulated = True

            def spec(self, *args, **kwargs):
                spec = super().spec(*args, **kwargs)
                sandbox = spec.argv[spec.argv.index("--sandbox") + 1]
                script = """
import json, sys
from pathlib import Path
assert 'Tarea sintética' in sys.stdin.read()
if sys.argv[1] == 'workspace-write':
    Path('added.txt').write_text('en la copia', encoding='utf-8')
print(json.dumps({'type':'item.completed', 'item':{'type':'agent_message','text':'terminado'}}))
print(json.dumps({'type':'turn.completed','usage':{'input_tokens':10,'output_tokens':5}}))
"""
                return replace(spec, argv=[sys.executable, "-c", script, sandbox])

        cfg = {"allow_commercial": True, "providers": {"codex": {"enabled": True, "data": ["synthetic"]}}}
        native_exe = adapters.native_exe
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(adapters, "native_exe",
                              side_effect=lambda name: "codex-falso" if name == "codex" else native_exe(name)),
        ):
            root = Path(tmp)
            repo, home = root / "repo", root / "state"
            repo.mkdir()
            home.mkdir()
            store = Store(home / "chorastra.db")
            for mode in ("preguntar", "lectura", "plan", "edicion"):
                with self.subTest(mode=mode):
                    spec = agent.CodexAgent().spec("p", None, str(repo), "high", mode)
                    self.assertEqual(spec.argv[:4], ["codex-falso", "--ask-for-approval", "never", "exec"])
                    self.assertEqual(spec.cwd, str(repo))
                    self.assertTrue(spec.live)
                    self.assertIn("--ignore-user-config", spec.argv)
                    self.assertIn("project_doc_max_bytes=0", spec.argv)
                    sandbox = spec.argv[spec.argv.index("--sandbox") + 1]
                    self.assertEqual(sandbox, "workspace-write" if mode == "edicion" else "read-only")
            tid = agent.run_agent(store, cfg, home, repo, "Tarea sintética", "codex", data="synthetic",
                                  modo="edicion", adapter=FakeCodex(), confirmo_gasto=True)
            _, attempts = store.task(tid)
            self.assertEqual((attempts[0]["status"], attempts[0]["output"], attempts[0]["simulated"]),
                             ("succeeded", "terminado", 1))
            self.assertEqual(json.loads(attempts[0]["usage"])["output"], 5)
            self.assertFalse((repo / "added.txt").exists())
            self.assertTrue((Path(agent.info_of(store, tid)["cwd"]) / "added.txt").exists())

    def test_prepare_git_worktree_dirty_and_subfolder(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            _init_repo(repo)
            sub = repo / "pkg"
            sub.mkdir()
            (sub / "a.txt").write_text("base\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            (sub / "dirty.txt").write_text("sin commit\n", encoding="utf-8")

            info = workcopy.prepare(sub, home, "T1")
            self.assertEqual(info["mode"], "worktree")
            self.assertEqual(info["rel"], "pkg")
            self.assertEqual(Path(info["cwd"]), Path(info["work"]) / "pkg")
            self.assertIn("pkg/dirty.txt", info["dirty"])
            self.assertFalse((Path(info["cwd"]) / "dirty.txt").exists())

            (Path(info["cwd"]) / "a.txt").write_text("editado\n", encoding="utf-8")
            self.assertEqual((sub / "a.txt").read_text(encoding="utf-8"), "base\n")
            workcopy.discard(info, home=home)

    def test_prepare_non_git_copy_and_limit(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "plain"
            home = root / "home"
            (src / "node_modules").mkdir(parents=True)
            (src / "node_modules" / "dep.js").write_text("x", encoding="utf-8")
            (src / "app.py").write_text("print(1)\n", encoding="utf-8")

            info = workcopy.prepare(src, home, "T2")
            self.assertEqual(info["mode"], "copy")
            self.assertTrue((Path(info["work"]) / "app.py").is_file())
            self.assertFalse((Path(info["work"]) / "node_modules").exists())
            workcopy.discard(info, home=home)

            (src / "b.py").write_text("print(2)\n", encoding="utf-8")
            with mock.patch.object(workcopy, "MAX_FILES", 1):
                with self.assertRaises(PolicyError):
                    workcopy.prepare(src, home, "T2B")
            self.assertFalse((home / "work" / "T2B").exists())

    def test_prepare_rejects_protected_and_inside_home(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            home.mkdir()
            protected = root / "Windows" / "System32" / "project"
            protected.mkdir(parents=True)
            inside = home / "sub"
            inside.mkdir()

            with self.assertRaises(PolicyError):
                workcopy.prepare(protected, home, "T3A")
            with self.assertRaises(PolicyError):
                workcopy.prepare(inside, home, "T3B")

    def test_changes_added_modified_deleted_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            _init_repo(repo)
            (repo / "mod.txt").write_text("uno\ndos\n", encoding="utf-8")
            (repo / "del.txt").write_text("adios\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            info = workcopy.prepare(repo, home, "T4")
            w = Path(info["work"])
            (w / "add.txt").write_text("a\nb\n", encoding="utf-8")
            (w / "mod.txt").write_text("uno\ndos edit\ntres\n", encoding="utf-8")
            (w / "del.txt").unlink()
            (w / "bin.dat").write_bytes(b"\x00\x01\x02\xff")

            files = {f["path"]: f for f in workcopy.changes(info)}
            self.assertEqual(files["add.txt"]["status"], "added")
            self.assertEqual((files["add.txt"]["plus"], files["add.txt"]["minus"]), (2, 0))
            self.assertEqual(files["mod.txt"]["status"], "modified")
            self.assertEqual((files["mod.txt"]["plus"], files["mod.txt"]["minus"]), (2, 1))
            self.assertEqual(files["mod.txt"]["hunks"][0]["id"], 0)
            self.assertEqual(files["del.txt"]["status"], "deleted")
            self.assertEqual((files["del.txt"]["plus"], files["del.txt"]["minus"]), (0, 1))
            self.assertTrue(files["bin.dat"]["binary"])
            workcopy.discard(info, home=home)

    def test_apply_whole_file_and_selected_hunks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            _init_repo(repo)
            base_lines = [f"linea {i}\n" for i in range(1, 21)]
            (repo / "multi.txt").write_text("".join(base_lines), encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            info = workcopy.prepare(repo, home, "T5")
            w = Path(info["work"])
            edited = list(base_lines)
            edited[1] = "linea 2 CAMBIO1\n"
            edited[17] = "linea 18 CAMBIO2\n"
            (w / "multi.txt").write_text("".join(edited), encoding="utf-8")
            (w / "extra.txt").write_text("nuevo\n", encoding="utf-8")

            files = {f["path"]: f for f in workcopy.changes(info)}
            self.assertEqual(len(files["multi.txt"]["hunks"]), 2)

            res1 = workcopy.apply(info, {"multi.txt": [1]})
            self.assertEqual(res1["applied"], ["multi.txt"])
            after_one = (repo / "multi.txt").read_text(encoding="utf-8").splitlines()
            self.assertEqual(after_one[1], "linea 2")
            self.assertEqual(after_one[17], "linea 18 CAMBIO2")

            # Restore base and apply all hunks plus whole file
            (repo / "multi.txt").write_text("".join(base_lines), encoding="utf-8")
            res_all = workcopy.apply(info, {"multi.txt": [0, 1], "extra.txt": None})
            self.assertEqual(set(res_all["applied"]), {"multi.txt", "extra.txt"})
            self.assertEqual((repo / "multi.txt").read_bytes(), (w / "multi.txt").read_bytes())
            self.assertEqual((repo / "extra.txt").read_text(encoding="utf-8"), "nuevo\n")
            workcopy.discard(info, home=home)

    def test_apply_preserves_crlf(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            _init_repo(repo, autocrlf=True)
            (repo / "win.txt").write_bytes(b"uno\r\ndos\r\n")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            # Ensure CRLF in the original file on disk
            (repo / "win.txt").write_bytes(b"uno\r\ndos\r\n")

            info = workcopy.prepare(repo, home, "T6")
            (Path(info["work"]) / "win.txt").write_bytes(b"uno\ndos editado\n")

            res = workcopy.apply(info, {"win.txt": None})
            self.assertEqual(res["applied"], ["win.txt"])
            self.assertEqual((repo / "win.txt").read_bytes(), b"uno\r\ndos editado\r\n")
            workcopy.discard(info, home=home)

    def test_apply_conflict_leaves_original_untouched(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            _init_repo(repo)
            (repo / "a.txt").write_text("base a\n", encoding="utf-8")
            (repo / "b.txt").write_text("base b\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            info = workcopy.prepare(repo, home, "T7")
            (Path(info["work"]) / "a.txt").write_text("agente a\n", encoding="utf-8")
            (Path(info["work"]) / "b.txt").write_text("agente b\n", encoding="utf-8")
            (repo / "a.txt").write_text("conflicto humano\n", encoding="utf-8")

            res = workcopy.apply(info, {"a.txt": None, "b.txt": None})
            self.assertEqual(res["applied"], ["b.txt"])
            self.assertEqual(len(res["conflicts"]), 1)
            self.assertEqual(res["conflicts"][0]["path"], "a.txt")
            self.assertEqual((repo / "a.txt").read_text(encoding="utf-8"), "conflicto humano\n")
            self.assertEqual((repo / "b.txt").read_text(encoding="utf-8"), "agente b\n")
            workcopy.discard(info, home=home)

    def test_apply_rejects_malicious_path(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            _init_repo(repo)
            (repo / "a.txt").write_text("base\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            info = workcopy.prepare(repo, home, "T8")
            with self.assertRaises(PolicyError):
                workcopy.apply(info, {"../x": None})
            workcopy.discard(info, home=home)

    def test_run_agent_simulated_and_stream_events(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            home = root / "home"
            home.mkdir()
            _init_repo(repo)
            (repo / "README.md").write_text("hola\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            store = Store(home / "chorastra.db")
            cfg = {"providers": {"fake": {"enabled": True, "data": ["personal"]}}, "allow_commercial": False}
            tid = agent.run_agent(
                store, cfg, home, repo, "Crea hola.txt", "fake", adapter=FakeAgentAdapter()
            )
            rows = store.query("SELECT id, status FROM attempts WHERE task_id = ?", (tid,))
            self.assertEqual(len(rows), 1)
            aid, status = rows[0]["id"], rows[0]["status"]
            self.assertEqual(status, "succeeded")

            run_dir = home / "runs" / aid
            stream_lines = (run_dir / "stream.jsonl").read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(stream_lines), 2)
            evs, off = agent.stream_events(run_dir, 0)
            self.assertEqual(evs, ["🔧 Write hola.txt", "✔ fin"])
            self.assertGreater(off, 0)

            self.assertFalse((repo / "hola.txt").exists())
            info = agent.info_of(store, tid)
            workcopy.apply(info, {"hola.txt": None})
            self.assertTrue((repo / "hola.txt").is_file())
            workcopy.discard(info, home=home)

    def test_discard_worktree_and_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            repo = root / "repo"
            plain = root / "plain"
            _init_repo(repo)
            (repo / "f.txt").write_text("x\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")
            plain.mkdir()
            (plain / "f.txt").write_text("x\n", encoding="utf-8")

            w_info = workcopy.prepare(repo, home, "TD1")
            c_info = workcopy.prepare(plain, home, "TD2")
            self.assertTrue(Path(w_info["work"]).exists())
            self.assertTrue(Path(c_info["work"]).exists())

            workcopy.discard(w_info, home=home)
            workcopy.discard(c_info, home=home)
            self.assertFalse(Path(w_info["work"]).exists())
            self.assertFalse(Path(c_info["work"]).exists())

    def test_cli_aplicar_without_si_exits_3(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            home.mkdir()
            repo = root / "repo"
            _init_repo(repo)
            (repo / "base.txt").write_text("base\n", encoding="utf-8")
            _git(repo, "add", "-A")
            _git(repo, "commit", "-m", "init")

            store = Store(home / "chorastra.db")
            cfg = {"providers": {"fake": {"enabled": True, "data": ["personal"]}}, "allow_commercial": False}
            tid = agent.run_agent(
                store, cfg, home, repo, "Crea hola.txt", "fake", adapter=FakeAgentAdapter()
            )

            from chorastra import messages
            from chorastra.cli import main
            with override_env("CHORASTRA_HOME", str(home)), \
                    contextlib.redirect_stdout(io.StringIO()) as out:
                rc = main(["aplicar", tid])
            self.assertEqual(rc, 3)
            self.assertIn(f"hola.txt: {messages.text('cli_apply_full_file', home=home)}", out.getvalue())
            self.assertFalse((repo / "hola.txt").exists())
            workcopy.discard(agent.info_of(store, tid), home=home)

    def test_a_copy_in_use_for_a_moment_is_read_and_deleted(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = self._repo_with(root, {"app.py": b"one\n"})
            info = workcopy.prepare(repo, root / "home", "T-busy")
            work = Path(info["work"])
            (work / "app.py").write_text("two\n", encoding="utf-8")
            lock = Path(_git(work, "rev-parse", "--absolute-git-dir").strip()) / "index.lock"
            lock.touch()                                     # another Git command is working on the copy
            timer = threading.Timer(0.3, lock.unlink)
            timer.start()
            self.assertEqual([f["path"] for f in workcopy.changes(info)], ["app.py"])
            timer.join()
            with subprocess.Popen([sys.executable, "-c", "import time; print(1, flush=True); time.sleep(0.4)"], cwd=work, stdout=subprocess.PIPE) as other:
                other.stdout.readline()                      # a program that is about to finish still holds the folder
                workcopy.discard(info, root / "home")
            self.assertFalse(work.exists())

    def _repo_with(self, root: Path, files: dict, autocrlf: bool = False) -> Path:
        repo = root / "repo"
        _init_repo(repo, autocrlf)
        for name, data in files.items():
            (repo / name).write_bytes(data)
        _git(repo, "add", "-A")
        _git(repo, "commit", "-m", "init")
        return repo

    def test_hunks_ignore_form_feed_and_unicode_separators(self):
        """splitlines() would split on \x0c and \u2028 and misalign line numbers."""
        with tempfile.TemporaryDirectory() as tmp:
            base = "".join(f"l{i}\n" for i in range(1, 21)).replace("l3\n", "l3 \x0c fin\n").replace("l4\n", "l4 \u2028 x\n")
            repo = self._repo_with(Path(tmp), {"f.py": base.encode("utf-8")})
            info = workcopy.prepare(repo, Path(tmp) / "home", "TF")
            edited = base.replace("l2\n", "l2 A\n").replace("l19\n", "l19 B\n")
            (Path(info["work"]) / "f.py").write_bytes(edited.encode("utf-8"))
            workcopy.apply(info, {"f.py": [1]})
            self.assertEqual((repo / "f.py").read_bytes(), base.replace("l19\n", "l19 B\n").encode("utf-8"))
            workcopy.discard(info, home=Path(tmp) / "home")

    def test_deleted_file_with_block_selection_is_deleted_not_emptied(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._repo_with(Path(tmp), {"x.txt": b"a\nb\n"})
            info = workcopy.prepare(repo, Path(tmp) / "home", "TX")
            (Path(info["work"]) / "x.txt").unlink()
            res = workcopy.apply(info, {"x.txt": [0]})
            self.assertEqual(res["applied"], ["x.txt"])
            self.assertFalse((repo / "x.txt").exists())
            workcopy.discard(info, home=Path(tmp) / "home")

    def test_lf_original_stays_lf_when_agent_writes_crlf(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = self._repo_with(Path(tmp), {"u.txt": b"uno\ndos\n"})
            info = workcopy.prepare(repo, Path(tmp) / "home", "TL")
            (Path(info["work"]) / "u.txt").write_bytes(b"uno\r\ndos 2\r\n")
            workcopy.apply(info, {"u.txt": None})
            self.assertEqual((repo / "u.txt").read_bytes(), b"uno\ndos 2\n")
            workcopy.discard(info, home=Path(tmp) / "home")

    def test_repo_storing_crlf_blocks_do_not_double_cr(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = b"".join(b"r%d\r\n" % i for i in range(1, 21))
            repo = self._repo_with(Path(tmp), {"w.txt": base})          # autocrlf=false: Git keeps CR bytes
            info = workcopy.prepare(repo, Path(tmp) / "home", "TC")
            (Path(info["work"]) / "w.txt").write_bytes(base.replace(b"r2\r\n", b"r2 A\r\n").replace(b"r19\r\n", b"r19 B\r\n"))
            workcopy.apply(info, {"w.txt": [1]})
            self.assertEqual((repo / "w.txt").read_bytes(), base.replace(b"r19\r\n", b"r19 B\r\n"))
            workcopy.discard(info, home=Path(tmp) / "home")

    def test_repo_without_commits_is_refused_clearly(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "vacio"
            _init_repo(repo)
            with self.assertRaises(PolicyError) as e:
                workcopy.prepare(repo, Path(tmp) / "home", "TE")
            self.assertEqual(str(e.exception), messages.text("err_repo_no_commits", path=repo.resolve()))

    def test_agent_specs_limit_tools_to_the_copy(self):
        with mock.patch.object(agent, "native_exe", side_effect=lambda name: name), \
                mock.patch("chorastra.adapters.native_exe", side_effect=lambda name: name):
            c = agent.ClaudeAgent().spec("t", None, cwd="C:/copia")
            self.assertEqual((c.cwd, c.live), ("C:/copia", True))
            self.assertEqual(c.argv[c.argv.index("--tools") + 1], "Read,Edit,Write,Glob,Grep")
            self.assertEqual(c.argv[c.argv.index("--permission-mode") + 1], "acceptEdits")
            self.assertIn("--strict-mcp-config", c.argv)
            g = agent.AgyAgent().spec("t", None, cwd="C:/copia")
            self.assertEqual(g.argv[g.argv.index("--mode") + 1], "accept-edits")
            self.assertIn("--sandbox", g.argv)
            self.assertEqual((g.cwd, g.live), ("C:/copia", True))


    # Trimmed real sample from `agy -p --output-format stream-json`.
    AGY_STREAM = [
        {"event": "init", "conversation_id": "c1", "init": {"model": "gemini-4-hydrogen-high", "tools": ["view_file"]}},
        {"event": "step_update", "step_update": {"step_index": 1, "state": "DONE", "step_type": "agent_response"}},
        {"event": "step_update", "step_update": {"step_index": 2, "state": "ACTIVE", "step_type": "tool",
         "tool_name": "read_file", "tool_info": {"parameters": {"Path": "C:\\copia\\chorastra\\ui.py"}}}},
        {"event": "step_update", "step_update": {"step_index": 2, "state": "DONE", "step_type": "tool", "tool_name": "read_file"}},
        {"event": "step_update", "step_update": {"step_index": 3, "state": "ERROR", "step_type": "tool",
         "tool_name": "run_command", "tool_info": {"parameters": {"CommandLine": "python -m unittest"}}}},
        {"event": "result", "result": {"conversation_id": "c1", "status": "SUCCESS", "response": "hecho",
         "usage": {"input_tokens": 13650, "output_tokens": 497, "thinking_tokens": 187, "cache_read_tokens": 0}}},
    ]

    def test_agy_stream_is_parsed_and_summarized(self):
        import json
        out = "\n".join(json.dumps(e) for e in self.AGY_STREAM) + "\n"
        res = agent.AgyAgent().parse(out, "", 0)
        self.assertTrue(res.ok)
        self.assertEqual((res.output, res.usage["input_total"], res.usage["output"]), ("hecho", 13650, 497))
        lines = [agent.summarize(e) for e in self.AGY_STREAM]
        self.assertEqual([x for x in lines if x], ["🔧 read_file ui.py", "✖ run_command python -m unittest", "✔ fin"])
        denied = {"event": "result", "result": {"status": "SUCCESS", "response": "",
                                                "denied_actions": [{"action": "command", "display_name": "Bash"}]}}
        self.assertEqual(agent.summarize(denied), "✖ error (denegado: Bash)")
        self.assertFalse(agent.AgyAgent().parse(json.dumps(denied), "", 0).ok)


if __name__ == "__main__":
    unittest.main()
