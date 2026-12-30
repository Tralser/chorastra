"""First steps in the app: an empty chat offers modes to pick, and narrow windows open the sidebar as a drawer."""
import unittest

from tests.ui_js_harness import node_available, run_ui_v2_probe


@unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
class TestFirstSteps(unittest.TestCase):
    def test_a_card_picks_the_mode_and_keeps_what_was_typed(self):
        result = run_ui_v2_probe("""
            view = { kind: "chat", project: "general", session: "new" };
            const cards = starters().querySelectorAll("button"), out = [];
            for (const card of cards) { $("prompt").value = ""; card.click(); out.push([mode, $("prompt").value.length > 0]); }
            $("prompt").value = "mine"; cards[3].click();
            console.log(JSON.stringify({ out, kept: $("prompt").value, mode }));
        """)
        self.assertEqual(result["out"], [["chat", True], ["council", True], ["audit", True], ["plan", True],
                                         ["agente", True], ["agente", True]])
        self.assertEqual((result["kept"], result["mode"]), ("mine", "plan"))

    def test_opening_a_chat_closes_the_sidebar_drawer(self):
        result = run_ui_v2_probe("""
            view = { kind: "home", project: "general" };
            const states = [];
            showSide(true); states.push([document.body.classList.contains("side-open"), $("sideBtn").getAttribute("aria-expanded")]);
            openChat("general", "one"); states.push([document.body.classList.contains("side-open"), $("sideBtn").getAttribute("aria-expanded")]);
            console.log(JSON.stringify(states));
        """)
        self.assertEqual(result, [[True, "true"], [False, "false"]])


if __name__ == "__main__":
    unittest.main()
