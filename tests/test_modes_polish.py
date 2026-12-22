"""Tests for Boomerang plan handoffs, scope fields in UI catalog, and mode polish."""
from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

from chorastra import orchestration, orchestrator, ui, ui_cmds
from chorastra.store import Store


class ModesPolishTests(unittest.TestCase):
    def test_compact_step_handoff_bounds_and_formats(self):
        step = {"n": 2, "ejecutor": "ollama", "tarea": "Inspect modules"}
        long_output = "\n".join(f"finding line {i}: detail" for i in range(100))
        packet = orchestration.compact_step_handoff(step, "succeeded", long_output, "T-123", max_chars=400)
        self.assertLessEqual(len(packet), 400)
        self.assertIn("Step 2 (ollama)", packet)
        self.assertIn("[T-123]", packet)
        self.assertIn("succeeded", packet)
        self.assertTrue(packet.endswith("[truncated]"))

    def test_plan_execute_isolates_follow_up_steps_with_boomerang_handoff(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            tid, _ = store.create_task(
                "plan", "ship feature",
                [{"provider": "claude", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": 10}],
                meta={
                    "project": "demo",
                    "session": "s1",
                    "data": "personal",
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "ollama", "tarea": "Draft outline", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "ollama", "tarea": "Implement outline", "valido": True, "motivo": None},
                        ],
                        "riesgos": None,
                    },
                },
            )
            calls: list[list[str]] = []
            logs: list[str] = []

            def fake_run(argv, stdin=None):
                calls.append(list(argv))
                step_tid, [aid] = store.create_task(
                    "ask", argv[-1],
                    [{"provider": "ollama", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": len(argv[-1])}],
                )
                store.attempt_running(aid, 1)
                store.attempt_finish(aid, "succeeded", output="Outline ready: module A and B.", usage={})
                return SimpleNamespace(returncode=0)

            rc = orchestrator.ejecutar(store, tid, None, True, say=logs.append, run=fake_run, home=home)
            self.assertEqual(rc, 0)
            self.assertEqual(len(calls), 2)
            # Step 1 keeps normal session context; step 2 is isolated with compact handoff passed separately.
            self.assertNotIn("--no-history", calls[0])
            self.assertIn("--no-history", calls[1])
            self.assertEqual(calls[1][-1], "Implement outline")
            self.assertTrue(
                any(tok.startswith("--handoff=") and "Outline ready: module A and B." in tok for tok in calls[1]),
                calls[1],
            )
            plan_task, _ = store.task(tid)
            step_results = json.loads(plan_task["meta"])["step_results"]
            self.assertEqual(len(step_results), 2)
            self.assertEqual(step_results[0]["step"], 1)
            self.assertTrue(any("summary prepared" in line.lower() or "resumen del paso" in line.lower() for line in logs))

    def test_ui_cmds_agent_and_apply_accept_scope_globs(self):
        with tempfile.TemporaryDirectory() as tmp:
            argv_agent = ui_cmds.build(
                "agent",
                {"carpeta": tmp, "tarea_txt": "Update docs", "allow_path": ["docs/**"], "deny_path": [".env"]},
                {"claude", "agy", "codex"},
                True,
            )
            self.assertIn("--allow-path=docs/**", argv_agent)
            self.assertIn("--deny-path=.env", argv_agent)

            argv_apply = ui_cmds.build(
                "apply",
                {"tarea": "T-1", "allow_path": ["tests/**"], "deny_path": [".github/**"]},
                {"claude", "agy", "codex"},
                True,
            )
            self.assertIn("--allow-path=tests/**", argv_apply)
            self.assertIn("--deny-path=.github/**", argv_apply)

    def test_plan_execute_persists_partial_results_and_retries_with_handoff(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            tid, _ = store.create_task(
                "plan", "ship feature",
                [{"provider": "claude", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": 10}],
                meta={
                    "project": "demo",
                    "session": "s1",
                    "data": "personal",
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "ollama", "tarea": "Draft outline", "valido": True, "motivo": None},
                            {"n": 2, "ejecutor": "ollama", "tarea": "Implement outline", "valido": True, "motivo": None},
                        ],
                        "riesgos": None,
                    },
                },
            )
            calls: list[list[str]] = []
            fail_step2 = {"active": True}

            def fake_run(argv, stdin=None):
                calls.append(list(argv))
                _, [aid] = store.create_task(
                    "ask", argv[-1],
                    [{"provider": "ollama", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": len(argv[-1])}],
                )
                store.attempt_running(aid, 1)
                if len(calls) == 2 and fail_step2["active"]:
                    store.attempt_finish(aid, "failed", error_class="provider_error", error="boom")
                    return SimpleNamespace(returncode=1)
                store.attempt_finish(aid, "succeeded", output="Outline ready: module A and B.", usage={})
                return SimpleNamespace(returncode=0)

            rc = orchestrator.ejecutar(store, tid, None, True, say=lambda _m: None, run=fake_run, home=home)
            self.assertEqual(rc, 1)
            meta = json.loads(store.task(tid)[0]["meta"])
            self.assertFalse(meta.get("ejecutado", False))
            self.assertEqual([r["status"] for r in meta["step_results"]], ["succeeded", "failed"])
            self.assertEqual(meta["step_results"][1]["summary_chars"], 0)

            # Retry only step 2: it should receive step 1's compact handoff and complete the plan.
            fail_step2["active"] = False
            rc2 = orchestrator.ejecutar(store, tid, [2], True, say=lambda _m: None, run=fake_run, home=home)
            self.assertEqual(rc2, 0)
            self.assertIn("--no-history", calls[2])
            self.assertEqual(calls[2][-1], "Implement outline")
            self.assertTrue(
                any(tok.startswith("--handoff=") and "Outline ready: module A and B." in tok for tok in calls[2]),
                calls[2],
            )
            meta2 = json.loads(store.task(tid)[0]["meta"])
            self.assertTrue(meta2.get("ejecutado", False))
            self.assertEqual([r["status"] for r in meta2["step_results"]], ["succeeded", "succeeded"])

    def test_plan_of_matches_handoffs_panel_and_council_card_actions(self):
        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        const planTask = {
          id: "T-plan", kind: "plan", status: "completed", objective: "Ship it", created_at: 100,
          attempts: [{ id: "A-p", provider: "claude", status: "succeeded" }],
          orq: {
            plan: {
              pasos: [
                { n: 1, ejecutor: "ollama", tarea: "Draft outline", valido: true },
                { n: 2, ejecutor: "ollama", tarea: "Implement outline", valido: true },
                { n: 3, ejecutor: "ollama", tarea: "Verify output", valido: true },
              ],
            },
            step_results: [
              { step: 1, executor: "ollama", task_id: "T-s1", status: "succeeded", summary_chars: 140 },
              { step: 2, executor: "ollama", task_id: "T-s2", status: "failed", summary_chars: 0 },
            ],
          },
        };
        const t1 = {
          id: "T-s1", kind: "ask", status: "completed", objective: "Draft outline", created_at: 110,
          attempts: [{ id: "A-s1", provider: "ollama", status: "succeeded", output: "Done 1", duration_s: 2, usage: { total_tokens: 100 } }],
          orq: {},
        };
        const t2 = {
          id: "T-s2", kind: "ask", status: "failed",
          objective: "Previous step summary:\nStep 1 (ollama) — succeeded [T-s1]\nDone 1\n\nTask:\nImplement outline",
          created_at: 120,
          attempts: [{ id: "A-s2", provider: "ollama", status: "failed", error: "boom" }],
          orq: {},
        };
        const council = {
          id: "T-c", kind: "ask", status: "completed", objective: "Compare options", created_at: 130,
          attempts: [
            { id: "A-c1", provider: "claude", status: "succeeded", output: "Option A details" },
            { id: "A-c2", provider: "ollama", status: "succeeded", output: "Option B details" },
          ],
          orq: {},
        };
        S = { tasks: [planTask, t1, t2, council], attempts: [...t1.attempts, ...t2.attempts, ...council.attempts], providers: [] };
        view = { kind: "chat", project: "demo", session: "s1" };
        turns = [planTask, t1, t2];
        const pl = planOf(turns);
        const resume = planResumeTargets(pl);
        const pbox = el("div");
        panelPlan(pbox);
        const panelTexts = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) panelTexts.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        walk(pbox);
        const cEl = consilioEntry(council);
        const cardImplButtons = [];
        const walkBtns = n => {
          if (!n) return;
          if (n.tagName === "BUTTON" && String(n.dataset?.k || "").endsWith(":impl")) cardImplButtons.push(n.textContent);
          for (const ch of n.children || []) walkBtns(ch);
        };
        walkBtns(cEl);
        const councilActItems = [];
        const origWheel = wheel;
        wheel = (_k, _lbl, fn) => { councilActItems.push(...fn().filter(x => x && x.label).map(x => x.label)); return el("button"); };
        turnActs(council, 3, null);
        const singleItems = [];
        wheel = (_k, _lbl, fn) => { singleItems.push(...fn().filter(x => x && x.label).map(x => x.label)); return el("button"); };
        turnActs(t1, 1, null);
        wheel = origWheel;
        console.log(JSON.stringify({
          states: pl.steps.map(s => s.state),
          matchedIds: pl.steps.map(s => s.task ? s.task.id : null),
          resume,
          panelTexts,
          cardImplButtons,
          councilActItems,
          singleItems,
        }));
        """
        for lang, expected_impl, expected_copy in [("en", "Implement with…", "Copy answer"), ("es", "Implementar con…", "Copiar respuesta")]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertEqual(out["states"], ["ok", "bad", "wait"])
            self.assertEqual(out["matchedIds"], ["T-s1", "T-s2", None])
            self.assertEqual(out["resume"]["steps"], [2, 3])
            # Step 1 (succeeded) must NOT include "waiting"/"esperando".
            step1_meta = [t for t in out["panelTexts"] if "140" in t]
            self.assertTrue(step1_meta, out["panelTexts"])
            self.assertNotIn("waiting", step1_meta[0].lower())
            self.assertNotIn("esperando", step1_meta[0].lower())
            self.assertEqual(out["cardImplButtons"], [expected_impl, expected_impl])
            self.assertNotIn(expected_impl, out["councilActItems"])
            self.assertIn(expected_copy, out["singleItems"])
            self.assertIn(expected_impl, out["singleItems"])

    def test_parse_audit_verdict_and_ui_audit_and_agent_repair_controls(self):
        from chorastra import stages
        self.assertEqual(stages.parse_audit_verdict("VERDICT: PASS\nLooks solid."), "pass")
        self.assertEqual(stages.parse_audit_verdict("**Verdict:** ISSUES\n1. Bug"), "issues")
        self.assertEqual(stages.parse_audit_verdict("VEREDICTO: ACEPTABLE\nTodo bien."), "pass")
        self.assertEqual(stages.parse_audit_verdict("VEREDICTO: Necesita cambios\n- Falta test"), "issues")
        self.assertIsNone(stages.parse_audit_verdict("Freeform review without explicit header."))

        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        const solver = {
          id: "T-sol", kind: "ask", status: "completed", objective: "Write parser", created_at: 100,
          attempts: [{ id: "A-sol", provider: "ollama", model: "qwen", status: "succeeded", output: "draft" }],
          orq: { audit: { status: "completed", verdict: "issues" } },
        };
        const auditIssues = {
          id: "T-aud1", kind: "critique", status: "completed", parent_id: "T-sol", objective: "Audit", created_at: 110,
          attempts: [{ id: "A-aud1", provider: "claude", status: "succeeded", output: "VERDICT: ISSUES\nMissing edge case." }],
          orq: { automatic_audit: true, source_task: "T-sol" },
        };
        const auditPass = {
          id: "T-aud2", kind: "critique", status: "completed", parent_id: "T-sol", objective: "Audit", created_at: 120,
          attempts: [{ id: "A-aud2", provider: "claude", status: "succeeded", output: "VERDICT: PASS\nAll good." }],
          orq: { automatic_audit: true, source_task: "T-sol" },
        };
        const agTask = {
          id: "T-ag", kind: "agent", status: "completed", objective: "Refactor helper", created_at: 130,
          attempts: [{ id: "A-ag", provider: "ollama", status: "succeeded", output: "Updated." }],
          orq: { modo: "edicion", scope: { allow: ["src/**"], deny: [] }, pruebas: { copia: { rc: 1, salida: "AssertionError: boom" } } },
        };
        S = { tasks: [solver, auditIssues, auditPass, agTask], attempts: [], providers: [{ name: "ollama", installed: true, commercial: false }] };
        turns = [solver, auditIssues, auditPass, agTask];
        changesCache["T-ag"] = { folder: "/tmp/demo", files: [{ path: "src/a.py" }] };
        const collect = root => {
          const out = [];
          const walk = n => {
            if (!n) return;
            if (n.textContent && (!n.children || !n.children.length)) out.push(n.textContent);
            for (const ch of n.children || []) walk(ch);
          };
          walk(root);
          return out;
        };
        const issuesTexts = collect(answerEntry(auditIssues, auditIssues.attempts[0], null));
        const passTexts = collect(answerEntry(auditPass, auditPass.attempts[0], null));
        const agentTexts = collect(agentEntry(agTask));
        console.log(JSON.stringify({ issuesTexts, passTexts, agentTexts }));
        """
        for lang, v_issues, v_pass, send_fixes, repair_lbl in [
            ("en", "Audit: issues found", "Audit: pass", "Send fixes to solver", "Repair failures"),
            ("es", "Auditoría: hallazgos", "Auditoría: aprobada", "Enviar correcciones", "Reparar fallos"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(v_issues, out["issuesTexts"])
            self.assertIn(send_fixes, out["issuesTexts"])
            self.assertIn(v_pass, out["passTexts"])
            self.assertNotIn(send_fixes, out["passTexts"])
            self.assertIn(repair_lbl, out["agentTexts"])

    def test_council_model_picker_linked_reviews_chat_retry_and_plan_step_selection(self):
        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        const council = {
          id: "T-c", kind: "ask", status: "completed", objective: "Compare", created_at: 100,
          attempts: [
            { id: "A-c1", provider: "claude", status: "succeeded", output: "One" },
            { id: "A-c2", provider: "ollama", status: "succeeded", output: "Two" },
          ],
          orq: {},
        };
        const linkedCrit = {
          id: "T-cr", kind: "critique", status: "completed", parent_id: "T-c", objective: "Critique", created_at: 110,
          attempts: [{ id: "A-cr", provider: "claude", status: "succeeded", output: "Review" }],
          orq: { source_task: "T-c" },
        };
        const single = {
          id: "T-1", kind: "ask", status: "completed", objective: "Hello", created_at: 120,
          attempts: [{ id: "A-1", provider: "ollama", status: "succeeded", output: "Hi" }],
          orq: {},
        };
        const planTask = {
          id: "T-p", kind: "plan", status: "completed", objective: "Build", created_at: 130,
          attempts: [{ id: "A-p", provider: "claude", status: "succeeded" }],
          orq: {
            plan: {
              pasos: [
                { n: 1, ejecutor: "ollama", tarea: "Step one", valido: true },
                { n: 2, ejecutor: "ollama", tarea: "Step two", valido: true },
              ],
            },
          },
        };
        S = {
          tasks: [council, linkedCrit, single, planTask],
          attempts: [],
          providers: [
            { name: "claude", installed: true, commercial: true, models: ["sonnet", "opus"] },
            { name: "ollama", installed: true, commercial: false, models: ["qwen"] },
          ],
        };
        turns = [council, linkedCrit, single, planTask];
        const collect = root => {
          const out = [];
          const walk = n => {
            if (!n) return;
            if (n.textContent && (!n.children || !n.children.length)) out.push(n.textContent);
            for (const ch of n.children || []) walk(ch);
          };
          walk(root);
          return out;
        };
        const councilTexts = collect(consilioEntry(council));
        const menus = [];
        const origMenu = ctxMenu;
        ctxMenu = (_anchor, items) => { menus.push(items); };
        councilFollowMenu(el("button"), council, "critique");
        const topMenu = menus[0];
        const claudeEntry = topMenu.find(it => it && it.label === "Claude");
        claudeEntry.fn();
        const modelMenu = menus[1];
        ctxMenu = origMenu;
        const singleItems = [];
        const origWheel = wheel;
        wheel = (_k, _lbl, fn) => { singleItems.push(...fn().filter(x => x && x.label).map(x => x.label)); return el("button"); };
        turnActs(single, 1, null);
        wheel = origWheel;
        const pl = planOf([planTask]);
        const pEl = planEntry(planTask, pl);
        const checkboxes = [];
        const walkCb = n => {
          if (!n) return;
          if (n.tagName === "INPUT" && n.type === "checkbox") checkboxes.push(n);
          for (const ch of n.children || []) walkCb(ch);
        };
        walkCb(pEl);
        checkboxes[1].checked = false;
        checkboxes[1].onchange();
        const planTexts = collect(pEl);
        console.log(JSON.stringify({
          councilTexts,
          modelLabels: (modelMenu || []).filter(x => x && x.label).map(x => x.label),
          singleItems,
          checkboxCount: checkboxes.length,
          planTexts,
        }));
        """
        for lang, linked_lbl, default_lbl, retry_lbl, selected_lbl in [
            ("en", "Critique · Claude", "Default model", "Retry with…", "Approve selected (1)"),
            ("es", "Crítica · Claude", "Modelo por defecto", "Reintentar con…", "Aprobar seleccionados (1)"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(linked_lbl, out["councilTexts"])
            self.assertEqual(out["modelLabels"], [default_lbl, "sonnet", "opus"])
            self.assertIn(retry_lbl, out["singleItems"])
            self.assertEqual(out["checkboxCount"], 2)
            self.assertIn(selected_lbl, out["planTexts"])

    def test_plan_edit_endpoint_and_token_saving_helpers(self):
        from chorastra import ui_routes
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            store = Store(home / "chorastra.db")
            tid, _ = store.create_task(
                "plan", "ship",
                [{"provider": "claude", "model": None, "simulated": True, "prompt_sha": None, "prompt_chars": 4}],
                meta={
                    "plan": {
                        "pasos": [
                            {"n": 1, "ejecutor": "ollama", "tarea": "Verbose original step", "valido": True, "motivo": None},
                        ],
                    },
                },
            )
            responses: list[tuple[int, dict]] = []
            handler = SimpleNamespace(
                _store=lambda: store,
                _send=lambda code, payload: responses.append((code, payload)),
            )
            ui_routes._post_plan_edit(handler, {"task": tid, "step": 1, "text": "Concise step"}, home)
            self.assertEqual(responses[-1][0], 200)
            self.assertEqual(responses[-1][1]["text"], "Concise step")
            saved_meta = json.loads(store.task(tid)[0]["meta"])
            self.assertEqual(saved_meta["plan"]["pasos"][0]["tarea"], "Concise step")

            # After execution starts, edits must be refused.
            store.set_meta(tid, "plan.step_results", step_results=[{"step": 1, "status": "succeeded"}])
            ui_routes._post_plan_edit(handler, {"task": tid, "step": 1, "text": "Too late"}, home)
            self.assertEqual(responses[-1][0], 409)

        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        const stripped = stripAuditVerdictLine("VERDICT: ISSUES\n- Fix line 12");
        const noisy = Array.from({ length: 40 }, (_, i) => `passing test ${i}`).join("\n")
          + "\nFAIL: test_edge\nAssertionError: expected 1 got 2\n"
          + Array.from({ length: 15 }, (_, i) => `noise tail ${i}`).join("\n");
        const compact = compactFailureExcerpt(noisy, 1200);
        const auditTask = {
          id: "T-a", kind: "critique", status: "completed", parent_id: "T-s", objective: "Audit", created_at: 100,
          attempts: [{ id: "A-a", provider: "claude", status: "succeeded", output: "VERDICT: ISSUES\n- Missing check" }],
          orq: { automatic_audit: true, source_task: "T-s" },
        };
        const out = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) out.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        S = { tasks: [auditTask], attempts: [], providers: [] };
        turns = [auditTask];
        walk(answerEntry(auditTask, auditTask.attempts[0], null));
        console.log(JSON.stringify({ stripped, compact, renderedAudit: out.join("\n") }));
        """
        out = run_ui_v2_probe(probe, language="en")
        self.assertEqual(out["stripped"], "- Fix line 12")
        self.assertIn("FAIL: test_edge", out["compact"])
        self.assertIn("AssertionError", out["compact"])
        self.assertNotIn("noise tail 10", out["compact"])
        self.assertNotIn("VERDICT: ISSUES", out["renderedAudit"])
        self.assertIn("Audit: issues found", out["renderedAudit"])

    def test_continue_with_another_provider_skips_policy_refusal(self):
        from ui_js_harness import node_available, run_ui_v2_probe
        if not node_available():
            self.skipTest("node not installed")
        probe = r"""
        const limited = {
          id: "T-lim", kind: "ask", status: "rate_limited", objective: "Draft reply", created_at: 100,
          attempts: [{ id: "A-lim", provider: "claude", status: "rate_limited", error_class: "rate_limited", error: "quota" }],
          orq: { data: "personal" },
        };
        const refused = {
          id: "T-ref", kind: "ask", status: "failed", objective: "Blocked", created_at: 110,
          attempts: [{ id: "A-ref", provider: "claude", status: "failed", error_class: "policy_refusal", error: "declined" }],
          orq: { data: "personal" },
        };
        S = {
          tasks: [limited, refused],
          attempts: [...limited.attempts, ...refused.attempts],
          providers: [
            { name: "claude", installed: true, commercial: true },
            { name: "ollama", installed: true, commercial: false },
          ],
        };
        turns = [limited, refused];
        const collect = root => {
          const out = [];
          const walk = n => {
            if (!n) return;
            if (n.textContent && (!n.children || !n.children.length)) out.push(n.textContent);
            for (const ch of n.children || []) walk(ch);
          };
          walk(root);
          return out;
        };
        console.log(JSON.stringify({
          limitedTexts: collect(answerEntry(limited, limited.attempts[0], null)),
          refusedTexts: collect(answerEntry(refused, refused.attempts[0], null)),
        }));
        """
        for lang, btn in [("en", "Continue with another provider"), ("es", "Continuar con otro proveedor")]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(btn, out["limitedTexts"])
            self.assertNotIn(btn, out["refusedTexts"])

    def test_plan_step_type_toggle_in_api_and_ui(self):
        from chorastra import ui_routes
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "chorastra.db")
            tid, _ = store.create_task(
                "plan", "ship",
                [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "a", "prompt_chars": 4}],
                meta={
                    "project": "demo",
                    "plan": {
                        "pasos": [{"n": 1, "ejecutor": "fake", "tipo": "text", "tarea": "Check app.py", "valido": True, "motivo": None}],
                        "steps": [{"number": 1, "executor": "fake", "type": "text", "task": "Check app.py", "valid": True, "reason": None}],
                        "riesgos": None,
                    },
                },
            )
            sent = {}

            class _H:
                def _store(self):
                    return store

                def _send(self, code, payload):
                    sent["code"] = code
                    sent["payload"] = payload

            ui_routes._post_plan_edit(_H(), {"task": tid, "step": 1, "type": "edit"}, None)
            self.assertEqual(sent["code"], 200)
            self.assertEqual(sent["payload"]["type"], "edit")
            meta = json.loads(store.task(tid)[0]["meta"])
            self.assertEqual(meta["plan"]["pasos"][0]["tipo"], "edit")
            self.assertEqual(meta["plan"]["steps"][0]["type"], "edit")
            with self.assertRaises(ValueError):
                ui_routes._post_plan_edit(_H(), {"task": tid, "step": 1, "type": "shell"}, None)

        from ui_js_harness import node_available, run_ui_v2_probe
        if node_available():
            probe = r"""
            (async () => {
              const posted = [];
              fetch = async (url, opt) => {
                if (String(url) === "/api/plan/edit") {
                  const body = JSON.parse(opt.body);
                  posted.push(body);
                  return { ok: true, status: 200, json: async () => ({ ok: true, task: body.task, step: body.step, text: "Check app.py", type: body.type }) };
                }
                return { ok: true, status: 200, json: async () => ({ seq: 0, providers: [], tasks: [], attempts: [], quotas: [], accounts: [], projects: ["demo"] }) };
              };
              const planTask = {
                id: "T-p1", kind: "plan", status: "completed", objective: "ship", created_at: 100,
                attempts: [{ id: "A-p1", provider: "fake", status: "succeeded", output: "" }],
                orq: { plan: { pasos: [{ n: 1, ejecutor: "fake", tipo: "edit", tarea: "Check app.py", valido: true }], riesgos: null } },
              };
              S = { tasks: [planTask], attempts: planTask.attempts, providers: [] };
              view = { kind: "chat", project: "demo", session: "s1" };
              const pl = planOf([planTask]);
              const node = planEntry(planTask, pl);
              const findBtn = n => {
                if (!n) return null;
                if (n.tagName === "BUTTON" && n.dataset && n.dataset.k === "T-p1:type:1") return n;
                for (const c of n.children || []) { const hit = findBtn(c); if (hit) return hit; }
                return null;
              };
              const btn = findBtn(node);
              await btn.onclick({ stopPropagation() {}, preventDefault() {} });
              console.log(JSON.stringify({ label: btn ? btn.textContent : null, posted }));
            })();
            """
            out = run_ui_v2_probe(probe, language="en")
            self.assertEqual(out["label"], "edit")
            self.assertEqual(out["posted"], [{"task": "T-p1", "step": 1, "type": "text"}])

    def test_ui_chat_syntax_clean(self):
        for name in ("ui_core.js", "ui_chat.js", "ui_modes.js", "ui_panels.js"):
            path = Path(ui.__file__).with_name(name)
            res = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, f"{name}: {res.stderr}")


if __name__ == "__main__":
    unittest.main()
