//! What the window asks of the program. Each act runs in a thread of its own, and its answer comes back here.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::api::{self, ApiAnswer, commands as listed, requests, uploads};
use crate::atlas::{Atlas, learn};
use crate::compaction::CompactionState;
use crate::connections;
use crate::data::{Template, templates_of};
use crate::deals::Better;
use crate::json::is_set;
use crate::kept::Kept;
use crate::land;
use crate::messages::Texts;
use crate::outcome::Stop;
use crate::project::{Note, Rules, Tested};
use crate::review::clash;
use crate::score::name_of;
use crate::server::access::AccessCache;
use crate::server::commands;
use crate::server::http::Response;
use crate::server::later::LaterSender;
use crate::system;
use crate::text::line_of;

const IMAGE_MAX: u64 = 5_000_000;
const TEXT_MAX: u64 = 200_000;

/// What to ask, to whom and where.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub project: String,
    pub session: String,
    pub text: String,
    /// Nobody chosen is Chorastra's own choice.
    pub to: Vec<String>,
    pub attached: Vec<Attachment>,
    /// With a folder, agents work in a copy of it.
    pub folder: Option<PathBuf>,
    /// Whether an agent writes at once or proposes first. Without a choice, as the project says.
    pub edits: Option<bool>,
    /// Who writes, before the work, the checks that it will have to pass.
    pub checks_by: Option<String>,
    /// Ask for the steps of a plan, from the first one chosen who can do it.
    pub is_plan: bool,
    /// The model of the only one it goes to, and how much to think. Empty is what is usual.
    pub model: String,
    pub effort: &'static str,
    /// The turn that it takes the place of. It goes to a new chat, with what was said before that turn.
    pub instead_of: Option<String>,
    /// The agent whose copy goes on, with what it already changed.
    pub goes_on: Option<String>,
    pub terms: Terms,
}

/// How something is asked, beyond what and to whom. Empty is what is usual.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Terms {
    /// Whose data it has.
    pub data: &'static str,
    /// How much of the chat goes along.
    pub budget: &'static str,
    /// Among whom Chorastra chooses: the paid ones or the local ones.
    pub pool: &'static str,
    /// Who checks the answer, and with which model.
    pub auditor: Option<(String, String)>,
    /// What an agent may change, by its place in `SCOPES`.
    pub scope: usize,
    /// The parts of what goes around the message that stay out of it.
    pub left_out: Vec<String>,
    /// Where the files that the message names are.
    pub looks_in: Option<PathBuf>,
    /// The programs of the project that the answer can use.
    pub connections: Vec<String>,
}

impl Terms {
    /// Data of the job only goes to local models.
    pub fn is_work(&self) -> bool {
        self.data == "work"
    }
}

/// The text of each scope, what an agent may change with it, and what not.
pub const SCOPES: [(&str, &[&str], &[&str]); 4] = [
    ("scope_preset_all", &[], &[]),
    ("scope_preset_docs", &["docs/**", "*.md"], &[]),
    ("scope_preset_tests", &["tests/**"], &[]),
    ("scope_preset_protect", &[], &["**/.env", "*.env", ".github/**"]),
];

/// When a message that waits goes out.
#[derive(Clone, Debug, PartialEq)]
pub enum When {
    At(f64),
    /// Once this provider has quota again.
    Renewed(String),
    /// Only with what the plan of this provider would lose.
    Spare(String),
}

/// To have the answers of a turn read by somebody else.
#[derive(Clone, Debug, PartialEq)]
pub struct Opinion {
    pub task: String,
    pub by: String,
    /// Empty is its usual one.
    pub model: String,
    /// Look for errors, or put several answers together.
    pub is_critique: bool,
}

/// The steps of a plan to run.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub task: String,
    pub steps: Vec<i64>,
    pub folder: Option<PathBuf>,
    /// The user agrees to spend more than the project allows without asking.
    pub is_costly: bool,
}

/// A file or an image that the program keeps, known by its content.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub is_image: bool,
}

impl Attachment {
    /// Whether it is what the user wrote, which was too long for a message.
    pub fn is_message(&self) -> bool {
        !self.is_image && self.name == uploads::MESSAGE
    }
}

/// What an agent changed in its copy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub folder: String,
    pub files: Vec<ChangedFile>,
    pub is_discarded: bool,
    pub can_undo: bool,
    /// Some of them are in the folder of the user.
    pub is_applied: bool,
    /// How the project was tested last: in the folder of the user once they are applied, and before in the copy.
    pub tests: Option<Tests>,
    /// What was applied can be kept in Git.
    pub can_commit: bool,
    pub commit: Option<String>,
    /// What the user had not kept in Git when the copy was made, which is not in it.
    pub left_out: Vec<String>,
    /// What the agent did, in order.
    pub events: Vec<String>,
    /// What other works do with the same files, and what changed in the folder meanwhile.
    pub around: Vec<Around>,
}

/// Something to know before the changes are applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Around {
    pub said: String,
    pub is_bad: bool,
    /// What the tests wrote when they failed.
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tests {
    /// Nothing when they could not run or took too long.
    pub code: Option<i64>,
    pub seconds: f64,
    pub said: String,
}

/// What the user has to agree to before something is done with the changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// To test the project from now on with a command that nobody has chosen yet.
    Tests { project: String, words: Vec<String> },
    /// To keep in Git what was applied, with a message.
    Commit { message: String, about: String },
    /// To take back what was applied: what happens to each file, and whether anything can be done.
    Undo { files: Vec<String>, is_possible: bool },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangedFile {
    pub path: String,
    pub status: String,
    pub is_binary: bool,
    /// It is not among what the agent was allowed to change, and it will not be applied.
    pub is_outside: bool,
    pub plus: u64,
    pub minus: u64,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub id: i64,
    pub header: String,
    /// Each line after its sign.
    pub lines: Vec<(char, String)>,
}

/// The blocks of each file to apply. A file without a list goes whole.
pub type Selection = Vec<(String, Option<Vec<i64>>)>;

pub enum Reply {
    Done,
    /// It spends quota: what it is, and what it will cost.
    Confirm {
        title: String,
        preview: String,
        /// It may spend more than the project allows without asking.
        is_costly: bool,
    },
    /// What was kept, and why the rest was not.
    Attached(Vec<Attachment>, Vec<String>),
    Folder(PathBuf),
    Changes(Changes),
    /// What a decision about the changes left, and the changes as they are now.
    Decided {
        said: Vec<String>,
        is_bad: bool,
        now: Changes,
    },
    Asked(Ask),
    /// A message that was too long, what is written now in its place, and the file that has it whole.
    Shortened {
        was: String,
        now: String,
        file: Attachment,
    },
    /// Something to write in the message.
    Text(String),
    /// How a project works, as it is now, and why something was refused.
    Rules(Box<Rules>, Vec<String>),
    /// The new chat that goes on from another one.
    Branch(String),
    /// The messages that have what was looked for.
    Found(Vec<Hit>),
    /// What was asked, as the program tells it.
    Told(Value),
    /// What the program says of what it did.
    Said(String),
}

/// A change in how a project works.
pub enum Change {
    /// Who does what, what is allowed and what it may spend, with the names that the program gives them.
    Rules(Value),
    /// Something about its notes.
    Notes(Value),
    /// What every chat of the project has to follow.
    Instructions(String),
    /// Files that the project knows. The program keeps a copy of each one.
    Add(Vec<PathBuf>),
    /// Ask the user for those files.
    Choose(system::Owner),
    /// Remove the copy of a file.
    Remove(String),
    /// Something about the programs that its models can use.
    Connection(connections::Change),
    /// Something about its templates.
    Template(Value),
    /// The brief as the user leaves it, and the one that they were reading.
    Brief { text: String, before: String },
    /// Bring the brief up to date with what happened in the chats.
    BriefUpdate,
    /// Whether to use the brief that waits.
    BriefProposal(bool),
}

pub type Answer = Result<Reply, String>;

fn texts(home: &Path) -> &'static Texts {
    Texts::of(crate::config::language(home))
}

fn told<T>(home: &Path, answer: ApiAnswer<T>) -> Result<T, String> {
    answer.map_err(|why| the_reason(&why.why(texts(home))).to_owned())
}

/// Without the mark and the word that a terminal puts before it.
fn the_reason(why: &str) -> &str {
    let why = why.trim();
    why.strip_prefix("✗ ").and_then(|why| why.split_once("  ")).map_or(why, |(_, reason)| reason.trim_start())
}

/// Send a question. It goes on by itself, also when the window closes; the answer here is whether it was accepted.
pub fn send(home: &Path, question: &Question, is_confirmed: bool) -> Answer {
    // Until the user accepts what it costs there is no new chat.
    if !is_confirmed && (question.folder.is_some() || question.is_plan) {
        return ask(home, question, false);
    }
    if let Some((auditor, model)) = question.terms.auditor.as_ref().filter(|_| !is_confirmed) {
        let named = |name: &str, model: &str| {
            let name = name_of(name);
            if model.is_empty() { name } else { format!("{name} ({model})") }
        };
        let solver = named(question.to.first().map(String::as_str).unwrap_or_default(), &question.model);
        let fields = [("solver", solver.as_str()), ("auditor", &named(auditor, model))];
        let (title, preview) = (texts(home).get("confirm_audit_title"), texts(home).with("confirm_audit_preview_pair", &fields));
        return Ok(Reply::Confirm { title: title.to_owned(), preview, is_costly: false });
    }
    in_its_chat(home, question, |question| ask(home, question, is_confirmed))
}

/// Leave a question to go out by itself later.
pub fn postpone(home: &Path, question: &Question, when: &When, sender: &LaterSender) -> Answer {
    let mut question = question.clone();
    // What is lost is of one of them.
    if let When::Spare(provider) = when {
        question.to = vec![provider.clone()];
    }
    in_its_chat(home, &question, |question| {
        let (body, when) = (
            Value::Object(asked(question, false)),
            match when {
                When::At(at) => json!({"at": at}),
                When::Renewed(provider) => json!({"provider": provider}),
                When::Spare(provider) => json!({"spare": provider}),
            },
        );
        let (kind, body) = body["id"].as_str().map_or(("ask", &body), |kind| (kind, &body["args"]));
        let asked =
            json!({"action": "add", "project": question.project, "session": question.session, "kind": kind, "body": body, "when": when});
        told(home, api::later::act(home, &object(asked), sender)).map(|_| Reply::Done)
    })
}

/// Send at once a message that waits, or never.
pub fn settle(home: &Path, id: i64, is_wanted: bool, sender: &LaterSender) -> Answer {
    let asked = json!({"action": if is_wanted { "now" } else { "cancel" }, "id": id});
    told(home, api::later::act(home, &object(asked), sender)).map(|_| Reply::Done)
}

/// A message that was written again goes to a new chat, and the others to their own.
fn in_its_chat(home: &Path, question: &Question, send: impl Fn(&Question) -> Answer) -> Answer {
    let Some(turn) = &question.instead_of else { return send(question) };
    let session = split(home, &question.project, &question.session, turn, false)?;
    match send(&Question { session: session.clone(), ..question.clone() }) {
        Ok(Reply::Done) => Ok(Reply::Branch(session)),
        other => {
            // Nothing was said in it.
            let _ = file(home, &question.project, &session, json!({"estado": "eliminado"}));
            other
        }
    }
}

/// Ask the same thing again in a new chat, with the files that went with it.
pub fn retry(home: &Path, question: &Question) -> Answer {
    let attached = match question.instead_of.as_deref().map(|turn| attached_to(home, turn)).transpose()? {
        Some(Reply::Attached(attached, _)) => attached,
        _ => Vec::new(),
    };
    send(home, &Question { attached, ..question.clone() }, true)
}

/// Keep what was asked and the beginning of the answer in the notes of the project.
pub fn keep_note(home: &Path, project: &str, asked: &str, said: &str) -> Answer {
    let said: String = said.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(320).collect();
    let asked: String = asked.trim().chars().take(140).collect();
    let text = if asked.is_empty() { said } else { format!("{asked} -> {said}") };
    notes(home, json!({"action": "add", "kind": "decision", "text": text, "project": project}))?;
    Ok(Reply::Said(texts(home).get("promote_to_note_saved").to_owned()))
}

/// What sets the answers of a council apart. It spends no tokens.
pub fn compare(home: &Path, task: &str) -> Answer {
    let session = told(home, api::open_session(home))?;
    told(home, api::compared(&session, task)).map(Reply::Told)
}

/// How each agent of a duel did, and which one Chorastra would choose.
pub fn standing(home: &Path, duel: &str, project: &str) -> Answer {
    let session = told(home, api::open_session(home))?;
    let found = told(home, crate::commands::duel::standing_checked(&session, home, duel, Some(project)).map_err(Into::into))?;
    Ok(Reply::Told(found.unwrap_or_default()))
}

/// Write a chat as text in the file that the user chooses.
pub fn export(home: &Path, project: &str, session: &str, owner: system::Owner) -> Answer {
    let field = |name: &str| Some(if name == "project" { project } else { session }.to_owned());
    let made = told(home, api::downloads::answer(home, "/api/export", &field))?;
    keep_as(home, &made, owner)
}

/// Write what the program made where the user says.
fn keep_as(home: &Path, made: &Response, owner: system::Owner) -> Answer {
    let named = made.headers.iter().find_map(|(name, value)| (name == "Content-Disposition").then(|| value.split('"').nth(1))).flatten();
    let Some(path) = system::save(named.unwrap_or("chorastra"), owner) else { return Ok(Reply::Done) };
    std::fs::write(&path, &made.body).map_err(|error| error.to_string())?;
    Ok(Reply::Said(texts(home).with("saved_in", &[("path", &path.to_string_lossy())])))
}

/// Go on from a turn in a new chat. The one it comes from stays as it is.
pub fn branch(home: &Path, project: &str, session: &str, turn: &str) -> Answer {
    split(home, project, session, turn, true).map(Reply::Branch)
}

fn split(home: &Path, project: &str, session: &str, turn: &str, is_included: bool) -> Result<String, String> {
    let asked = json!({"project": project, "session": session, "task": turn, "include": is_included});
    let made = told(home, api::projects::fork(home, &object(asked)))?;
    let name = word(&made["session"]);
    // Without a title, the program names it after the moment when the first chat began.
    if let Some(end) = made["title"].as_str().and_then(|title| title.strip_prefix(session)) {
        let db = told(home, api::open_session(home))?.db;
        let turns = crate::chats::turns(&db, project, session).unwrap_or_default();
        let first = turns.first().and_then(|turn| turn.row[3].text().trim().lines().next()).unwrap_or(session);
        let title = first.chars().take(64).collect::<String>() + end;
        file(home, project, &name, json!({"title": title}))?;
    }
    Ok(name)
}

/// The conversations of Codex and Claude Code in this computer.
pub fn elsewhere(home: &Path) -> Answer {
    let session = told(home, api::open_session(home))?;
    let shown = |found: &crate::bring::Found| json!({"client": found.program(), "id": found.id, "title": found.title, "folder": found.folder, "at": found.at});
    Ok(Reply::Told(crate::bring::list(&session.db).iter().map(shown).collect()))
}

/// Copy one of them as a chat of a project, which is what comes back.
pub fn bring(home: &Path, project: &str, id: &str) -> Answer {
    let session = told(home, api::open_session(home))?;
    let all = crate::bring::list(&session.db);
    let found = all.iter().find(|found| found.id == id).ok_or_else(|| texts(home).with("bring_err_unknown", &[("id", id)]))?;
    let made = crate::bring::add(&session, home, found, project).map_err(crate::api::ApiErr::from);
    told(home, made).map(|(chat, _)| Reply::Branch(chat))
}

/// The files and images that went with a question.
pub fn attached_to(home: &Path, turn: &str) -> Answer {
    let session = told(home, api::open_session(home))?;
    let rows = session.db.query("SELECT meta FROM tasks WHERE id=?", &[turn.into()]).map_err(|error| error.to_string())?;
    let about: Value = rows.first().and_then(|row| serde_json::from_str(row[0].text()).ok()).unwrap_or_default();
    let images = about["images"].as_array().into_iter().flatten();
    let images = images.map(|one| Attachment { id: word(&one["sha256_16"]), name: word(&one["name"]), is_image: true });
    let files = about["context_refs"].as_array().into_iter().flatten().filter_map(|one| {
        // The ones that the program found by itself are not kept in a folder with their own mark.
        let path = PathBuf::from(one["path"].as_str()?);
        let id = one["sha256_16"].as_str().filter(|id| path.parent().is_some_and(|folder| folder.ends_with(id)))?;
        Some(Attachment { id: id.into(), name: path.file_name()?.to_string_lossy().into(), is_image: false })
    });
    Ok(Reply::Attached(images.chain(files).collect(), Vec::new()))
}

/// Ask somebody else about the answers of a turn, without saying who wrote them.
pub fn consult(home: &Path, opinion: &Opinion, is_confirmed: bool) -> Answer {
    let op = if opinion.is_critique { "critique" } else { "synthesize" };
    let model = Some(&opinion.model).filter(|model| !model.is_empty());
    let args = json!({"tarea": opinion.task, "op": op, "by": opinion.by, "model": model});
    let asked = json!({"id": "follow", "args": args, "confirm": is_confirmed});
    outcome(home, &told(home, listed::run(home, &object(asked)))?)
}

fn ask(home: &Path, question: &Question, is_confirmed: bool) -> Answer {
    let asked = asked(question, is_confirmed);
    let answer = if question.folder.is_some() || question.is_plan {
        listed::run(home, &asked)
    } else {
        read_folder(home, &question.project);
        requests::ask(home, &asked).and_then(|words| commands::launch(home, &words))
    };
    outcome(home, &told(home, answer)?)
}

/// The folder that the user linked to a project goes with its chats. The first time its files are read here, without a model.
fn read_folder(home: &Path, project: &str) {
    let Some(folder) = Kept::read(home).folder(project).filter(|folder| folder.is_dir()) else { return };
    if Atlas::read(home, project).is_none_or(|known| known.folder != folder) {
        // Without it the question goes as before.
        let _ = learn::learn(home, project, &folder, None, texts(home), &|_, _, _| {});
    }
}

fn asked(question: &Question, is_confirmed: bool) -> Map<String, Value> {
    let Question { project, session, text, to, attached, folder, edits, checks_by, is_plan, model, effort, goes_on, terms, instead_of: _ } =
        question;
    let chosen = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
    let (model, effort) = (chosen(model), chosen(effort));
    let mode = edits.map(|edits| if edits { "edit" } else { "ask" });
    let of = |is_image: bool| attached.iter().filter(|one| one.is_image == is_image).map(|one| one.id.as_str()).collect::<Vec<_>>();
    let (data, budget) = (chosen(terms.data), chosen(terms.budget));
    let (_, allow, deny) = SCOPES[terms.scope];
    let asked = match folder {
        _ if *is_plan => {
            let args = json!({"objetivo": text, "cadena": to, "project": project, "session": session, "data": data, "presupuesto": budget});
            json!({"id": "plan", "args": args, "confirm": is_confirmed})
        }
        None => {
            let to = if to.is_empty() { &["auto".to_owned()][..] } else { to };
            let (auditor, auditor_model) = terms.auditor.clone().unzip();
            let looks_in = terms.looks_in.as_ref().map(|folder| folder.to_string_lossy());
            // Only a choice of Chorastra can be among some of them.
            let prefer = chosen(terms.pool).filter(|_| to == ["auto"]);
            json!({
                "prompt": text, "providers": to, "project": project, "session": session, "images": of(true), "files": of(false),
                "model": model, "effort": effort, "data": data, "presupuesto": budget, "prefer": prefer, "exclude": terms.left_out,
                "repo": looks_in, "connections": terms.connections, "auditor": auditor, "auditor_model": auditor_model.filter(|model| !model.is_empty()),
            })
        }
        Some(folder) if to.len() > 1 => {
            let args = json!({"folder": folder.to_string_lossy(), "task": text, "provider": to, "project": project, "session": session, "data": data, "allow_path": allow, "deny_path": deny});
            json!({"id": "duel", "args": args, "confirm": is_confirmed})
        }
        Some(folder) => {
            let args = json!({"carpeta": folder.to_string_lossy(), "tarea_txt": text, "provider": to.first(), "proyecto": project, "session": session, "modo": mode, "model": model, "effort": effort, "continue_copy": goes_on, "checks_by": checks_by, "data": data, "allow_path": allow, "deny_path": deny, "tool": terms.connections});
            json!({"id": "agent", "args": args, "confirm": is_confirmed})
        }
    };
    asked.as_object().cloned().unwrap_or_default()
}

/// What would go with a message and what it would cost, and who already answered the same. It spends no tokens.
pub fn ahead(home: &Path, about: &Value) -> Answer {
    let context = told(home, api::context::context(home, &object(about.clone())))?;
    let asked = about["prompt"].as_str().unwrap_or_default();
    let is_question = matches!(about["mode"].as_str(), Some("chat" | "council" | "audit")) && !about["session"].is_null();
    let is_alone = about["images"] == 0 && about["files"].as_array().is_none_or(Vec::is_empty);
    let similar = if is_question && is_alone && (12..=1500).contains(&asked.chars().count()) {
        let db = told(home, api::open_session(home))?.db;
        crate::asked::similar(&db, asked, about["project"].as_str(), 2)
    } else {
        None
    };
    Ok(Reply::Told(json!({"context": context, "similar": similar})))
}

/// A message that has what was looked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub place: (String, String),
    pub task: String,
    pub text: String,
}

/// The messages of every chat that have some words, the ones of now first.
pub fn find(home: &Path, words: &str) -> Answer {
    let session = told(home, api::open_session(home))?;
    let found = told(home, crate::commands::search::value_checked(&session, home, words, None).map_err(Into::into))?;
    let hits = found.as_array().into_iter().flatten().map(|hit| Hit {
        place: (word(&hit["project"]), word(&hit["session"])),
        task: word(&hit["task_id"]),
        text: word(&hit["fragmento"]),
    });
    Ok(Reply::Found(hits.collect()))
}

/// What can be named with an @ in a message.
pub fn names(home: &Path, folder: Option<&Path>, word: &str) -> Answer {
    let folder = folder.map(|folder| folder.to_string_lossy()).unwrap_or_default();
    told(home, api::places::mentions(home, texts(home), &folder, word)).map(Reply::Told)
}

/// Test the project with its own command, and write what failed in the message. It spends no tokens.
pub fn failures(home: &Path, project: &str, folder: Option<&Path>) -> Answer {
    let folder = folder.map(|folder| folder.to_string_lossy());
    let ran = told(home, api::checks::run(home, &object(json!({"project": project, "repo": folder}))))?;
    let texts = texts(home);
    if ran["configured"] != true {
        return Ok(Reply::Said(texts.get("checks_not_configured").to_owned()));
    }
    if ran["ok"] == true {
        return Ok(Reply::Said(texts.with("checks_all_passed", &[("duration", &ran["duration_s"].to_string())])));
    }
    let fields = [("command", word(&ran["command"])), ("rc", ran["rc"].to_string()), ("summary", word(&ran["summary"]))];
    Ok(Reply::Text(texts.with("checks_prompt_block", &fields.each_ref().map(|(name, value)| (*name, value.as_str())))))
}

/// Something about the summary that takes the place of the first turns of a chat.
pub fn compact(home: &Path, (project, session): &(String, String), budget: &str, action: Value, state: &CompactionState) -> Answer {
    let mut asked = object(action);
    let budget = Some(budget).filter(|budget| !budget.is_empty());
    asked.extend(object(json!({"project": project, "session": session, "budget": budget})));
    told(home, api::compaction::act(home, &asked, state)).map(Reply::Told)
}

/// What a command answered: that it is on its way, what it will cost, or why it was refused.
fn outcome(home: &Path, response: &Response) -> Answer {
    let said: Value = serde_json::from_slice(&response.body).unwrap_or_default();
    let word = |name: &str| said[name].as_str().unwrap_or_default().to_owned();
    if response.status >= 400 || said["ok"] == false {
        let why = [word("error"), last_lines(&word("out")), texts(home).get("error_generic").to_owned()];
        return Err(why.into_iter().find(|why| !why.is_empty()).unwrap_or_default());
    }
    if said["confirm"] != true {
        return Ok(Reply::Done);
    }
    Ok(Reply::Confirm { title: word("title"), preview: word("preview"), is_costly: said["confirm_spend_required"] == true })
}

fn last_lines(said: &str) -> String {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" ")
}

/// Take some tasks out of what waits for the user.
pub fn dismiss(home: &Path, tasks: &[String]) -> Answer {
    told(home, api::projects::dismiss(home, &object(json!({"dismiss": tasks})))).map(|_| Reply::Done)
}

/// What was spent in the last days, and on what.
pub fn spent(home: &Path, days: u32) -> Answer {
    let read = api::open_session(home).and_then(|session| api::metrics::metrics(&session, home, &days.to_string()));
    told(home, read).map(Reply::Told)
}

/// Ask every client what is left of its quota. It spends no tokens.
pub fn check_quotas(home: &Path) -> Answer {
    let response = told(home, listed::run(home, &object(json!({"id": "models", "args": {"refresh": true}}))))?;
    outcome(home, &response)?;
    let said: Value = serde_json::from_slice(&response.body).unwrap_or_default();
    let is_warning = |line: &&str| line.starts_with("aviso:") || line.starts_with("warning:");
    Ok(Reply::Said(said["out"].as_str().unwrap_or_default().lines().filter(is_warning).collect::<Vec<_>>().join(" ")))
}

/// Say whose account a provider uses.
pub fn confirm_account(home: &Path, provider: &str, label: &str) -> Answer {
    let asked = json!({"id": "account", "args": {"provider": provider, "label": label}});
    outcome(home, &told(home, listed::run(home, &object(asked)))?)
}

pub fn stop(home: &Path, tasks: &[String]) -> Answer {
    for task in tasks {
        let asked = Map::from_iter([("task".to_owned(), Value::from(task.as_str()))]);
        let answer = requests::cancel(home, &asked).and_then(|words| commands::run(home, &words));
        outcome(home, &told(home, answer)?)?;
    }
    Ok(Reply::Done)
}

/// Everything that the program can do, to choose it from a list.
pub fn commands(home: &Path) -> Answer {
    let read = api::open_session(home).map(|session| listed::list(&session, home));
    told(home, read).map(|found| Reply::Told(found.unwrap_or_default()))
}

/// Run one of them. What it answers is told as it is.
pub fn command(home: &Path, asked: &Value) -> Answer {
    let response = told(home, listed::run(home, asked.as_object().unwrap_or(&Map::new())))?;
    let said: Value = serde_json::from_slice(&response.body).unwrap_or_default();
    if response.status >= 400 {
        return Err(said["error"].as_str().unwrap_or_default().to_owned());
    }
    Ok(Reply::Told(said))
}

/// Let an agent do what it proposed, in a new copy. A deal can go without some of its checks.
pub fn approve(home: &Path, task: &str, without: &[usize]) -> Answer {
    let words = requests::approve_plan(home, &asked_about(task, json!({"without": without})));
    outcome(home, &told(home, words.and_then(|words| commands::launch(home, &words)))?)
}

/// Let somebody else correct what failed of a deal, in the same copy.
pub fn try_again(home: &Path, task: &str, by: &Better) -> Answer {
    let mut words = vec!["try-again".to_owned(), format!("--provider={}", by.to)];
    words.extend(
        [("model", by.model), ("effort", by.effort)]
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| format!("--{name}={value}")),
    );
    words.extend(["--".to_owned(), task.to_owned()]);
    outcome(home, &told(home, commands::launch(home, &words))?)
}

/// Run the steps of a plan, once the user has seen what they will do.
pub fn run(home: &Path, run: &Run, is_confirmed: bool) -> Answer {
    let steps: Vec<String> = run.steps.iter().map(i64::to_string).collect();
    let folder = run.folder.as_ref().map(|folder| folder.to_string_lossy());
    let args = json!({"tarea": run.task, "paso": steps, "folder": folder, "confirm_spend": run.is_costly});
    let asked = json!({"id": "plan-run", "args": args, "confirm": is_confirmed});
    let answer = outcome(home, &told(home, listed::run(home, asked.as_object().unwrap_or(&Map::new())))?)?;
    // The command tells its steps for a terminal, and the window already shows them.
    let Reply::Confirm { title, is_costly, .. } = answer else { return Ok(answer) };
    let texts = texts(home);
    let mut preview = texts.with("plan_will_run", &[("steps", &steps.join(", "))]);
    if is_costly {
        preview = [&preview, texts.get("plan_over_limit")].join("\n");
    }
    Ok(Reply::Confirm { title, preview, is_costly })
}

/// Change a step of a plan that has not started.
pub fn rewrite(home: &Path, task: &str, step: i64, change: Value) -> Answer {
    let mut asked = asked_about(task, change);
    asked.insert("step".into(), step.into());
    told(home, api::plans::edit(home, &asked))?;
    Ok(Reply::Done)
}

/// Say whether an answer was of use. With several, each one has its own verdict.
pub fn judge(home: &Path, task: &str, attempt: Option<&str>, is_good: bool) -> Answer {
    let asked = asked_about(task, json!({"value": if is_good { "accepted" } else { "rejected" }, "attempt": attempt}));
    let answer = requests::verdict(home, &asked).and_then(|words| commands::run(home, &words));
    outcome(home, &told(home, answer)?)
}

/// Rename a chat, pin it, or put it away.
pub fn file(home: &Path, project: &str, session: &str, mut change: Value) -> Answer {
    (change["project"], change["session"]) = (project.into(), session.into());
    told(home, api::projects::change_chat(home, &object(change)))?;
    Ok(Reply::Done)
}

/// The same for several. What was decided before one that fails stays decided.
pub fn remember_all(home: &Path, notes: &[i64], is_kept: bool) -> Answer {
    notes.iter().try_fold(Reply::Done, |_, note| remember(home, *note, is_kept))
}

/// Decide about something that a model wants to be remembered.
pub fn remember(home: &Path, note: i64, is_kept: bool) -> Answer {
    notes(home, json!({"id": note, "action": if is_kept { "accept" } else { "reject" }}))
}

fn notes(home: &Path, change: Value) -> Answer {
    let change = object(change);
    if change["action"] == "budget" {
        told(home, api::settings::change_notes_budget(home, &change))?;
        return Ok(Reply::Done);
    }
    let answer = requests::memory(home, &change).and_then(|words| commands::run(home, &words));
    outcome(home, &told(home, answer)?)
}

/// Change something of the whole program, and tell which models it can use then.
pub fn set_up(home: &Path, access: &AccessCache, change: Option<Value>) -> Answer {
    if let Some(change) = change {
        told(home, api::setup::act(home, &object(change), || {}))?;
    }
    let session = told(home, api::open_session(home))?;
    let found = api::setup::read(&session, home, access).ok_or_else(|| session.texts.get("setup_unavailable").to_owned())?;
    Ok(Reply::Told(found))
}

/// Visit the links of the answers from now on, or stop.
pub fn visit_links(home: &Path, is_on: bool) -> Answer {
    told(home, api::setup::act(home, &object(json!({"action": "links", "enabled": is_on})), || {}))?;
    Ok(Reply::Done)
}

/// The skills, after saving one or taking it away if it is asked.
pub fn skills(home: &Path, change: Option<Value>) -> Answer {
    let texts = texts(home);
    if let Some(change) = change {
        let part = |name: &str| change[name].as_str().unwrap_or_default();
        let done = match part("action") {
            "remove" => crate::skills::remove(home, texts, part("name")),
            _ => crate::skills::save(home, texts, part("name"), part("about"), part("body")),
        };
        told(home, done.map_err(Into::into))?;
    }
    let rules = told(home, crate::send::files::Rules::read_checked(home).map_err(Into::into))?;
    Ok(Reply::Told(crate::skills::all(home, None, &rules, texts).iter().map(|one| one.told(texts)).collect()))
}

/// The safety copies, after making one or going back to one if it is asked.
pub fn copies(home: &Path, change: Option<Value>) -> Answer {
    if let Some(change) = change {
        told(home, api::copies::act(home, &object(change)))?;
    }
    Ok(Reply::Told(api::copies::list(home)))
}

/// Whether everything is ready, after deciding about a note that waits if it is asked. It spends no tokens.
pub fn health(home: &Path, decided: Option<(i64, bool)>) -> Answer {
    if let Some((id, is_kept)) = decided {
        notes(home, json!({"id": id, "action": if is_kept { "accept" } else { "reject" }}))?;
    }
    let session = told(home, api::open_session(home))?;
    let found = api::health::health(&session, home).ok_or_else(|| session.texts.get("health_check_failed").to_owned())?;
    Ok(Reply::Told(found))
}

/// An earlier version of the brief of a project.
pub fn brief_before(home: &Path, project: &str, version: &str) -> Answer {
    let found = crate::brief::version(home, project, version);
    found.map(Reply::Text).ok_or_else(|| texts(home).get("err_brief_version_missing").to_owned())
}

/// How the folder of a project is, after doing some of the suggestions if they are asked. `start` is what somebody wants to make
/// in a new one, and what it is for.
pub fn folder(home: &Path, folder: &Path, start: Option<(String, String)>, chosen: Option<Vec<i64>>) -> Answer {
    let folder = folder.to_string_lossy();
    let (kind, about) = start.unwrap_or_default();
    let Some(chosen) = chosen else {
        let start = Some(crate::assistant::Start { kind: &kind, about: &about }).filter(|start| !start.kind.is_empty());
        return told(home, api::init::diagnose(home, &folder, start)).map(Reply::Told);
    };
    let asked = object(json!({"path": folder, "approved": chosen, "confirm": true, "kind": kind, "about": about}));
    let done = told(home, api::init::apply(home, &asked))?;
    Ok(Reply::Told(done))
}

/// What the program knows of what a folder has inside, after reading it or stopping if it is asked.
pub fn land(home: &Path, project: &str, folder: &Path, act: &land::Act) -> Answer {
    let failed = |stop| match stop {
        Stop::Refuse(why) => why,
        _ => texts(home).get("err_unexpected_short").to_owned(),
    };
    match act {
        land::Act::Learn => {
            let args = ["understand", "--project", project, "--", &folder.to_string_lossy()].map(str::to_owned);
            crate::server::commands::start(home, &args, false)?;
        }
        land::Act::Stop => {
            learn::stop(home, project);
        }
        land::Act::Look | land::Act::Ask(_) => {}
    }
    land::state(home, project, folder).map(Reply::Told).map_err(failed)
}

/// What a packed project would have.
pub fn preview(home: &Path, project: &str) -> Answer {
    told(home, api::downloads::preview(home, &|name| (name == "project").then(|| project.to_owned()))).map(Reply::Told)
}

/// Pack a project without some of its parts, in the file that the user chooses.
pub fn pack(home: &Path, project: &str, left_out: &[&str], owner: system::Owner) -> Answer {
    let field = |name: &str| match name {
        "project" => Some(project.to_owned()),
        "confirm" => Some("1".to_owned()),
        "exclude" => Some(left_out.join(",")),
        _ => None,
    };
    let made = told(home, api::downloads::answer(home, "/api/project-bundle", &field))?;
    keep_as(home, &made, owner)
}

/// Add to a project what somebody packed.
pub fn unpack(home: &Path, project: &str, owner: system::Owner) -> Answer {
    let Some(path) = system::choose(system::Wanted::Bundle, owner).into_iter().next() else { return Ok(Reply::Done) };
    let is_huge = std::fs::metadata(&path).is_ok_and(|about| about.len() > crate::server::BUNDLE_LIMIT as u64);
    if is_huge {
        return Err(texts(home).with("err_knowledge_size", &[("limit", &crate::server::BUNDLE_LIMIT.to_string())]));
    }
    let content = std::fs::read(&path).map_err(|error| error.to_string())?;
    told(home, api::downloads::import(home, &content, Some(project))).map(Reply::Told)
}

/// Remember whom the user chose for a way of working, or forget it.
pub fn prefer(home: &Path, project: &str, mode: &str, choice: Value) -> Answer {
    told(home, api::settings::prefer(home, &object(json!({"project": project, "mode": mode, "selection": choice})))).map(|_| Reply::Done)
}

fn templates(home: &Path, project: &str) -> Result<Vec<Template>, String> {
    let session = told(home, api::open_session(home))?;
    told(home, api::templates::list(&session, project)).map(|list| templates_of(&list))
}

/// The text of a template with its fields filled.
pub fn fill(home: &Path, project: &str, name: &str, fields: &[(String, String)]) -> Answer {
    let values: Map<String, Value> = fields.iter().map(|(field, value)| (field.clone(), value.as_str().into())).collect();
    let asked = json!({"action": "expand", "project": project, "name": name, "values": values});
    told(home, api::templates::act(home, &object(asked))).map(|filled| Reply::Text(word(&filled["prompt"])))
}

/// How a project works, and what it remembers.
pub fn rules(home: &Path, project: &str) -> Answer {
    let session = told(home, api::open_session(home))?;
    let found = told(home, api::settings::read(&session, home, project))?;
    let names = |value: &Value| value.as_array().into_iter().flatten().map(word).collect::<Vec<_>>();
    let sql = "SELECT id, kind, text, state FROM notes WHERE closed_at IS NULL AND state IN ('active', 'proposed') \
               AND project IN (?, 'global') ORDER BY kind, id";
    let notes = session.db.query(sql, &[project.into()]).map_err(|error| error.to_string())?;
    let about = told(home, api::projects::about(home, project))?;
    let file = |file: &Value| (word(&file["nombre"]), file["bytes"].as_u64().unwrap_or_default());
    let note = |row: &Vec<crate::db::Cell>| Note {
        id: row[0].int(),
        kind: row[1].text().to_owned(),
        text: row[2].text().to_owned(),
        is_proposed: row[3].text() == "proposed",
    };
    let version = |one: &Value| (word(&one["version"]), one["chars"].as_u64().unwrap_or_default());
    let sql = "SELECT kind, COUNT(*) FROM tasks WHERE COALESCE(json_extract(meta, '$.project'), json_extract(meta, '$.proyecto'), \
               'general')=? AND kind IN ('plan', 'agent') GROUP BY kind";
    let jobs = session.db.query(sql, &[project.into()]).map_err(|error| error.to_string())?;
    let count = |kind: &str| jobs.iter().find(|row| row[0].text() == kind).map_or(0, |row| row[1].int());
    let tested = |place: &str| {
        let ended = Some(&found["test_results"][place]).filter(|ended| ended.is_object())?;
        Some(Tested { is_real: place == "real", code: ended["rc"].as_i64(), seconds: ended["duration"].as_f64().unwrap_or_default() })
    };
    let allowed = &found["permisos"];
    Ok(Reply::Rules(
        Box::new(Rules {
            chain: names(&found["orquestacion"]["cadena"]),
            executors: names(&found["orquestacion"]["ejecutores"]),
            mode: word(&allowed["modo"]),
            limit: allowed["umbral_tokens"].as_u64(),
            helper: word(&found["auxiliary_model"]),
            helpers: names(&found["local_providers"]),
            notes: notes.iter().map(note).collect(),
            notes_size: allowed["memory_budget"].as_i64().unwrap_or(crate::send::project::NOTES_BUDGET),
            brief: word(&about["ficha"]),
            proposed: crate::brief::proposal(home, project).flatten(),
            versions: about["ficha_historial"].as_array().into_iter().flatten().map(version).collect(),
            plans: count("plan"),
            agents: count("agent"),
            instructions: word(&about["instrucciones"]),
            files: about["conocimiento"].as_array().into_iter().flatten().map(file).collect(),
            templates: templates(home, project)?,
            tests: line_of(&names(&allowed["pruebas"])),
            test_time: allowed["pruebas_timeout_s"].as_u64().unwrap_or(600),
            connections: connections::list(home, project)?,
            tested: ["copia", "real"].into_iter().filter_map(tested).collect(),
        }),
        Vec::new(),
    ))
}

/// Change how a project works, and tell how it is left.
pub fn change(home: &Path, project: &str, change: Change) -> Answer {
    let mut refused = Vec::new();
    let change = match change {
        Change::Choose(owner) => Change::Add(system::choose(system::Wanted::Files, owner)),
        change => change,
    };
    match change {
        Change::Rules(mut change) => {
            change["project"] = project.into();
            told(home, api::settings::write(home, &object(change)))?;
        }
        Change::Notes(mut change) => {
            change["project"] = project.into();
            notes(home, change)?;
        }
        Change::Instructions(text) => {
            told(home, api::projects::instruct(home, &object(json!({"project": project, "instrucciones": text}))))?;
        }
        Change::Add(files) => {
            // Each one by itself, so that one that is refused does not stop the rest.
            for file in files {
                if let Err(why) = know(home, project, &format!("--add={}", file.display())) {
                    refused.push(format!("{}: {why}", file.file_name().unwrap_or_default().to_string_lossy()));
                }
            }
        }
        Change::Connection(change) => drop(connections::change(home, project, change)?),
        Change::Template(mut change) => {
            change["project"] = project.into();
            told(home, api::templates::act(home, &object(change)))?;
        }
        Change::Brief { text, before } => {
            told(home, api::write_brief(home, &object(json!({"project": project, "texto": text, "anterior": before}))))?;
        }
        Change::BriefUpdate | Change::BriefProposal(_) => {
            let action = match change {
                Change::BriefUpdate => "update",
                Change::BriefProposal(true) => "accept",
                _ => "discard",
            };
            let words = ["brief", project, action].map(str::to_owned);
            outcome(home, &told(home, commands::run(home, &words))?)?;
        }
        Change::Remove(name) => know(home, project, &format!("--remove={name}"))?,
        Change::Choose(_) => {}
    }
    match rules(home, project)? {
        Reply::Rules(rules, _) => Ok(Reply::Rules(rules, refused)),
        other => Ok(other),
    }
}

/// Change what a project knows, with the command that checks each file.
fn know(home: &Path, project: &str, option: &str) -> Result<(), String> {
    let words = ["project", option, "--", project].map(str::to_owned);
    outcome(home, &told(home, commands::run(home, &words))?).map(|_| ())
}

/// Keep some files for a question. A folder among them is where the agents will work.
pub fn attach(home: &Path, paths: &[PathBuf]) -> Answer {
    if let Some(folder) = paths.iter().find(|path| path.is_dir()) {
        return Ok(Reply::Folder(folder.clone()));
    }
    let (mut kept, mut refused) = (Vec::new(), Vec::new());
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match keep(home, path, &name) {
            Ok(one) => kept.push(one),
            Err(why) => refused.push(if why.starts_with(&name) { why } else { format!("{name}: {why}") }),
        }
    }
    Ok(Reply::Attached(kept, refused))
}

fn keep(home: &Path, path: &Path, name: &str) -> Result<Attachment, String> {
    let end = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let is_image = ["png", "jpg", "jpeg", "webp"].contains(&end.as_str());
    let (limit, key) = if is_image { (IMAGE_MAX, "file_too_large_image") } else { (TEXT_MAX, "file_too_large_text") };
    // Asked before reading it, because it can be of any size.
    if path.metadata().map_err(|error| error.to_string())?.len() > limit {
        return Err(texts(home).with(key, &[("name", name)]));
    }
    let content = std::fs::read(path).map_err(|error| error.to_string())?;
    if is_image {
        return keep_image(home, &content, name);
    }
    // The name travels with its marks escaped, as from the pages.
    let kept = told(home, uploads::attach(home, Some(&name.replace('%', "%25")), None, &content))?;
    Ok(Attachment { id: word(&kept["sha256_16"]), name: word(&kept["nombre"]), is_image })
}

fn keep_image(home: &Path, content: &[u8], name: &str) -> Result<Attachment, String> {
    let kept = told(home, uploads::image(home, content))?;
    Ok(Attachment { id: word(&kept["sha256_16"]), name: name.to_owned(), is_image: true })
}

/// Keep a message that is too long as a file that goes with it. What stays begins as it did, which gives the chat its title.
pub fn shorten(home: &Path, text: &str) -> Answer {
    const TITLE: usize = 80;
    let kept = told(home, uploads::attach(home, Some(uploads::MESSAGE), None, text.trim().as_bytes()))?;
    let first = text.lines().map(|line| line.trim_start_matches('#').trim()).find(|line| !line.is_empty()).unwrap_or_default();
    let title: String = first.chars().take(TITLE).collect();
    let now = format!("{title}\n\n{}", texts(home).get("long_message"));
    let file = Attachment { id: word(&kept["sha256_16"]), name: word(&kept["nombre"]), is_image: false };
    Ok(Reply::Shortened { was: text.to_owned(), now, file })
}

/// Keep the image in the clipboard, if there is one.
pub fn paste(home: &Path) -> Answer {
    let Some(content) = crate::system::copied_image() else { return Ok(Reply::Done) };
    let name = texts(home).get("screenshot_name");
    if content.len() as u64 > IMAGE_MAX {
        return Err(texts(home).with("file_too_large_image", &[("name", name)]));
    }
    Ok(Reply::Attached(vec![keep_image(home, &content, name)?], Vec::new()))
}

pub fn changes(home: &Path, task: &str) -> Answer {
    read_changes(home, task).map(Reply::Changes)
}

fn read_changes(home: &Path, task: &str) -> Result<Changes, String> {
    let found = told(home, api::review::changes(home, task))?;
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let outside: Vec<String> = list(&found["scope_violations"]).iter().map(|one| word(&one["path"])).collect();
    let line = |line: &Value| (line[0].as_str().and_then(|sign| sign.chars().next()).unwrap_or(' '), word(&line[1]));
    let block = |block: &Value| Block {
        id: block["id"].as_i64().unwrap_or_default(),
        header: word(&block["header"]),
        lines: list(&block["lines"]).iter().map(line).collect(),
    };
    let file = |file: &Value| ChangedFile {
        path: word(&file["path"]),
        status: word(&file["status"]),
        is_binary: file["binary"] == true,
        is_outside: outside.contains(&word(&file["path"])),
        plus: file["plus"].as_u64().unwrap_or_default(),
        minus: file["minus"].as_u64().unwrap_or_default(),
        blocks: list(&file["hunks"]).iter().map(block).collect(),
    };
    let events = api::open_session(home).and_then(|session| api::streams::agent(&session, home, task, "")).unwrap_or_default();
    let is_undone = is_set(found["undone"].get("undone"));
    let is_applied = !is_undone && is_set(found["applied"].get("applied"));
    let tests = found["pruebas"].get(scope(is_applied)).filter(|tests| tests.is_object());
    let commit = found["commit"]["sha"].as_str().map(|sha| sha.chars().take(12).collect());
    Ok(Changes {
        around: around(texts(home), &found),
        folder: word(&found["folder"]),
        files: list(&found["files"]).iter().map(file).collect(),
        is_discarded: found["discarded"] == true,
        can_undo: found["undo_available"] == true,
        is_applied,
        tests: tests.map(|tests| Tests {
            code: tests["rc"].as_i64(),
            seconds: tests["duracion"].as_f64().unwrap_or_default(),
            said: word(&tests["salida"]),
        }),
        can_commit: is_applied && commit.is_none() && found["mode"] == "worktree",
        commit,
        left_out: list(&found["dirty"]).iter().map(word).collect(),
        events: list(&events["lines"]).iter().map(word).collect(),
    })
}

fn around(texts: &Texts, found: &Value) -> Vec<Around> {
    let mut out = Vec::new();
    for one in found["clashes"].as_array().into_iter().flatten() {
        let failed = if one["tests"]["rc"] == 0 { String::new() } else { word(&one["tests"]["salida"]) };
        let said = clash::told(one, texts);
        let last = said.len().saturating_sub(1);
        let detail = |at: usize| if at == last { failed.clone() } else { String::new() };
        out.extend(said.into_iter().enumerate().map(|(at, (said, is_bad))| Around { said, is_bad, detail: detail(at) }));
    }
    for (joins, key) in [(false, "moved_same"), (true, "moved_joins")] {
        let moved = found["moved"].as_array().into_iter().flatten().filter(|one| one["joins"] == joins);
        let files = moved.map(|one| word(&one["path"])).collect::<Vec<_>>().join(", ");
        if !files.is_empty() {
            out.push(Around { said: texts.with(key, &[("files", &files)]), is_bad: !joins, detail: String::new() });
        }
    }
    out
}

/// The name that the program gives to the place where the project is tested.
fn scope(is_applied: bool) -> &'static str {
    if is_applied { "real" } else { "copia" }
}

/// Test the project where the changes are. A command that the user has just accepted is kept first.
pub fn test(home: &Path, task: &str, is_applied: bool, accepted: Option<(String, Vec<String>)>) -> Answer {
    if let Some((project, words)) = accepted {
        told(home, api::settings::write(home, &object(json!({"project": project, "pruebas": words}))))?;
    }
    let done = told(home, api::tests::run(home, &asked_about(task, json!({"scope": scope(is_applied)}))))?;
    if done["resultado"].is_object() {
        return Ok(Reply::Decided { said: Vec::new(), is_bad: false, now: read_changes(home, task)? });
    }
    let words: Vec<String> = done["sugerencia"].as_array().into_iter().flatten().map(word).collect();
    if words.is_empty() {
        return Err(texts(home).get("configure_tests").to_owned());
    }
    Ok(Reply::Asked(Ask::Tests { project: word(&done["project"]), words }))
}

/// Keep in Git only what was applied, once the user has seen what goes in.
pub fn commit(home: &Path, task: &str, message: &str, is_confirmed: bool) -> Answer {
    let asked = json!({"id": "commit-task", "args": {"tarea": task, "mensaje": message}, "confirm": is_confirmed});
    match outcome(home, &told(home, listed::run(home, &object(asked)))?)? {
        Reply::Confirm { preview, .. } => {
            // The first line names the task and the last one is for a terminal.
            let lines: Vec<&str> = preview.lines().map(str::trim).filter(|line| !line.is_empty() && !line.contains("--yes")).collect();
            Ok(Reply::Asked(Ask::Commit { message: message.to_owned(), about: lines[1.min(lines.len())..].join("\n") }))
        }
        _ => Ok(Reply::Decided { said: Vec::new(), is_bad: false, now: read_changes(home, task)? }),
    }
}

/// Write the chosen changes in the folder of the user. What cannot be written is told, and the rest can be undone.
pub fn apply(home: &Path, task: &str, chosen: &Selection) -> Answer {
    let chosen: Map<String, Value> = chosen.iter().map(|(path, blocks)| (path.clone(), json!(blocks))).collect();
    let done = told(home, api::review::apply(home, &asked_about(task, json!({"selection": chosen, "join": true}))))?;
    let texts = texts(home);
    let applied: Vec<String> = done["applied"].as_array().into_iter().flatten().map(word).collect();
    let first = if applied.is_empty() {
        texts.get("no_files_applied").to_owned()
    } else {
        let [count, plus, minus] = [applied.len().to_string(), done["plus"].to_string(), done["minus"].to_string()];
        texts.with("applied_summary", &[("count", &count), ("files", &applied.join(", ")), ("plus", &plus), ("minus", &minus)])
    };
    decided(home, task, first, &done["conflicts"], "change_conflict")
}

pub fn discard(home: &Path, task: &str) -> Answer {
    told(home, api::review::discard(home, &asked_about(task, json!({}))))?;
    decided(home, task, texts(home).get("copy_discarded_unchanged").to_owned(), &Value::Null, "change_conflict")
}

/// Take back what was applied. What the user has changed since then stays. Without a yes, only tell what would happen.
pub fn undo(home: &Path, task: &str, is_confirmed: bool) -> Answer {
    if !is_confirmed {
        let preview = told(home, api::review::undo_preview(home, task))?;
        let texts = texts(home);
        let file = |one: &Value| {
            let path = word(&one["path"]);
            let action = match one["action"].as_str().unwrap_or_default() {
                "conflict" => return texts.with("undo_conflict_item", &[("path", &path), ("reason", texts.get(why_kept(&one["reason"])))]),
                "restore" => "undo_action_restore",
                "recreate" => "undo_action_recreate",
                "delete" => "undo_action_delete",
                _ => "undo_action_noop",
            };
            format!("{path}: {}", texts.get(action))
        };
        let list = |name: &str| preview[name].as_array().map(Vec::as_slice).unwrap_or_default();
        let mut files: Vec<String> = list("items").iter().map(file).collect();
        if !list("conflicts").is_empty() {
            files.push(texts.get("undo_preserves_user_work").to_owned());
        }
        return Ok(Reply::Asked(Ask::Undo { files, is_possible: !list("revertible").is_empty() }));
    }
    let done = told(home, api::review::undo(home, &asked_about(task, json!({"confirm": true}))))?;
    let first = texts(home).get("applied_changes_undone").to_owned();
    let conflicts = done["conflicts"].as_array().into_iter().flatten();
    let conflicts = conflicts.map(|one| json!({"path": one["path"], "reason": texts(home).get(why_kept(&one["reason"]))}));
    decided(home, task, first, &conflicts.collect(), "undo_conflict_item")
}

/// The text for why a file was not taken back.
fn why_kept(reason: &Value) -> &'static str {
    match reason.as_str().unwrap_or_default() {
        "modified_by_user" => "undo_reason_modified",
        "deleted_by_user" => "undo_reason_deleted",
        "recreated_by_user" => "undo_reason_recreated",
        "replaced_with_dir" => "undo_reason_dir",
        "missing_backup" => "undo_reason_missing_backup",
        "write_failed" => "conflict_write",
        _ => "undo_reason_already",
    }
}

fn asked_about(task: &str, mut more: Value) -> Map<String, Value> {
    more["task"] = task.into();
    object(more)
}

fn object(value: Value) -> Map<String, Value> {
    if let Value::Object(fields) = value { fields } else { Map::new() }
}

fn decided(home: &Path, task: &str, first: String, conflicts: &Value, key: &str) -> Answer {
    let conflict = |one: &Value| texts(home).with(key, &[("path", &word(&one["path"])), ("reason", &word(&one["reason"]))]);
    let conflicts: Vec<String> = conflicts.as_array().into_iter().flatten().map(conflict).collect();
    let is_bad = !conflicts.is_empty();
    Ok(Reply::Decided { said: std::iter::once(first).chain(conflicts).collect(), is_bad, now: read_changes(home, task)? })
}

fn word(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::process::Command;

    use super::*;
    use crate::text::words_of;

    const PLAN: &str = "STEP 1 | mine | text | Say one\nSTEP 2 | mine | edit | Change it\nRISKS: none";
    const CHANGE: &str = "a.txt\n<<<<<<< SEARCH\none\n=======\ntwo\n>>>>>>> REPLACE\n\nDone.";

    /// A local model that always answers the same.
    fn model() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream.unwrap());
                let (mut line, mut length) = (String::new(), 0);
                while stream.read_line(&mut line).unwrap_or_default() > 2 {
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut asked = vec![0; length];
                let _ = stream.read_exact(&mut asked);
                let is_plan = String::from_utf8_lossy(&asked).contains("Return only a work plan");
                let said = if is_plan { PLAN } else { CHANGE };
                let said = json!({"message": {"content": said}, "done": true, "prompt_eval_count": 2, "eval_count": 1}).to_string() + "\n";
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", said.len());
                let _ = stream.get_mut().write_all((head + &said).as_bytes());
            }
        });
        format!("http://{address}")
    }

    /// A data folder whose only model is the local one, and a folder with a file under Git.
    fn start(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let place = std::env::temp_dir().join(format!("chorastra-native-{name}-{}", std::process::id()));
        let (home, folder) = (place.join("home"), place.join("folder"));
        // Another run that had this number may have left its own.
        let _ = std::fs::remove_dir_all(&place);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let mine = json!({"name": "mine", "model": "mine", "style": "ollama", "vision": false, "url": model()});
        std::fs::write(home.join("config.json"), json!({"language": "en", "local_models": [mine]}).to_string()).unwrap();
        std::fs::write(folder.join("a.txt"), "one\n").unwrap();
        let git = |words: &[&str]| assert!(Command::new("git").current_dir(&folder).args(words).output().unwrap().status.success());
        git(&["init", "-q"]);
        git(&["add", "a.txt"]);
        git(&["config", "user.name", "a"]);
        git(&["config", "user.email", "a@example.org"]);
        git(&["commit", "-qm", "one"]);
        (place, home, folder)
    }

    /// Wait until something is written in the database.
    fn wait_for(home: &Path, sql: &str) -> String {
        let read = || {
            let db = crate::db::Db::open(&home.join("chorastra.db"), 1000).ok()?;
            db.query(sql, &[]).ok()?.first().map(|row| row[0].text().to_owned())
        };
        let wait = || std::thread::sleep(std::time::Duration::from_millis(100));
        (0..300).find_map(|_| read().or_else(|| (wait(), None).1)).unwrap()
    }

    /// Take the folders away. A program that has just told its answer may still be closing its files.
    fn leave(place: &Path) {
        let is_gone = || std::fs::remove_dir_all(place).is_ok() || !place.exists();
        assert!((0..100).any(|_| is_gone() || (std::thread::sleep(std::time::Duration::from_millis(100)), false).1), "{}", place.display());
    }

    #[test]
    fn a_reason_comes_without_the_marks_of_a_terminal() {
        assert_eq!(the_reason("  ✗ rejected  No eligible provider: it is off"), "No eligible provider: it is off");
        assert_eq!(the_reason("✗ it is off"), "✗ it is off");
        assert_eq!(the_reason(" two  words "), "two  words");
    }

    /// The steps of a plan run only once they are accepted, and an answer gets its verdict.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn a_plan_waits_for_the_user_and_then_does_its_steps() {
        let (place, home, folder) = start("plan");
        let words = ["orchestrator", "garden", "--chain=mine", "--executors=mine"].map(str::to_owned);
        assert!(commands::run(&home, &words).is_ok_and(|said| said.status == 200));
        let (project, session, text) = ("garden".to_owned(), "one".to_owned(), "do it".to_owned());
        let question = Question { project, session, text, is_plan: true, to: vec!["mine".into()], ..Question::default() };
        assert!(matches!(send(&home, &question, true), Ok(Reply::Done)));
        let plan = wait_for(&home, "SELECT id FROM tasks WHERE kind='plan' AND json_extract(meta, '$.plan') IS NOT NULL");
        assert!(rewrite(&home, &plan, 1, json!({"text": "Say two"})).is_ok());

        let steps = Run { task: plan.clone(), steps: vec![1, 2], folder: Some(folder.clone()), is_costly: false };
        let Ok(Reply::Confirm { preview, is_costly, .. }) = run(&home, &steps, false) else { panic!("not asked") };
        assert_eq!((preview.contains("1, 2"), preview.contains("--"), is_costly), (true, false, false));
        let count = |sql: &str| crate::db::Db::open(&home.join("chorastra.db"), 1000).unwrap().query(sql, &[]).unwrap().len();
        assert_eq!(count("SELECT id FROM tasks"), 1);
        assert!(matches!(run(&home, &steps, true), Ok(Reply::Done)));
        wait_for(&home, "SELECT id FROM tasks WHERE json_extract(meta, '$.ejecutado')=1");
        assert_eq!(count("SELECT id FROM tasks WHERE status='completed'"), 3);
        assert_eq!(std::fs::read_to_string(folder.join("a.txt")).unwrap(), "one\n");
        assert!(rewrite(&home, &plan, 1, json!({"text": "late"})).is_err());

        let first = wait_for(&home, "SELECT id FROM tasks WHERE objective='Say two'");
        assert!(matches!(judge(&home, &first, None, false), Ok(Reply::Done)));
        assert_eq!(count("SELECT id FROM tasks WHERE json_extract(meta, '$.verdict')='rechazada'"), 1);
        leave(&place);
    }

    /// Another model reads an answer, and a message that is written again goes on in a chat of its own with its file.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn an_answer_is_reviewed_and_a_message_is_changed_in_a_new_chat() {
        let (place, home, _) = start("again");
        let note = place.join("note.md");
        std::fs::write(&note, "water at seven").unwrap();
        let Ok(Reply::Attached(attached, _)) = attach(&home, &[note]) else { panic!("not kept") };
        let ask = |text: &str, attached: &[Attachment]| Question {
            project: "garden".into(),
            session: "one".into(),
            text: text.into(),
            to: vec!["mine".into()],
            attached: attached.to_vec(),
            ..Question::default()
        };
        let done = |text: &str| wait_for(&home, &format!("SELECT id FROM tasks WHERE status='completed' AND objective LIKE '{text}'"));
        assert!(matches!(send(&home, &ask("first", &[]), true), Ok(Reply::Done)));
        done("first");
        assert!(matches!(send(&home, &ask("second", &attached), true), Ok(Reply::Done)));
        let second = done("second");

        let opinion = Opinion { task: second.clone(), by: "mine".into(), model: String::new(), is_critique: true };
        assert!(matches!(consult(&home, &opinion, false), Ok(Reply::Confirm { .. })));
        assert!(matches!(consult(&home, &opinion, true), Ok(Reply::Done)));
        assert!(wait_for(&home, "SELECT objective FROM tasks WHERE status='completed' AND kind='critique'").ends_with(&second));

        let Ok(Reply::Attached(again, _)) = attached_to(&home, &second) else { panic!("not found") };
        assert_eq!(again, attached);
        let changed = Question { instead_of: Some(second.clone()), ..ask("better", &again) };
        let Ok(Reply::Branch(session)) = send(&home, &changed, true) else { panic!("not sent") };
        done("better");
        let told = |session: &str| {
            let db = crate::db::Db::open(&home.join("chorastra.db"), 1000).unwrap();
            crate::chats::turns(&db, "garden", session).unwrap().iter().map(|turn| turn.row[3].text().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!((told(&session), told("one").len()), (vec!["first".to_owned(), "better".into()], 3));
        let Ok(Reply::Branch(session)) = branch(&home, "garden", "one", &second) else { panic!("not split") };
        assert_eq!(told(&session), ["first", "second"]);
        let titles = wait_for(&home, "SELECT group_concat(title, ', ') FROM session_meta");
        assert_eq!(titles, "first · rama 2, first · rama 3");

        // One that is refused does not leave an empty chat in the list.
        let wrong = Question { to: vec!["nobody".into()], ..changed };
        assert!(send(&home, &wrong, true).is_err());
        let db = crate::db::Db::open(&home.join("chorastra.db"), 1000).unwrap();
        assert_eq!(db.query("SELECT session FROM session_meta WHERE estado='eliminado'", &[]).unwrap().len(), 1);
        drop(db);
        leave(&place);
    }

    #[test]
    fn a_question_carries_its_model_and_effort_only_when_they_are_chosen() {
        let home = std::env::temp_dir();
        let words = |model: &str, effort| {
            let question = Question { text: "how".into(), to: vec!["claude".into()], model: model.into(), effort, ..Question::default() };
            let question = Question { project: "garden".into(), session: "one".into(), ..question };
            requests::ask(&home, &asked(&question, false)).unwrap_or_default().join(" ")
        };
        let (chosen, usual) = (words("opus", "high"), words("", ""));
        assert!(
            chosen.contains("--model") && chosen.contains("opus") && chosen.contains("--effort") && chosen.contains("high"),
            "{chosen}"
        );
        assert!(usual.contains("claude") && !usual.contains("--model") && !usual.contains("--effort"), "{usual}");
    }

    /// What is changed in the page of a project is what the page shows next, and a chat that is put away comes back whole.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that keeps the notes"]
    fn a_project_is_left_as_the_user_says() {
        let (place, home, _) = start("rules");
        let settled = |answer: Answer| match answer {
            Ok(Reply::Rules(rules, refused)) => (*rules, assert!(refused.is_empty())).0,
            Err(why) => panic!("{why}"),
            Ok(_) => panic!("no rules"),
        };
        let set = |given: Change| settled(change(&home, "garden", given));
        assert_eq!(settled(rules(&home, "garden")).limit, Some(50_000));
        let now = set(Change::Rules(json!({"cadena": ["mine", "claude"], "ejecutores": ["mine"]})));
        assert_eq!((now.chain, now.executors), (vec!["mine".to_owned(), "claude".into()], vec!["mine".to_owned()]));
        let now = set(Change::Rules(json!({"modo": "plan", "umbral_tokens": null, "auxiliary_model": "mine"})));
        assert_eq!((now.mode.as_str(), now.limit, now.helper.as_str(), now.chain.len()), ("plan", None, "mine", 2));
        assert_eq!(settled(rules(&home, "choir")).mode, "preguntar");
        assert!(change(&home, "garden", Change::Rules(json!({"cadena": ["nobody"]}))).is_err());

        let now = set(Change::Notes(json!({"action": "add", "kind": "objective", "text": "Water less"})));
        assert_eq!((now.notes.len(), now.notes[0].text.as_str(), now.notes[0].is_proposed), (1, "Water less", false));
        assert_eq!(set(Change::Notes(json!({"action": "budget", "memory_budget": 3000}))).notes_size, 3000);
        assert!(set(Change::Notes(json!({"action": "close", "id": now.notes[0].id}))).notes.is_empty());

        assert_eq!(set(Change::Instructions("Short.\nIn Spanish.".into())).instructions, "Short.\nIn Spanish.");
        assert!(set(Change::Instructions(String::new())).instructions.is_empty());
        let (one, other, image) = (place.join("plan.md"), place.join("folder/plan.md"), place.join("photo.png"));
        for (path, text) in [(&one, "first"), (&other, "second"), (&image, "none")] {
            std::fs::write(path, text).unwrap();
        }
        // A file with the name of another one does not take its place, and one that is refused does not stop the rest.
        let Ok(Reply::Rules(now, refused)) = change(&home, "garden", Change::Add(vec![one.clone(), image, other])) else {
            panic!("not added")
        };
        assert_eq!((now.files, refused.len()), (vec![("plan-2.md".into(), 6), ("plan.md".into(), 5)], 1));
        assert!(refused[0].starts_with("photo.png: "), "{refused:?}");
        assert_eq!(set(Change::Remove("plan-2.md".into())).files, [("plan.md".to_owned(), 5)]);
        assert!(one.is_file());

        let write = |name: &str, body: &str, original: Value| {
            change(&home, "garden", Change::Template(json!({"action": "save", "name": name, "body": body, "original": original})))
        };
        assert!(write("Water", "Water the {{what}} {{when}}.", Value::Null).is_ok());
        assert!(write("water", "again", Value::Null).is_err());
        let now = settled(write("Watering", "Water the {{what}} {{when}}.", json!("Water"))).templates;
        assert_eq!((now.len(), now[0].name.as_str(), now[0].fields.join(" ").as_str()), (1, "Watering", "what when"));
        let given = |when: &str| [("what".to_owned(), "seeds".to_owned()), ("when".to_owned(), when.to_owned())];
        assert!(matches!(fill(&home, "garden", "Watering", &given("today")), Ok(Reply::Text(text)) if text == "Water the seeds today."));
        assert!(fill(&home, "garden", "Watering", &given("today")[..1]).is_err());
        assert!(set(Change::Template(json!({"action": "remove", "name": "Watering"}))).templates.is_empty());

        let brief = |text: &str, before: &str| Change::Brief { text: text.into(), before: before.into() };
        let now = set(brief("## Objetivo\nGrow beans", ""));
        assert!(now.brief.contains("Grow beans") && now.versions.is_empty() && now.proposed.is_none());
        assert!(change(&home, "garden", brief("## Objetivo\nx", "another")).is_err());
        let after = set(brief("## Objetivo\nGrow peas", &now.brief));
        assert!(after.brief.contains("peas") && after.versions.len() == 1);
        let before = brief_before(&home, "garden", &after.versions[0].0);
        assert!(matches!(before, Ok(Reply::Text(text)) if text.contains("beans")));
        assert!(brief_before(&home, "garden", "../ficha").is_err());

        let told = |answer: Answer| match answer {
            Ok(Reply::Told(found)) => found,
            _ => panic!("it was refused"),
        };
        assert_eq!(told(preview(&home, "garden"))["brief"]["present"], true);
        let beds = home.join("beds");
        std::fs::create_dir_all(&beds).unwrap();
        let first = told(folder(&home, &beds, None, None));
        let one = first["proposals"][0]["n"].as_i64().unwrap();
        let done = told(folder(&home, &beds, None, Some(vec![one])));
        assert_eq!(
            (&done["results"][0]["done"], done["diagnosis"]["proposals"].as_array().unwrap().len() + 1),
            (&json!(true), first["proposals"].as_array().unwrap().len())
        );
        assert!(folder(&home, &home.join("nowhere"), None, None).is_err());
        assert_eq!(told(copies(&home, Some(json!({"action": "now"})))).as_array().unwrap().len(), 1);
        assert!(copies(&home, Some(json!({"action": "restore", "name": "x", "confirm": true}))).is_err());
        let choice = json!({"providers": ["mine"], "model": "", "auditor": "", "auditor_model": ""});
        assert!(prefer(&home, "garden", "chat", choice.clone()).is_ok() && prefer(&home, "garden", "council", choice).is_err());
        assert!(prefer(&home, "garden", "chat", Value::Null).is_ok());

        let line = "python -m \"my tests\"";
        assert_eq!(set(Change::Rules(json!({"pruebas": words_of(line)}))).tests, line);
        assert!(set(Change::Rules(json!({"pruebas": null}))).tests.is_empty());

        for state in [json!("archivado"), json!("eliminado"), Value::Null] {
            assert!(file(&home, "garden", "one", json!({"estado": state})).is_ok());
        }
        assert!(file(&home, "garden", "one", json!({"title": ""})).is_err());
        leave(&place);
    }

    /// A message that waits goes out when its time comes, at once, or never.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn a_message_waits_for_its_time() {
        let (place, home, folder) = start("later");
        crate::db::prepare_home(&home);
        let sender = LaterSender::start(home.clone(), Default::default());
        let ask = |text: &str| Question {
            project: "garden".into(),
            session: "one".into(),
            text: text.into(),
            to: vec!["mine".into()],
            ..Question::default()
        };
        let tomorrow = When::At(crate::clock::now() + 86_400.0);
        let agent = Question { folder: Some(folder), edits: Some(true), ..ask("change it") };
        let plan = Question { is_plan: true, ..ask("a plan") };
        for question in [&ask("first"), &agent, &plan] {
            assert!(matches!(postpone(&home, question, &tomorrow, &sender), Ok(Reply::Done)));
        }
        assert!(postpone(&home, &ask("late"), &When::At(1.0), &sender).is_err());
        assert!(postpone(&home, &ask("never"), &When::Renewed("mine".into()), &sender).is_err());
        let waiting = || {
            let db = crate::db::Db::open(&home.join("chorastra.db"), 1000).unwrap();
            let rows = db.query("SELECT id, kind FROM scheduled WHERE state='waiting' ORDER BY id", &[]).unwrap();
            rows.iter().map(|row| (row[0].int(), row[1].text().to_owned())).collect::<Vec<_>>()
        };
        let all = waiting();
        assert_eq!(all.iter().map(|(_, kind)| kind.as_str()).collect::<Vec<_>>(), ["ask", "agent", "plan"]);
        assert!(settle(&home, all[2].0, false, &sender).is_ok() && settle(&home, all[2].0, true, &sender).is_err());
        for (id, _) in &all[..2] {
            assert!(settle(&home, *id, true, &sender).is_ok());
        }
        assert!(waiting().is_empty());
        for kind in ["ask", "agent"] {
            wait_for(&home, &format!("SELECT id FROM tasks WHERE status='completed' AND kind='{kind}'"));
        }

        // A message that is written again waits in its own chat.
        let first = wait_for(&home, "SELECT id FROM tasks WHERE objective='first'");
        let again = Question { instead_of: Some(first), ..ask("better") };
        let Ok(Reply::Branch(session)) = postpone(&home, &again, &tomorrow, &sender) else { panic!("not left") };
        assert_eq!(wait_for(&home, "SELECT session FROM scheduled WHERE state='waiting'"), session);
        sender.stop();
        leave(&place);
    }

    /// The project is tested in the copy and in the folder, and Git keeps only what was applied.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn what_was_applied_is_tested_and_kept_in_git() {
        let (place, home, folder) = start("commit");
        let (project, session, text) = ("garden".to_owned(), "one".to_owned(), "change it".to_owned());
        let question = Question { project, session, text, to: vec!["mine".into()], edits: Some(true), ..Question::default() };
        assert!(matches!(send(&home, &Question { folder: Some(folder.clone()), ..question }, true), Ok(Reply::Done)));
        let task = wait_for(&home, "SELECT id FROM tasks WHERE status='completed'");
        let now = |answer: Answer| match answer {
            Ok(Reply::Decided { now, .. } | Reply::Changes(now)) => now,
            Err(why) => panic!("{why}"),
            Ok(_) => panic!("not decided"),
        };
        let code = |changes: &Changes| changes.tests.as_ref().map(|tests| tests.code);

        // Nobody has said how to test this folder, and nothing in it tells.
        assert!(test(&home, &task, false, None).is_err());
        let words = |line: &str| Some(("garden".to_owned(), words_of(line)));
        let tested = now(test(&home, &task, false, words("git --version")));
        assert_eq!((code(&tested), tested.is_applied, tested.can_commit), (Some(Some(0)), false, false));
        assert!(tested.tests.is_some_and(|tests| tests.said.starts_with("git version")));

        std::fs::write(folder.join("b.txt"), "mine\n").unwrap();
        let applied = now(apply(&home, &task, &vec![("a.txt".into(), None)]));
        assert_eq!((code(&applied), applied.is_applied, applied.can_commit), (None, true, true));
        assert_eq!(code(&now(test(&home, &task, true, words("git nothing")))), Some(Some(1)));
        let Ok(Reply::Asked(Ask::Commit { message, about })) = commit(&home, &task, "Change a", false) else { panic!("not asked") };
        assert!(message == "Change a" && about.contains("a.txt") && !about.contains("--yes") && !about.contains(&task), "{about}");
        let git =
            |words: &[&str]| String::from_utf8(Command::new("git").current_dir(&folder).args(words).output().unwrap().stdout).unwrap();
        assert_eq!(git(&["rev-list", "--count", "HEAD"]).trim(), "1");
        let kept = now(commit(&home, &task, "Change a", true));
        assert_eq!((kept.commit, kept.can_commit), (Some(git(&["rev-parse", "HEAD"])[..12].to_owned()), false));
        assert_eq!(git(&["status", "--short"]).trim(), "?? b.txt");
        assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "Change a");
        leave(&place);
    }

    /// An agent changes a copy, and its change is applied, taken back and discarded.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn the_folder_only_changes_when_the_user_says_so() {
        let (place, home, folder) = start("agent");
        let now = || std::fs::read_to_string(folder.join("a.txt")).unwrap().replace('\r', "");
        let text = "change it".to_owned();
        let (project, session, to) = ("garden".to_owned(), "one".to_owned(), vec!["mine".to_owned()]);
        let question = Question { project, session, text, to, folder: Some(folder.clone()), edits: Some(true), ..Question::default() };
        let first = send(&home, &question, false);
        assert!(matches!(first, Ok(Reply::Confirm { .. })), "{:?}", first.err());
        assert!(matches!(send(&home, &question, true), Ok(Reply::Done)));

        let task = wait_for(&home, "SELECT id FROM tasks WHERE status='completed'");
        let Ok(Reply::Changes(found)) = changes(&home, &task) else { panic!("no changes") };
        assert_eq!((found.files.len(), found.files[0].path.as_str(), found.can_undo, now().as_str()), (1, "a.txt", false, "one\n"));
        let decided = |answer: Answer| match answer {
            Ok(Reply::Decided { said, is_bad, now }) => (is_bad, now.can_undo, now.is_discarded, said.len()),
            _ => panic!("not decided"),
        };
        assert_eq!(decided(apply(&home, &task, &vec![("a.txt".into(), None)])), (false, true, false, 1));
        assert_eq!(now(), "two\n");
        let Ok(Reply::Asked(Ask::Undo { files, is_possible: true })) = undo(&home, &task, false) else {
            panic!("what would be taken back")
        };
        assert!(!files.is_empty());
        assert_eq!(decided(undo(&home, &task, true)), (false, false, false, 1));
        assert_eq!(now(), "one\n");
        assert_eq!(decided(discard(&home, &task)), (false, false, true, 1));
        assert_eq!(now(), "one\n");
        leave(&place);
    }

    #[test]
    fn the_folder_of_a_project_is_read_when_it_is_first_needed() {
        let place = std::env::temp_dir().join(format!("chorastra-native-folder-{}", std::process::id()));
        let (home, folder) = (place.join("home"), place.join("game"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Plan.md"), "# The plan\n").unwrap();
        read_folder(&home, "game");
        assert!(Atlas::read(&home, "game").is_none());
        Kept::read(&home).keep_folder("game", &folder);
        read_folder(&home, "game");
        let known = Atlas::read(&home, "game").unwrap();
        assert!(known.folder == folder && known.cards.contains_key("Plan.md") && known.model.is_empty());
        std::fs::remove_dir_all(&place).unwrap();
    }
}
