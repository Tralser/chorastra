"""Tests for uniform live progress indicators across CLI and web app."""
from __future__ import annotations

import contextlib
import io
import json
import os
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from chorastra import adapters as ad
from chorastra import agent, cli, messages, orchestrator, term, ui
from chorastra.policy import load_config
from chorastra.store import Store

from ui_js_harness import node_available, run_ui_v2_probe


class FakeTTY:
    """In-memory stream that reports whether it is a TTY and exposes a writable encoding."""

    def __init__(self, *, tty: bool = True, encoding: str = "utf-8"):
        self._buf = io.StringIO()
        self._tty = tty
        self.encoding = encoding

    def isatty(self) -> bool:
        return self._tty

    def write(self, s: str) -> int:
        return self._buf.write(s)

    def flush(self) -> None:
        self._buf.flush()

    def getvalue(self) -> str:
        return self._buf.getvalue()


class TestStreamingDetection(unittest.TestCase):
    def test_supports_streaming_distinguishes_antigravity_from_streaming_adapters(self):
        self.assertFalse(ad.supports_streaming(ad.Antigravity()))
        self.assertFalse(ad.supports_streaming(ad.AntigravityClaude()))
        self.assertTrue(ad.supports_streaming(ad.Claude()))
        self.assertTrue(ad.supports_streaming(ad.Codex()))
        self.assertTrue(ad.supports_streaming(ad.HttpLocal("ollama", "http://127.0.0.1:1", "m", "ollama")))
        self.assertTrue(ad.supports_streaming(ad.Fake("fake:stream", "stream")))
        self.assertFalse(ad.supports_streaming(None))


class TestCliProgress(unittest.TestCase):
    def test_format_line_uniform_structure_and_ascii_sanitization(self):
        th = term.Theme(color_mode="24", unicode_ok=True, width=100, stream=FakeTTY())
        p = term.Progress(th, stream=FakeTTY())
        line = term.strip_ansi(
            p.format_line("Gemini", "12 s", "preparing plan", step="step 2/4", detail="🔧 read_file app.py")
        )
        self.assertRegex(line, "[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]")
        self.assertIn("Gemini", line)
        self.assertIn("12 s", line)
        self.assertIn("step 2/4", line)
        self.assertIn("preparing plan", line)
        self.assertIn("read_file app.py", line)

        th_ascii = term.Theme(color_mode="none", unicode_ok=False, width=80, stream=FakeTTY(encoding="ascii"))
        pa = term.Progress(th_ascii, stream=FakeTTY(encoding="ascii"))
        ascii_line = pa.format_line("Gemini", "3 s", "working in copy", detail="🔧 edit_file main.py")
        self.assertNotIn("\x1b[", ascii_line)
        ascii_line.encode("ascii")
        self.assertIn("edit_file main.py", ascii_line)
        self.assertRegex(ascii_line, r"^ *[|/\\-] ")

    def test_run_with_progress_bilingual_non_streaming_step_and_activity(self):
        for lang, want_wait, want_step in (
            ("en", "waiting for full reply (sent at the end)", "step 2/4"),
            ("es", "esperando respuesta completa (llega al final)", "paso 2/4"),
        ):
            with self.subTest(lang=lang), tempfile.TemporaryDirectory() as tmp:
                tty = FakeTTY(tty=True)
                th = term.Theme(color_mode="24", unicode_ok=True, width=120, stream=tty)
                cfg = {"language": lang}

                def slow():
                    time.sleep(0.32)
                    return "ok"

                res = cli._run_with_progress(
                    slow,
                    ["agy"],
                    Path(tmp),
                    ["A-1"],
                    cfg,
                    stream=tty,
                    theme=th,
                    step=(2, 4),
                    non_streaming=True,
                )
                self.assertEqual(res, "ok")
                out = term.strip_ansi(tty.getvalue())
                self.assertIn("Gemini", out)
                self.assertIn(want_step, out)
                self.assertIn(want_wait, out)
                self.assertTrue(tty.getvalue().endswith("\r\x1b[2K"))

        with tempfile.TemporaryDirectory() as tmp:
            tty = FakeTTY(tty=True)
            th = term.Theme(color_mode="24", unicode_ok=True, width=120, stream=tty)
            calls = {"n": 0}

            def flaky_activity():
                calls["n"] += 1
                if calls["n"] == 1:
                    raise RuntimeError("transient read error")
                return "💬 Reading README.md"

            def slow():
                time.sleep(0.6)
                return "done"

            res = cli._run_with_progress(
                slow,
                ["claude"],
                Path(tmp),
                ["A-1"],
                {"language": "en"},
                stream=tty,
                theme=th,
                status_key="cli_progress_agent_running",
                activity_fn=flaky_activity,
            )
            self.assertEqual(res, "done")
            out = term.strip_ansi(tty.getvalue())
            self.assertIn("working in copy", out)
            self.assertIn("Reading README.md", out)

    def test_run_with_progress_respects_no_color_plain_and_json_disabled(self):
        with tempfile.TemporaryDirectory() as tmp:
            def slow():
                time.sleep(0.32)
                return "ok"

            tty_nc = FakeTTY(tty=True)
            with patch.dict(os.environ, {"NO_COLOR": "1"}):
                th_nc = term.Theme.for_stream(tty_nc, plain=False, width=100, env={"NO_COLOR": "1"})
            self.assertEqual(th_nc.color_mode, "none")
            cli._run_with_progress(
                slow, ["agy"], Path(tmp), ["A-1"], {"language": "en"},
                stream=tty_nc, theme=th_nc, non_streaming=True,
            )
            raw_nc = tty_nc.getvalue()
            self.assertNotIn("\x1b[", raw_nc)
            self.assertIn("Gemini", raw_nc)
            self.assertIn("waiting for full reply", raw_nc)

            tty_plain = FakeTTY(tty=True)
            th_plain = term.Theme(color_mode="24", unicode_ok=True, width=100, stream=tty_plain, plain=True)
            cli._run_with_progress(
                slow, ["agy"], Path(tmp), ["A-1"], {"language": "en"},
                stream=tty_plain, theme=th_plain, non_streaming=True,
            )
            self.assertEqual(tty_plain.getvalue(), "")

            tty_json = FakeTTY(tty=True)
            th_json = term.Theme(color_mode="24", unicode_ok=True, width=100, stream=tty_json)
            cli._run_with_progress(
                lambda: {"answer": 1}, ["agy"], Path(tmp), ["A-1"], {"language": "en"},
                enabled=False, stream=tty_json, theme=th_json, non_streaming=True,
            )
            self.assertEqual(tty_json.getvalue(), "")

    def test_parse_progress_step_validation(self):
        cases = [
            ("1/3", (1, 3)),
            ("2/2", (2, 2)),
            ("", None),
            ("0/3", None),
            ("4/3", None),
            ("a/b", None),
            ("2", None),
        ]
        for raw, expected in cases:
            with self.subTest(raw=raw), patch.dict(os.environ, {"CHORASTRA_PROGRESS_STEP": raw}):
                self.assertEqual(cli._parse_progress_step(), expected)

    def test_plan_and_agent_wire_uniform_progress(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as repo_tmp:
            home = Path(tmp)
            repo = Path(repo_tmp)
            (repo / "a.txt").write_text("hi\n", encoding="utf-8")
            store = Store(home / "chorastra.db")
            cfg = load_config(home)
            cfg["language"] = "en"

            # 1) pedir_plan routes through _run_with_progress with planning status
            seen_calls = []
            orig = cli._run_with_progress

            def spy(fn, providers, runs_dir, attempt_ids, cfg_arg, **kw):
                seen_calls.append((providers, dict(kw)))
                kw["enabled"] = False
                return orig(fn, providers, runs_dir, attempt_ids, cfg_arg, **kw)

            with patch.object(cli, "_run_with_progress", side_effect=spy):
                tid, _plan = orchestrator.pedir_plan(
                    store, cfg, home, "add tests", "p", None, "personal",
                    ["fake:plan"], ["fake"], say=lambda _m: None,
                )
            self.assertEqual(len(seen_calls), 1)
            self.assertEqual(seen_calls[0][1].get("status_key"), "cli_progress_planning")

            # 2) ejecutar sets CHORASTRA_PROGRESS_STEP per step and restores previous env
            steps_seen = []

            def fake_run(argv, stdin=None):
                steps_seen.append(os.environ.get("CHORASTRA_PROGRESS_STEP"))
                return type("R", (), {"returncode": 0})()

            store.set_meta(tid, "orquesta.plan", plan={
                "pasos": [
                    {"n": 1, "ejecutor": "fake", "tarea": "one", "valido": True},
                    {"n": 2, "ejecutor": "fake", "tarea": "two", "valido": True},
                ]
            })
            with patch.dict(os.environ, {"CHORASTRA_PROGRESS_STEP": "prev"}):
                rc = orchestrator.ejecutar(store, tid, None, True, say=lambda _m: None, run=fake_run)
                self.assertEqual(os.environ.get("CHORASTRA_PROGRESS_STEP"), "prev")
            self.assertEqual(rc, 0)
            self.assertEqual(steps_seen, ["1/2", "2/2"])

            # 3) agent.run_agent wires progress with agent status and live stream activity
            agent_calls = []

            class DummyAgent(ad.Fake):
                def __init__(self):
                    super().__init__("fake", "ok")

                def spec(self, prompt, model, cwd=None, effort=None, modo="edicion", herramientas=None):
                    return super().spec(prompt, model)

            def spy_agent(fn, providers, runs_dir, attempt_ids, cfg_arg, **kw):
                agent_calls.append((providers, runs_dir, attempt_ids, dict(kw)))
                ev_dir = Path(runs_dir) / attempt_ids[0]
                ev_dir.mkdir(parents=True, exist_ok=True)
                (ev_dir / "stream.jsonl").write_text(
                    json.dumps({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"file_path": "a.txt"}}]}}) + "\n",
                    encoding="utf-8",
                )
                act = kw["activity_fn"]() if kw.get("activity_fn") else None
                kw["enabled"] = False
                res = orig(fn, providers, runs_dir, attempt_ids, cfg_arg, **kw)
                agent_calls[-1] = (*agent_calls[-1], act)
                return res

            cfg.setdefault("providers", {})["fake"] = {"enabled": True, "data": ["personal", "synthetic"]}
            with patch.object(cli, "_run_with_progress", side_effect=spy_agent):
                agent.run_agent(store, cfg, home, repo, "inspect a.txt", "fake", adapter=DummyAgent(), via="cli")
            self.assertEqual(len(agent_calls), 1)
            self.assertEqual(agent_calls[0][3].get("status_key"), "cli_progress_agent_running")
            self.assertTrue(agent_calls[0][3].get("enabled"))
            self.assertIn("Read a.txt", agent_calls[0][4] or "")

            with patch.object(cli, "_run_with_progress", side_effect=spy_agent):
                agent.run_agent(store, cfg, home, repo, "inspect again", "fake", adapter=DummyAgent(), via="ui")
            self.assertFalse(agent_calls[1][3].get("enabled"))

    def test_ask_json_output_is_clean_without_progress(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            out_buf = io.StringIO()
            err_buf = FakeTTY(tty=True)
            with patch.dict(os.environ, {"CHORASTRA_HOME": str(home), "NO_COLOR": "1"}):
                with contextlib.redirect_stdout(out_buf), contextlib.redirect_stderr(err_buf):
                    rc = cli.main(["ask", "-p", "fake", "--json", "hello"])
            self.assertEqual(rc, 0)
            payload = json.loads(out_buf.getvalue())
            self.assertEqual(payload["task"]["status"], "completed")
            self.assertNotIn("\r", err_buf.getvalue())
            self.assertNotIn("\x1b[", out_buf.getvalue())
            self.assertNotIn("\x1b[", err_buf.getvalue())


class TestAskStreamMetadata(unittest.TestCase):
    def test_ask_stream_reports_streaming_flag_for_agy_and_claude(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            tid, [aid_agy, aid_claude] = store.create_task(
                "council",
                "hi",
                [
                    {"provider": "agy", "simulated": False},
                    {"provider": "claude", "simulated": False},
                ],
            )
            store.attempt_running(aid_agy, 12345)
            store.attempt_running(aid_claude, 12346)
            data = ui.ask_stream(store, home, {}, tid)
            by_p = {a["provider"]: a for a in data["attempts"]}
            self.assertFalse(by_p["agy"]["streaming"])
            self.assertTrue(by_p["claude"]["streaming"])
            for key in ("id", "provider", "status", "live", "started_at", "text", "streaming"):
                self.assertIn(key, by_p["agy"])


@unittest.skipUnless(node_available(), "node is not installed")
class TestWebAppProgressBehavior(unittest.TestCase):
    def test_uniform_progress_renders_for_ask_agy_council_plan_and_agent(self):
        probe = r"""
        const now = Math.floor(Date.now() / 1000) - 5;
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

        S = {
          providers: [],
          attempts: [
            { id: "A-agy", task_id: "T-agy", provider: "agy", status: "running", started_at: now },
            { id: "A-cl", task_id: "T-council", provider: "claude", status: "running", started_at: now },
            { id: "A-ag2", task_id: "T-council", provider: "agy", status: "running", started_at: now },
            { id: "A-plan", task_id: "T-plan", provider: "agy", status: "running", started_at: now },
            { id: "A-step1", task_id: "T-step1", provider: "codex", status: "running", started_at: now },
            { id: "A-agent", task_id: "T-agent", provider: "agy", status: "running", started_at: now },
          ],
          tasks: [],
        };
        const askTask = {
          id: "T-agy", kind: "ask", status: "running", created_at: now, objective: "hi",
          attempts: [{ id: "A-agy", provider: "agy", status: "running" }],
          orq: {},
        };
        const askEl = answerEntry(askTask, askTask.attempts[0], null);
        const askProg = findAll(askEl, n => hasClass(n, "live-prog"))[0];
        const askElapsed = findAll(askEl, n => hasClass(n, "elapsed"))[0];
        const askState = findAll(askEl, n => hasClass(n, "lp-state"))[0];

        const councilTask = {
          id: "T-council", kind: "ask", status: "running", created_at: now, objective: "compare",
          attempts: [
            { id: "A-cl", provider: "claude", status: "running" },
            { id: "A-ag2", provider: "agy", status: "running" },
          ],
          orq: {},
        };
        const councilEl = consilioEntry(councilTask);
        const councilProgs = findAll(councilEl, n => hasClass(n, "live-prog"));

        const planPrepTask = {
          id: "T-plan", kind: "plan", status: "running", created_at: now, objective: "ship feature",
          attempts: [{ id: "A-plan", provider: "agy", status: "running" }],
          orq: { orquestador: "agy" },
        };
        const planPrepEl = planEntry(planPrepTask, null);
        const planPrepPanel = el("div");
        view = { kind: "chat", project: "p", session: "s" };
        turns = [planPrepTask];
        panelPlan(planPrepPanel);

        const planDoneTask = {
          id: "T-plan2", kind: "plan", status: "completed", created_at: now - 10, objective: "build",
          attempts: [{ id: "A-p2", provider: "claude", status: "succeeded" }],
          orq: { orquestador: "claude", plan: { pasos: [{ n: 1, ejecutor: "codex", tarea: "step one", valido: true }] } },
        };
        const stepTask = {
          id: "T-step1", kind: "ask", status: "running", created_at: now, objective: "step one",
          attempts: [{ id: "A-step1", provider: "codex", status: "running" }],
          orq: {},
        };
        turns = [planDoneTask, stepTask];
        const plObj = planOf(turns);
        const planRunEl = planEntry(planDoneTask, plObj);
        const planRunPanel = el("div");
        panelPlan(planRunPanel);

        const agentTask = {
          id: "T-agent", kind: "agent", status: "running", created_at: now, objective: "fix bug",
          attempts: [{ id: "A-agent", provider: "agy", status: "running" }],
          orq: { modo: "edicion" },
        };
        liveAgentEvent["T-agent"] = "🔧 read_file app.py";
        const agentEl = agentEntry(agentTask);

        // Verify zero innerHTML assignment in progress helpers
        const helperSrc = [liveBox, agentEventBox, progressBar, streamTick].map(String).join("\n");

        console.log(JSON.stringify({
          hasAskProg: Boolean(askProg),
          askText: collectText(askProg),
          askElapsedStart: askElapsed ? askElapsed.dataset.start : null,
          askStateAriaLive: askState ? askState.getAttribute("aria-live") : null,
          askElapsedAriaLive: askElapsed ? askElapsed.getAttribute("aria-live") : null,
          councilProgCount: councilProgs.length,
          councilCompact: councilProgs.every(n => hasClass(n, "compact")),
          councilText: councilProgs.map(collectText),
          planPrepText: collectText(planPrepEl),
          planPrepPanelText: collectText(planPrepPanel),
          planPrepPanelHasStop: findAll(planPrepPanel, n => n.tagName === "BUTTON" && hasClass(n, "stop")).length > 0,
          planRunText: collectText(planRunEl),
          planRunHasStop: findAll(planRunEl, n => n.tagName === "BUTTON").some(b => /stop/i.test(collectText(b))),
          planRunPanelHasProg: findAll(planRunPanel, n => hasClass(n, "live-prog")).length > 0,
          agentText: collectText(agentEl),
          usesInnerHTML: helperSrc.includes("innerHTML"),
        }));
        """
        out = run_ui_v2_probe(probe)
        self.assertTrue(out["hasAskProg"])
        self.assertIn("Gemini", out["askText"])
        self.assertIn("Waiting for full reply (sent at the end)", out["askText"])
        self.assertTrue(out["askElapsedStart"])
        self.assertEqual(out["askStateAriaLive"], "polite")
        self.assertEqual(out["askElapsedAriaLive"], "off")
        self.assertEqual(out["councilProgCount"], 2)
        self.assertTrue(out["councilCompact"])
        self.assertTrue(any("Waiting for full reply" in t for t in out["councilText"]))
        self.assertIn("Waiting for full reply", out["planPrepText"])
        self.assertTrue(out["planPrepPanelHasStop"])
        self.assertIn("Step 1 of 1", out["planRunText"])
        self.assertTrue(out["planRunHasStop"])
        self.assertTrue(out["planRunPanelHasProg"])
        self.assertIn("Working in copy", out["agentText"])
        self.assertIn("read_file app.py", out["agentText"])
        self.assertFalse(out["usesInnerHTML"])


if __name__ == "__main__":
    unittest.main()
