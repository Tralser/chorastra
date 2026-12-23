"""The Today page, safety copies, work that was cut short, questions already answered, and drafts. No provider is called."""
import contextlib
import io
import json
import os
import tempfile
import threading
import time
import unittest
import zipfile
from datetime import date, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from chorastra import asked, backup, keeper, later, projects, today
from chorastra.policy import PolicyError, database_path, load_config
from chorastra.runner import pid_alive, process_started
from chorastra.store import Store
from tests.ui_js_harness import node_available, run_ui_v2_probe

DAY = 86400


class Base(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        (self.home / "config.json").write_text(json.dumps({"language": "en"}), encoding="utf-8")
        self.cfg, self.store, self.now = load_config(self.home), Store(database_path(self.home)), time.time()

    def turn(self, text, *, kind="ask", project="web", session="s", answer="The answer.", provider="claude",
             attempt="succeeded", task="completed", age=0.0, **meta):
        tid, aids = self.store.create_task(kind, text, [{"provider": provider}], {"project": project, "session": session, **meta})
        at = self.now - age
        with self.store.tx() as c:
            c.execute("UPDATE attempts SET status=?, output=?, started_at=?, ended_at=? WHERE id=?",
                      (attempt, answer if attempt == "succeeded" else None, at, at, aids[0]))
            c.execute("UPDATE tasks SET status=?, created_at=?, updated_at=? WHERE id=?", (task, at, at, tid))
        return tid

    def kinds(self):
        return [(x["kind"], x["task"]) for x in today.waiting(self.store, self.now)]


class TestToday(Base):
    PLAN = {"plan": {"pasos": [{"n": 1, "valido": True}, {"n": 2, "valido": False}]}}

    def test_a_plan_waits_until_it_is_approved_dismissed_or_left_behind(self):
        tid = self.turn("Plan the trip", kind="plan", **self.PLAN)
        item = today.waiting(self.store, self.now)[0]
        self.assertEqual((item["kind"], item["task"], item["steps"], item["project"]), ("plan", tid, 1, "web"))
        self.turn("Something else in another chat", session="other")
        self.assertEqual(self.kinds(), [("plan", tid)])
        self.assertEqual(today.dismiss(self.store, [tid]), 1)
        self.assertEqual(self.kinds(), [])
        self.turn("A second plan", kind="plan", session="b", age=60, **self.PLAN)
        self.turn("The chat went on", session="b")
        self.assertEqual(self.kinds(), [])

    def test_a_failure_waits_until_the_chat_goes_on(self):
        self.turn("Explain this", attempt="rate_limited", task="failed", age=60)
        item = today.waiting(self.store, self.now)[0]
        self.assertEqual((item["kind"], item["provider"], item["status"]), ("failed", "claude", "rate_limited"))
        self.turn("Explain this again")
        self.assertEqual(self.kinds(), [])

    def test_agent_changes_wait_until_they_are_applied(self):
        work = self.home / "copy"
        work.mkdir()
        tid = self.turn("Fix the title", kind="agent", mode="edit", workcopy={"work": str(work)}, pruebas={"copia": {"rc": 1}})
        with patch.object(today.workcopy, "changes", return_value=["index.html"]), patch.dict(today._changed, clear=True):
            item = today.waiting(self.store, self.now)[0]
            self.assertEqual((item["kind"], item["tests"]), ("changes", False))
            self.store.set_meta(tid, "task.applied", applied=True)
            self.assertEqual(self.kinds(), [])

    def test_a_duel_is_one_item_and_goes_away_whole(self):
        a, b = (self.turn("Fix it", kind="agent", provider=p, session=p, duel="D1") for p in ("claude", "codex"))
        self.assertEqual([k for k, _ in self.kinds()], ["duel"])
        today.dismiss(self.store, [a])
        self.assertEqual(self.kinds(), [])
        self.assertEqual(json.loads(self.store.task(b)[0]["meta"])["dismissed"], "today")

    def test_archived_chats_do_not_ask_for_attention(self):
        self.turn("Explain this", attempt="failed", task="failed")
        projects.archivar(self.store, "web", "s", "archivado")
        self.assertEqual(self.kinds(), [])

    def test_proposed_memory_opens_the_turn_that_proposed_it(self):
        tid = self.turn("Which database?")
        self.store.add_note("decision", "Use SQLite", ref=tid, project="web", state="proposed")
        item = today.waiting(self.store, self.now)[0]
        self.assertEqual((item["kind"], item["task"], item["count"]), ("memory", tid, 1))

    def test_a_message_that_could_not_go_out_is_listed(self):
        with patch.object(later, "pending", return_value=[{"id": 7, "state": "failed", "project": "web", "session": "s",
                                                           "objective": "Hi", "due_at": self.now}]):
            item = today.waiting(self.store, self.now)[0]
        self.assertEqual((item["kind"], item["later"], item["task"]), ("unsent", 7, None))

    def test_the_command_lists_the_same(self):
        self.turn("Explain this", attempt="rate_limited", task="failed", age=60)
        self.turn("Make a plan", kind="plan", session="b", **self.PLAN)
        out = io.StringIO()
        with patch("chorastra.cli_common.ctx", return_value=(self.home, self.store, self.cfg)), contextlib.redirect_stdout(out):
            today._cmd_today(SimpleNamespace(json=False))
        for text in ("Claude ran out of quota", "Explain this", "Make a plan", "2 things are waiting"):
            self.assertIn(text, out.getvalue())

    def test_the_last_two_weeks_count_answers_by_model(self):
        self.turn("One")
        self.turn("Two", provider="qwen")
        self.turn("Old", age=30 * DAY)
        self.turn("Failed", attempt="failed", task="failed")
        days = today.build(self.store, self.now)["days"]
        self.assertEqual(len(days), 14)
        self.assertEqual(days[-1], {"day": date.fromtimestamp(self.now).isoformat(), "voices": {"claude": 1, "qwen": 1}})
        self.assertEqual(sum(len(d["voices"]) for d in days), 2)


class TestCopies(Base):
    def setUp(self):
        super().setUp()
        self.first = self.turn("Before")
        self.notes = self.home / "proyectos" / "web" / "INSTRUCCIONES.md"
        self.notes.parent.mkdir(parents=True)
        self.notes.write_text("old", encoding="utf-8")

    def test_restoring_brings_back_chats_and_files_and_can_be_undone(self):
        copy = backup.make(self.home)
        second = self.turn("After")
        self.notes.write_text("new", encoding="utf-8")
        done = backup.restore(self.store, self.home, copy["name"])
        self.assertIsNotNone(self.store.task(self.first)[0])
        self.assertIsNone(self.store.task(second)[0])
        self.assertEqual(self.notes.read_text(encoding="utf-8"), "old")
        backup.restore(self.store, self.home, done["undo"])
        self.assertIsNotNone(self.store.task(second)[0])
        self.assertEqual(self.notes.read_text(encoding="utf-8"), "new")

    def test_restoring_changes_nothing_while_a_model_works_or_when_the_copy_is_damaged(self):
        copy = backup.make(self.home)
        path = backup.folder(self.home) / copy["name"]
        self.turn("Live", attempt="running", task="running")
        with self.assertRaisesRegex(PolicyError, "working"):
            backup.restore(self.store, self.home, copy["name"], self.cfg)
        with self.store.tx() as c:
            c.execute("UPDATE attempts SET status='failed'")
        with zipfile.ZipFile(path, "w") as z:
            z.writestr("chorastra.db", b"not a database")
        for name, reason in ((copy["name"], "damaged"), ("../config.json", "list"), ("chorastra-20200101-000000.zip", "list"), (None, "list")):
            with self.assertRaisesRegex(PolicyError, reason):
                backup.restore(self.store, self.home, name, self.cfg)
        self.assertEqual(len(backup.listing(self.home)), 1)
        self.assertEqual([p.name for p in backup.folder(self.home).iterdir()], [copy["name"]])       # no leftovers

    def test_a_copy_cannot_write_outside_the_state_folder(self):
        copy = backup.make(self.home)
        with zipfile.ZipFile(backup.folder(self.home) / copy["name"], "a") as z:
            for name in ("../escape.txt", "proyectos/../../escape.txt", "config.json", "proyectos/C:/escape.txt", "/escape.txt"):
                z.writestr(name, "x")
        backup.restore(self.store, self.home, copy["name"])
        self.assertFalse((self.home.parent / "escape.txt").exists())
        self.assertEqual(json.loads((self.home / "config.json").read_text(encoding="utf-8")), {"language": "en"})

    def test_private_settings_are_not_copied(self):
        copy = backup.make(self.home)
        with zipfile.ZipFile(backup.folder(self.home) / copy["name"]) as z:
            self.assertEqual(sorted(z.namelist()), ["chorastra.db", "proyectos/web/INSTRUCCIONES.md"])

    def attach(self):
        from chorastra import attachments
        from chorastra.ui_actions import save_image
        note = attachments.guardar(self.home, "list.txt", b"rye and wheat")
        image = save_image(b"\x89PNG\r\n\x1a\n" + b"pixels" * 9, self.home)
        root = self.home / "adjuntos"
        return root / note["sha256_16"] / "list.txt", root / (image["sha256_16"] + ".png")

    def test_attached_files_come_back_and_are_saved_only_once(self):
        note, image = self.attach()
        before = image.read_bytes()
        first, second = backup.make(self.home), backup.make(self.home)
        store = backup.saved(self.home)
        self.assertEqual(len([p for p in store.rglob("*") if p.is_file()]), 2)
        with zipfile.ZipFile(backup.folder(self.home) / second["name"]) as z:
            self.assertFalse([n for n in z.namelist() if n.startswith("adjuntos/")])
        note.unlink()
        image.write_bytes(b"damaged")
        backup.restore(self.store, self.home, first["name"])
        self.assertEqual(note.read_bytes(), b"rye and wheat")
        self.assertEqual(image.read_bytes(), before)

    def test_a_deleted_attachment_goes_away_with_the_last_copy_that_needs_it(self):
        note, image = self.attach()
        old = backup.make(self.home, now=self.now - 90 * DAY)
        note.unlink()
        for days in range(3):
            backup.make(self.home, now=self.now - days * DAY)
        kept = backup.saved(self.home) / note.parent.name / "list.txt"
        self.assertTrue(kept.is_file())
        (backup.folder(self.home) / old["name"]).unlink()
        backup.prune(self.home)
        self.assertFalse(kept.parent.exists())
        self.assertTrue((backup.saved(self.home) / image.name).is_file())

    def test_a_damaged_copy_keeps_every_saved_attachment(self):
        note, _ = self.attach()
        copy = backup.make(self.home)
        (backup.folder(self.home) / copy["name"]).write_bytes(b"not a zip")
        backup.prune(self.home)
        self.assertTrue((backup.saved(self.home) / note.parent.name / "list.txt").is_file())

    def test_a_copy_cannot_ask_for_attachments_outside_their_folder(self):
        copy = backup.make(self.home)
        with zipfile.ZipFile(backup.folder(self.home) / copy["name"], "a") as z:
            z.writestr("adjuntos.json", json.dumps(["../config.json", "0123456789abcdef/..", "0123456789abcdef/a/b", 7]))
        self.assertEqual(backup._listed(backup.folder(self.home) / copy["name"]), [])
        backup.restore(self.store, self.home, copy["name"])

    def test_one_copy_a_day_only_when_something_changed(self):
        self.assertIsNotNone(backup.daily(self.home, self.now))
        self.assertIsNone(backup.daily(self.home, self.now + 3600))
        database = database_path(self.home)
        for p in (database, Path(f"{database}-wal")):
            if p.exists():
                os.utime(p, (self.now - 10, self.now - 10))
        self.assertIsNone(backup.daily(self.home, self.now + 2 * DAY))
        os.utime(database, (self.now + DAY, self.now + DAY))
        self.assertIsNotNone(backup.daily(self.home, self.now + 2 * DAY))

    def test_old_copies_thin_out(self):
        noon = datetime(2026, 12, 23, 12)
        copies = [{"name": str(i), "made_at": (noon - timedelta(days=i)).timestamp()} for i in range(90)]
        copies.insert(1, {"name": "same day", "made_at": (noon - timedelta(hours=1)).timestamp()})
        copies.insert(4, {"name": "extra", "made_at": (noon - timedelta(days=2, hours=1)).timestamp()})
        gone = {c["name"] for c in backup.surplus(copies)}
        kept = [c["name"] for c in copies if c["name"] not in gone]
        self.assertEqual(kept[:8], ["0", "same day", "1", "2", "3", "4", "5", "6"])
        self.assertEqual(len(kept), 12)
        self.assertLess(int(kept[-1]), 36)


class TestFirstStart(unittest.TestCase):
    def test_a_new_database_can_be_opened_from_everywhere_at_once(self):
        for _ in range(15):
            with tempfile.TemporaryDirectory() as tmp:
                home, together, errors = Path(tmp), threading.Barrier(5), []

                def run(job):
                    together.wait()
                    try:
                        job()
                    except Exception as e:  # noqa: BLE001 - every error is a failure here
                        errors.append(repr(e))
                jobs = [lambda: Store(database_path(home))] * 4 + [lambda: (Store(database_path(home)), backup.daily(home))]
                threads = [threading.Thread(target=run, args=(job,)) for job in jobs]
                for t in threads:
                    t.start()
                for t in threads:
                    t.join()
                self.assertEqual(errors, [])


    def test_a_copy_can_be_the_first_thing_asked(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertGreater(backup.make(Path(tmp))["bytes"], 0)

    def test_a_copy_that_fails_says_why_and_leaves_nothing_behind(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(backup.zipfile, "ZipFile", side_effect=OSError("disk full")):
            with self.assertRaisesRegex(PolicyError, "disk full"):
                backup.make(Path(tmp))
            self.assertEqual(list(backup.folder(Path(tmp)).iterdir()), [])


class TestKeeper(Base):
    def live(self, status, pid, owner, running_at=None):
        tid, (aid,) = self.store.create_task("ask", "x", [{"provider": "claude"}], {"project": "web", "session": "s"})
        with self.store.tx() as c:
            c.execute("UPDATE attempts SET status=?, pid=?, owner_pid=?, started_at=? WHERE id=?", (status, pid, owner, self.now, aid))
            if running_at:
                c.execute("INSERT INTO events(ts, task_id, attempt_id, type, data) VALUES(?,?,?,'attempt.running','{}')", (running_at, tid, aid))
        return aid

    def status(self, aid):
        return self.store.query("SELECT status FROM attempts WHERE id=?", (aid,))[0]["status"]

    def test_an_answer_being_saved_is_not_lost(self):
        aid = self.live("running", 11, 22)
        self.assertEqual(self.store.reconcile(lambda pid: pid == 22), [])          # the provider ended, the executor is saving
        self.assertEqual(self.store.reconcile(lambda pid: False), [aid])
        self.assertEqual(self.status(aid), "interrupted")

    def test_a_reused_process_number_does_not_keep_a_chat_working(self):
        aid = self.live("running", 11, 22, self.now)
        self.assertEqual(self.store.reconcile(lambda pid: True, lambda pid: self.now - 1), [])
        self.assertEqual(self.store.reconcile(lambda pid: True, lambda pid: self.now + 600), [aid])

    def test_the_system_tells_when_a_process_started(self):
        started = process_started(os.getpid())
        self.assertIsNotNone(started)
        self.assertLess(abs(time.time() - started), DAY)
        self.assertIsNone(process_started(2 ** 22 + 1) if not pid_alive(2 ** 22 + 1) else None)

    def test_queued_work_nobody_will_start_is_closed_after_a_while(self):
        aid = self.live("queued", None, None)
        self.assertEqual(keeper.close_lost(self.store, self.now + 60), [])
        self.assertEqual(keeper.close_lost(self.store, self.now + 3600), [aid])
        self.assertEqual(self.status(aid), "interrupted")

    def test_works_by_itself_and_stops(self):
        aid = self.live("running", 2 ** 22 + 1, 2 ** 22 + 1)
        k = keeper.Keeper(lambda: Store(database_path(self.home)), self.home, every=0.05)
        k.start()
        for _ in range(100):
            if self.status(aid) == "interrupted" and backup.listing(self.home):
                break
            time.sleep(0.05)
        k.stop.set()
        k.join(5)
        self.assertFalse(k.is_alive())
        self.assertEqual((self.status(aid), len(backup.listing(self.home))), ("interrupted", 1))


class TestAsked(Base):
    def setUp(self):
        super().setUp()
        for text in ("How do I bake sourdough bread at home?", "Which plants survive a cold winter?", "Write a poem about the sea"):
            self.turn(text)

    def found(self, text, project="web"):
        return [h["question"] for h in asked.similar(self.store, text, project)]

    def test_finds_the_same_question_said_almost_the_same(self):
        self.assertEqual(self.found("how can I bake sourdough bread at home"), ["How do I bake sourdough bread at home?"])
        self.assertEqual(self.found("which plant survives a cold winter", "other"), ["Which plants survive a cold winter?"])
        self.assertEqual(self.found("how do I bake sourdogh bread at home"), ["How do I bake sourdough bread at home?"])

    def test_a_different_question_is_not_the_same(self):
        self.turn("Summarize chapter 3 of the book about whales")
        for text in ("How do I bake rye bread at home?", "Summarize chapter 4 of the book about whales", "Which plants do not survive a cold winter?",
                     "@notes.md How do I bake sourdough bread at home?", "bread", ""):
            self.assertEqual(self.found(text), [], text)

    def test_only_answers_worth_reading_again(self):
        self.turn("Compare electric and acoustic guitars", session="gone")
        self.assertTrue(self.found("compare electric and acoustic guitars"))
        projects.archivar(self.store, "web", "gone", "eliminado")
        self.turn("Explain tidal power for children", verdict="rechazada")
        self.turn("Translate the museum leaflet", attempt="failed", task="failed")
        for text in ("Compare electric and acoustic guitars", "Explain tidal power for children", "Translate the museum leaflet"):
            self.assertEqual(self.found(text), [], text)


class TestSearch(Base):
    def test_words_in_any_order_quotes_together_and_the_turn_to_open(self):
        tid = self.turn("Dónde veo las Pléyades", answer="Mira hacia Orión en diciembre.")
        search = lambda text: [h["task_id"] for h in projects.buscar(self.store, text)]
        self.assertEqual(search("pleyades veo"), [tid])
        self.assertEqual(search("diciembre orion"), [tid])
        self.assertEqual(search('"orion en diciembre"'), [tid])
        self.assertEqual(search('"diciembre orion"'), [])
        self.assertEqual(search("orion marte"), [])


@unittest.skipUnless(node_available(), "Node.js is required for the UI probe")
class TestWindow(unittest.TestCase):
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


if __name__ == "__main__":
    unittest.main()
