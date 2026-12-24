"""Tests for automatic agent verification hooks and safe undo checkpoints (EN & ES)."""
from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from unittest.mock import patch

from chorastra import agent, cli, messages, permissions, ui, workcopy
from chorastra.adapters import Result, Spec
from chorastra.policy import PolicyError, load_config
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


class _StubAgent:
    name = "claude"
    commercial = False
    simulated = True
    account_key = "stub"
    family = "claude"
    data_classes = frozenset({"personal", "public", "synthetic", "work"})

    def __init__(self, edits: dict[str, bytes | None]):
        self.edits = edits

    def available(self) -> bool:
        return True

    def spec(self, prompt: str, model: str | None, cwd: str, effort: str | None = None,
             modo: str = "edicion", herramientas=None) -> Spec:
        self._cwd = Path(cwd)
        return Spec(["stub"], prompt, {}, cwd=cwd, live=False)

    def run_stub(self, spec: Spec) -> Result:
        for rel, content in self.edits.items():
            target = Path(spec.cwd) / rel
            if content is None:
                if target.exists():
                    target.unlink()
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)
        return Result(0, "done", "", {"input_total": 10, "input_cached": 0, "output": 5})


def _make_fake_run_attempt(edits: dict[str, bytes | None]):
    def _fake(store, tid, aid, adapter, prompt, model, run_dir, timeout_s, opts):
        cwd = Path(opts["cwd"])
        for rel, content in edits.items():
            target = cwd / rel
            if content is None:
                if target.exists():
                    target.unlink()
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)
        store.attempt_running(aid, 123)
        store.attempt_finish(aid, "succeeded", output="ok", usage={"input_total": 10, "input_cached": 0, "output": 5})
    return _fake


class AutoVerifyTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        _init_repo(self.repo, {"app.py": b"value = 1\n"})
        self.store = Store(self.home / "chorastra.db")

    def tearDown(self):
        self.tmp.cleanup()

    def _set_lang(self, lang: str) -> dict:
        cfg_path = self.home / "config.json"
        cfg = load_config(self.home)
        cfg["language"] = lang
        cfg_path.write_text(json.dumps(cfg), encoding="utf-8")
        return cfg

    def _run_with_pruebas(self, argv, *, mode="edicion", proyecto="proj", lang="en") -> str:
        cfg = self._set_lang(lang)
        permissions.set_(self.home, proyecto, modo=mode, umbral_tokens=None, pruebas=argv, pruebas_timeout_s=30)
        stub = _StubAgent({"app.py": b"value = 2\n"})
        with patch.object(agent, "run_attempt", side_effect=_make_fake_run_attempt({"app.py": b"value = 2\n"})):
            return agent.run_agent(
                self.store, cfg, self.home, self.repo, "bump value", "claude",
                adapter=stub, proyecto=proyecto, modo=mode, progress=False,
            )

    def test_auto_verify_runs_passing_and_failing_commands(self):
        tid_ok = self._run_with_pruebas(["python", "-c", "print('all good')"], proyecto="passproj")
        task_ok, _ = self.store.task(tid_ok)
        verify_ok = json.loads(task_ok["meta"])["pruebas"]["copia"]
        self.assertEqual(verify_ok["rc"], 0)
        self.assertIn("all good", verify_ok["salida"])

        tid_fail = self._run_with_pruebas(
            ["python", "-c", "import sys; print('boom test'); sys.exit(2)"],
            proyecto="failproj",
        )
        task_fail, _ = self.store.task(tid_fail)
        verify_fail = json.loads(task_fail["meta"])["pruebas"]["copia"]
        self.assertEqual(verify_fail["rc"], 2)
        self.assertIn("boom test", verify_fail["salida"])

    def test_auto_verify_skips_when_unconfigured_or_read_only(self):
        tid_none = self._run_with_pruebas(None, proyecto="noproj")
        task_none, _ = self.store.task(tid_none)
        self.assertNotIn("pruebas", json.loads(task_none["meta"]))

        tid_read = self._run_with_pruebas(["python", "-c", "print('should not run')"], mode="lectura", proyecto="readproj")
        task_read, _ = self.store.task(tid_read)
        self.assertNotIn("pruebas", json.loads(task_read["meta"]))

    def test_cli_preview_and_agent_output_show_verification_in_en_and_es(self):
        tid_ok = self._run_with_pruebas(["python", "-c", "print('ok')"], proyecto="p1", lang="en")
        tid_fail = self._run_with_pruebas(["python", "-c", "import sys; print('errline'); sys.exit(3)"], proyecto="p2", lang="en")
        tid_none = self._run_with_pruebas(None, proyecto="p3", lang="en")

        for lang, ok_txt, fail_txt, none_txt in (
            ("en", "Verification passed", "Verification failed", "not configured"),
            ("es", "Verificación superada", "Verificación fallida", "no configurada"),
        ):
            self._set_lang(lang)
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}):
                for tid, expected in ((tid_ok, ok_txt), (tid_fail, fail_txt), (tid_none, none_txt)):
                    buf = io.StringIO()
                    with contextlib.redirect_stdout(buf):
                        rc = cli.main(["apply", tid])
                    self.assertEqual(rc, 3)
                    self.assertIn(expected, buf.getvalue())

                # Verify _cmd_agente renders status + failure tail too.
                buf_ag = io.StringIO()
                fake_run = lambda *a, **kw: tid_fail
                with patch.object(agent, "run_agent", side_effect=fake_run), contextlib.redirect_stdout(buf_ag):
                    rc = cli.main(["agent", str(self.repo), "fix", "-p", "claude"])
                self.assertEqual(rc, 0)
                self.assertIn(fail_txt, buf_ag.getvalue())
                self.assertIn("errline", buf_ag.getvalue())


class CheckpointUndoTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        _init_repo(self.repo, {
            "mod.txt": b"line1\r\nline2\r\n",
            "gone.txt": b"old content\n",
            "keep.txt": b"untouched\n",
        })
        self.store = Store(self.home / "chorastra.db")

    def tearDown(self):
        self.tmp.cleanup()

    def _set_lang(self, lang: str) -> dict:
        cfg_path = self.home / "config.json"
        cfg = load_config(self.home)
        cfg["language"] = lang
        cfg_path.write_text(json.dumps(cfg), encoding="utf-8")
        return cfg

    def _create_agent_task(self, edits: dict[str, bytes | None]) -> tuple[str, dict]:
        cfg = load_config(self.home)
        permissions.set_(self.home, "general", modo="edicion", umbral_tokens=None)
        stub = _StubAgent(edits)
        with patch.object(agent, "run_attempt", side_effect=_make_fake_run_attempt(edits)):
            tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "edit files", "claude",
                adapter=stub, modo="edicion", progress=False, auto_verify=False,
            )
        return tid, agent.info_of(self.store, tid, cfg, home=self.home)

    def _run_cli(self, argv: list[str], lang: str = "en") -> tuple[int, str, str]:
        self._set_lang(lang)
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, {"CHORASTRA_HOME": str(self.home), "NO_COLOR": "1"}):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                rc = cli.main(argv)
        return rc, out.getvalue(), err.getvalue()

    def test_apply_checkpoint_and_undo_preview_and_revert_all_file_types(self):
        tid, _ = self._create_agent_task({
            "mod.txt": b"line1\nchanged\n",
            "gone.txt": None,
            "added/sub/new.txt": b"brand new\n",
        })
        rc, out, _ = self._run_cli(["apply", tid, "--yes"], lang="en")
        self.assertEqual(rc, 0)
        self.assertIn("Checkpoint saved", out)
        self.assertEqual((self.repo / "mod.txt").read_bytes(), b"line1\r\nchanged\r\n")
        self.assertFalse((self.repo / "gone.txt").exists())
        self.assertEqual((self.repo / "added/sub/new.txt").read_bytes(), b"brand new\n")

        # Checkpoint lives under CHORASTRA_HOME/checkpoints, never in the user's repo.
        cp_root = self.home / "checkpoints" / tid
        self.assertTrue(cp_root.is_dir())
        self.assertFalse((self.repo / "checkpoints").exists())

        # Preview without --yes (EN and ES) leaves files untouched and exits 3.
        for lang, hdr in (("en", "Undo preview"), ("es", "Vista previa para deshacer")):
            rc, prev_out, _ = self._run_cli(["undo", tid], lang=lang)
            self.assertEqual(rc, 3)
            self.assertIn(hdr, prev_out)
            self.assertIn("mod.txt", prev_out)
            self.assertIn("gone.txt", prev_out)
            self.assertIn("added/sub/new.txt", prev_out)
            self.assertEqual((self.repo / "mod.txt").read_bytes(), b"line1\r\nchanged\r\n")

        # Undo via Spanish alias without task ID selects the latest applied task!
        rc, undo_out, err_out = self._run_cli(["deshacer", "--si"], lang="es")
        self.assertEqual(rc, 0, err_out)
        self.assertIn("Revertidos: 3", undo_out)
        self.assertEqual((self.repo / "mod.txt").read_bytes(), b"line1\r\nline2\r\n")
        self.assertEqual((self.repo / "gone.txt").read_bytes(), b"old content\n")
        self.assertFalse((self.repo / "added/sub/new.txt").exists())
        self.assertFalse((self.repo / "added").exists())
        self.assertEqual((self.repo / "keep.txt").read_bytes(), b"untouched\n")

        # Approvals log includes deshacer.
        approvals = permissions.listar(self.store, 7)
        self.assertTrue(any(a["accion"] == "deshacer" and a["task_id"] == tid for a in approvals))

    def test_undo_never_overwrites_or_deletes_user_work(self):
        tid, _ = self._create_agent_task({
            "mod.txt": b"line1\nagent-edit\n",
            "gone.txt": None,
            "agent_new.txt": b"from agent\n",
            "safe_new.txt": b"safe remove\n",
        })
        rc, _, _ = self._run_cli(["apply", tid, "--yes"])
        self.assertEqual(rc, 0)

        # User modifies agent-edited file, modifies agent-created file, recreates agent-deleted file.
        (self.repo / "mod.txt").write_bytes(b"line1\nuser-work\n")
        (self.repo / "agent_new.txt").write_bytes(b"user-kept-file\n")
        (self.repo / "gone.txt").write_bytes(b"user-recreated\n")

        rc, prev_out, _ = self._run_cli(["undo", tid], lang="en")
        self.assertEqual(rc, 3)
        self.assertIn("Preserved mod.txt", prev_out)
        self.assertIn("Preserved agent_new.txt", prev_out)
        self.assertIn("Preserved gone.txt", prev_out)
        self.assertIn("safe_new.txt", prev_out)

        rc, undo_out, err_out = self._run_cli(["undo", tid, "--yes"], lang="en")
        self.assertEqual(rc, 1)
        self.assertIn("Reverted: 1", undo_out)
        self.assertIn("Preserved mod.txt", err_out)
        self.assertIn("Preserved agent_new.txt", err_out)
        self.assertIn("Preserved gone.txt", err_out)
        # Verify user work is 100% intact and only the untouched agent file was removed.
        self.assertEqual((self.repo / "mod.txt").read_bytes(), b"line1\nuser-work\n")
        self.assertEqual((self.repo / "agent_new.txt").read_bytes(), b"user-kept-file\n")
        self.assertEqual((self.repo / "gone.txt").read_bytes(), b"user-recreated\n")
        self.assertFalse((self.repo / "safe_new.txt").exists())

    def test_rejects_bad_checkpoint_paths_and_mismatched_repo(self):
        tid, info = self._create_agent_task({"mod.txt": b"line1\nagent\n"})
        with self.assertRaises(PolicyError):
            workcopy.preview_undo(info, self.home, "../escape/cp")
        with self.assertRaises(PolicyError):
            workcopy.preview_undo(info, self.home, "T-1/missing")
        rc, _, _ = self._run_cli(["apply", tid, "--yes"])
        self.assertEqual(rc, 0)
        task, _ = self.store.task(tid)
        cp_rel = json.loads(task["meta"])["applied"]["checkpoint"]
        other_repo = Path(self.tmp.name) / "other"
        other_repo.mkdir()
        bad_info = {**info, "folder": str(other_repo)}
        with self.assertRaises(PolicyError):
            workcopy.preview_undo(bad_info, self.home, cp_rel)

    def test_names_with_spaces_or_quotes_are_applied_and_undone(self):
        _, info = self._create_agent_task({"two words.txt": b"one\n", "a b/c d.txt": b"two\n", "gone.txt": None})
        self.assertEqual([f["path"] for f in workcopy.changes(info)], ["a b/c d.txt", "gone.txt", "two words.txt"])
        _, folder = workcopy.new_checkpoint_dir(self.home, "T-1")
        result = workcopy.apply(info, {"two words.txt": None, "a b/c d.txt": [0]}, checkpoint_dir=folder)
        self.assertEqual((result["applied"], result["conflicts"]), (["two words.txt", "a b/c d.txt"], []))
        self.assertEqual((self.repo / "a b" / "c d.txt").read_bytes(), b"two\n")
        self.assertTrue(workcopy.undo_apply(info, self.home, result["checkpoint"])["undone"])
        self.assertFalse((self.repo / "a b").exists() or (self.repo / "two words.txt").exists())
        self.assertEqual(workcopy._plain_name('"b/a\\"\\\\\\t\\001\u00f1"'), 'b/a"\\\t\x01\u00f1')

    def test_a_rejected_file_leaves_the_others_untouched(self):
        _, info = self._create_agent_task({"mod.txt": b"line1\nagent\n", "z.txt": b"z\n"})
        changed = workcopy._parse_diff

        def with_link(text):
            files = changed(text)
            files[-1]["symlink"] = True
            return files

        _, folder = workcopy.new_checkpoint_dir(self.home, "T-1")
        with patch.object(workcopy, "_parse_diff", side_effect=with_link), self.assertRaises(PolicyError):
            workcopy.apply(info, {"mod.txt": None, "z.txt": None}, checkpoint_dir=folder)
        self.assertEqual((self.repo / "mod.txt").read_bytes(), b"line1\r\nline2\r\n")
        self.assertFalse(folder.exists())

    def test_a_file_that_cannot_be_written_does_not_stop_the_others(self):
        _, info = self._create_agent_task({"gone.txt": b"new\n", "mod.txt": b"line1\nagent\n"})
        write = Path.write_bytes

        def locked(path, data):
            if path.name == "gone.txt":
                raise PermissionError("in use")
            return write(path, data)

        _, folder = workcopy.new_checkpoint_dir(self.home, "T-1")
        with patch.object(Path, "write_bytes", locked):
            result = workcopy.apply(info, {"gone.txt": None, "mod.txt": None}, checkpoint_dir=folder)
        self.assertEqual((result["applied"], result["partial"]), (["mod.txt"], True))
        self.assertEqual([c["path"] for c in result["conflicts"]], ["gone.txt"])
        with patch.object(Path, "write_bytes", side_effect=PermissionError("in use")):
            undone = workcopy.undo_apply(info, self.home, result["checkpoint"])
        self.assertEqual((undone["undone"], undone["conflicts"]), (False, [{"path": "mod.txt", "reason": "write_failed"}]))
        self.assertTrue(workcopy.undo_apply(info, self.home, result["checkpoint"])["undone"])
        self.assertEqual((self.repo / "mod.txt").read_bytes(), b"line1\r\nline2\r\n")


class UndoWebApiTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.repo = Path(self.tmp.name) / "repo"
        _init_repo(self.repo, {"hello.txt": b"before\n"})
        self.store = Store(self.home / "chorastra.db")
        cfg = load_config(self.home)
        cfg["language"] = "en"
        (self.home / "config.json").write_text(json.dumps(cfg), encoding="utf-8")
        permissions.set_(self.home, "general", modo="edicion", umbral_tokens=None)
        stub = _StubAgent({"hello.txt": b"after\n"})
        with patch.object(agent, "run_attempt", side_effect=_make_fake_run_attempt({"hello.txt": b"after\n"})):
            self.tid = agent.run_agent(
                self.store, cfg, self.home, self.repo, "say after", "claude",
                adapter=stub, modo="edicion", progress=False, auto_verify=False,
            )
        self.srv, url = ui.make_server(0, self.home)
        self.base = url.split("/#")[0]
        self.tok = self.srv.token
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self):
        self.srv.shutdown()
        self.srv.server_close()
        self.tmp.cleanup()

    def _call(self, path: str, body=None):
        data = json.dumps(body).encode("utf-8") if body is not None else None
        req = urllib.request.Request(
            self.base + path,
            data=data,
            headers={"X-Chorastra-Token": self.tok, "Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                return resp.status, json.loads(resp.read())
        except urllib.error.HTTPError as exc:
            return exc.code, json.loads(exc.read())

    def test_web_apply_preview_confirm_and_undo(self):
        st, applied = self._call("/api/apply", {"task": self.tid, "selection": {"hello.txt": None}})
        self.assertEqual(st, 200)
        self.assertTrue(applied.get("checkpoint"))
        self.assertEqual((self.repo / "hello.txt").read_bytes(), b"after\n")

        st, changes = self._call(f"/api/changes?task={self.tid}")
        self.assertEqual(st, 200)
        self.assertTrue(changes["undo_available"])

        st, preview = self._call(f"/api/undo?task={self.tid}")
        self.assertEqual(st, 200)
        self.assertEqual(preview["revertible"], ["hello.txt"])
        self.assertEqual((self.repo / "hello.txt").read_bytes(), b"after\n")

        # Missing confirm must be rejected without modifying disk.
        st, _ = self._call("/api/undo", {"task": self.tid})
        self.assertEqual(st, 400)
        self.assertEqual((self.repo / "hello.txt").read_bytes(), b"after\n")

        st, undone = self._call("/api/undo", {"task": self.tid, "confirm": True})
        self.assertEqual(st, 200)
        self.assertTrue(undone["undone"])
        self.assertEqual(undone["reverted"], ["hello.txt"])
        self.assertEqual((self.repo / "hello.txt").read_bytes(), b"before\n")

        st, changes_after = self._call(f"/api/changes?task={self.tid}")
        self.assertEqual(st, 200)
        self.assertFalse(changes_after["undo_available"])
        self.assertTrue(changes_after["undone"]["undone"])

    def test_review_js_verify_banner_and_undo_preview_behavior(self):
        en_cat = json.dumps(messages.catalog("en"), ensure_ascii=False)
        es_cat = json.dumps(messages.catalog("es"), ensure_ascii=False)
        js = Path(ui.__file__).with_name("ui_review.js").read_text(encoding="utf-8")
        setup = r"""
const assert = require("node:assert/strict");
function makeEl(tag) {
  return {
    tagName: tag.toUpperCase(),
    className: "",
    textContent: "",
    hidden: false,
    disabled: false,
    children: [],
    attrs: {},
    setAttribute(k, v) { this.attrs[k] = v; },
    append(...items) {
      for (const it of items) {
        if (typeof it === "string") this.children.push({ textContent: it, children: [], className: "" });
        else if (it) { it.parentNode = this; this.children.push(it); }
      }
    },
    appendChild(it) { this.append(it); return it; },
    removeChild(it) { this.children = this.children.filter(c => c !== it); it.parentNode = null; return it; },
    replaceChildren(...items) { this.children = []; this.append(...items); },
    querySelectorAll() { return []; },
    addEventListener() {},
    removeEventListener() {},
    focus() {},
    contains() { return true; },
    parentNode: null,
  };
}
function textOf(node) {
  return (node.textContent || "") + " " + (node.children || []).map(textOf).join(" ");
}
global.document = {
  body: makeEl("body"),
  head: makeEl("head"),
  activeElement: null,
  hidden: false,
  getElementById() { return null; },
  createElement: makeEl,
  createDocumentFragment() { return makeEl("frag"); },
  addEventListener() {},
  removeEventListener() {},
};
global.window = {};
global.el = (tag, cls, txt) => {
  const n = makeEl(tag);
  if (cls) n.className = cls;
  if (txt !== undefined) n.textContent = txt;
  return n;
};
const calls = [];
global.api = async (url, body) => {
  calls.push([url, body]);
  if (url.startsWith("/api/undo?")) {
    return [200, {
      items: [
        { path: "a.py", action: "restore", reason: "" },
        { path: "b.py", action: "conflict", reason: "modified_by_user" },
      ],
      revertible: ["a.py"],
      conflicts: [{ path: "b.py", reason: "modified_by_user" }],
    }];
  }
  if (url === "/api/undo") {
    return [200, { undone: false, reverted: ["a.py"], conflicts: [{ path: "b.py", reason: "modified_by_user" }] }];
  }
  return [200, {}];
};
"""
        run = r"""
(async () => {
  for (const [lang, cat, btnTxt, conflictTxt, okBanner, failBanner] of [
    ["en", EN_CAT, "Undo applied changes", "Preserved b.py: modified after apply", "Verification passed in the working copy", "Verification failed in the working copy"],
    ["es", ES_CAT, "Deshacer cambios aplicados", "Conservado b.py: modificado tras aplicar", "Verificación superada en la copia de trabajo", "La verificación falló en la copia de trabajo"],
  ]) {
    global.chorastraLocale = {
      text(key, vals) {
        let s = cat[key] ?? key;
        for (const [k, v] of Object.entries(vals || {})) s = s.replaceAll("{" + k + "}", String(v));
        return s;
      },
    };
    calls.length = 0;
    let doneCalled = false;
    const widget = global.window.Review.undoAction("T-1", () => { doneCalled = true; });
    assert.equal(widget.children[0].textContent, btnTxt);
    await widget.children[0].onclick();
    const previewText = textOf(widget.children[1]);
    assert.ok(previewText.includes("a.py"), previewText);
    assert.ok(previewText.includes(conflictTxt), previewText);
    const confirmBtn = widget.children[1].children[0].children.find(c => c.className === "rv-undo-acts").children[0];
    await confirmBtn.onclick();
    assert.equal(doneCalled, true);
    const lastPost = calls.filter(c => c[0] === "/api/undo")[0];
    assert.deepEqual(lastPost[1], { task: "T-1", confirm: true });

    for (const [rc, expectedBanner] of [[0, okBanner], [2, failBanner]]) {
      const host = makeEl("div");
      global.api = async (url, body) => {
        if (url.startsWith("/api/changes?")) {
          return [200, { task: "T-2", mode: "worktree", folder: "/tmp/repo", dirty: [], files: [], pruebas: { copia: { rc, duracion: 0.4, salida: "out" } } }];
        }
        if (url.startsWith("/api/agent/stream?")) return [200, { lines: [], offset: 0, live: false }];
        calls.push([url, body]);
        if (url.startsWith("/api/undo?")) {
          return [200, { items: [{ path: "a.py", action: "restore", reason: "" }, { path: "b.py", action: "conflict", reason: "modified_by_user" }], revertible: ["a.py"], conflicts: [{ path: "b.py", reason: "modified_by_user" }] }];
        }
        return [200, { undone: false, reverted: ["a.py"], conflicts: [{ path: "b.py", reason: "modified_by_user" }] }];
      };
      global.window.Review.open("T-2", { host, live: false });
      await new Promise(r => setImmediate(r));
      const allText = textOf(host);
      assert.ok(allText.includes(expectedBanner), `${lang} rc=${rc}: ${allText}`);
      global.window.Review.close();
    }
    console.log("OK:" + lang);
  }
})().catch(e => { console.error(e); process.exit(1); });
""".replace("EN_CAT", en_cat).replace("ES_CAT", es_cat)
        full = setup + "\n" + js + "\n" + run
        probe_file = Path(self.tmp.name) / "review_probe.js"
        probe_file.write_text(full, encoding="utf-8")
        res = subprocess.run(["node", str(probe_file)], capture_output=True, text=True, encoding="utf-8", check=False)
        self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
        self.assertIn("OK:en", res.stdout)
        self.assertIn("OK:es", res.stdout)


if __name__ == "__main__":
    unittest.main()
