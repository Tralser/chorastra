"""What the scripts of the page do, run by Node.js with a page made for the test."""
import json
import re
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path

from tests.support_pages import REVIEW_JS, V2_SCRIPTS, browser_script, texts
from tests.ui_js_harness import node_available, run_ui_v2_probe

ROOT = Path(__file__).resolve().parents[1]
JS = "\n".join(path.read_text(encoding="utf-8") for path in V2_SCRIPTS)


@unittest.skipUnless(node_available(), "Node.js is required")
class TestAnswers(unittest.TestCase):
    def test_answer_el_and_copy_hide_only_uppercase_memoria_paren_lines(self):
        probe = r"""
        const text = [
          "Hello world.",
          "Memoria RAM: 16 GB",
          "- Memoria: usa 300 MB",
          "memoria(evidence): lowercase stays visible",
          "MEMORIA: missing paren stays visible",
          "MEMORIA(next): Run tests tomorrow",
          "MEMORIA(bad missing paren",
          "**MEMORIA(decision):** malformed marker",
          "- MEMORIA(rule) bullet marker",
          "```",
          "MEMORIA(next): keep inside code fence",
          "```",
          "Final sentence.",
        ].join("\n");
        const rendered = [];
        let copied = "";
        Md = { render(src) { rendered.push(src); return el("div", "md", src); } };
        navigator = { clipboard: { writeText: async v => { copied = v; } } };
        answerEl(text, false, "k1");
        copyAnswerText(text);
        console.log(JSON.stringify({ rendered: rendered[0] || "", copied }));
        """
        out = run_ui_v2_probe(probe, language="en")
        for label, body in (("rendered", out["rendered"]), ("copied", out["copied"])):
            with self.subTest(target=label):
                self.assertIn("Hello world.", body)
                self.assertIn("Memoria RAM: 16 GB", body)
                self.assertIn("- Memoria: usa 300 MB", body)
                self.assertIn("memoria(evidence): lowercase stays visible", body)
                self.assertIn("MEMORIA: missing paren stays visible", body)
                self.assertIn("Final sentence.", body)
                self.assertIn("MEMORIA(next): keep inside code fence", body)
                for hidden in (
                    "Run tests tomorrow",
                    "bad missing paren",
                    "malformed marker",
                    "bullet marker",
                ):
                    self.assertNotIn(hidden, body)

    def test_code_and_diff_are_folded_with_honest_counts(self):
        js = JS
        start = js.index("const openAnswerDetails")
        end = js.index("function openComparison", start)
        harness = browser_script("es") + r"""
const uiText = (key, values) => globalThis.chorastraLocale.text(key, values);
const assert = require("node:assert/strict");
function el(tag, cls, text) {
  return {tag, cls, text, dataset: {}, children: [], append(...items) { this.children.push(...items); }};
}
const window = {Md:true};
const Md = {render(text) {
  const code = {textContent:text, classList: {contains: k => k === "lang-diff" && text.startsWith("@@")},
    children: [], replaceChildren() { this.children = []; }, append(...items) { this.children.push(...items); }};
  const block = {querySelector: () => code, replaceWith(detail) { view.detail = detail; }};
  const view = {querySelectorAll: () => [block], code};
  return view;
}};
"""
        cases = r"""
const plain = answerEl("a\nb", false, "plain");
assert.equal(plain.detail.tag, "details");
assert.equal(plain.detail.open, false);
assert.equal(plain.detail.children[0].children[0], "Código · 2 líneas");
const patch = answerEl("@@\n--- a/x\n+++ b/x\n-quitar\n+agregar\n", false, "diff");
const summary = patch.detail.children[0];
assert.deepEqual(summary.children[1].children.map(n=>n.text), ["+1", "−1"]);
assert.deepEqual(patch.code.children.filter(n=>n.cls).map(n=>n.cls), ["diff-del", "diff-add"]);
patch.detail.open = true;
patch.detail.ontoggle();
assert.equal(answerEl("@@\n+agregar", false, "diff").detail.open, true);
assert.equal(answerEl("@@\n+agregar").detail, undefined);
const untagged = answerEl("--- a/x\n+++ b/x\n@@ -1 +1 @@\n--- quitado\n+++ agregado", false, "untagged");
assert.deepEqual(untagged.detail.children[0].children[1].children.map(n=>n.text), ["+1", "−1"]);
"""
        result = subprocess.run(["node"], input=harness + js[start:end] + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_answer_proposal_groups_before_and_after_and_counts_only_changed_lines(self):
        js = JS
        start = js.index("const openAnswerDetails")
        end = js.index("function answerEl", start)
        harness = browser_script("es") + r"""
const uiText = (key, values) => globalThis.chorastraLocale.text(key, values);
const assert = require("node:assert/strict");
function el(tag, cls, text) {
  return {tagName:tag.toUpperCase(), cls, textContent:text, children:[], dataset:{}, classList:{contains: name=>cls === name},
    append(...nodes) { this.children.push(...nodes); },
    querySelector(selector) { return selector === "pre code" ? this.children[0] : null; },
    replaceWith(card) { this.card = card; },
    remove() { this.removed = true; }
  };
}
const fenced = text => {
  const block = el("div", "codeblock");
  block.append(el("code", "", text));
  return block;
};
"""
        cases = r"""
const heading = el("h3", "", "CAMBIO: src/app.py");
const beforeLabel = el("p", "", "Antes:");
const before = fenced("import sys\nold()\n");
const afterLabel = el("p", "", "Después:");
const after = fenced("import sys\nnew()\nextra()\n");
const second = el("h3", "", "CAMBIO: src/app.py");
const secondBefore = fenced("antes()");
const secondAfter = fenced("despues()");
const fullHeading = el("h3", "", "ARCHIVO: tests/test_app.py");
const full = fenced("import unittest\n\n");
const other = fenced("ejemplo()");
const group = answerProposals({children:[heading, beforeLabel, before, afterLabel, after,
  second, beforeLabel, secondBefore, afterLabel, secondAfter, fullHeading, full, other]}, "turn");
assert.equal(heading.card, group);
assert.equal(group.open, false);
assert.deepEqual(group.children[0].children.filter(n=>n.tagName).slice(0,2).map(n=>n.textContent), ["2 archivos", "1 completo"]);
assert.equal(group.children[1].children.length, 2);
const [card, complete] = group.children[1].children;
assert.equal(card.open, false);
assert.equal(card.children[0].children[0].textContent, "src/app.py");
assert.deepEqual(card.children[0].children.find(n=>n.cls === "delta").children.map(n=>n.textContent), ["+3", "−2"]);
assert.deepEqual(card.children[2].children.map(n=>n.cls), ["", "diff-del", "diff-add", "diff-add"]);
assert.deepEqual(card.children[4].children.map(n=>n.cls), ["diff-del", "diff-add"]);
assert.deepEqual(complete.children[0].children.filter(n=>n.tagName).map(n=>n.textContent), ["tests/test_app.py", "Archivo completo · 2 líneas"]);
assert.equal(complete.children[1], full);
assert.ok([beforeLabel, before, afterLabel, after].every(n=>n.removed));
assert.equal(other.removed, undefined);
assert.equal(answerProposals({children:[heading, beforeLabel, before, other]}, "partial"), null);
"""
        result = subprocess.run(["node"], input=harness + js[start:end] + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_council_does_not_ask_again_about_a_discarded_answer(self):
        start = JS.index("function consilioEntry(")
        end = JS.index("function planEntry(", start)
        harness = browser_script("es") + '''
const uiText = (key, values) => globalThis.chorastraLocale.text(key, values);
const voiced = node => node;
const assert = require("node:assert/strict");
const LIVE = [], QUOTA = [];
function el(tag, cls, text) {
  return {tag, cls, text, dataset: {}, childNodes: [], append(...nodes) { this.childNodes.push(...nodes); }};
}
const entry = () => { const e = el("article"), body = el("div"); e.append(body); return [e, body]; };
const byLine = () => el("div");
const costSpan = () => el("span"), orqTitle = () => "", nice = n => n, tokens = () => 0;
const answerEl = t => el("p", "", t), ghostBtn = t => el("button", "", t);
const turnActs = () => null, memoEl = () => null;
'''
        cases = '''
const attempts = ["a", "b"].map(id => ({id, provider:id, status:"succeeded", output:"respuesta"}));
function collect(node) { return [node, ...node.childNodes.flatMap(collect)]; }
const nodes = consilioEntry({id:"T", attempts, orq:{attempt_verdicts:{a:{value:"rechazada"}}}});
assert.equal(collect(nodes).filter(n => n.text === "descartada").length, 1);
assert.equal(collect(nodes).filter(n => n.text === "Es la mejor").length, 1);
const rejected = consilioEntry({id:"T", attempts, orq:{attempt_verdicts:{a:{value:"rechazada"},b:{value:"rechazada"}}}});
assert.equal(collect(rejected).filter(n => n.text === "descartada").length, 2);
assert.equal(collect(rejected).filter(n => n.text === "Es la mejor" || n.cls === "chelp").length, 0);
const empty = {kind:"critique", status:"completed", attempts:[],
  orq:{automatic_audit:true, audit:{status:"pending"}}};
assert.deepEqual(turnEls(empty, 1, null, null), []);
'''
        turns = JS[JS.index("function turnEls("):JS.index("function answerEntry(")]
        result = subprocess.run(["node"], input=harness + turns + JS[start:end] + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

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


@unittest.skipUnless(node_available(), "Node.js is required")
class TestModes(unittest.TestCase):
    def test_plan_of_matches_handoffs_panel_and_council_card_actions(self):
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

    def test_an_audit_and_an_agent_offer_what_to_do_next(self):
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

    def test_the_verdict_line_and_the_noise_of_a_failure_are_not_repeated(self):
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

    def test_the_kind_of_a_plan_step_can_be_changed(self):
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



@unittest.skipUnless(node_available(), "Node.js is required")
class TestReview(unittest.TestCase):
    def test_review_mounts_one_collapsed_card_and_renders_unified_lines(self):
        js = REVIEW_JS.read_text(encoding="utf-8")
        harness = r"""
const assert = require("node:assert/strict");
class Element {
  constructor(tag, cls, text) {
    Object.assign(this, {tag, cls, textContent: text, children: [], attrs: {}, style: {setProperty() {}}});
    this.classList = {remove() {}};
  }
  append(...items) { this.children.push(...items); }
  appendChild(item) { this.append(item); }
  replaceChildren(...items) { this.children = items; }
  setAttribute(key, value) { this.attrs[key] = value; }
  querySelector() { return null; }
}
const el = (tag, cls, text) => new Element(tag, cls, text);
const window = {};
const document = {
  body: el("body"), head: el("head"), getElementById: () => null,
  createElement: el, createTextNode: text => text,
  createDocumentFragment: () => el("fragment"),
  addEventListener() {}, removeEventListener() {},
};
const file = {path:"app.py", plus:1, minus:1, hunks:[
  {id:0, header:"@@ -4,2 +4,2 @@", old_start:4, new_start:4,
   lines:[[" ", "import sys"], ["-", "old()"], ["+", "new()"]]}
]};
const api = async path => path.startsWith("/api/changes")
  ? [200, {files:[file]}] : [200, {live:false}];
const all = (root, pred) => root && typeof root === "object"
  ? [...(pred(root) ? [root] : []), ...root.children.flatMap(n => all(n, pred))] : [];
"""
        cases = r"""
(async () => {
  const host = el("div");
  window.Review.mount(host, "T-agent", false);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(document.body.children.length, 0);
  const [review] = host.children;
  assert.equal(review.attrs.role, undefined);
  const cards = all(review, n => n.cls === "rv-card");
  assert.equal(cards.length, 1);
  const [card] = cards;
  assert.equal(card.tag, "details");
  assert.equal(card.open, false);
  assert.deepEqual(card.children[0].children.slice(-2).map(n => n.textContent), ["+1", "−1"]);
  const lines = all(card, n => n.cls?.startsWith("rv-line "));
  assert.deepEqual(lines.map(n => n.cls), ["rv-line ctx", "rv-line del rv-chg", "rv-line add rv-chg"]);
  assert.deepEqual(lines.map(n => n.children[2].textContent), [" ", "−", "+"]);
  card.open = true;
  window.Review.mount(host, "T-agent", false);
  assert.equal(host.children[0], review);
  assert.equal(card.open, true);
})().catch(error => { console.error(error); process.exitCode = 1; });
"""
        result = subprocess.run(["node"], input=harness + js + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_review_js_verify_banner_and_undo_preview_behavior(self):
        en_cat = json.dumps(texts("en"), ensure_ascii=False)
        es_cat = json.dumps(texts("es"), ensure_ascii=False)
        js = REVIEW_JS.read_text(encoding="utf-8")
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
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        probe_file = Path(folder.name) / "review_probe.js"
        probe_file.write_text(full, encoding="utf-8")
        res = subprocess.run(["node", str(probe_file)], capture_output=True, text=True, encoding="utf-8", check=False)
        self.assertEqual(res.returncode, 0, res.stderr + res.stdout)
        self.assertIn("OK:en", res.stdout)
        self.assertIn("OK:es", res.stdout)


@unittest.skipUnless(node_available(), "Node.js is required")
class TestPanels(unittest.TestCase):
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

    def test_panel_context_renders_attached_turns_and_budget_selector(self):
        probe = r"""
        view = { kind: "chat", project: "demo", session: "s1" };
        scheduleContext = () => {};
        S = { notes: [], providers: [] };
        contextResult = {
          chars: 500,
          capas: { literales: 300, recuperados: 200 },
          memory_budget: 3000,
          layer_turns: { literal: ["T-10", "T-11"], retrieved: ["T-2"] },
          breakdown: [{ key: "history", chars: 500, tokens: 125, excluded: false, removable: true }],
          estimates: [],
        };
        const host = el("div");
        panelContext(host);
        const texts = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) texts.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        walk(host);
        console.log(JSON.stringify({ texts }));
        """
        for lang, summary_lbl, budget_lbl in [
            ("en", "Attached turns (2 verbatim, 1 retrieved)", "Notes budget"),
            ("es", "Turnos adjuntos (2 literales, 1 recuperados)", "Presupuesto de notas"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(summary_lbl, out["texts"])
            self.assertIn("T-10", out["texts"])
            self.assertIn("T-11", out["texts"])
            self.assertIn("T-2", out["texts"])
            self.assertIn(budget_lbl, out["texts"])

    def test_panel_context_renders_routing_explainer_and_savings_hint(self):
        probe = r"""
        view = { kind: "chat", project: "demo", session: "s1" };
        scheduleContext = () => {};
        S = { notes: [], providers: [{ name: "ollama", commercial: false }] };
        contextResult = {
          chars: 400,
          capas: { memoria: 400 },
          breakdown: [{ key: "memory", chars: 400, tokens: 100, excluded: false, removable: true }],
          estimates: [],
          routing: { ok: true, chosen: ["ollama"], reasons: ["ollama: local free", "claude: auto_commercial is off"] },
          savings_hint: { level: "light", suggest_local: true, suggest_budget: "economic", reason: "short_simple" },
        };
        const host = el("div");
        panelContext(host);
        const texts = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) texts.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        walk(host);
        console.log(JSON.stringify({ texts }));
        """
        for lang, routing_lbl, hint_lbl in [
            ("en", "Routing decision: Ollama", "Short question — consider a local model or Economic budget to save paid tokens."),
            ("es", "Decisión de enrutado: Ollama", "Pregunta breve — considera un modelo local o presupuesto Económico para ahorrar tokens."),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(routing_lbl, out["texts"])
            self.assertIn(hint_lbl, out["texts"])
            self.assertIn("claude: auto_commercial is off", out["texts"])

    def test_render_project_notes_filters_by_project_and_query(self):
        probe = r"""
        view = { kind: "chat", project: "demo", session: "s1" };
        S = {
          notes: [
            { id: 1, kind: "decision", text: "Keep stdlib only", project: "demo" },
            { id: 2, kind: "next", text: "Measure real session", project: "demo" },
            { id: 3, kind: "rule", text: "Private other project note", project: "other" },
            { id: 4, kind: "rule", text: "Global safety rule", project: "global" },
          ],
        };
        notesQuery = "";
        const host = el("div");
        renderProjectNotes(host);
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
        const allTexts = collect(host);
        notesQuery = "stdlib";
        const filtered = el("div");
        renderProjectNotes(filtered);
        const filteredTexts = collect(filtered);
        console.log(JSON.stringify({ allTexts, filteredTexts }));
        """
        for lang, title, close_lbl in [
            ("en", "Project notes", "Close"),
            ("es", "Notas del proyecto", "Cerrar"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(title, out["allTexts"])
            self.assertIn("Keep stdlib only", out["allTexts"])
            self.assertIn("Measure real session", out["allTexts"])
            self.assertIn("Global safety rule", out["allTexts"])
            self.assertNotIn("Private other project note", out["allTexts"])
            self.assertIn(close_lbl, out["allTexts"])
            self.assertIn("Keep stdlib only", out["filteredTexts"])
            self.assertNotIn("Measure real session", out["filteredTexts"])

    def test_the_figures_show_efficiency_and_saved_context(self):
        probe = r"""
        S = { seq: 1 };
        metricsDays = 7;
        metricsCache["7:1"] = {
          days: 7,
          quality: { real_tasks: 1, accepted: 1, rejected: 0, judged: 1, accept_rate_pct: 100, commercial_in_total: 10000, commercial_in_per_accepted: 10000, accepted_per_100k: 10 },
          balance: { local_calls: 0, paid_calls: 1, local_share_pct: 0 },
          context_savings: { tasks: 1, full_chars: 5000, sent_chars: 1000, saved_chars: 4000, saved_tokens_est: 1000 },
          providers: [], modes: [], fixed_costs: [],
        };
        const box = $("metricsBox");
        paintMetrics();
        const texts = [];
        const walk = n => {
          if (!n) return;
          if (n.textContent && (!n.children || !n.children.length)) texts.push(n.textContent);
          for (const ch of n.children || []) walk(ch);
        };
        walk(box);
        console.log(JSON.stringify({ texts }));
        """
        for lang, eff_lbl, ctx_lbl in [
            ("en", "Accepted / 100k", "Context saved"),
            ("es", "Aceptadas / 100k", "Contexto ahorrado"),
        ]:
            out = run_ui_v2_probe(probe, language=lang)
            self.assertIn(eff_lbl, out["texts"])
            self.assertIn(ctx_lbl, out["texts"])


@unittest.skipUnless(node_available(), "Node.js is required")
class TestSettings(unittest.TestCase):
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

    def test_the_first_steps_never_open_a_dialog_of_the_browser(self):
        probe = run_ui_v2_probe(r"""
view = { kind: "welcome", project: "demo" };
const w = welcomeEl();
const pf = projectFolderEl("demo");
console.log(JSON.stringify({
  welcomeClass: w.className,
  welcomeChildren: w.children.length,
  folderId: pf.id,
  folderProject: pf.dataset.project,
  confirmCalls: __getConfirmCalls(),
}));
""")
        self.assertEqual(probe["welcomeClass"], "wizard")
        self.assertGreaterEqual(probe["welcomeChildren"], 4)
        self.assertEqual(probe["folderId"], "projFolderBox")
        self.assertEqual(probe["folderProject"], "demo")
        self.assertEqual(probe["confirmCalls"], 0)

    def test_planetarium_shows_the_version_from_settings(self):
        version = tomllib.loads((ROOT / "rust" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        settings = {"version": version, "proveedores": [], "modos": [],
                    "permisos": {}, "orquestacion": {"cadena": [], "ejecutores": []}}
        result = run_ui_v2_probe(f"""
            view = {{ kind: "settings", project: "general" }};
            healthBusy = true;
            settingsCache.general = {json.dumps(settings)};
            const groups = settingsEl().querySelectorAll("div").filter(node => node.className === "set");
            const group = groups.find(group => group.children.some(item => item.textContent === uiText("settings_version")));
            const label = group.children.findIndex(item => item.textContent === uiText("settings_version"));
            console.log(JSON.stringify({{ version: group.children[label + 1].textContent }}));
        """)
        self.assertEqual(result["version"], version)


@unittest.skipUnless(node_available(), "Node.js is required")
class TestKeyboard(unittest.TestCase):
    def test_focus_stays_in_a_dialog_and_menus_follow_the_arrows(self):
        # Execute real ui_v2.js handlers for focus trap, menu keyboard nav, ctxMenu guards, and Escape dismissal
        result = run_ui_v2_probe(r"""
const box = document.createElement("div");
const b1 = document.createElement("button");
const b2 = document.createElement("button");
const b3 = document.createElement("button");
b2.disabled = true;
box.append(b1, b2, b3);

b3.focus();
let preventedTab = false;
trapFocus(box, { key: "Tab", shiftKey: false, preventDefault() { preventedTab = true; } });
const wrappedForward = document.activeElement === b1 && preventedTab;

let preventedShift = false;
trapFocus(box, { key: "Tab", shiftKey: true, preventDefault() { preventedShift = true; } });
const wrappedBackward = document.activeElement === b3 && preventedShift;

let preventedOther = false;
trapFocus(box, { key: "Enter", shiftKey: false, preventDefault() { preventedOther = true; } });
const ignoredNonTab = !preventedOther;

// menuKeyNav skips disabled items and supports ArrowDown/ArrowUp/Home/End
const menu = document.createElement("div");
fillMenu(menu, [{ label: "First", fn() {} }, { label: "Second", fn() {} }]);
const roleItems = menu.querySelectorAll("button").map(b => b.getAttribute("role"));
menu.children[0].focus();
menuKeyNav(menu, { key: "ArrowDown", preventDefault() {} });
const movedDown = document.activeElement === menu.children[1];
menuKeyNav(menu, { key: "Home", preventDefault() {} });
const movedHome = document.activeElement === menu.children[0];
menuKeyNav(menu, { key: "End", preventDefault() {} });
const movedEnd = document.activeElement === menu.children[1];
menuKeyNav(menu, { key: "ArrowUp", preventDefault() {} });
const movedUp = document.activeElement === menu.children[0];

// ctxMenu ignores empty items, opens with items, and Escape closes it restoring focus
const anchor = document.createElement("button");
anchor.focus();
$("ctx").hidden = true;
ctxMenu(anchor, []);
const stayedHiddenOnEmpty = $("ctx").hidden === true;

ctxMenu(anchor, [{ label: "Rename", fn() {} }]);
const openedWithItems = $("ctx").hidden === false && anchor.getAttribute("aria-expanded") === "true";
document.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {}, stopPropagation() {} });
const escapeClosedCtx = $("ctx").hidden === true && document.activeElement === anchor;

console.log(JSON.stringify({
  wrappedForward, wrappedBackward, ignoredNonTab,
  roleItems, movedDown, movedHome, movedEnd, movedUp,
  stayedHiddenOnEmpty, openedWithItems, escapeClosedCtx,
}));
""")
        self.assertTrue(result["wrappedForward"])
        self.assertTrue(result["wrappedBackward"])
        self.assertTrue(result["ignoredNonTab"])
        self.assertEqual(result["roleItems"], ["menuitem", "menuitem"])
        self.assertTrue(result["movedDown"])
        self.assertTrue(result["movedHome"])
        self.assertTrue(result["movedEnd"])
        self.assertTrue(result["movedUp"])
        self.assertTrue(result["stayedHiddenOnEmpty"])
        self.assertTrue(result["openedWithItems"])
        self.assertTrue(result["escapeClosedCtx"])


@unittest.skipUnless(node_available(), "Node.js is required")
class TestAuto(unittest.TestCase):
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


@unittest.skipUnless(node_available(), "Node.js is required")
class TestChats(unittest.TestCase):
    SCENE = """
        S = { providers: [], attempts: [], tasks: [], sessions: [] };
        sessions = [{ project: "p", session: "a", n: 1, last: 1 }, { project: "p", session: "b", n: 1, last: 1 }];
        const at = (kind, session, project = "p") => { view = { kind, project, session }; swapDraft(view); return $("prompt").value; };
    """

    def test_each_chat_keeps_its_own_draft(self):
        result = run_ui_v2_probe(self.SCENE + """
            const out = [];
            at("chat", "a"); $("prompt").value = "for a"; files = [{ sha: "1", name: "x" }];
            out.push(at("chat", "b"), files.length);
            $("prompt").value = "for b";
            out.push(at("chat", "a"), files.length, at("home"));
            $("prompt").value = "not sent yet";
            out.push(at("chat", "2026-12-23 10:00"), at("home", undefined, "q"), at("chat", "b"), hasDraft("p", "a"));
            sentDraft(); $("prompt").value = "";
            at("chat", "a"); out.push(at("chat", "b"), hasDraft("p", "b"));
            console.log(JSON.stringify(out));
        """)
        self.assertEqual(result, ["", 0, "for a", 1, "", "not sent yet", "", "for b", True, "", False])

    def test_searched_words_stand_out_with_or_without_accents(self):
        result = run_ui_v2_probe(self.SCENE + """
            const read = (text, q) => marked(text, q).children.map(n => n.tagName === "MARK" ? `[${n.textContent}]` : n.textContent ?? String(n));
            console.log(JSON.stringify([read("Mira Orión hoy", "orion"), read("nada", "orion")]));
        """)
        self.assertIn("[Orión]", result[0])
        self.assertNotIn("[", "".join(result[1]))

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
