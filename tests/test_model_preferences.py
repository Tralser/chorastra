"""Cover persistence, authenticated writes, local readiness, and composer choices."""
import http.client
import json
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch

from chorastra import adapters, ui
from chorastra.store import Store
from chorastra.ui_state import LocalReadiness
from ui_js_harness import node_available, run_ui_v2_probe


class ModelPreferences(unittest.TestCase):
    def test_settings_roundtrip_atomic_validation_and_reset(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp)
            (home / "config.json").write_text(json.dumps({"local_models": [{
                "name": "ollama", "model": "example-model", "style": "ollama", "vision": False,
                "url": "http://127.0.0.1:11434",
            }]}), encoding="utf-8")
            server, _ = ui.make_server(0, home)
            thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
            thread.start()

            def request(path, body=None, origin=None):
                port = server.server_address[1]
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                try:
                    headers = {"X-Chorastra-Token": server.token, "Origin": origin or f"http://127.0.0.1:{port}",
                               "Content-Type": "application/json"}
                    conn.request("GET" if body is None else "POST", path,
                                 json.dumps(body) if body is not None else None, headers)
                    resp = conn.getresponse()
                    return resp.status, json.loads(resp.read())
                finally:
                    conn.close()

            def write(mode, selection, project="demo", **kwargs):
                return request("/api/model-preference", {"project": project, "mode": mode, "selection": selection}, **kwargs)

            def read(project):
                return request(f"/api/settings?project={project}")[1]["model_preferences"]

            selections = {
                "chat": {"providers": ["claude"], "model": "sonnet"},
                "council": {"providers": ["ollama", "agy"]},
                "audit": {"providers": ["claude"], "model": "sonnet", "auditor": "claude", "auditor_model": "opus"},
                "plan": {"providers": ["agy", "claude", "ollama"]},
                "agente": {"providers": ["codex"]},
            }
            try:
                self.assertEqual(write("chat", selections["chat"], origin="https://example.test")[0], 403)
                self.assertEqual(read("demo"), {})
                for mode, selection in selections.items():
                    code, body = write(mode, selection)
                    self.assertEqual(code, 200, (mode, body))
                self.assertEqual(write("chat", {"providers": ["ollama"]}, project="other")[0], 200)
                self.assertEqual(write("council", {"providers": ["ollama"]})[0], 400)
                self.assertEqual(write("agente", {"providers": ["ollama"]}, project="local-agent")[0], 200)
                self.assertEqual(write("agente", {"providers": ["agy-claude"]})[0], 400)
                self.assertEqual(write("audit", {"providers": ["claude"], "auditor": "claude"})[0], 400)
                self.assertEqual(write("chat", {"providers": ["unknown"]})[0], 400)
                self.assertEqual(read("demo"), selections)
                self.assertEqual(read("other"), {"chat": {"providers": ["ollama"]}})
                self.assertEqual(write("audit", None)[0], 200)
                del selections["audit"]
                self.assertEqual(read("demo"), selections)
                self.assertEqual(Store(home / "chorastra.db").query("SELECT id FROM tasks"), [])
            finally:
                server.shutdown()
                server.server_close()
                thread.join()

    def test_local_profiles_share_a_readiness_probe_and_expire(self):
        first = adapters.HttpLocal("one", "http://127.0.0.1:1234/api/chat", "one", "ollama")
        second = adapters.HttpLocal("two", "http://127.0.0.1:1234/api/chat", "two", "ollama")
        cache = LocalReadiness()
        with patch("chorastra.local_models.discover_ollama", side_effect=[["one:latest"], ["two:latest"]]) as probe:
            with patch("chorastra.ui_state.time.monotonic", return_value=100):
                self.assertEqual(cache.get([first, second]), {"one": True, "two": False})
                self.assertEqual(cache.get([first, second]), {"one": True, "two": False})
            with patch("chorastra.ui_state.time.monotonic", return_value=121):
                self.assertEqual(cache.get([first, second]), {"one": False, "two": True})
            self.assertEqual(probe.call_count, 2)

    @unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
    def test_composer_restores_modes_and_project_and_suggests_without_saving(self):
        for language in ("en", "es"):
            with self.subTest(language=language):
                result = run_ui_v2_probe("""
                (async () => {
                  const writes = [], asks = [];
                  refresh = async () => {};
                  poll = async () => {};
                  api = async (path, body) => {
                    if (path === "/api/model-preference") writes.push([path, body]);
                    if (path === "/api/ask") {
                      asks.push(body.providers);
                      return [202, { started: true }];
                    }
                    return [200, { saved: true }];
                  };
                  view = {project: "first", kind: "chat", session: "Demo"};
                  const provider = (name, commercial = false, models = []) => ({
                    name, commercial, models, installed: true, local_ready: true,
                    allowed_data: commercial ? ["personal"] : ["personal", "work"],
                  });
                  S = {providers: [provider("ollama"), provider("spare"), provider("codex", true),
                                   provider("claude", true, ["sonnet", "opus"]), provider("agy", true)]};
                  settingsCache.first = {model_preferences: {
                    chat: {providers: ["ollama"]},
                    council: {providers: ["ollama", "codex"]},
                    audit: {providers: ["claude"], model: "sonnet", auditor: "claude", auditor_model: "opus"},
                    plan: {providers: ["agy", "claude"]},
                    agente: {providers: ["codex"]},
                  }};
                  settingsCache.second = {model_preferences: {chat: {providers: ["spare"]}}};
                  const recalled = {};
                  for (const m of ["chat", "council", "audit", "plan", "agente"]) {
                    setMode(m);
                    recalled[m] = { ...modelChoice };
                  }
                  setMode("chat");
                  view.project = "second";
                  paintModels();
                  const other = picked.slice();
                  view.project = "first";
                  S.providers[0].local_ready = false;
                  paintModels();
                  const blocked = modelUnavailable;
                  const notice = $("modelPreference").children[0].children[0].textContent;
                  $("prompt").value = "Example request";
                  await send();
                  $("modelPreference").querySelectorAll("button")[0].click();
                  const alternative = picked.slice();
                  const preserved = settingsCache.first.model_preferences.chat.providers.slice();
                  await send();
                  const blockedAgain = modelUnavailable;
                  const writesBeforeForget = writes.length;
                  setMode("plan");
                  S.providers.find(p => p.name === "agy").reserve = true;
                  paintModels();
                  const quota = modelProblems(modelPreference())[0].reason;
                  opts.data = "work";
                  const paidRejected = modelBlock("agy");
                  opts.data = "personal";
                  setMode("chat");
                  S.providers[0].local_ready = true;
                  paintModels();
                  const restored = picked.slice();
                  $("modelPreference").querySelectorAll("button").at(-1).click();
                  await modelWrite;
                  const forgotten = !$("modelPreference").children.length;
                  console.log(JSON.stringify({ recalled, other, blocked, notice, alternative, preserved, writesBeforeForget,
                                              quota, paidRejected, restored, forgotten, writes, asks, blockedAgain }));
                })();
                """, language=language)
                self.assertEqual(result["recalled"]["chat"]["providers"], ["ollama"])
                self.assertEqual(result["recalled"]["council"]["providers"], ["ollama", "codex"])
                self.assertEqual(result["recalled"]["audit"]["auditor_model"], "opus")
                self.assertEqual(result["recalled"]["plan"]["providers"], ["agy", "claude"])
                self.assertEqual(result["recalled"]["agente"]["providers"], ["codex"])
                self.assertEqual(result["other"], ["spare"])
                self.assertTrue(result["blocked"])
                self.assertIn("offline" if language == "en" else "apagado", result["notice"])
                self.assertEqual(result["alternative"], ["spare"])
                self.assertEqual(result["preserved"], ["ollama"])
                self.assertEqual(result["writesBeforeForget"], 0)
                self.assertEqual(result["quota"], "model_pref_quota")
                self.assertEqual(result["paidRejected"], "model_pref_policy")
                self.assertEqual(result["asks"], [["spare"]])
                self.assertTrue(result["blockedAgain"])
                self.assertEqual(result["restored"], ["ollama"])
                self.assertTrue(result["forgotten"])
                self.assertEqual(result["writes"], [
                    ["/api/model-preference", {"project": "first", "mode": "chat", "selection": None}]
                ])
