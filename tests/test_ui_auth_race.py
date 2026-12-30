"""Regression tests for bootAuth()/poll()/403 race handling in ui_core.js."""
from __future__ import annotations

import unittest

from tests.ui_js_harness import node_available, run_ui_v2_probe


@unittest.skipUnless(node_available(), "node not installed")
class UiAuthRaceTests(unittest.TestCase):
    def test_visibilitychange_and_early_403_do_not_poison_auth_session(self):
        probe = r"""
        (async () => {
          const removed = [];
          const stored = { orqToken: '"existing-tok"' };
          const calls = [];
          let resolveExchange;
          const exchangePromise = new Promise(res => { resolveExchange = res; });

          sessionStorage.getItem = k => (Object.hasOwn(stored, k) ? stored[k] : null);
          sessionStorage.setItem = (k, v) => { stored[k] = String(v); };
          sessionStorage.removeItem = k => { removed.push(k); delete stored[k]; };
          location.hash = "#code=boot123";
          history.replaceState = () => {};
          document.hidden = false;

          let force403 = true;
          fetch = async (url, opt) => {
            calls.push(String(url));
            if (String(url) === "/api/auth/exchange") {
              await exchangePromise;
              return { ok: true, status: 200, json: async () => ({ token: "fresh-tok" }) };
            }
            if (force403) return { ok: false, status: 403, json: async () => ({ error: "forbidden" }) };
            if (String(url) === "/api/state") return { ok: true, status: 200, json: async () => ({ attempts: [], seq: 0, providers: [], tasks: [], notes: [], quotas: [], accounts: [], projects: ["general"] }) };
            if (String(url).startsWith("/api/settings")) return { ok: true, status: 200, json: async () => ({ orquestacion: { cadena: [], ejecutores: [] }, permisos: { modo: "preguntar" } }) };
            if (String(url).startsWith("/api/project")) return { ok: true, status: 200, json: async () => ({ instrucciones: "", conocimiento: [] }) };
            return { ok: true, status: 200, json: async () => [] };
          };

          // Start auth exchange (stays pending).
          const authTask = bootAuth();

          // Firing visibilitychange and poll() before bootAuth() completes must not hit the API.
          document.dispatchEvent({ type: "visibilitychange" });
          await poll();
          const callsBeforeAuth = calls.filter(u => u.startsWith("/api/events"));

          // An explicit 403 before exchange finishes must not clear orqToken or lock noToken.
          let earlyRejected = false;
          try {
            await api("/api/state");
          } catch (e) {
            earlyRejected = e.message === "403";
          }
          const removedBeforeAuth = removed.slice();
          const noTokenBeforeAuth = noToken;
          const keptTokenBeforeAuth = stored.orqToken || null;

          // Finish exchange and verify polling works cleanly afterwards.
          force403 = false;
          resolveExchange();
          await authTask;
          clearTimeout(pollTimer);
          document.dispatchEvent({ type: "visibilitychange" });
          await Promise.resolve();
          await Promise.resolve();
          clearTimeout(pollTimer);
          const callsAfterAuth = calls.filter(u => u.startsWith("/api/events"));

          // A 403 after bootAuth() finishes must clear session and stop polling.
          force403 = true;
          let lateRejected = false;
          try {
            await api("/api/state");
          } catch (e) {
            lateRejected = e.message === "403";
          }
          console.log(JSON.stringify({
            callsBeforeAuth,
            earlyRejected,
            removedBeforeAuth,
            noTokenBeforeAuth,
            keptTokenBeforeAuth,
            finalToken: TOKEN,
            callsAfterAuth,
            lateRejected,
            removedAfterAuth: removed,
            noTokenAfterAuth: noToken,
          }));
        })();
        """
        out = run_ui_v2_probe(probe, language="en")
        self.assertEqual(out["callsBeforeAuth"], [])
        self.assertTrue(out["earlyRejected"])
        self.assertEqual(out["removedBeforeAuth"], [])
        self.assertFalse(out["noTokenBeforeAuth"])
        self.assertEqual(out["keptTokenBeforeAuth"], '"existing-tok"')
        self.assertEqual(out["finalToken"], "fresh-tok")
        self.assertEqual(len(out["callsAfterAuth"]), 1)
        self.assertTrue(out["lateRejected"])
        self.assertIn("orqToken", out["removedAfterAuth"])
        self.assertTrue(out["noTokenAfterAuth"])


if __name__ == "__main__":
    unittest.main()
