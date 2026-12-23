"""Planetario v2 interface. The page is served at / and the classic console at /clasica; it is self-contained (CSP
'self'), without injected HTML or idle animations; the agent joins a chat via --session; and chat names
containing spaces and timestamps are also accepted by the action catalog."""
import json
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path

from chorastra import ui, ui_cmds
from chorastra.store import Store

ROOT = Path(__file__).resolve().parent.parent
PROVS = {"codex", "claude", "agy", "ollama"}


class Pagina(unittest.TestCase):
    from chorastra.messages import page
    html = page(ui.PAGE.read_text(encoding="utf-8"), "es")
    js = "\n".join(p.read_text(encoding="utf-8") for p in ui.V2_SCRIPTS)

    def test_es_la_maqueta_aprobada(self):
        self.assertEqual(ui.PAGE.name, "ui_v2.html")
        for token in ("--display: Gabriola", "--text: Candara", '"Cascadia Code"', '[data-sky="daylight"]', '[data-sky="brass"]'):
            self.assertIn(token, self.html)
        for copy in ("Chat nuevo", "Buscar en los chats", "Proyectos", "Ajustes", "Proyecto", "Panel", ">Chat<",
                     ">Plan<", ">Agente<", ">Auto<", "Cambios", "Cuotas", "terminado", "trabajando"):
            self.assertIn(copy, self.html)
        for key in ("approve_and_run", "review_changes", "stop_plan", "check_now", "who_proposes_plan",
                    "model_pref_choose_one", "auto_chat_desc", "switch_to_plan", "who_works", "instructions",
                    "knowledge", "listen"):
            self.assertIn(f'uiText("{key}"', self.js)
        for key in ("apply_selection", "discard_copy"):
            self.assertIn(key, ui.REVIEW_JS.read_text(encoding="utf-8"))
        self.assertIn("border-radius: var(--radius)", self.html)

    def test_autocontenida_y_sin_html_inyectado(self):
        self.assertIsNone(re.search(r"https?://(?!www\.w3\.org/2000/svg)|@import|url\((?!#)", self.html + self.js))
        scripts = re.findall(r"<script([^>]*)>", self.html)
        self.assertEqual(scripts, [' src="/ui_sky.js"', ' src="/messages.js"', ' src="/md.js"', ' src="/ui_core.js"',
                                   ' src="/ui_score.js"', ' src="/ui_chat.js"', ' src="/ui_modes.js"', ' src="/ui_panels.js"',
                                   ' src="/ui_project.js"', ' src="/ui_settings.js"', ' src="/ui_templates.js"', ' src="/ui_model_preferences.js"', ' src="/ui_compaction.js"', ' src="/ui_duel.js"', ' src="/ui_later.js"', ' src="/ui_drafts.js"', ' src="/ui_today.js"',
                                   ' src="/v2.js"',
                                   ' src="/review.js"', ' src="/palette.js"'])
        self.assertIsNone(re.search(r"<link(?! rel=\"icon\" href=\"/favicon.svg\")", self.html))
        self.assertNotIn("innerHTML", self.html + self.js)
        self.assertNotIn("insertAdjacentHTML", self.js)
        self.assertNotIn("eval(", self.js)

    def test_cero_animaciones_en_reposo(self):
        # Continuous motion exists only in rules active while something is working, and never with
        # reduced motion enabled; when idle, nothing moves.
        moving = re.search(r"@media \(prefers-reduced-motion: no-preference\) \{(.*?)\n  \}\n", self.html, re.S)
        self.assertIsNotNone(moving)
        rest = self.html.replace(moving.group(0), "")
        self.assertNotIn("@keyframes", rest)
        self.assertNotIn("animation", rest)
        for sel in re.findall(r"^\s*([^@{}\n][^{}\n]*?)\s*\{[^{}]*animation:", moving.group(1), re.M):
            self.assertTrue(".working" in sel or ".live" in sel, sel)
        self.assertIn('box.classList.toggle("working", working.length > 0)', self.js)
        self.assertNotIn("requestAnimationFrame", self.js)
        self.assertEqual(self.js.count("setInterval("), 1)                 # the "N s" timer...
        self.assertIn("if (!live && tick) { clearInterval(tick); tick = null; }", self.js)   # ...stops when idle
        self.assertIn("if (polling) { pollAgain = true; return; }", self.js)       # single polling chain
        self.assertIn("if (document.hidden && !(notifyOn && busy())) return;", self.js)  # hidden: no polling
        self.assertIn("if (my !== refreshSeq || c1 !== 200) return;", self.js)  # stale response does not overwrite state
        self.assertIn('sessionStorage.removeItem("orqToken")', self.js)
        self.assertIn("function keepFocus(", self.js)

    def test_globales_que_usan_revision_y_paleta(self):
        for g in ("\nasync function api(", "\nasync function poll(", "\nfunction showErr("):
            self.assertIn(g, self.js)

    def test_nada_que_se_elige_se_escribe(self):
        # models, folder, and settings are chosen from controls: no text inputs for them
        self.assertNotIn('id="c-model"', self.html)
        self.assertIn("/api/dirs", self.js)
        self.assertEqual(re.findall(r'<input type="(\w+)"', self.html), ["search", "file"])
        self.assertIn('run("plan-run", f ? { tarea: tid, folder: f } : { tarea: tid })', self.js)

    def test_herramientas_dentro_del_compositor(self):
        # Context and Audit live inside the composer bar, not loose below it
        composer = self.html[self.html.index('<div class="composer" id="composer">'):self.html.index('<p class="hint" id="hint"')]
        for marca in ('id="contextPreview"', 'id="auditBtn"', 'id="auditControls"'):
            self.assertIn(marca, composer)
        self.assertNotIn("<details id=\"auditControls\"", self.html)
        self.assertNotIn('$("auditControls").open', self.js)
        # Before/After copy buttons have custom styling (no browser default gray)
        self.assertIn(".proposal-copy button { margin-left: 5px; background: none;", self.html)
        # panel width stays constant across tabs and tabs stay on a single row
        self.assertNotIn(".panel.open.reviewing { width: clamp", self.html)
        self.assertIn(".tabs { display: flex; flex-wrap: nowrap;", self.html)

    def test_modelos_se_eligen_y_contexto_sin_capas_vacias(self):
        from chorastra import adapters as ad
        from support_env import LOCAL_MODELS
        reg = ad.registry({"local_models": LOCAL_MODELS})
        self.assertEqual(ad.model_options(reg["claude"]), ["sonnet", "opus", "haiku"])
        self.assertTrue(ad.model_options(reg["agy"]) and all(m.startswith("gemini-") for m in ad.model_options(reg["agy"])))
        self.assertTrue(all(m.startswith("claude-") for m in ad.model_options(reg["agy-claude"])))
        self.assertEqual(ad.model_options(reg["codex"]), [])        # chosen by its client
        self.assertEqual(ad.model_options(reg["ollama"]), [])       # the provider is already a model
        self.assertIn('<select id="solveModel">', self.html)
        self.assertIn('<select id="auditModel">', self.html)
        self.assertIn("filter(([, n]) => n > 0)", self.js)
        self.assertIn('.fold[aria-pressed="true"] svg { transform: rotate(180deg); }', self.html)

    def test_sintaxis(self):
        node = shutil.which("node")
        if not node:
            self.skipTest("node no está instalado")
        for path in (*ui.V2_SCRIPTS, ui.REVIEW_JS, ui.PALETTE_JS):
            r = subprocess.run([node, "--check", str(path)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, path.name + r.stderr)


class Catalogo(unittest.TestCase):
    def test_nombres_de_chat_con_hora(self):
        argv = ui_cmds.build("plan", {"objetivo": "x", "project": "chorastra", "session": "2026-12-17 09:30"}, PROVS)
        self.assertIn("--session=2026-12-17 09:30", argv)
        argv = ui_cmds.build("agente", {"carpeta": str(ROOT), "tarea_txt": "x", "provider": "agy", "proyecto": "chorastra",
                                        "session": "Diseño: v2"}, PROVS)
        self.assertIn("--session=Diseño: v2", argv)
        for bad in ("-x", " ", "a/b", "a\\b", "x" * 61, "a\tb"):
            with self.assertRaises(ValueError, msg=bad):
                ui_cmds.build("plan", {"objetivo": "x", "session": bad}, PROVS)


class Servidor(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.srv, url = ui.make_server(0, self.home)
        self.base, self.tok = url.split("/#")[0], self.srv.token
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self):
        self.srv.shutdown(); self.srv.server_close(); self.tmp.cleanup()

    def get(self, path, token=True):
        req = urllib.request.Request(self.base + path, headers={"X-Chorastra-Token": self.tok} if token else {})
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, r.headers.get("Content-Type"), r.read().decode("utf-8")

    def test_rutas(self):
        st, ct, body = self.get("/", token=False)
        self.assertEqual((st, ct.split(";")[0]), (200, "text/html"))
        self.assertIn('id="sky"', body)
        st, ct, body = self.get("/clasica", token=False)
        self.assertIn('id="p-proj"', body)
        st, ct, body = self.get("/ui_score.js", token=False)
        self.assertEqual((st, ct.split(";")[0]), (200, "text/javascript"))
        self.assertIn("function renderScore", body)
        st, ct, body = self.get("/v2.js", token=False)
        self.assertEqual((st, ct.split(";")[0]), (200, "text/javascript"))
        self.assertIn("bootAuth()", body)

    def test_plan_visible_en_el_chat(self):
        st = Store(self.home / "chorastra.db")
        tid, _ = st.create_task("plan", "Rediseñar", [{"provider": "fake", "model": None, "simulated": True,
                                                       "prompt_sha": "0" * 16, "prompt_chars": 1}],
                                meta={"data": "personal", "project": "p", "session": "2026-12-17 09:30"})
        plan = {"pasos": [{"n": 1, "ejecutor": "fake", "tarea": "maqueta", "valido": True, "motivo": None}]}
        st.set_meta(tid, "orquesta.plan", plan=plan, orquestador="fake")
        expected_plan = {"pasos": [{"n": 1, "ejecutor": "fake", "tarea": "maqueta", "valido": True, "motivo": None, "tipo": "text"}]}
        _, _, body = self.get("/api/session?project=p&session=" + urllib.request.quote("2026-12-17 09:30"))
        turn = json.loads(body)[0]
        self.assertEqual((turn["kind"], turn["orq"]["plan"], turn["orq"]["orquestador"]), ("plan", expected_plan, "fake"))
        _, _, body = self.get("/api/task/" + tid)
        self.assertEqual(json.loads(body)["task"]["meta"]["plan"], expected_plan)


class AgenteEnElChat(unittest.TestCase):
    def test_session_en_la_meta(self):
        sys.path.insert(0, str(ROOT / "tests"))
        from test_agent import FakeAgentAdapter, _git, _init_repo
        from chorastra import agent
        from chorastra.sessions import turns
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); repo, home = root / "repo", root / "home"
            home.mkdir(); _init_repo(repo)
            (repo / "README.md").write_text("hola\n", encoding="utf-8")
            _git(repo, "add", "-A"); _git(repo, "commit", "-m", "init")
            store = Store(home / "chorastra.db")
            cfg = {"providers": {"fake": {"enabled": True, "data": ["personal"]}}, "allow_commercial": False}
            tid = agent.run_agent(store, cfg, home, repo, "Crea hola.txt", "fake", adapter=FakeAgentAdapter(),
                                  proyecto="chorastra", session="2026-12-17 09:30")
            self.assertEqual([t["id"] for t in turns(store, "chorastra", "2026-12-17 09:30")], [tid])
            agent.workcopy.discard(agent.info_of(store, tid), home=home)
            sin = agent.run_agent(store, cfg, home, repo, "Otra", "fake", adapter=FakeAgentAdapter())
            meta = json.loads(store.task(sin)[0]["meta"])
            self.assertNotIn("session", meta)                     # without a session, as before
            agent.workcopy.discard(agent.info_of(store, sin), home=home)


if __name__ == "__main__":
    unittest.main()


class D44(unittest.TestCase):
    """Console windows, chat trash, local-only preference, and updated JS."""

    def test_sin_ventanas(self):
        from chorastra import no_windows as sw
        self.assertEqual(sw.flags(0), sw.NO_WINDOW)
        self.assertEqual(sw.flags(0x200), 0x200 | sw.NO_WINDOW)          # combined with any existing flags
        self.assertEqual(sw.flags(0x10), 0x10)                          # own console requested: left untouched
        self.assertEqual(sw.flags(0x8), 0x8)                            # detached process: left untouched
        if sys.platform == "win32":
            self.assertTrue(sw.instalar(forzar=True))
            self.assertTrue(sw.instalar(forzar=True))                   # installed only once
            r = subprocess.run([sys.executable, "-c", "print(7)"], capture_output=True, text=True)
            self.assertEqual(r.stdout.strip(), "7")                     # captured output is unchanged

    def test_archivar_y_papelera(self):
        from chorastra import projects
        from chorastra.policy import PolicyError
        with tempfile.TemporaryDirectory() as d:
            st = Store(Path(d) / "s.db")
            projects.fijar(st, "p", "a", True)
            projects.archivar(st, "p", "a", "eliminado")
            m = projects.meta_sesiones(st)[("p", "a")]
            self.assertEqual((m["estado"], m["pinned"]), ("eliminado", False))    # hidden from view, unpinned
            projects.archivar(st, "p", "a", None)
            self.assertIsNone(projects.meta_sesiones(st)[("p", "a")]["estado"])
            with self.assertRaises(PolicyError):
                projects.archivar(st, "p", "a", "borrado")

    def test_base_anterior_se_migra(self):
        from chorastra import projects
        with tempfile.TemporaryDirectory() as d:
            st = Store(Path(d) / "s.db")
            with st.tx() as c:                                          # legacy table schema before the state column was added
                c.execute("DROP TABLE IF EXISTS session_meta")
                c.execute("CREATE TABLE session_meta (project TEXT NOT NULL, session TEXT NOT NULL, title TEXT, "
                          "pinned INTEGER NOT NULL DEFAULT 0, updated_at REAL NOT NULL, PRIMARY KEY(project, session))")
                c.execute("INSERT INTO session_meta VALUES ('p', 'a', 't', 1, 0)")
            self.assertEqual(projects.meta_sesiones(st)[("p", "a")], {"title": "t", "pinned": True, "estado": None})

    def test_prefer_solo_con_auto(self):
        argv = ui.ask_argv({"prompt": "hola", "providers": ["auto"], "prefer": "local"})
        self.assertEqual(argv[argv.index("--prefer") + 1], "local")
        with self.assertRaises(ValueError):
            ui.ask_argv({"prompt": "hola", "providers": ["claude"], "prefer": "local"})
        with self.assertRaises(ValueError):
            ui.ask_argv({"prompt": "hola", "providers": ["auto"], "prefer": "x"})

    def test_js(self):
        js = Pagina.js
        for s in ('function chatItems(', 'function projectItems(', 'function orchMenu(', 'function panelThreads(',
                  'chatState(p, s, "eliminado")', 'function backToChat(', 'uiText("back_to_chat")', 'data-tab="hilos"',
                  'uiText("pool_paid_opt")', 'uiText("pool_local_opt")', 'function modeGuide(', 'uiText("strata_tooltip")'):
            self.assertIn(s, js + Pagina.html)
        self.assertIn('id="orchBtn"', Pagina.html)
        self.assertIn('id="ctx"', Pagina.html)


class ServidorD44(Servidor):
    def post(self, path, body):
        req = urllib.request.Request(self.base + path, data=json.dumps(body).encode(), method="POST",
                                     headers={"X-Chorastra-Token": self.tok, "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            with e:
                return e.code, json.loads(e.read())

    def test_rutas(self):        # inherited; only trash behavior is tested here
        pass

    def test_plan_visible_en_el_chat(self):
        pass

    def test_chat_a_la_papelera_y_de_vuelta(self):
        st = Store(self.home / "chorastra.db")
        st.create_task("ask", "hola", [{"provider": "fake", "model": None, "simulated": True, "prompt_sha": "0" * 16,
                                       "prompt_chars": 1}], meta={"data": "personal", "project": "p", "session": "s1"})
        code, r = self.post("/api/chat", {"project": "p", "session": "s1", "estado": "eliminado"})
        self.assertEqual((code, r["estado"]), (200, "eliminado"))
        rows = json.loads(self.get("/api/sessions")[2])
        self.assertEqual([x["estado"] for x in rows if x["session"] == "s1"], ["eliminado"])
        self.assertEqual(len(st.query("SELECT id FROM tasks")), 1)      # the task remains so spend tracking is preserved
        code, r = self.post("/api/chat", {"project": "p", "session": "s1", "estado": None})
        self.assertEqual((code, r["estado"]), (200, None))
        code, r = self.post("/api/chat", {"project": "p", "session": "s1", "estado": "x"})
        self.assertEqual(code, 400)


class D46(unittest.TestCase):
    def test_js(self):
        js, html = Pagina.js, Pagina.html
        for x in ("function consilioEntry(", 'el("div", "cards")', 'uiText("best_answer")', 'core.onclick = () => openThreads(null)',
                  "function loadHealth(", 'uiText("settings_lead"', 'uiText("who_orchestrates")', 'uiText("if_out_of_quota")',
                  'uiText("turn_options")', 'b.onclick = () => lastChat(p) ? openChat(p, lastChat(p)) : openHome(p)'):
            self.assertIn(x, js)
        self.assertNotIn("¿Te sirve?", js)                       # no follow-up prompts under each answer
        self.assertNotIn('"Guardar los ajustes"', js)            # each setting is saved immediately on change
        for x in (".cards {", ".ocard", ".prow"):
            self.assertIn(x, html)

    def test_consilio_no_vuelve_a_pedir_veredicto_sobre_una_respuesta_descartada(self):
        import shutil
        import subprocess
        node = shutil.which("node")
        if not node:
            self.skipTest("Node no instalado para la prueba de JavaScript")
        start = Pagina.js.index("function consilioEntry(")
        end = Pagina.js.index("function planEntry(", start)
        from chorastra import messages
        harness = messages.browser_script("es") + '''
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
        turns = Pagina.js[Pagina.js.index("function turnEls("):Pagina.js.index("function answerEntry(")]
        result = subprocess.run([node], input=harness + turns + Pagina.js[start:end] + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)


    def test_code_and_diff_are_folded_with_honest_counts(self):
        import shutil
        import subprocess
        node = shutil.which("node")
        if not node:
            self.skipTest("Node no instalado para la prueba de JavaScript")
        js = Pagina.js
        start = js.index("const openAnswerDetails")
        end = js.index("function openComparison", start)
        from chorastra import messages
        harness = messages.browser_script("es") + r"""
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
        result = subprocess.run([node], input=harness + js[start:end] + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_comparison_opens_in_the_existing_side_panel(self):
        self.assertNotIn('id="answerDialog"', Pagina.html)
        self.assertIn("grid-template-columns: minmax(0, 1fr)", Pagina.html)
        self.assertIn('openComparison(tid) { openPanel("cambios", tid)', Pagina.js)
        self.assertIn('Review?.mount(p, tid,', Pagina.js)

    def test_answer_proposal_groups_before_and_after_and_counts_only_changed_lines(self):
        node = shutil.which("node")
        if not node:
            self.skipTest("Node no instalado para la prueba de JavaScript")
        js = Pagina.js
        start = js.index("const openAnswerDetails")
        end = js.index("function answerEl", start)
        from chorastra import messages
        harness = messages.browser_script("es") + r"""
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
        result = subprocess.run([node], input=harness + js[start:end] + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_review_mounts_one_collapsed_card_and_renders_unified_lines(self):
        node = shutil.which("node")
        if not node:
            self.skipTest("Node no instalado para la prueba de JavaScript")
        js = ui.REVIEW_JS.read_text(encoding="utf-8")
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
        result = subprocess.run([node], input=harness + js + cases,
                                capture_output=True, text=True, encoding="utf-8", timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_plan_step_controls_stay_on_single_line_css(self):
        import re
        style = re.search(r"<style>(.*?)</style>", Pagina.html, re.S).group(1)
        rules = re.findall(r"([^{}]+)\{([^{}]+)\}", style)
        # Compute cascaded declarations matching `.steps .who` (specificity: `.steps .who` > `.who`).
        specific = {}
        generic = {}
        for sel, body in rules:
            sels = [s.strip() for s in sel.split(",")]
            decls = {}
            for item in body.split(";"):
                if ":" in item:
                    k, v = item.split(":", 1)
                    decls[k.strip().lower()] = v.strip().lower()
            if ".who" in sels:
                generic.update(decls)
            if ".steps .who" in sels:
                specific.update(decls)
        computed = {**generic, **specific}
        self.assertIn(computed.get("display"), ("inline-flex", "flex"),
                      f".steps .who inherits {computed.get('display')!r} from .who instead of single-row flex")
        self.assertEqual(computed.get("flex-wrap"), "nowrap")
        self.assertEqual(computed.get("white-space"), "nowrap")
        self.assertIn(computed.get("border-top"), ("0", "none"))
        self.assertIn(computed.get("padding"), ("0", "0px"))
