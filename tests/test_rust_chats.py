"""How a question inside a chat, or without naming who answers, reaches the model."""
from __future__ import annotations

from tests import support_expected  # first, because it settles the clock

import json
import shutil
import time
import unittest

from tests.example_data import Store, fingerprint, useful_turns
from tests.test_rust_ask import Sending
from tests.test_rust_commands import RUST

GARDEN = "¿Cómo riego el jardín en verano? Los tomates y las lechugas necesitan agua."


def add_turn(c, project, session, number, question, answer, *, at=None, **meta):
    """An answered turn. The times only have to grow."""
    status = meta.pop("status", "completed")
    provider = meta.pop("provider", "claude")
    seconds = meta.pop("seconds", 4.0)
    task, at = f"T-old-{session}-{number}", 1000 + number if at is None else at
    c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,'ask',?,?,?,?,?)",
              (task, question, status, at, at, json.dumps({"project": project, "session": session, **meta})))
    if answer is not None:
        c.execute("INSERT INTO attempts(id,task_id,provider,status,prompt_chars,started_at,ended_at,duration_s,output) VALUES(?,?,?,'succeeded',9,?,?,?,?)",
                  (f"A-old-{session}-{number}", task, provider, at, at + seconds, seconds, answer))
    return task


def talk(count, project="general", session="s", **every):
    """A chat of that many turns, some of them about the same subject."""
    def fill(home):
        with Store(home / "chorastra.db").tx() as c:
            for n in range(count):
                question = GARDEN if n == 1 else f"Pregunta {n}: ¿qué   hago\ncon el módulo {n}?" + " muy largo" * (n % 3 * 90)
                add_turn(c, project, session, n, question, f"\n  Respuesta v1.{n} al módulo. ¡Listo! Más.\u2028Y otra línea 🎵\n" + "detalle " * (n % 4 * 200), **every)
    return fill


def together(*steps):
    def fill(home):
        for step in steps:
            step(home)
    return fill


def project_files(home, name="general"):
    folder = home / "proyectos" / name
    (folder / "conocimiento" / ".hidden").mkdir(parents=True)
    (folder / "instrucciones.md").write_bytes("\r\nResponde en español.\r\nSin rodeos.\r\n\r\n".encode())
    (folder / "ficha.md").write_text("## Ahora\n- riego por goteo\n", encoding="utf-8")
    files = folder / "conocimiento"
    (files / "b.md").write_text("<!-- scope: src/*.py -->\nEl jardín se riega\nen verano por la noche.\n\nOtra cosa.\n\n" + "tomates y lechugas con agua " * 40 + "\n", encoding="utf-8")
    (files / "a.txt").write_bytes("Agua para tomates.\r\n\r\n\r\nNada que ver aquí.\r\n".encode())
    (files / "zeta.py").write_text("# tomates = agua\n" * 200, encoding="utf-8")
    (files / "raw.bin").write_bytes(b"\xff\xfe tomates agua")
    (files / ".oculto.md").write_text("tomates agua", encoding="utf-8")


def notes(project="general"):
    def fill(home):
        with Store(home / "chorastra.db").tx() as c:
            rows = [("objective", "Un huerto que se cuida solo", "", "active"), ("rule", "No usar pesticidas. " * 20, "norma", "active"),
                    ("decision", "Los tomates se riegan con agua de lluvia", "", "active"), ("decision", "La valla es verde", "", "active"),
                    ("blocker", "Falta la bomba", "a.py:3", "active"), ("next", "Comprar semillas " * 12, "", "active"), ("next", "Podar " * 200, "", "active"),
                    *(("evidence", f"El agua del jardín costó {n}", f"r{n}", "active") for n in range(6)), ("decision", "Sin confirmar", "", "proposed")]
            for kind, text, reference, state in rows:
                c.execute("INSERT INTO notes(project,kind,text,ref,state,created_at) VALUES(?,?,?,?,?,1)", (project, kind, text, reference, state))
            c.execute("INSERT INTO notes(project,kind,text,ref,state,created_at) VALUES('global','rule','Citar las fuentes','','active',1)")
    return fill


def branch(home):
    """A chat that starts from the third turn of another one."""
    talk(5, session="madre")(home)
    with Store(home / "chorastra.db").tx() as c:
        c.execute("INSERT INTO session_fork(project,session,parent,upto,include,created_at) VALUES('general','s','madre',1002,1,1)")
        add_turn(c, "general", "s", 9, "¿Y en la rama?", "Aquí también.")


def turns_that_do_not_count(home):
    with Store(home / "chorastra.db").tx() as c:
        add_turn(c, "general", "s", 1, "rechazada", "mala", verdict="rechazada")
        add_turn(c, "general", "s", 2, "fallida", "no", status="failed")
        add_turn(c, "general", "s", 3, "a medias", "vale", status="partial", provider="agy")
        add_turn(c, "general", "s", 4, "sin respuesta", None)
        add_turn(c, "general", "s", 5, "vacía", "  ")
        add_turn(c, "general", "otro", 6, "de otro chat", "no va")


def compaction(covered=4, target=500, data="personal", after=lambda home: None):
    """A summary that the user asked for."""
    def fill(home):
        talk(7, data=data)(home)
        store = Store(home / "chorastra.db")
        turns = useful_turns(store, "general", "s")
        about = {"upto": turns[covered - 1]["id"], "covered": covered, "target": target, "fingerprint": fingerprint(turns[:covered])}
        with store.tx() as c:
            c.execute("INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES('T-old-c','compaction','x','completed',1,1,?)",
                      (json.dumps({"compaction": about}),))
            c.execute("INSERT INTO attempts(id,task_id,provider,status,prompt_chars,started_at,ended_at,output) VALUES('A-old-c','T-old-c','mine','succeeded',1,1,2,?)",
                      ("<think>a\nb</think>\nSe habló del jardín.",))
            c.execute("INSERT INTO chat_compaction VALUES('general','s','T-old-c')")
        after(home)
    return fill


def change_a_turn(home):
    with Store(home / "chorastra.db").tx() as c:
        c.execute("UPDATE attempts SET output='otra' WHERE id='A-old-s-2'")


def verdicts(provider, good, bad, seconds=2.0):
    def fill(home):
        with Store(home / "chorastra.db").tx() as c:
            for n in range(good + bad):
                own = {"attempt_verdicts": {f"A-old-{provider}-{n}": {"value": "aceptada" if n < good else "rechazada"}}}
                whole = {"verdict": "aceptada" if n < good else "rechazada"}
                add_turn(c, "x", provider, n, "q", "a", at=time.time() - 60 + n, provider=provider, seconds=seconds + n, **(own if n % 2 else whole))
    return fill


@unittest.skipUnless(RUST.is_file(), "The Rust program is not built")
class TestChats(Sending):
    def chat(self, *more, before, prompt=GARDEN, provider="fake", language="en", config=None, **rest):
        return {"args": [prompt, "-p", provider, "--session", "s", *more], "before": before, "config": {"language": language, **(config or {})}, **rest}

    def test_the_history_fits_its_budget(self):
        lengths = [self.chat(before=talk(count), language="es" if count % 2 else "en") for count in (0, 1, 7, 8, 13)]
        budgets = [self.chat("--history-budget", name, before=talk(12)) for name in ("economic", "normal", "deep", "economico")]
        self.compare([
            *lengths, *budgets,
            self.chat(before=talk(9), config={"session_budget": "profundo"}),
            self.chat("--presupuesto=economico", before=talk(4), prompt="hola"),
            self.chat(before=branch), self.chat(before=turns_that_do_not_count),
        ])

    def test_a_summary_grows_with_the_chat(self):
        def asked_before(home):
            talk(8)(home)
            store = Store(home / "chorastra.db")
            _, trace = self.ask([str(RUST)], home, ["ask", "sigue", "-p", "fake", "--session", "s"])
            self.assertEqual(trace["code"], 0, trace["err"])
            shutil.rmtree(home / "runs")
            with store.tx() as c:                # only the summary that it made is left
                for table, column in (("events", "task_id"), ("attempts", "task_id"), ("tasks", "id")):
                    c.execute(f"DELETE FROM {table} WHERE {column} NOT LIKE 'T-old%'")
                for n in range(20, 26):
                    add_turn(c, "general", "s", n, f"nueva {n}", "Hecho. Sí" * n)

        def lost(home):                          # the turn it reached is not in the chat any more
            asked_before(home)
            with Store(home / "chorastra.db").tx() as c:
                c.execute("UPDATE session_summary SET upto='T-gone'")
        self.compare([self.chat(before=asked_before), self.chat("--history-budget", "deep", before=asked_before), self.chat(before=lost)])

    def test_a_requested_summary_is_used_while_it_holds(self):
        self.compare([
            self.chat(before=compaction()), self.chat("--json", before=compaction(covered=7), language="es"),
            self.chat(before=compaction(target=5)), self.chat(before=compaction(after=change_a_turn)),
            self.chat(before=compaction(), provider="claude"),
            self.chat(before=compaction(data="work"), provider="claude", code=2),
        ])

    def test_the_project_goes_along(self):
        everything = together(talk(3), project_files, notes())
        parts = ("instructions", "memory", "knowledge", "history", "files", "conocimiento")
        self.compare([
            self.chat(before=everything), self.chat(before=everything, language="es", provider="claude"), self.chat(before=everything, provider="agy"),
            *(self.chat("--exclude", part, before=everything) for part in parts),
            self.chat("--no-history", "--exclude=memoria", before=everything, provider="agy"),
            self.chat("--memory", "general", before=everything), self.chat("--memory", "general", "--exclude", "memory", before=everything, language="es"),
            self.chat(before=everything, prompt="agua", config={"knowledge_char_budget": 300}),
            self.chat(before=everything, config={"knowledge_char_budget": 300}), self.chat(before=everything, config={"knowledge_char_budget": 0}),
            self.chat(before=everything, prompt="¿tomates con agua?", config={"knowledge_char_budget": 90}, language="es"),
            self.chat(before=together(project_files, lambda home: (home / "permisos.json").write_text('{"general": {"memory_budget": 700}}'), notes())),
        ])

    def test_projects_have_their_own_folder_and_memory(self):
        named = "Mi huerto: año 2"
        self.compare([
            self.chat("--project", named, before=together(talk(2, project=named), lambda home: project_files(home, "Mi_huerto__año_2-27de1956"), notes(named))),
            self.chat("--project", "jardín", before=together(talk(2, project="jardín"), lambda home: project_files(home, "jardín"), notes("jardín"))),
            {"args": [GARDEN, "-p", "claude", "--memory"], "before": notes("chorastra")},
            {"args": [GARDEN, "-p", "agy", "--memory", "general"], "before": notes(), "config": {"language": "es", "memory_char_budget": 900}},
            {"args": ["-p", "claude", "--session", "s", "--repo", ".", "--", "--rare question"], "before": talk(1)},
            {"args": ["hola", "-p", "fake", "--session", "/s"], "code": 2},
            {"args": ["hola", "-p", "fake", "--session", "s", "--project", "a/b"], "code": 2},
        ])

    def test_the_best_one_is_chosen_without_naming_it(self):
        def auto(*more, prompt="hola", before=None, code=0, **config):
            return {"args": [prompt, "-p", "auto", *more], "config": config, "before": before, "local": True, "code": code}
        def without_costs(home):                 # then only what is left decides between two plans
            with Store(home / "chorastra.db").tx() as c:
                c.execute("DELETE FROM attempts")
        paid = {"auto_commercial": True}
        every = {"enabled": True, "data": ["personal", "public"]}
        self.compare([
            auto(), auto("--session", "s", before=together(talk(5), project_files, notes()), language="es"),
            auto("--data", "public", "--prefer", "local", **paid), auto(**paid), auto("--prefer=commercial", language="es", **paid),
            auto(prompt="x" * 25_000, **paid),
            auto(before=verdicts("mine", 1, 5), **paid), auto(before=verdicts("other", 3, 0)), auto("--prefer", "local", before=verdicts("claude", 4, 1), **paid),
            auto(before=together(verdicts("claude", 0, 6), verdicts("agy", 5, 0, 11.25)), language="es", **paid),
            auto(before=without_costs, **paid), auto("--data", "work", code=2), auto("--prefer", "commercial", code=2),
            auto(providers={"claude": every, "agy": {**every, "enabled": False}, "mine": {**every, "auto": False}, "other": {**every, "data": ["public"]}}, **paid),
        ])

    def test_a_plan_that_cannot_be_used_is_left_out(self):
        paid = {"args": ["hola", "-p", "auto"], "local": True}
        for mode in ("signed-out", "low"):
            self.compare([{**paid, "config": {"auto_commercial": True, "language": language}, "env": {"STUB_MODE": mode}} for language in ("en", "es")])

    def test_no_plan_is_read_when_none_can_be_chosen(self):
        _, trace = self.ask([str(RUST)], self.home(), ["ask", "hola", "-p", "auto"])
        self.assertEqual((trace["code"], trace["calls"]), (0, []), trace["err"])


if __name__ == "__main__":
    unittest.main()
