"""Quota pace, messages sent later, and the choice in a duel. No provider is called."""
import json
import sqlite3
import tempfile
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import Mock, patch

from chorastra import access, duel, later, model_preferences, workcopy
from chorastra.pace import pace
from chorastra.policy import PolicyError, load_config
from chorastra.store import Store
from tests.ui_js_harness import node_available, run_ui_v2_probe

HOUR, DAY = 3600, 86400


def iso(t):
    return datetime.fromtimestamp(t, timezone.utc).isoformat()


class TestPace(unittest.TestCase):
    NOW = 1_800_000_000

    def week(self, days_left, remaining, name="semanal"):
        return pace(name, remaining, self.NOW + days_left * DAY, self.NOW, self.NOW)

    def test_a_fast_week_runs_out_before_it_renews(self):
        out = self.week(4, 40)                        # 60% in three days: two more days left
        self.assertEqual(out["even"], 57)
        self.assertAlmostEqual(out["out_at"], self.NOW + 2 * DAY, delta=5)
        self.assertNotIn("left_at_reset", out)

    def test_running_out_just_before_the_renewal_is_not_a_warning(self):
        self.assertEqual(self.week(1, 12), {"even": 14})

    def test_a_slow_week_leaves_quota_unused(self):
        self.assertEqual(self.week(1, 70)["left_at_reset"], 65)
        self.assertEqual(self.week(1, 100)["left_at_reset"], 100)

    def test_says_nothing_when_it_cannot_know(self):
        self.assertEqual(self.week(6.9, 90), {"even": 99})            # the window has just started
        self.assertEqual(self.week(2, 0), {"even": 29})
        self.assertIsNone(self.week(2, 50, "cuota"))
        self.assertIsNone(pace("semanal", 50, None, self.NOW, self.NOW))
        self.assertIsNone(self.week(-1, 50))
        self.assertIsNone(pace("5 horas", 50, self.NOW + 9 * HOUR, self.NOW, self.NOW))


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        (self.home / "config.json").write_text(json.dumps({"language": "en", "allow_commercial": True}), encoding="utf-8")
        self.cfg, self.store = load_config(self.home), Store(self.home / "chorastra.db")
        for patcher in (patch.object(access, "_probe", return_value="ready"), patch.dict(access._states, clear=True),
                        patch.dict(access._without_windows, clear=True)):
            patcher.start()
            self.addCleanup(patcher.stop)


class TestLater(Base):
    BODY = {"prompt": "Hello", "providers": ["claude"], "data": "personal", "project": "web", "session": "s"}

    def quota(self, remaining, resets_at, window="Five Hour Limit Remaining"):
        self.store.observe_quota("claude", "available", "test", window=window, unit="%", remaining=remaining,
                                 resets_at=iso(resets_at))

    def add(self, when, **body):
        return later.add(self.store, self.cfg, self.home, "web", "s", "ask", {**self.BODY, **body}, when)

    def test_waits_for_the_window_that_ran_out(self):
        now = time.time()
        self.quota(3, now + 2 * HOUR)
        self.quota(60, now + HOUR, "Weekly Limit Remaining")
        self.assertAlmostEqual(self.add({"provider": "claude"})["due_at"], now + 2 * HOUR + later.MARGIN_S, delta=5)

    def test_sends_once_when_quota_is_back_and_waits_while_it_is_not(self):
        now, calls = time.time(), []
        mid = self.add({"at": now + 60})["id"]
        launch = lambda argv: calls.append(argv)
        self.assertEqual(later.tick(self.store, self.home, launch, now), [])
        self.quota(2, now + HOUR)
        self.assertEqual(later.tick(self.store, self.home, launch, now + 61), [])
        waiting = later.pending(self.store)[0]
        self.assertAlmostEqual(waiting["due_at"], now + HOUR + later.MARGIN_S, delta=5)
        after = now + HOUR + 2 * later.MARGIN_S                        # that window is over, so its reading no longer counts
        self.assertEqual(later.tick(self.store, self.home, launch, after), [mid])
        self.assertEqual(later.tick(self.store, self.home, launch, after), [])
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][-2:], ["--", "Hello"])
        self.assertEqual(later.pending(self.store), [])

    def test_a_refusal_stays_visible_until_retried_or_removed(self):
        now = time.time()
        mid = self.add({"at": now})["id"]
        later.tick(self.store, self.home, lambda argv: "It said no", now + 1)
        row = later.pending(self.store)[0]
        self.assertEqual((row["state"], row["error"]), ("failed", "It said no"))
        self.assertTrue(later.send_now(self.store, mid))
        self.assertEqual(later.pending(self.store)[0]["state"], "waiting")
        self.assertTrue(later.cancel(self.store, mid))
        self.assertFalse(later.cancel(self.store, mid))

    def test_a_command_that_cannot_start_is_not_counted_as_sent(self):
        now = time.time()
        self.add({"at": now})
        self.assertEqual(later.tick(self.store, self.home, Mock(side_effect=OSError("no memory")), now + 1), [])
        self.assertEqual(later.pending(self.store)[0]["error"], "no memory")

    def test_a_busy_database_does_not_stop_the_sender(self):
        passes = []

        def busy(*_args):
            passes.append(1)
            if len(passes) == 2:
                sender.stop.set()
            raise sqlite3.OperationalError("database is locked")
        sender = later.Sender(lambda: self.store, self.home, None, every=0.01)
        with patch.object(later, "tick", busy):
            sender.run()
        self.assertEqual(len(passes), 2)

    def test_rejects_what_it_could_not_send(self):
        for when in ({"at": time.time() + 30 * DAY}, {"at": "soon"}, {"at": True}, {}, {"provider": "claude"}, {"provider": 3}):
            with self.subTest(when=when), self.assertRaises((PolicyError, ValueError)):
                self.add(when)
        with self.assertRaises(ValueError):
            self.add({"at": time.time() + 60}, prompt="")
        self.assertEqual(later.pending(self.store), [])


class TestDuel(Base):
    def entry(self, provider, status="succeeded", rc=0, tokens=100):
        tid, (aid,) = self.store.create_task("agent", "Fix it", [{"provider": provider, "model": None, "simulated": False}],
                                             meta={"duel": "D-1", "project": "web", "workcopy": {"work": str(self.home), "who": provider},
                                                   **({"pruebas": {"copia": {"rc": rc}}} if rc is not None else {})})
        self.store.attempt_finish(aid, status, usage={"input_total": tokens, "output": 0})
        return tid

    def compare(self, sizes):
        with patch.object(workcopy, "changes", side_effect=lambda info: [{"plus": sizes[info["who"]], "minus": 0}]):
            return duel.compare(self.store, "D-1")

    def test_suggests_the_smallest_change_that_passes(self):
        self.entry("claude", rc=1)
        wide, small = self.entry("agy"), self.entry("codex")
        data = self.compare({"claude": 1, "agy": 40, "codex": 12})
        self.assertEqual((data["suggested"], data["tested"]), (small, True))
        self.assertNotEqual(small, wide)

    def test_without_tests_the_user_decides(self):
        self.entry("claude", rc=None)
        self.entry("agy", rc=None)
        data = self.compare({"claude": 1, "agy": 2})
        self.assertEqual((data["suggested"], data["tested"]), (None, False))

    def test_checks_everyone_before_spending(self):
        access._states["agy"] = ("signed_out", time.time())
        with patch.object(duel.agent, "run_agent") as run, patch.object(duel, "admit"), \
                patch.object(duel.agent, "_resolve_agent_adapter", side_effect=lambda cfg, n: (_Paid(n), False)):
            for names in (["claude", "agy"], ["claude"], ["claude", "claude"], ["a", "b", "c", "d"]):
                with self.subTest(names=names), self.assertRaises(PolicyError):
                    duel.run(self.store, self.cfg, self.home, self.home, "Fix it", names)
            run.assert_not_called()

    def test_remembers_up_to_three_agents(self):
        pick = lambda names, model="": model_preferences.update(self.store, self.cfg, "web", "agente", {"providers": names, "model": model})
        pick(["claude", "agy", "codex"])
        self.assertEqual(model_preferences.get(self.store, "web")["agente"]["providers"], ["claude", "agy", "codex"])
        with self.assertRaises(PolicyError):
            pick(["claude", "agy"], "opus")


class _Paid:
    commercial, simulated = True, False

    def __init__(self, name):
        self.name = self.account_key = name

    def available(self):
        return True


@unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
class TestInterface(unittest.TestCase):
    def test_duel_later_and_pace_in_the_app(self):
        for language in ("en", "es"):
            with self.subTest(language=language):
                got = run_ui_v2_probe("""
                (async () => {
                  const sent = [];
                  api = async (path, body) => {
                    if (path === "/api/later" || path === "/api/run") sent.push([path, body]);
                    if (path === "/api/later") return [200, { id: 1, due_at: Date.now() / 1000 + 3600 }];
                    return path === "/api/run" ? [202, { started: true }] : [200, { saved: true }];
                  };
                  refresh = async () => {}; poll = () => {};
                  const soon = h => new Date(Date.now() + h * 36e5).toISOString();
                  const paid = (name, left, extra = {}) => ({ name, commercial: true, installed: true, models: [], allowed_data: ["personal"],
                    windows: [{ window: "semanal", remaining: left, resets_at: soon(30), pace: { even: 20 } }], ...extra });
                  view = { project: "web", kind: "chat", session: "s" };
                  settingsCache.web = { model_preferences: {}, orquestacion: { cadena: ["claude"], ejecutores: [] } };
                  S = { providers: [paid("claude", 80), paid("agy", 60), paid("codex", 0, { reserve: true })], later: [], attempts: [], policy: {} };
                  setMode("agente"); store.set(folderKey(), "C:/demo");
                  const before = duelOn();
                  setDuel(true);
                  const pair = picked.slice();
                  $("prompt").value = "Fix the date";
                  await send();
                  setDuel(false);
                  const single = [duelOn(), picked.slice()];
                  setMode("chat");
                  chooseModels({ ...emptyModelChoice(), providers: ["codex"] });
                  $("prompt").value = "Later, please";
                  await send({ provider: "codex" });
                  const labels = laterItems(["codex"], () => {}).filter(x => x !== "-").map(x => x.label);
                  S.providers[0].windows[0].pace = { even: 20, out_at: Date.now() / 1000 + 7200 };
                  S.providers[1].windows[0].pace = { even: 20, left_at_reset: 55 };
                  const advice = paceAdvice();
                  S.providers[0].windows[0].pace = S.providers[1].windows[0].pace = { even: 20, left_at_reset: 10 };
                  console.log(JSON.stringify({ before, pair, single, sent, labels, advice: advice.children.length, quiet: paceAdvice() }));
                })();
                """, language=language)
                self.assertFalse(got["before"])
                self.assertEqual(got["pair"], ["claude", "agy"])
                self.assertEqual(got["single"], [False, ["claude"]])
                (first, run), (second, queued) = got["sent"]
                self.assertEqual((first, run["id"], run["args"]["provider"]), ("/api/run", "duel", ["claude", "agy"]))
                self.assertEqual((second, queued["when"], queued["body"]["providers"]),
                                 ("/api/later", {"provider": "codex"}, ["codex"]))
                self.assertEqual(len(got["labels"]) in (3, 4), True)
                self.assertEqual((got["advice"], got["quiet"]), (2, None))


if __name__ == "__main__":
    unittest.main()
