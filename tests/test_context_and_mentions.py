"""Tests for context breakdown before sending and deterministic `@` mentions (EN and ES)."""
from __future__ import annotations

import contextlib
import http.client
import io
import json
import os
import subprocess
import tempfile
import threading
import unittest
from urllib.parse import urlencode
from pathlib import Path
from unittest.mock import patch

from chorastra import cli, consumo, mentions, messages, provider_setup, proyectos, sessions, ui
from chorastra.policy import PolicyError, load_config
from chorastra.store import Store

from ui_js_harness import node_available, run_ui_v2_probe


def _git(cwd: Path, *args: str) -> str:
    res = subprocess.run(["git", "-C", str(cwd), *args], capture_output=True, text=True, check=True)
    return res.stdout.strip()


def _make_repo(path: Path) -> Path:
    path.mkdir(parents=True, exist_ok=True)
    _git(path, "init")
    _git(path, "config", "user.email", "test@example.invalid")
    _git(path, "config", "user.name", "Test")
    (path / "app.py").write_text("def greet():\n    return 'hello'\n", encoding="utf-8")
    (path / "README.md").write_text("# Sample\n", encoding="utf-8")
    _git(path, "add", ".")
    _git(path, "commit", "-m", "init")
    return path


class TestMentionsResolver(unittest.TestCase):
    def test_parse_mentions_ignores_emails_and_deduplicates(self):
        parsed = mentions.parse_mentions(
            "Check @diff and @staged with user@file.com, @file:app.py:1-2, @diff, and @map"
        )
        self.assertEqual([m["raw"] for m in parsed], ["@diff", "@staged", "@file:app.py:1-2", "@map"])

    def test_resolve_diff_staged_file_and_map_with_zero_tokens(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _make_repo(Path(tmp))
            (repo / "app.py").write_text("def greet():\n    return 'unstaged'\n", encoding="utf-8")
            (repo / "README.md").write_text("# Staged change\n", encoding="utf-8")
            _git(repo, "add", "README.md")

            res = mentions.resolve_mentions(
                "@diff @staged @file:app.py:1-2 @map",
                repo,
                60000,
                {"language": "en"},
                strict=True,
            )
            by_raw = {item["raw"]: item for item in res["items"]}
            self.assertGreater(by_raw["@diff"]["chars"], 0)
            self.assertGreater(by_raw["@staged"]["chars"], 0)
            self.assertGreater(by_raw["@file:app.py:1-2"]["chars"], 0)
            self.assertGreater(by_raw["@map"]["chars"], 0)
            self.assertIn("unstaged", res["text"])
            self.assertIn("Staged change", res["text"])
            self.assertIn("app.py", res["text"])

    def test_resolve_mentions_blocks_traversal_credentials_and_secrets(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as ext:
            repo = _make_repo(Path(tmp))
            outside = Path(ext) / "secret.txt"
            outside.write_text("outside", encoding="utf-8")
            (repo / ".env").write_text("FOO=bar\n", encoding="utf-8")
            fake_tok = "sk-" + "proj-1234567890abcdefghijklmnop"
            (repo / "leaked.py").write_text(f"TOKEN='{fake_tok}'\n", encoding="utf-8")
            _git(repo, "add", ".env", "leaked.py")
            _git(repo, "commit", "-m", "add bad")

            for bad_prompt in (
                "@file:../secret.txt",
                f"@file:{outside}",
                "@file:.env",
                "@file:leaked.py",
                "@map:../",
            ):
                with self.subTest(bad=bad_prompt):
                    with self.assertRaises(PolicyError):
                        mentions.resolve_mentions(bad_prompt, repo, 60000, {"language": "en"}, strict=True)

    def test_autocomplete_candidates_filter_and_hide_credentials(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = _make_repo(Path(tmp))
            (repo / ".env").write_text("A=1\n", encoding="utf-8")
            _git(repo, "add", ".env")
            _git(repo, "commit", "-m", "env")

            all_items = mentions.list_mention_candidates(repo, "", {"language": "en"})
            vals = [i["value"] for i in all_items]
            self.assertIn("@diff", vals)
            self.assertIn("@staged", vals)
            self.assertIn("@map", vals)
            self.assertIn("@file:app.py", vals)
            self.assertNotIn("@file:.env", vals)

            filtered = mentions.list_mention_candidates(repo, "file:app", {"language": "es"})
            self.assertEqual([i["value"] for i in filtered], ["@file:app.py"])


class TestCliBreakdownAndMentions(unittest.TestCase):
    def test_ask_estimate_shows_bilingual_breakdown_and_honors_exclude(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as repo_tmp:
            home = Path(tmp)
            repo = _make_repo(Path(repo_tmp))
            (repo / "app.py").write_text("def greet():\n    return 'changed'\n", encoding="utf-8")
            proyectos.guardar_instrucciones(home, "demo", "Always keep answers short and exact.")
            store = Store(home / "chorastra.db")
            store.add_note("rule", "Never invent metrics.", project="demo")
            store.create_task(
                "ask", "prior question",
                [{"provider": "fake", "simulated": True}],
                meta={"project": "demo", "session": "s1"},
            )

            for lang, want_title, want_inst, want_excl in (
                ("en", "Context breakdown", "Instructions", "excluded"),
                ("es", "Desglose del contexto", "Instrucciones", "excluido"),
            ):
                with self.subTest(lang=lang):
                    provider_setup.configure_language(home, lang)
                    err = io.StringIO()
                    out = io.StringIO()
                    with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                            rc = cli.main([
                                "ask", "-p", "fake", "--project", "demo", "--session", "s1",
                                "--repo", str(repo), "--estimate", "--exclude", "instructions",
                                "@diff explain this change",
                            ])
                    self.assertEqual(rc, 0)
                    text = err.getvalue()
                    self.assertIn(want_title, text)
                    self.assertIn(want_inst, text)
                    self.assertIn(want_excl, text)
                    self.assertIn("@diff", text)

    def test_memoria_partes_separates_instructions_and_memory(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            proyectos.guardar_instrucciones(home, "proj", "Rule one.")
            store = Store(home / "chorastra.db")
            store.add_note("rule", "Note one.", project="proj")
            parts = sessions.memoria_partes(home, "proj", store, "check")
            self.assertIn("Rule one.", parts["instructions"])
            self.assertIn("Note one.", parts["memory"])
            only_mem = sessions.memoria_proyecto(home, "proj", store, "check", exclude={"instructions"})
            self.assertNotIn("Rule one.", only_mem)
            self.assertIn("Note one.", only_mem)


class TestApiContextAndMentions(unittest.TestCase):
    def test_context_breakdown_exclude_and_mentions_endpoints(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as repo_tmp:
            home = Path(tmp)
            repo = _make_repo(Path(repo_tmp))
            (repo / "app.py").write_text("def greet():\n    return 'modified'\n", encoding="utf-8")
            proyectos.guardar_instrucciones(home, "demo", "Keep responses compact.")
            srv, _ = ui.make_server(0, home)
            port = srv.server_address[1]
            threading.Thread(target=srv.serve_forever, daemon=True).start()
            try:
                # 1) GET /api/mentions returns @diff/@staged/@map and tracked files
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                conn.request(
                    "GET",
                    "/api/mentions?" + urlencode({"repo": repo.as_posix(), "q": ""}),
                    headers={"X-Chorastra-Token": srv.token},
                )
                r = conn.getresponse()
                data = json.loads(r.read().decode("utf-8"))
                conn.close()
                self.assertEqual(r.status, 200)
                self.assertTrue(data["has_repo"])
                vals = [i["value"] for i in data["items"]]
                self.assertIn("@diff", vals)
                self.assertIn("@file:app.py", vals)

                # 2) POST /api/context returns breakdown + mentions and shrinks chars on exclude
                def post_ctx(exclude):
                    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                    payload = {
                        "project": "demo",
                        "session": None,
                        "prompt": "@diff explain",
                        "mode": "chat",
                        "repo": str(repo),
                        "exclude": exclude,
                    }
                    conn.request(
                        "POST",
                        "/api/context",
                        body=json.dumps(payload),
                        headers={"Content-Type": "application/json", "X-Chorastra-Token": srv.token},
                    )
                    resp = conn.getresponse()
                    out = json.loads(resp.read().decode("utf-8"))
                    conn.close()
                    return resp.status, out

                code1, full = post_ctx([])
                code2, trimmed = post_ctx(["instructions", "files"])
                self.assertEqual((code1, code2), (200, 200))
                self.assertGreater(full["chars"], trimmed["chars"])
                self.assertEqual(trimmed["chars"], 0)
                self.assertEqual(full["mentions"][0]["raw"], "@diff")
                self.assertGreater(full["mentions"][0]["chars"], 0)
                by_key = {row["key"]: row for row in trimmed["breakdown"]}
                self.assertTrue(by_key["instructions"]["excluded"])
                self.assertTrue(by_key["files"]["excluded"])

                # 3) ui_actions.ask_argv forwards --exclude
                argv = ui.ask_argv({
                    "prompt": "hello",
                    "providers": ["fake"],
                    "exclude": ["instructions", "history"],
                }, home=home)
                self.assertIn("--exclude", argv)
                self.assertIn("instructions", argv)
                self.assertIn("history", argv)
            finally:
                srv.shutdown()
                srv.server_close()


@unittest.skipUnless(node_available(), "node is not installed")
class TestWebAppBreakdownAndMentionsBehavior(unittest.TestCase):
    def test_context_panel_toggles_and_mention_autocomplete_in_node(self):
        probe = r"""
        function collectText(node) {
          if (!node) return "";
          let out = node.textContent || "";
          for (const c of node.children || []) out += " " + collectText(c);
          return out.replace(/\s+/g, " ").trim();
        }
        function findAll(node, pred, out = []) {
          if (!node) return out;
          if (pred(node)) out.push(node);
          for (const c of node.children || []) findAll(c, pred, out);
          return out;
        }
        const hasClass = (n, cls) => String(n.className || "").split(/\s+/).includes(cls);

        view = { kind: "chat", project: "demo", session: "s1" };
        S = { seq: 1, providers: [], attempts: [], tasks: [] };
        const _origSched = scheduleContext;
        scheduleContext = () => {};
        contextResult = {
          chars: 1200,
          prompt_chars: 20,
          capas: { memoria: 400 },
          estimates: [],
          breakdown: [
            { key: "instructions", chars: 400, tokens: 100, excluded: false, removable: true },
            { key: "files", chars: 800, tokens: 200, excluded: false, removable: true },
            { key: "prompt", chars: 20, tokens: 5, excluded: false, removable: false },
          ],
          mentions: [
            { raw: "@diff", kind: "diff", chars: 800, tokens: 200, empty: false, error: null },
          ],
        };
        const panel = el("div");
        panelContext(panel);
        const panelText = collectText(panel);
        const toggles = findAll(panel, n => hasClass(n, "ctx-row-toggle"));
        scheduleContext = _origSched;
        toggles[0].click();
        const excludedNow = [...excludedCtx];
        const chipText = collectText($("ctxExcluded"));
        toggleContextPart("instructions");
        const excludedAfterRestore = [...excludedCtx];

        // Mention token detection + insertion
        const tok = detectMentionToken("Check @fi", 9);
        const emailTok = detectMentionToken("mail user@file.com", 18);
        mentionRange = { start: tok.start, end: tok.end };
        $("prompt").value = "Check @fi";
        paintMentionMenu([
          { value: "@file:app.py", label: "@file:app.py", desc: "Tracked file" },
          { value: "@diff", label: "@diff", desc: "Diff" },
        ], false);
        const menuOpen = !$("mentionMenu").hidden;
        const menuText = collectText($("mentionMenu"));
        applyMention(0);
        const promptAfter = $("prompt").value;

        console.log(JSON.stringify({
          panelText,
          toggleCount: toggles.length,
          excludedNow,
          chipText,
          excludedAfterRestore,
          tok,
          emailTok,
          menuOpen,
          menuText,
          promptAfter,
        }));
        """
        out = run_ui_v2_probe(probe)
        self.assertIn("Instructions", out["panelText"])
        self.assertIn("Files & mentions", out["panelText"])
        self.assertIn("@diff", out["panelText"])
        self.assertEqual(out["toggleCount"], 2)
        self.assertEqual(out["excludedNow"], ["instructions"])
        self.assertIn("Instructions excluded", out["chipText"])
        self.assertEqual(out["excludedAfterRestore"], [])
        self.assertEqual(out["tok"], {"query": "fi", "start": 6, "end": 9})
        self.assertIsNone(out["emailTok"])
        self.assertTrue(out["menuOpen"])
        self.assertIn("@file:app.py", out["menuText"])
        self.assertIn("Choose folder", out["menuText"])
        self.assertEqual(out["promptAfter"], "Check @file:app.py ")


if __name__ == "__main__":
    unittest.main()
