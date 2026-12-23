"""Auto spends first the plan that would expire unused, and the window says whom it would choose. No provider is called."""
import json
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

from chorastra import access, adapters, router, ui
from chorastra.policy import load_config
from chorastra.store import Store
from tests.ui_js_harness import node_available, run_ui_v2_probe

DAY = 86400


class TestAutoPace(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        (self.home / "config.json").write_text(json.dumps({
            "language": "en", "allow_commercial": True, "auto_commercial": True,
            "providers": {n: {"enabled": True, "data": ["personal"]} for n in ("one", "two", "three")}}), encoding="utf-8")
        self.cfg, self.store = load_config(self.home), Store(self.home / "chorastra.db")
        self.registry = {n: adapters.Fake(n, commercial=True) for n in ("one", "two", "three")}
        for patcher in (patch.object(access, "_probe", return_value="ready"), patch.dict(access._states, clear=True)):
            patcher.start()
            self.addCleanup(patcher.stop)

    def week(self, name, remaining, days_left, window="Weekly Limit Remaining"):
        resets = datetime.fromtimestamp(time.time() + days_left * DAY, timezone.utc).isoformat()
        self.store.observe_quota(name, "available", "test", window=window, unit="%", remaining=remaining, resets_at=resets)

    def order(self, **kw):
        chosen, why = router.route(self.store, self.cfg, self.registry, "personal", n=3, **kw)
        return [a.name for a in chosen], " ".join(why)

    def test_what_would_expire_goes_first_and_what_runs_out_goes_last(self):
        self.week("one", 40, 5)                 # 60% spent in two days: it will not last
        self.week("two", 60, 3.5)               # an even pace
        self.week("three", 55, 0.5)             # half a day left and more than half unused
        order, why = self.order()
        self.assertEqual(order, ["three", "two", "one"])
        self.assertIn("would expire unused", why)
        self.assertIn("runs out before it renews", why)

    def test_a_short_window_running_out_weighs_more_than_a_spare_week(self):
        self.week("one", 90, 1)
        self.week("one", 20, 4 / 24, "Five Hour Limit Remaining")
        self.assertEqual(router.pace_state(self.store, self.registry["one"])[0], 1)

    def test_measured_quality_still_decides_first(self):
        self.week("one", 95, 1)
        self.week("two", 60, 3.5)
        with patch("chorastra.quality.stats", return_value={"two": {"puntaje": 0.9, "tasa": 0.9, "aceptadas": 9, "juzgadas": 10, "seg_mediana": 5}}):
            self.assertEqual(self.order()[0][0], "two")

    def test_a_model_that_cannot_take_the_message_is_left_out(self):
        self.week("three", 90, 1)
        self.registry["three"].max_chars = 24000
        self.assertEqual(self.order(chars=24000)[0][0], "three")
        order, why = self.order(chars=24001)
        self.assertEqual(order, ["one", "two"])
        self.assertIn("up to 24000 characters", why)

    def test_without_readings_nothing_changes(self):
        self.assertEqual(router.pace_state(self.store, self.registry["one"]), (0, {}))
        self.assertEqual(self.order()[0], ["one", "three", "two"])


class TestServerErrors(unittest.TestCase):
    def test_an_unexpected_failure_answers_with_its_reason(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            (home / "config.json").write_text('{"language": "en"}', encoding="utf-8")
            srv, _ = ui.make_server(0, home)
            threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
            try:
                for body in (None, b"{}"):
                    with patch.object(ui.ui_routes, "dispatch_get" if body is None else "dispatch_post", side_effect=OSError("disk full")):
                        request = urllib.request.Request(f"http://127.0.0.1:{srv.server_address[1]}/api/today", data=body, headers={
                            "X-Chorastra-Token": srv.token, "Content-Type": "application/json"})
                        with self.assertRaises(urllib.error.HTTPError) as caught:
                            urllib.request.urlopen(request, timeout=10)
                        with caught.exception as answer:
                            self.assertEqual(answer.code, 500)
                            self.assertIn("disk full", json.loads(answer.read())["error"])
            finally:
                srv.shutdown()
                srv.server_close()


@unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
class TestWindow(unittest.TestCase):
    SCENE = """
        const plan = (name, remaining, extra = {}) => ({ name, commercial: true, installed: true, allowed_data: ["personal"], models: [],
            windows: [{ window: "semanal", remaining }], remaining, ...extra });
        S = { providers: [plan("agy", 60, { turn: -1, expires_pct: 40 }), plan("claude", 90, { turn: 0 }), plan("codex", 100, { access: "signed_out" }), plan("agy-claude", 100, { in_auto: false }),
            { name: "qwen", commercial: false, installed: true, allowed_data: ["personal"], models: [] }], attempts: [], tasks: [] };
        view = { kind: "chat", project: "p", session: "s" }; picked = [];
    """

    def test_paid_choices_follow_the_same_order_and_skip_signed_out_plans(self):
        self.assertEqual(run_ui_v2_probe(self.SCENE + 'console.log(JSON.stringify([paidByQuota(), autoAgent()]));'), [["agy", "claude"], "agy"])

    def test_a_long_message_skips_the_model_that_cannot_take_it(self):
        result = run_ui_v2_probe(self.SCENE + """
            S.providers[0].max_chars = 24000;
            $("prompt").value = "x".repeat(20000); aroundChars = 0;
            const out = [paidByQuota()];
            aroundChars = 5000;
            out.push(paidByQuota(), autoAgent());
            console.log(JSON.stringify(out));
        """)
        self.assertEqual(result, [["agy", "claude"], ["claude"], "claude"])

    def test_the_composer_warns_when_the_chosen_model_cannot_take_it(self):
        result = run_ui_v2_probe(self.SCENE + """
            picked = ["agy"]; $("prompt").value = "x".repeat(20000);
            paintTooLong({ chars: 9000, estimates: [{ provider: "agy", max_chars: 24000 }] });
            const out = [longNote()];
            picked = ["claude"]; out.push(longNote());
            picked = ["agy"]; paintTooLong({ chars: 10, estimates: [{ provider: "agy" }] }); out.push(longNote());
            console.log(JSON.stringify(out));
        """)
        self.assertIn("Gemini takes up to", result[0])
        self.assertEqual(result[1:], [None, None])

    def test_the_composer_names_whom_auto_would_choose(self):
        result = run_ui_v2_probe(self.SCENE + """
            const out = [];
            for (const name of ["agy", "qwen", null]) {
              paintAutoPick(name && { estimates: [{ provider: name }] });
              out.push([$("mlabel").textContent, $("mbtn").title]);
            }
            console.log(JSON.stringify(out));
        """)
        self.assertEqual(result[0][0], "Auto, Gemini")
        self.assertIn("40%", result[0][1])
        self.assertEqual(result[1][0], "Auto, Qwen")
        self.assertIn("spends no quota", result[1][1])
        self.assertEqual(result[2], ["Auto", ""])


if __name__ == "__main__":
    unittest.main()
