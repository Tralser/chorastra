"""Token usage. No live service calls: arguments, local database, and routing with simulated providers."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from support_env import LOCAL_MODELS, config_with_local_models

from chorastra import adapters as ad  # noqa: E402
from chorastra import consumo  # noqa: E402
from chorastra.policy import DEFAULT_CONFIG  # noqa: E402
from chorastra.store import Store  # noqa: E402


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.store = Store(self.home / "chorastra.db")

    def tearDown(self):
        self.tmp.cleanup()

    def real(self, provider, input_total, prompt_chars=40, kind="ask", meta=None, output=10, reasoning=0):
        """Finished real attempt with the usage the client would report."""
        tid, (aid,) = self.store.create_task(kind, "p", [{"provider": provider, "simulated": False,
                                                          "prompt_chars": prompt_chars}], meta=meta or {})
        self.assertTrue(self.store.claim(aid))
        self.store.attempt_finish(aid, "succeeded", output="r", usage={
            "input_total": input_total, "input_cached": 0, "output": output, "reasoning": reasoning})
        return tid


class TestClaudeLean(unittest.TestCase):
    def setUp(self):
        self.enterContext(mock.patch.object(ad, "native_exe", side_effect=lambda name: name))

    def test_lean_by_default_adds_flags_and_env(self):
        spec = ad.Claude().spec("hola", "sonnet", effort="low")
        self.assertIn("--disable-slash-commands", spec.argv)
        self.assertIn("--exclude-dynamic-system-prompt-sections", spec.argv)
        self.assertNotIn("--system-prompt", spec.argv)
        self.assertEqual(spec.argv[spec.argv.index("--tools") + 1], "")      # still without tools
        for k, v in consumo.CLAUDE_LEAN_ENV.items():
            self.assertEqual(spec.env[k], v)

    def test_custom_system_prompt_replaces_dynamic_flag(self):
        c = ad.Claude()
        c.system_prompt = "Responde solo con el contexto adjunto."
        argv = c.spec("hola", None).argv
        self.assertEqual(argv[argv.index("--system-prompt") + 1], "Responde solo con el contexto adjunto.")
        self.assertNotIn("--exclude-dynamic-system-prompt-sections", argv)   # the CLI ignores it with a custom prompt

    def test_lean_can_be_turned_off_by_config(self):
        reg = ad.registry({"claude_lean": False})
        spec = reg["claude"].spec("hola", None)
        self.assertNotIn("--disable-slash-commands", spec.argv)
        self.assertNotIn("CLAUDE_CODE_DISABLE_CLAUDE_MDS", spec.env)
        reg = ad.registry({"claude_system_prompt": "x"})
        self.assertTrue(reg["claude"].lean)
        self.assertEqual(reg["claude"].system_prompt, "x")
        self.assertIsNone(ad.registry({})["claude"].system_prompt)

    def test_child_env_keeps_lean_flags_but_strips_other_claude_vars(self):
        from chorastra.guard import child_env
        env = child_env({"CLAUDE_CODE_DISABLE_CLAUDE_MDS": "1", "CLAUDECODE": "1",
                         "CLAUDE_CODE_OAUTH_TOKEN": "x", "PATH": "p"}, "T-1", "A-1")
        self.assertEqual(env["CLAUDE_CODE_DISABLE_CLAUDE_MDS"], "1")
        self.assertNotIn("CLAUDECODE", env)
        self.assertNotIn("CLAUDE_CODE_OAUTH_TOKEN", env)


class TestCodexLean(unittest.TestCase):
    def setUp(self):
        self.enterContext(mock.patch.object(ad, "native_exe", side_effect=lambda name: name))

    def test_new_exec_skips_repo_agents_md(self):
        argv = ad.Codex().spec("hola", None, effort="low").argv
        self.assertIn("project_doc_max_bytes=0", argv)
        self.assertEqual(argv[argv.index("project_doc_max_bytes=0") - 1], "-c")
        self.assertIn("read-only", argv)                                        # still read-only

    def test_lean_drops_unused_features_keeps_shell_and_images(self):
        argv = ad.Codex().spec("hola", None, effort="low").argv
        for f in ("plugins", "apps", "tool_suggest", "sleep_tool"):
            self.assertEqual(argv[argv.index(f) - 1], "--disable")
        for c in ("agents.enabled=false", "skills.bundled.enabled=false", "skills.include_instructions=false"):
            self.assertEqual(argv[argv.index(c) - 1], "-c")
        self.assertNotIn("shell_tool", argv)
        self.assertNotIn("view_image", argv)
        self.assertEqual(argv[-1], "-")                                          # prompt is still passed via stdin
        self.assertNotIn("agents.enabled=false", ad.registry({"codex_lean": False})["codex"].spec("h", None).argv)
        self.assertIn("agents.enabled=false", ad.registry({"local_models": LOCAL_MODELS})["codex"].spec("h", None).argv)


class TestGrouping(unittest.TestCase):
    def test_numbered_single_call(self):
        p = consumo.group_questions(["¿A?", "  ", "¿B?", "¿C?"])
        self.assertIn("1. ¿A?", p)
        self.assertIn("2. ¿B?", p)
        self.assertIn("3. ¿C?", p)
        self.assertIn("separately", p)

    def test_single_question_is_unchanged(self):
        self.assertEqual(consumo.group_questions(["¿A?"]), "¿A?")


class TestMeasure(Base):
    def test_estimate_uses_measured_fixed_cost_and_never_invents(self):
        self.assertIsNone(consumo.estimate(self.store, ad.Antigravity(), 400)["total"])   # unmeasured
        for i in (12000, 12400, 12800):
            self.real("agy", i + 10)                                            # 40 characters = 10 tokens
        e = consumo.estimate(self.store, ad.Antigravity(), 4000)
        self.assertEqual((e["fixed"], e["prompt"], e["total"], e["fixed_n"]), (12400, 1000, 13400, 3))
        local = consumo.estimate(self.store, ad.registry({"local_models": LOCAL_MODELS})["ollama"], 400)
        self.assertEqual((local["fixed"], local["total"], local["commercial"]), (0, 100, False))
        self.assertIn("~13,400", consumo.render_estimate([e, local], {"language": "en"}))
        self.assertIn("~13.400", consumo.render_estimate([e, local], {"language": "es"}))

    def test_por_modo_splits_chat_and_sums_real_usage(self):
        self.real("agy", 12000, output=100, reasoning=80)
        self.real("agy", 14000, output=300, reasoning=200)
        self.real("agy", 19000, meta={"session": "s", "project": "p"})
        self.real("ollama", 50, kind="council")
        rows = {(r["mode"], r["provider"]): r for r in consumo.por_modo(self.store)}
        self.assertEqual(rows[("consulta", "agy")]["n"], 2)
        self.assertEqual(rows[("consulta", "agy")]["input_sum"], 26000)
        self.assertEqual(rows[("consulta", "agy")]["input_median"], 13000)
        self.assertEqual(rows[("consulta", "agy")]["reasoning_sum"], 280)
        self.assertEqual(rows[("chat", "agy")]["input_sum"], 19000)
        self.assertIn(("consilio", "ollama"), rows)
        self.assertIn("consulta", consumo.render_por_modo(list(rows.values()), {"language": "es"}))

    def test_fixed_cost_only_lean_regime_and_no_images(self):
        from chorastra.models import fixed_cost
        old = [self.real("claude", 5440, prompt_chars=40), self.real("claude", 5460, prompt_chars=40)]
        with self.store.tx() as c:                                    # before enabling lean mode
            c.execute("UPDATE attempts SET started_at=? WHERE task_id IN (?,?)",
                      (consumo.LEAN_SINCE["claude"] - 3600, *old))
        fc = fixed_cost(self.store, "claude")
        self.assertEqual((fc["tokens"], fc["regime"]), (5440, "anterior"))
        self.assertIn("antes del modo liviano", consumo.render_estimate([consumo.estimate(self.store, ad.Claude(), 40)], {"language": "es"}))
        self.real("claude", 2660, prompt_chars=84)
        img = self.real("claude", 3974, prompt_chars=152)
        with self.store.tx() as c:                                    # with image: not fixed cost
            c.execute("UPDATE tasks SET meta=? WHERE id=?", (json.dumps({"images": [{"path": "x.png"}]}), img))
        fc = fixed_cost(self.store, "claude")
        self.assertEqual((fc["tokens"], fc["n"], fc["regime"]), (2639, 1, "liviano"))
        self.assertIsNone(fixed_cost(self.store, "agy") and None)    # no data: None
        self.real("agy", 12400)
        self.assertIsNone(fixed_cost(self.store, "agy")["regime"])  # agy has no lean mode

    def test_por_modelo_only_available_and_unmeasured_still_listed(self):
        self.real("agy", 12000, prompt_chars=400, output=100, reasoning=80)
        self.real("agy", 14000, prompt_chars=400, meta={"session": "s", "project": "p"})
        self.real("ollama", 50)
        cfg = {"providers": {"opencode-free": {"enabled": False}},
               "model_defaults": {"agy": {"*": "gemini-x"}}}
        reg = dict(ad.registry({"local_models": LOCAL_MODELS}), fake=ad.Fake("fake"))
        rows = {r["provider"]: r for r in consumo.por_modelo(self.store, cfg, reg)}
        self.assertNotIn("fake", rows)              # simulated
        self.assertNotIn("opencode-free", rows)     # disabled
        self.assertEqual(rows["agy"]["model"], "gemini-x")
        self.assertEqual(rows["agy"]["n"], 2)
        self.assertEqual(rows["agy"]["fixed"], 12900)                  # median of (input - prompt/4)
        self.assertEqual(rows["agy"]["modes"], {"consulta": 1, "chat": 1})
        self.assertEqual(rows["ollama"]["fixed"], 0)
        self.assertEqual(rows["ollama"]["model"], "example-small")
        self.assertEqual(rows["codex"]["n"], 0)                         # available, unmeasured
        self.assertIsNone(rows["codex"]["fixed"])
        self.assertFalse(rows["gpt-oss"]["auto"])
        self.assertIn("sin datos", consumo.render_por_modelo(list(rows.values()), {"language": "es"}))


class TestRouteByFixedCost(Base):
    def cfg(self):
        cfg = json.loads(json.dumps(config_with_local_models(DEFAULT_CONFIG)))
        cfg["allow_commercial"] = cfg["auto_commercial"] = True
        cfg["providers"].update({n: {"enabled": True, "data": ["personal"]} for n in ("c1", "c2")})
        return cfg

    def test_same_quality_cheaper_fixed_cost_first_even_with_less_quota(self):
        from chorastra.router import route
        reg = {"c1": ad.Fake("c1", commercial=True), "c2": ad.Fake("c2", commercial=True)}
        self.real("c1", 12400)
        self.real("c2", 5500)
        self.store.observe_quota("c1", "available", "t", window="w", unit="%", remaining=90)
        self.store.observe_quota("c2", "available", "t", window="w", unit="%", remaining=40)
        from chorastra import messages
        chosen, why = route(self.store, self.cfg(), reg, "personal", n=2)
        self.assertEqual([x.name for x in chosen], ["c2", "c1"])
        self.assertTrue(any(messages.text("router_cost_fixed", self.cfg(), tokens=5490) in r for r in why), why)

    def test_unmeasured_cost_goes_after_measured_and_quota_breaks_ties(self):
        from chorastra import messages
        from chorastra.router import route
        reg = {"c1": ad.Fake("c1", commercial=True), "c2": ad.Fake("c2", commercial=True)}
        self.real("c1", 12400)
        chosen, why = route(self.store, self.cfg(), reg, "personal", n=2)
        self.assertEqual([x.name for x in chosen], ["c1", "c2"])
        self.assertTrue(any("c2" in r and messages.text("router_cost_unmeasured", self.cfg()) in r for r in why), why)

    def test_prefer_commercial_does_not_crash(self):
        from chorastra.router import route
        cfg = self.cfg()
        reg = {"c1": ad.Fake("c1", commercial=True), "ollama": ad.registry({"local_models": LOCAL_MODELS})["ollama"]}
        chosen, _ = route(self.store, cfg, reg, "personal", n=2, prefer="commercial")
        self.assertEqual([x.name for x in chosen], ["c1"])


class TestCli(Base):
    def run_cli(self, *args):
        env = dict(os.environ, CHORASTRA_HOME=str(self.home / "cli"))
        return subprocess.run([sys.executable, "-B", "-m", "chorastra", *args], cwd=ROOT, env=env,
                              capture_output=True, text=True, encoding="utf-8")

    def test_estimate_only_sends_nothing(self):
        p = self.run_cli("ask", "hola", "-p", "fake", "--estimar")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertNotIn("eco:", p.stdout)
        db = Store(self.home / "cli" / "chorastra.db")
        self.assertEqual(db.query("SELECT count(*) n FROM tasks")[0]["n"], 0)

    def test_grouped_questions_go_in_one_attempt(self):
        p = self.run_cli("ask", "¿A?", "--y", "¿B?", "-p", "fake")
        self.assertEqual(p.returncode, 0, p.stderr)
        db = Store(self.home / "cli" / "chorastra.db")
        self.assertEqual(db.query("SELECT count(*) n FROM attempts")[0]["n"], 1)
        self.assertIn("2. ¿B?", db.query("SELECT objective FROM tasks")[0]["objective"])

    def test_consumo_command(self):
        p = self.run_cli("consumo", "--json")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(json.loads(p.stdout), [])


if __name__ == "__main__":
    unittest.main()


class TestPoda(unittest.TestCase):
    """Excluded from auto mode without measured advantage; config.json can re-enable them."""
    def test_auto_off_defaults_and_override(self):
        from chorastra.policy import in_auto
        self.assertFalse(in_auto({}, "gpt-oss"))
        self.assertFalse(in_auto({}, "agy-claude"))
        self.assertTrue(in_auto({}, "qwen-4b"))
        self.assertTrue(in_auto({"providers": {"gpt-oss": {"auto": True}}}, "gpt-oss"))
        self.assertNotIn("qwen-iq3", ad.registry({"local_models": LOCAL_MODELS}))


class TestRelevoCorto(unittest.TestCase):
    """Handoff evidence shows id and headline only; full text is retrieved via `note show`."""
    def test_evidence_headline_only(self):
        import tempfile
        from chorastra.handoff import headline, render
        self.assertEqual(headline("C4: intento relevado a agy real"), "C4: intento relevado a agy real")
        self.assertEqual(headline("Canario de escritura (solo cwd): Codex bloqueado. Más detalle"),
                         "Canario de escritura (solo cwd)")
        self.assertTrue(headline("x" * 200).endswith("…"))
        self.assertLessEqual(len(headline("x" * 200)), 90)
        with tempfile.TemporaryDirectory() as d:
            store = Store(Path(d) / "s.db")
            store.add_note("evidence", "Prueba larga: " + "detalle " * 40, ref="bench/x.json")
            store.add_note("next", "Siguiente paso: completo y sin recortar")
            text = render(store, ROOT)
        self.assertIn("Prueba larga", text)
        self.assertNotIn("detalle detalle", text)
        self.assertNotIn("bench/x.json", text)
        self.assertIn("Siguiente paso: completo y sin recortar", text)
