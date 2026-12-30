"""The page of the app: what it has, what it must not have, and how it looks and reads in every sky."""
import re
import subprocess
import unittest
from html.parser import HTMLParser

from tests.support_pages import CLASSIC, FILES, MD_JS, PAGE, PALETTE_JS, REVIEW_JS, V2_SCRIPTS, page
from tests.ui_js_harness import node_available

HTML = page(PAGE.read_text(encoding="utf-8"), "es")
JS = "\n".join(path.read_text(encoding="utf-8") for path in V2_SCRIPTS)


def _contrast_ratio(hex_a: str, hex_b: str) -> float:
    def lum(h: str) -> float:
        h = h.lstrip("#")
        r, g, b = (int(h[i:i + 2], 16) / 255.0 for i in (0, 2, 4))
        lin = [c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4 for c in (r, g, b)]
        return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]

    la, lb = lum(hex_a), lum(hex_b)
    hi, lo = max(la, lb), min(la, lb)
    return (hi + 0.05) / (lo + 0.05)


class TestPage(unittest.TestCase):
    def test_the_approved_design(self):
        self.assertEqual(PAGE.name, "ui_v2.html")
        for token in ("--display: Gabriola", "--text: Candara", '"Cascadia Code"', '[data-sky="daylight"]', '[data-sky="brass"]'):
            self.assertIn(token, HTML)
        for copy in ("Chat nuevo", "Buscar en los chats", "Proyectos", "Ajustes", "Proyecto", "Panel", ">Chat<",
                     ">Plan<", ">Agente<", ">Auto<", "Cambios", "Cuotas", "terminado", "trabajando"):
            self.assertIn(copy, HTML)
        for key in ("approve_and_run", "review_changes", "stop_plan", "check_now", "who_proposes_plan",
                    "model_pref_choose_one", "auto_chat_desc", "switch_to_plan", "who_works", "instructions",
                    "knowledge", "listen"):
            self.assertIn(f'uiText("{key}"', JS)
        for key in ("apply_selection", "discard_copy"):
            self.assertIn(key, REVIEW_JS.read_text(encoding="utf-8"))
        self.assertIn("border-radius: var(--radius)", HTML)

    def test_everything_comes_from_the_app_and_no_html_is_injected(self):
        self.assertIsNone(re.search(r"https?://(?!www\.w3\.org/2000/svg)|@import|url\((?!#)", HTML + JS))
        scripts = re.findall(r"<script([^>]*)>", HTML)
        self.assertEqual(scripts, [' src="/ui_sky.js"', ' src="/messages.js"', ' src="/md.js"', ' src="/ui_core.js"',
                                   ' src="/ui_score.js"', ' src="/ui_chat.js"', ' src="/ui_modes.js"', ' src="/ui_panels.js"',
                                   ' src="/ui_project.js"', ' src="/ui_settings.js"', ' src="/ui_templates.js"', ' src="/ui_model_preferences.js"', ' src="/ui_compaction.js"', ' src="/ui_duel.js"', ' src="/ui_later.js"', ' src="/ui_drafts.js"', ' src="/ui_today.js"',
                                   ' src="/v2.js"',
                                   ' src="/review.js"', ' src="/palette.js"'])
        self.assertIsNone(re.search(r"<link(?! rel=\"icon\" href=\"/favicon.svg\")", HTML))
        self.assertNotIn("innerHTML", HTML + JS)
        self.assertNotIn("insertAdjacentHTML", JS)
        self.assertNotIn("eval(", JS)

    def test_nothing_moves_while_nothing_works(self):
        # Continuous motion exists only in rules active while something is working, and never with
        # reduced motion enabled; when idle, nothing moves.
        moving = re.search(r"@media \(prefers-reduced-motion: no-preference\) \{(.*?)\n  \}\n", HTML, re.S)
        self.assertIsNotNone(moving)
        rest = HTML.replace(moving.group(0), "")
        self.assertNotIn("@keyframes", rest)
        self.assertNotIn("animation", rest)
        for sel in re.findall(r"^\s*([^@{}\n][^{}\n]*?)\s*\{[^{}]*animation:", moving.group(1), re.M):
            self.assertTrue(".working" in sel or ".live" in sel, sel)
        self.assertIn('box.classList.toggle("working", working.length > 0)', JS)
        self.assertNotIn("requestAnimationFrame", JS)
        self.assertEqual(JS.count("setInterval("), 1)                 # the "N s" timer...
        self.assertIn("if (!live && tick) { clearInterval(tick); tick = null; }", JS)   # ...stops when idle
        self.assertIn("if (polling) { pollAgain = true; return; }", JS)       # single polling chain
        self.assertIn("if (document.hidden && !(notifyOn && busy())) return;", JS)  # hidden: no polling
        self.assertIn("if (my !== refreshSeq || c1 !== 200) return;", JS)  # stale response does not overwrite state
        self.assertIn('sessionStorage.removeItem("orqToken")', JS)
        self.assertIn("function keepFocus(", JS)

    def test_what_the_review_and_the_palette_use(self):
        for g in ("\nasync function api(", "\nasync function poll(", "\nfunction showErr("):
            self.assertIn(g, JS)

    def test_what_is_chosen_is_never_typed(self):
        # models, folder, and settings are chosen from controls: no text inputs for them
        self.assertNotIn('id="c-model"', HTML)
        self.assertIn("/api/dirs", JS)
        self.assertEqual(re.findall(r'<input type="(\w+)"', HTML), ["search", "file"])
        self.assertIn('run("plan-run", f ? { tarea: tid, folder: f } : { tarea: tid })', JS)

    def test_the_tools_are_inside_the_composer(self):
        # Context and Audit live inside the composer bar, not loose below it
        composer = HTML[HTML.index('<div class="composer" id="composer">'):HTML.index('<p class="hint" id="hint"')]
        for marca in ('id="contextPreview"', 'id="auditBtn"', 'id="auditControls"'):
            self.assertIn(marca, composer)
        self.assertNotIn("<details id=\"auditControls\"", HTML)
        self.assertNotIn('$("auditControls").open', JS)
        # Before/After copy buttons have custom styling (no browser default gray)
        self.assertIn(".proposal-copy button { margin-left: 5px; background: none;", HTML)
        # panel width stays constant across tabs and tabs stay on a single row
        self.assertNotIn(".panel.open.reviewing { width: clamp", HTML)
        self.assertIn(".tabs { display: flex; flex-wrap: nowrap;", HTML)

    def test_models_are_chosen_and_empty_layers_are_not_shown(self):
        self.assertIn('<select id="solveModel">', HTML)
        self.assertIn('<select id="auditModel">', HTML)
        self.assertIn("filter(([, n]) => n > 0)", JS)
        self.assertIn('.fold[aria-pressed="true"] svg { transform: rotate(180deg); }', HTML)

    def test_chats_projects_and_the_way_back(self):
        js = JS
        for s in ('function chatItems(', 'function projectItems(', 'function orchMenu(', 'function panelThreads(',
                  'chatState(p, s, "eliminado")', 'function backToChat(', 'uiText("back_to_chat")', 'data-tab="hilos"',
                  'uiText("pool_paid_opt")', 'uiText("pool_local_opt")', 'function modeGuide(', 'uiText("strata_tooltip")'):
            self.assertIn(s, js + HTML)
        self.assertIn('id="orchBtn"', HTML)
        self.assertIn('id="ctx"', HTML)

    def test_councils_settings_and_health(self):
        js, html = JS, HTML
        for x in ("function consilioEntry(", 'el("div", "cards")', 'uiText("best_answer")', 'core.onclick = () => openThreads(null)',
                  "function loadHealth(", 'uiText("settings_lead"', 'uiText("who_orchestrates")', 'uiText("if_out_of_quota")',
                  'uiText("turn_options")', 'b.onclick = () => lastChat(p) ? openChat(p, lastChat(p)) : openHome(p)'):
            self.assertIn(x, js)
        self.assertNotIn("¿Te sirve?", js)                       # no follow-up prompts under each answer
        self.assertNotIn('"Guardar los ajustes"', js)            # each setting is saved immediately on change
        for x in (".cards {", ".ocard", ".prow"):
            self.assertIn(x, html)

    def test_comparison_opens_in_the_existing_side_panel(self):
        self.assertNotIn('id="answerDialog"', HTML)
        self.assertIn("grid-template-columns: minmax(0, 1fr)", HTML)
        self.assertIn('openComparison(tid) { openPanel("cambios", tid)', JS)
        self.assertIn('Review?.mount(p, tid,', JS)

    def test_plan_step_controls_stay_on_single_line_css(self):
        style = re.search(r"<style>(.*?)</style>", HTML, re.S).group(1)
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

    def test_compact_settings_and_composer_keep_readable_labels(self):
        shell = (FILES / "ui_v2.html").read_text(encoding="utf-8")
        settings = (FILES / "ui_settings.js").read_text(encoding="utf-8")
        self.assertIn("@container center (max-width:", shell)
        self.assertIn('class="mode-pick"', shell)
        self.assertIn('class="bar-tools"', shell)
        self.assertNotIn(".bar .sel > .k { display: none;", shell)
        self.assertIn('el("details", "test-editor")', settings)
        self.assertIn('uiText("project_test_outcome"', settings)

    def test_panel_headings_and_palette_focus(self):
        shell = (FILES / "ui_v2.html").read_text(encoding="utf-8")
        panels = (FILES / "ui_panels.js").read_text(encoding="utf-8")
        palette = (FILES / "ui_palette.js").read_text(encoding="utf-8")
        self.assertIn('<h2>{{shortcuts}}</h2>', shell)
        for key in ("context", "threads", "no_plan", "proposed_changes", "quotas"):
            self.assertIn(f'el("h2", null, uiText("{key}"))', panels)
        self.assertRegex(palette, r"#chorastra-palette :focus-visible \{\s*outline: 2px ")
        self.assertIn("option.textContent = command.title", palette)
        self.assertNotIn('"pal-id"', palette)

    def test_wcag_aa_contrast_in_every_sky_and_classic_idle(self):
        v2_html = (FILES / "ui_v2.html").read_text(encoding="utf-8")
        for sky in ("cyanotype", "daylight", "brass"):
            block = re.search(rf'\[data-sky="{sky}"\] \{{(.*?)\n  \}}', v2_html, re.S)
            self.assertIsNotNone(block, sky)
            colors = dict(re.findall(r"(--[a-z0-9-]+):\s*(#[0-9a-f]{6})\b", block.group(1)))
            texts = ("--ink", "--muted", "--faint", "--star", "--live", "--ok", "--bad", *(f"--v{n}" for n in range(1, 8)))
            for text in texts:
                for bg in ("--ground", "--side", "--surface", "--menu"):
                    ratio = _contrast_ratio(colors[text], colors[bg])
                    self.assertGreaterEqual(ratio, 4.5, f"{sky}: {text} on {bg} is {ratio:.2f}")
            for on in ("--accent", "--accent-2"):
                self.assertGreaterEqual(_contrast_ratio(colors["--on-accent"], colors[on]), 4.5, f"{sky}: {on}")

        classic_html = (FILES / "ui_page.html").read_text(encoding="utf-8")
        m2 = re.search(r"--idle:\s*(#[0-9a-fA-F]{6})", classic_html)
        self.assertIsNotNone(m2)
        idle = m2.group(1)
        for bg in ("#0e1621", "#121c28", "#172332"):
            ratio = _contrast_ratio(idle, bg)
            self.assertGreaterEqual(ratio, 4.5, f"--idle {idle} vs {bg} contrast {ratio:.2f} < 4.5")

    def test_accessibility_and_ui_landmarks(self):
        v2_html = (FILES / "ui_v2.html").read_text(encoding="utf-8")

        class MarkupInspector(HTMLParser):
            def __init__(self):
                super().__init__()
                self.by_id = {}
                self.skip_hrefs = []
                self.aria_controls = set()

            def handle_starttag(self, tag, attrs):
                d = {k: v for k, v in attrs}
                if "id" in d:
                    self.by_id[d["id"]] = (tag, d)
                if d.get("class") == "skip" and "href" in d:
                    self.skip_hrefs.append(d["href"])
                if "aria-controls" in d:
                    self.aria_controls.add(d["aria-controls"])

        insp = MarkupInspector()
        insp.feed(v2_html)

        # Structural ARIA and landmark checks on parsed HTML
        self.assertEqual(insp.by_id["sky"][1].get("role"), "group")
        self.assertEqual(insp.by_id["keys"][1].get("role"), "dialog")
        self.assertEqual(insp.by_id["keys"][1].get("aria-modal"), "true")
        self.assertIn("keysClose", insp.by_id)
        self.assertEqual(insp.by_id["gate"][1].get("role"), "alertdialog")
        self.assertEqual(insp.by_id["gate"][1].get("aria-modal"), "true")
        self.assertEqual(insp.by_id["log"][1].get("role"), "log")
        self.assertEqual(insp.by_id["log"][1].get("aria-live"), "polite")
        self.assertIn("#main", insp.skip_hrefs)
        self.assertIn("pbody", insp.aria_controls)
        self.assertIn("aria-pressed", insp.by_id["fold"][1])
        self.assertTrue(insp.by_id["fold"][1].get("aria-label"))
        self.assertTrue(insp.by_id["palBtn"][1].get("aria-label"))
        self.assertTrue(insp.by_id["dials"][1].get("aria-label"))

        # Focus-ring and wrapping CSS rules (whitespace-normalized)
        flat_css = " ".join(v2_html.split())
        for rule in (".find:focus-within", ".clist li:focus-visible", ".score .voice:focus-visible",
                     ":focus-visible { outline: 2px solid var(--star);", ".set > .seg { justify-self: start; flex-wrap: wrap;"):
            self.assertIn(rule, flat_css)

    @unittest.skipUnless(node_available(), "Node.js is required")
    def test_every_script_is_valid(self):
        for path in (*V2_SCRIPTS, REVIEW_JS, PALETTE_JS, MD_JS):
            with self.subTest(path.name):
                done = subprocess.run(["node", "--check", str(path)], capture_output=True, text=True)
                self.assertEqual(done.returncode, 0, done.stderr)
        inside = re.search(r"<script>(.*?)</script>", CLASSIC.read_text(encoding="utf-8"), re.S)[1]
        done = subprocess.run(["node", "--check", "-"], input=inside, capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_the_classic_console_uses_the_same_review(self):
        classic, review = CLASSIC.read_text(encoding="utf-8"), REVIEW_JS.read_text(encoding="utf-8")
        self.assertNotIn(".innerHTML =", classic)
        self.assertNotIn("innerHTML", review)
        self.assertIn("window.Review", review)
        for used in ('<script src="/review.js"></script>', "Review.open", "Review.agentForm", 'agent: "kind_agent"'):
            self.assertIn(used, classic)

    def test_the_classic_console_comes_from_the_app(self):
        classic = CLASSIC.read_text(encoding="utf-8")
        for pane in ('id="p-proj"', 'id="p-chat"', 'id="p-net"', 'id="p-quota"', 'id="status"'):
            self.assertIn(pane, classic)
        self.assertIsNone(re.search(r"https?://|@import|url\(|<script[^>]+src=(?!\"/(?:review|md|palette|messages)\.js\")|<link(?! rel=\"icon\" href=\"/favicon.svg\")", classic))
        self.assertNotIn(".innerHTML =", classic)                     # data is inserted as text, never raw HTML
        self.assertIn('<details id="c-pick">', classic)               # model picker folded onto a single line

    def test_the_classic_console_moves_only_while_something_works(self):
        classic = CLASSIC.read_text(encoding="utf-8")
        self.assertEqual(classic.count("requestAnimationFrame("), 1)    # single frame-scheduling site...
        self.assertIn("if (animating && !document.hidden && !anim) anim = requestAnimationFrame", classic)  # ...and guarded
        self.assertEqual(classic.count("setInterval("), 1)              # "thinking..." timer stops when idle
        self.assertIn("if (!live.length && tick) { clearInterval(tick)", classic)
        self.assertNotIn("@keyframes", classic)                        # no permanent CSS animations

    def test_the_classic_console_asks_once_at_a_time(self):
        classic = CLASSIC.read_text(encoding="utf-8")
        self.assertIn("if (polling) { pollAgain = true; return; }", classic)     # single polling chain
        self.assertIn("if (document.hidden && !(notifyOn && busy())) return;", classic)  # hidden tab: no polling unless a notification is pending
        self.assertIn("if (my !== refreshSeq || c1 !== 200) return;", classic)   # stale response does not overwrite state
        self.assertIn('sessionStorage.removeItem("orqToken")', classic)          # token from another run
        self.assertIn("function keepFocus(", classic)                             # keyboard keeps focus


if __name__ == "__main__":
    unittest.main()
