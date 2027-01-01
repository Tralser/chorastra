//! What a phone sees of this computer, and what it does in it. How it calls, and who may, is in `phone.rs`.
//!
//! Any phone of the user can look, ask, and put its chats in order. Setting agents to work and changing the files of a folder needs
//! a leave that is given on this computer, for each phone.

use std::collections::{BTreeSet, HashMap};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};

use crate::acts::{self, Ask, Attachment, Changes, Opinion, Question, Reply, Run, When};
use crate::agenda;
use crate::agent::deal::Mark;
use crate::composer::{self, Draft};
use crate::config;
use crate::connections::{self, Connection};
use crate::data::{Answer, Chat, Deal, Far, Later, Need, Plan, Shown, State, Steps, Turn, Voice};
use crate::kept::Kept;
use crate::messages::Texts;
use crate::quotas;
use crate::score::{self, name_of};
use crate::seal;
use crate::send::images;
use crate::song;
use crate::text::{first, line_of};

/// What a phone gets of a chat, and the longest message that it can send.
const TURNS: usize = 30;
const SAID_MAX: usize = 60_000;
const ASKED_MAX: usize = 20_000;
/// The lines of the changes that go to a phone, of one file and of all of them.
const LINES_OF_FILE: usize = 600;
const LINES_MAX: usize = 3000;
/// The turns that are heard. A longer song takes too long to arrive.
const SUNG: usize = 48;
/// The bytes of a picture that travels as it is, and the side of the ones that are made smaller.
const SEEN_MAX: usize = 1_500_000;
const SEEN_SIDE: u32 = 1000;
/// What a phone may only ask for with the leave of this computer.
const DIRECTS: [&str; 6] = ["approve", "run", "apply", "discard", "test", "undo"];

/// The tests that a phone asked for: nothing while they run, and then why they could not, and whether a yes is all they need.
type Tests = Arc<Mutex<HashMap<String, Option<(String, bool)>>>>;

pub struct Desk {
    pub far: Far,
    tests: Tests,
}

impl Desk {
    pub fn new(far: Far) -> Self {
        Self { far, tests: Tests::default() }
    }

    pub fn texts(&self) -> &'static Texts {
        Texts::of(config::language(&self.far.home))
    }

    /// What this computer says of itself and of its day. `places` is where a phone can find it.
    pub fn today(&self, computer: &str, places: &[Ipv4Addr], directs: bool) -> Value {
        let (shown, texts, now) = (self.far.shown(), self.texts(), crate::clock::now());
        let kept = Kept::read(&self.far.home);
        let mut folders = Map::new();
        let chats = shown.chats.iter().take(200).map(|chat| {
            if let Some(name) = kept.folder(&chat.project).and_then(|folder| Some(folder.file_name()?.to_string_lossy().into_owned())) {
                folders.insert(chat.project.clone(), name.into());
            }
            let is_busy = shown.today.working.iter().any(|one| one.place.0 == chat.project && one.place.1 == chat.session);
            json!({
                "project": chat.project, "session": chat.session, "title": chat.title, "last": chat.last, "pinned": chat.pinned,
                "busy": is_busy, "turns": chat.turns, "waits": chat.is_waiting,
            })
        });
        let chats: Vec<Value> = chats.collect();
        let projects: BTreeSet<&str> = shown.chats.iter().map(|chat| chat.project.as_str()).collect();
        let programs = projects.into_iter().filter_map(|project| {
            let own = connections::list(&self.far.home, project).ok().filter(|own| !own.is_empty())?;
            Some((project.to_owned(), own.iter().map(Connection::record).collect()))
        });
        let programs: Map<String, Value> = programs.collect();
        let waiting = shown.today.waiting.iter().map(|one| {
            json!({
                "project": one.place.0, "session": one.place.1, "task": one.task, "text": one.text, "about": agenda::about(texts, &one.need),
                "kind": kind_of(&one.need), "at": one.at,
            })
        });
        let working = shown.today.working.iter().map(|one| {
            json!({"project": one.place.0, "session": one.place.1, "task": one.task, "text": one.text, "who": one.who, "since": one.since})
        });
        let later = shown.later.iter().map(|one| told_later(texts, one, now));
        let choices = composer::moments_of(texts, &shown.voices, &[], now);
        let whens = choices.into_iter().map(|(label, hint, when)| json!({"label": label, "hint": hint, "when": told_when(&when)}));
        let days = shown.today.days.iter().map(|one| json!({"day": score::short_day(texts, one.day), "voices": one.voices}));
        let advice = quotas::advice(texts, &shown.voices, now).into_iter().map(|(said, _)| said);
        json!({
            "computer": computer, "addresses": places.iter().map(Ipv4Addr::to_string).collect::<Vec<_>>(), "ready": shown.is_read,
            "does": 2, "directs": directs, "chats": chats, "folders": folders, "programs": programs, "waiting": waiting.collect::<Vec<_>>(),
            "working": working.collect::<Vec<_>>(), "later": later.collect::<Vec<_>>(), "whens": whens.collect::<Vec<_>>(),
            "voices": shown.voices.iter().map(|voice| told_voice(texts, voice, now)).collect::<Vec<_>>(),
            "days": days.collect::<Vec<_>>(), "advice": advice.collect::<Vec<_>>(),
        })
    }

    /// What a phone gets for each thing that it can ask.
    pub fn told(&self, asked: &Value, directs: bool, steps: &mut Steps) -> Result<Value, String> {
        let (home, texts) = (&self.far.home, self.texts());
        let word = |name: &str| asked[name].as_str().unwrap_or_default();
        let (project, session, task) = (word("project"), word("session"), word("task"));
        let is_sure = asked["confirmed"] == true;
        let does = word("do");
        let sets_to_work = does == "ask" && matches!(word("mode"), "agent" | "duel");
        if !directs && (sets_to_work || DIRECTS.contains(&does)) {
            return Err(texts.get("phone_only_asks").to_owned());
        }
        let answer = match does {
            "chat" => return self.chat(project, session, steps),
            "changes" => return self.changes(task),
            "song" => return self.song(project, session),
            "find" => acts::find(home, first(word("words"), 200)),
            "elsewhere" => acts::elsewhere(home),
            "ask" => return self.ask(asked, directs),
            "picture" => return self.picture(word("content")),
            "see" => return self.see(project, session, word("picture")),
            "stop" => return self.stop(project, session, word("turn")),
            "settle" => acts::settle(home, asked["id"].as_i64().unwrap_or_default(), asked["wanted"] == true, &self.far.later),
            "bring" => acts::bring(home, project, word("id")),
            "file" => acts::file(home, project, session, arranged(asked).ok_or_else(|| texts.get("phone_unknown"))?),
            "remember" => acts::remember(home, asked["id"].as_i64().unwrap_or_default(), asked["wanted"] == true),
            "judge" => acts::judge(home, task, asked["attempt"].as_str(), asked["wanted"] == true),
            "consult" => {
                let opinion =
                    Opinion { task: task.into(), by: word("by").into(), model: String::new(), is_critique: asked["critique"] == true };
                acts::consult(home, &opinion, is_sure)
            }
            "dismiss" => acts::dismiss(home, &[task.to_owned()]),
            // These are seen before they are done, as on the computer.
            "approve" if !is_sure => return Ok(confirm(texts, "approve_agent_plan", "approve_agent_plan_preview")),
            "discard" if !is_sure => return Ok(confirm(texts, "discard_copy", "phone_discard_about")),
            "approve" => {
                let without: Vec<usize> =
                    asked["without"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|n| n as usize).collect();
                acts::approve(home, task, &without)
            }
            "run" => {
                let steps = asked["steps"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
                let folder = Kept::read(home).folder(project);
                acts::run(home, &Run { task: task.into(), steps, folder, is_costly: is_sure && asked["costly"] == true }, is_sure)
            }
            "apply" => {
                let files = asked["files"].as_array().into_iter().flatten().filter_map(Value::as_str);
                acts::apply(home, task, &files.map(|path| (path.to_owned(), None)).collect())
            }
            "discard" => acts::discard(home, task),
            "undo" => acts::undo(home, task, is_sure),
            "test" => return self.test(task, is_sure),
            _ => Err(texts.get("phone_unknown").to_owned()),
        };
        let told = told_reply(texts, answer?);
        self.far.tell();
        told
    }

    fn chat(&self, project: &str, session: &str, steps: &mut Steps) -> Result<Value, String> {
        let shown = self.far.shown(); // so that the window knows that somebody looks
        let texts = self.texts();
        let turns = self.far.turns(project, session, steps)?;
        let before = turns.len().saturating_sub(TURNS);
        let told: Vec<Value> = turns[before..].iter().map(|turn| told_turn(texts, turn)).collect();
        let parts = self.cast(&shown, project, turns);
        let voices = parts.iter().enumerate();
        let voices = voices.map(|(at, part)| {
            json!({"name": part.name, "shown": name_of(&part.name), "doing": part.doing, "line": score::line_of(at, parts.len())})
        });
        Ok(json!({"before": before, "turns": told, "voices": voices.collect::<Vec<_>>(), "lines": parts.len().max(5)}))
    }

    /// Who is in a chat, from the top line of its score down.
    fn cast(&self, shown: &Shown, project: &str, turns: Vec<Turn>) -> Vec<score::Part> {
        let crew = self.far.crew(project, &shown.voices);
        score::cast(self.texts(), &Shown { voices: shown.voices.clone(), turns, crew, ..Shown::default() })
    }

    /// The music of a chat, with fewer samples than on the computer because it has to travel.
    fn song(&self, project: &str, session: &str) -> Result<Value, String> {
        let mut turns = self.far.turns(project, session, &mut Steps::new())?;
        turns.drain(..turns.len().saturating_sub(SUNG));
        let parts = self.cast(&self.far.shown(), project, turns.clone());
        let notes = score::melody(&parts, &turns);
        let columns = song::columns(&notes);
        if columns == 0 {
            return Err(self.texts().get("phone_no_song").to_owned());
        }
        let content = images::to_base64(&song::lighter(&song::song(&format!("{project}/{session}"), &notes)));
        Ok(json!({"wav": content, "beat": song::beat(columns), "columns": columns}))
    }

    fn ask(&self, asked: &Value, directs: bool) -> Result<Value, String> {
        let (texts, shown) = (self.texts(), self.far.shown());
        let word = |name: &str| asked[name].as_str().unwrap_or_default().trim().to_owned();
        let (text, project) = (word("text"), word("project"));
        if text.is_empty() || text.chars().count() > ASKED_MAX {
            return Err(texts.with("phone_too_long", &[("most", &ASKED_MAX.to_string())]));
        }
        let asked_in = word("session");
        if !can_ask(&shown.chats, &project, &asked_in) {
            return Err(texts.get("phone_no_chat").to_owned());
        }
        let session = if asked_in.is_empty() { crate::window::new_chat(&project, &shown) } else { asked_in };
        let programs: Vec<&str> = asked["programs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let programs = connections::named_in(&self.far.home, &project, &programs, texts)?;
        if !directs && programs.iter().any(|one| one.changes) {
            return Err(texts.get("phone_only_asks").to_owned());
        }
        let to: Vec<String> = asked["to"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if to.len() > 3 || !to.iter().all(|name| shown.voices.iter().any(|voice| voice.name == *name)) {
            return Err(texts.get("phone_unknown").to_owned());
        }
        let mode = match asked["mode"].as_str().unwrap_or_default() {
            "agent" => "agente",
            "duel" => "duel",
            "plan" => "plan",
            _ if to.len() > 1 => "council",
            _ => "chat",
        };
        let folder = Kept::read(&self.far.home).folder(&project);
        if matches!(mode, "agente" | "duel") && folder.is_none() {
            return Err(texts.get("phone_no_folder").to_owned());
        }
        let mut draft = Draft::default();
        draft.begin(mode, folder, "", &shown.voices);
        if !to.is_empty() {
            draft.to = to;
        }
        draft.text = text;
        draft.is_deal = asked["deal"] == true;
        draft.terms.connections = programs.into_iter().map(|one| one.name).collect();
        let pictures = asked["pictures"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let is_kept = |id: &&str| id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        let name = texts.get("phone_picture");
        draft.attached =
            pictures.filter(is_kept).take(4).map(|id| Attachment { id: id.into(), name: name.into(), is_image: true }).collect();
        let question: Question = draft.question(&project, &session, &shown.voices).map_err(|key| texts.get(key))?;
        let reply = match when_of(&asked["when"]) {
            Some(when) => acts::postpone(&self.far.home, &question, &when, &self.far.later)?,
            None => acts::send(&self.far.home, &question, asked["confirmed"] == true)?,
        };
        self.far.tell();
        Ok(match reply {
            Reply::Confirm { title, preview, .. } => json!({"confirm": {"title": title, "preview": preview}}),
            _ => json!({"session": session}),
        })
    }

    /// Keep an image that will go with the next question.
    fn picture(&self, content: &str) -> Result<Value, String> {
        let content = from_base64(content).ok_or_else(|| self.texts().get("phone_unknown"))?;
        let kept = crate::api::uploads::image(&self.far.home, &content).map_err(|error| error.why(self.texts()))?;
        Ok(json!({"picture": kept["sha256_16"]}))
    }

    /// A picture that went with a question of that chat. A phone cannot name any other file.
    fn see(&self, project: &str, session: &str, print: &str) -> Result<Value, String> {
        let turns = self.far.turns(project, session, &mut Steps::new())?;
        let kept = turns.iter().flat_map(|turn| &turn.sent.pictures).find(|picture| picture["sha256_16"] == print);
        let picture = images::read_stored_ref(&self.far.home, kept.ok_or_else(|| self.texts().get("phone_unknown"))?)?;
        let raw = picture.verify_current(&self.far.home)?;
        let raw = smaller(raw).ok_or_else(|| self.texts().get("phone_picture_big"))?;
        Ok(json!({"picture": images::to_base64(&raw)}))
    }

    /// Only what is working in that chat, so a phone cannot name anything else.
    fn stop(&self, project: &str, session: &str, turn: &str) -> Result<Value, String> {
        let turns = self.far.turns(project, session, &mut Steps::new())?;
        let working: Vec<String> = turns.iter().filter(|one| one.id == turn && one.is_working()).map(|one| one.id.clone()).collect();
        acts::stop(&self.far.home, &working)?;
        self.far.tell();
        Ok(json!({"stopped": working.len()}))
    }

    fn changes(&self, task: &str) -> Result<Value, String> {
        let Reply::Changes(changes) = acts::changes(&self.far.home, task)? else { return Ok(json!({})) };
        let mut told = told_changes(&changes);
        let tests = self.tests.lock().unwrap_or_else(PoisonError::into_inner);
        told["testing"] = tests.get(task).is_some_and(Option::is_none).into();
        let trouble = tests.get(task).cloned().flatten();
        told["can_test"] = trouble.as_ref().is_some_and(|(_, is_proposed)| *is_proposed).into();
        told["trouble"] = json!(trouble.map(|(why, _)| why));
        Ok(told)
    }

    /// Test in the background, because it can take minutes. A command that nobody has chosen yet needs a yes first.
    fn test(&self, task: &str, is_sure: bool) -> Result<Value, String> {
        let Reply::Changes(changes) = acts::changes(&self.far.home, task)? else { return Ok(json!({})) };
        let lock = |tests: &Tests, what| tests.lock().unwrap_or_else(PoisonError::into_inner).insert(task.to_owned(), what);
        if lock(&self.tests, None).is_some_and(|before| before.is_none()) {
            return Ok(json!({"done": true})); // they are already running
        }
        let (home, tests, texts, far) = (self.far.home.clone(), Arc::clone(&self.tests), self.texts(), self.far.clone());
        let (name, is_applied) = (task.to_owned(), changes.is_applied);
        std::thread::spawn(move || {
            let mut said = acts::test(&home, &name, is_applied, None);
            if let (Ok(Reply::Asked(Ask::Tests { project, words })), true) = (&said, is_sure) {
                said = acts::test(&home, &name, is_applied, Some((project.clone(), words.clone())));
            }
            let trouble = match said {
                Err(why) => Some((why, false)),
                Ok(Reply::Asked(Ask::Tests { words, .. })) => {
                    Some((texts.with("phone_test_command", &[("command", &line_of(&words))]), true))
                }
                Ok(_) => None,
            };
            let mut tests = tests.lock().unwrap_or_else(PoisonError::into_inner);
            match trouble {
                Some(why) => drop(tests.insert(name, Some(why))),
                None => drop(tests.remove(&name)),
            }
            far.tell();
        });
        Ok(json!({"done": true}))
    }
}

/// A picture that travels soon: one of a screen is made smaller. Nothing when it is too big and has another format.
fn smaller(raw: Vec<u8>) -> Option<Vec<u8>> {
    if raw.len() <= SEEN_MAX {
        return Some(raw);
    }
    let mut out = Vec::new();
    let small = image::load_from_memory(&raw).ok()?.thumbnail(SEEN_SIDE, SEEN_SIDE);
    small.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// The picture that a phone writes with letters and digits, or nothing when they are not well written.
fn from_base64(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let digits = text.trim_end_matches('=');
    if text.len() - digits.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() / 4 * 3 + 2);
    for four in digits.as_bytes().chunks(4) {
        let mut bits = 0u32;
        for byte in four {
            bits = bits << 6 | images::DIGITS.iter().position(|digit| digit == byte)? as u32;
        }
        let whole = (bits << (6 * (4 - four.len()))).to_be_bytes();
        out.extend(&whole[1..four.len()]);
    }
    Some(out)
}

/// A phone writes where there is already something, or starts a chat of no project. New projects, with their rules, are made at the
/// computer.
fn can_ask(chats: &[Chat], project: &str, session: &str) -> bool {
    let is_there = |chat: &Chat| chat.project == project && (session.is_empty() || chat.session == session);
    project == "general" && session.is_empty() || chats.iter().any(is_there)
}

/// The changes in the place of a chat that a phone may ask for. It cannot throw one away.
fn arranged(asked: &Value) -> Option<Value> {
    if let Some(title) = asked["title"].as_str().map(str::trim).filter(|title| !title.is_empty()) {
        return Some(json!({"title": first(title, 120)}));
    }
    if let Some(pinned) = asked["pinned"].as_bool() {
        return Some(json!({"pinned": pinned}));
    }
    (asked["archived"] == true).then(|| json!({"estado": "archivado"}))
}

fn confirm(texts: &Texts, title: &str, preview: &str) -> Value {
    json!({"confirm": {"title": texts.get(title), "preview": texts.get(preview)}})
}

fn when_of(when: &Value) -> Option<When> {
    let word = |name: &str| when[name].as_str().map(str::to_owned);
    when["at"].as_f64().map(When::At).or_else(|| word("provider").map(When::Renewed)).or_else(|| word("spare").map(When::Spare))
}

fn told_when(when: &When) -> Value {
    match when {
        When::At(at) => json!({"at": at}),
        When::Renewed(provider) => json!({"provider": provider}),
        When::Spare(provider) => json!({"spare": provider}),
    }
}

fn kind_of(need: &Need) -> &'static str {
    match need {
        Need::Plan(_) => "plan",
        Need::Changes(_) => "changes",
        Need::Duel => "duel",
        Need::Failed { .. } => "failed",
        Need::Unsent => "unsent",
        Need::Memory(_) => "memory",
    }
}

fn told_later(texts: &Texts, one: &Later, now: f64) -> Value {
    json!({
        "id": one.id, "project": one.project, "session": one.session, "text": first(&one.text, 300), "goes": score::goes_out(texts, one, &score::coming(texts, one.at, now)),
        "trouble": one.trouble,
    })
}

fn told_voice(texts: &Texts, voice: &Voice, now: f64) -> Value {
    let spans = voice.spans.iter().map(|span| {
        json!({
            "name": quotas::name_of_span(texts, span), "left": span.left.round(), "even": span.even.map(f64::round),
            "back": span.renews.filter(|_| span.left < 100.0).map(|at| quotas::back(texts, at, now)),
            "pace": quotas::pace(texts, span, now), "fast": span.out_at.is_some(),
        })
    });
    json!({
        "name": voice.name, "shown": name_of(&voice.name), "left": voice.known_left().map(f64::round), "renews": voice.renews,
        "can": voice.trouble.is_none(), "trouble": voice.trouble.map(|key| texts.get(key)), "paid": voice.is_paid, "agent": voice.is_agent,
        "model": voice.model, "calls": voice.calls, "spans": spans.collect::<Vec<_>>(),
    })
}

fn state_of(state: State) -> &'static str {
    match state {
        State::Working => "working",
        State::Done => "done",
        State::Failed => "failed",
    }
}

fn told_answer(texts: &Texts, turn: &Turn, answer: &Answer) -> Value {
    let state = state_of(answer.state);
    // What the program says of an answer that the user stopped is of no use to them.
    let said = match answer.help {
        _ if answer.ending == "stopped" && state == "failed" => "",
        Some(help) => texts.get(help),
        None => first(&answer.said, SAID_MAX),
    };
    let wrong = answer.seal.as_array().into_iter().flatten().filter_map(seal::wrong).map(|(key, fields)| texts.with(key, &fields));
    let right = seal::count(&answer.seal).0;
    json!({
        "id": answer.id, "title": score::title(texts, turn, answer), "who": name_of(&answer.provider), "provider": answer.provider, "model": answer.model, "state": state,
        "ending": texts.get(answer.ending), "said": said, "seconds": answer.seconds, "looking": answer.is_looking,
        "tokens": answer.tokens[0] + answer.tokens[2], "wrong": wrong.collect::<Vec<_>>(),
        "right": (right > 0).then(|| texts.count("seal_right", right as i64)), "good": answer.verdict.as_ref().map(|verdict| verdict.is_good),
    })
}

fn told_plan(plan: &Plan) -> Value {
    let steps = plan.steps.iter().map(|step| {
        json!({
            "n": step.n, "who": name_of(&step.executor), "provider": step.executor, "task": step.task, "edits": step.edits,
            "trouble": step.trouble, "state": step.state.map(state_of),
        })
    });
    json!({
        "steps": steps.collect::<Vec<_>>(), "risks": plan.risks, "empty": plan.is_empty, "running": plan.is_running, "last": plan.is_last,
        "begun": plan.approved_at.is_some(), "left": plan.left(),
    })
}

fn told_deal(deal: &Deal) -> Value {
    let checks = deal.checks.iter().map(|check| {
        let mark = check.mark.as_ref().map(|mark| match mark {
            Mark::Kept => "kept",
            Mark::Broken => "broken",
            Mark::Doubted => "doubted",
        });
        json!({"says": check.says, "code": check.code, "mark": mark, "doubt": check.doubt})
    });
    json!({"checks": checks.collect::<Vec<_>>(), "doer": name_of(&deal.doer)})
}

fn told_turn(texts: &Texts, turn: &Turn) -> Value {
    let proposals = turn.proposals.iter().map(|one| json!({"id": one.id, "text": one.text, "kept": one.is_kept}));
    let pictures = turn.sent.pictures.iter().filter_map(|picture| picture["sha256_16"].as_str());
    json!({
        "id": turn.id, "at": turn.at, "asked": first(&turn.asked, SAID_MAX), "pictures": pictures.collect::<Vec<_>>(), "question": turn.is_question, "agent": turn.is_agent,
        "proposal": turn.is_proposal, "fate": turn.fate.map(|key| texts.get(key)), "duel": turn.duel, "step": turn.step,
        "plan": turn.plan.as_ref().map(told_plan), "deal": turn.deal.as_ref().map(told_deal), "own": turn.step.is_none() && turn.review.is_none(),
        "proposals": proposals.collect::<Vec<_>>(),
        "answers": turn.answers.iter().map(|answer| told_answer(texts, turn, answer)).collect::<Vec<_>>(),
    })
}

fn told_changes(changes: &Changes) -> Value {
    let mut room = LINES_MAX;
    let files = changes.files.iter().map(|file| {
        let mut left = LINES_OF_FILE.min(room);
        let mut is_cut = false;
        let mut blocks = Vec::new();
        for block in &file.blocks {
            let lines: Vec<String> = block.lines.iter().take(left).map(|(sign, line)| format!("{sign}{}", first(line, 400))).collect();
            is_cut |= lines.len() < block.lines.len();
            (left, room) = (left - lines.len(), room - lines.len());
            if !lines.is_empty() {
                blocks.push(json!({"header": block.header, "lines": lines}));
            }
        }
        json!({
            "path": file.path, "status": file.status, "binary": file.is_binary, "outside": file.is_outside, "plus": file.plus,
            "minus": file.minus, "blocks": blocks, "cut": is_cut,
        })
    });
    let files: Vec<Value> = files.collect();
    let around = changes.around.iter().map(|one| json!({"said": one.said, "bad": one.is_bad, "detail": first(&one.detail, 4000)}));
    let tests = changes.tests.as_ref().map(|tests| json!({"code": tests.code, "seconds": tests.seconds, "said": first(&tests.said, 8000)}));
    json!({
        "folder": changes.folder, "files": files, "discarded": changes.is_discarded, "applied": changes.is_applied, "undo": changes.can_undo,
        "tests": tests, "around": around.collect::<Vec<_>>(),
    })
}

/// What was done, in the words of a phone.
fn told_reply(texts: &Texts, reply: Reply) -> Result<Value, String> {
    Ok(match reply {
        Reply::Confirm { title, preview, is_costly } => json!({"confirm": {"title": title, "preview": preview, "costly": is_costly}}),
        Reply::Branch(session) => json!({"session": session}),
        Reply::Decided { said, is_bad, now } => json!({"said": said.join("\n"), "bad": is_bad, "changes": told_changes(&now)}),
        Reply::Asked(Ask::Undo { files, is_possible: true }) => {
            json!({"confirm": {"title": texts.get("undo_applied_btn"), "preview": files.join("\n")}})
        }
        Reply::Asked(Ask::Undo { files, .. }) => return Err(files.join("\n")),
        Reply::Said(said) | Reply::Text(said) => json!({"said": said}),
        Reply::Told(told) => json!({"told": told}),
        Reply::Found(hits) => {
            let hits = hits.iter().map(|hit| json!({"project": hit.place.0, "session": hit.place.1, "task": hit.task, "text": hit.text}));
            json!({"found": hits.collect::<Vec<_>>()})
        }
        _ => json!({"done": true}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_writes_only_where_there_is_something() {
        let chats = [Chat { project: "Garden".into(), session: "one".into(), ..Chat::default() }];
        let asked = [("general", ""), ("Garden", ""), ("Garden", "one"), ("Garden", "two"), ("general", "one"), ("Kitchen", "")];
        assert_eq!(asked.map(|(project, session)| can_ask(&chats, project, session)), [true, true, true, false, false, false]);
        assert!(can_ask(&[], "general", ""), "the first question of a new computer");
    }

    #[test]
    fn a_phone_puts_chats_in_order_and_throws_none_away() {
        assert_eq!(arranged(&json!({"title": " New "})), Some(json!({"title": "New"})));
        assert_eq!(arranged(&json!({"pinned": false})), Some(json!({"pinned": false})));
        assert_eq!(arranged(&json!({"archived": true})), Some(json!({"estado": "archivado"})));
        assert_eq!(arranged(&json!({"estado": "eliminado", "title": " "})), None);
    }

    #[test]
    fn a_moment_goes_to_the_phone_and_comes_back() {
        for when in [When::At(12.5), When::Renewed("codex".into()), When::Spare("agy".into())] {
            assert_eq!(when_of(&told_when(&when)), Some(when));
        }
        assert_eq!(when_of(&Value::Null), None);
    }

    #[test]
    fn a_big_picture_is_made_smaller() {
        assert_eq!(smaller(vec![7; 10]), Some(vec![7; 10]));
        assert_eq!(smaller(vec![7; SEEN_MAX + 1]), None);
        let noise = image::RgbImage::from_fn(1200, 900, |x, y| image::Rgb([x * y, x * 7 + y * 13, x ^ y].map(|n| (n * 31 % 251) as u8)));
        let mut raw = Vec::new();
        noise.write_to(&mut std::io::Cursor::new(&mut raw), image::ImageFormat::Png).unwrap();
        raw.resize(raw.len().max(SEEN_MAX + 1), 0);
        let small = image::load_from_memory(&smaller(raw).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (1000, 750));
    }

    #[test]
    fn letters_and_digits_become_a_picture() {
        for raw in [&b""[..], b"f", b"fo", b"foo", b"foob", &[0xff, 0xfe, 0xfb]] {
            assert_eq!(from_base64(&images::to_base64(raw)).as_deref(), Some(raw));
        }
        assert!(["Zg=", "Zm9*", "=Zm9", "Z==="].iter().all(|wrong| from_base64(wrong).is_none()));
    }

    #[test]
    fn long_changes_are_cut_and_say_so() {
        let block = |lines: usize| acts::Block { id: 1, header: "@@".into(), lines: vec![('+', "x".into()); lines] };
        let file = |lines: usize| acts::ChangedFile { path: "a".into(), blocks: vec![block(lines), block(3)], ..Default::default() };
        let files: Vec<_> = [2, 700].into_iter().chain([600; 8]).map(file).collect();
        let told = told_changes(&Changes { files, ..Changes::default() });
        let lines =
            |file: &Value| -> usize { file["blocks"].as_array().unwrap().iter().map(|one| one["lines"].as_array().unwrap().len()).sum() };
        let files = told["files"].as_array().unwrap();
        assert_eq!((lines(&files[0]), files[0]["cut"].as_bool()), (5, Some(false)));
        assert_eq!((lines(&files[1]), files[1]["cut"].as_bool()), (LINES_OF_FILE, Some(true)));
        assert_eq!(files.iter().map(lines).sum::<usize>(), LINES_MAX);
    }
}
