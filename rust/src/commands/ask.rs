//! A question to one model or to several at once, alone or as part of a chat. Explaining why something
//! cannot be sent still belongs to the engine: nothing is written before being sure.

use std::io::{Write, stderr};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::ask_args::{AskArgs, EFFORTS};
use super::ask_audit::Audit;
use super::ask_context;
use super::ask_estimate::{self, BreakdownRow};
use super::{model_name, print, show};
use crate::memory;
use crate::plans;
use crate::send::client::{Client, Content, LONGEST_COMMAND};
use crate::send::files::{Rules, attach};
use crate::send::guard::{Around, has_room};
use crate::send::history::{Budget, History, history};
use crate::send::images::{self, Image};
use crate::send::progress::{Progress, Work};
use crate::send::quota::Access;
use crate::send::route::{Route, Wish, route as choose};
use crate::send::run::{Attempt, Task};
use crate::send::{self, process, project, quota, run, store};
use crate::session::Session;
use crate::templates;
use crate::term::{Theme, Tone};
use crate::text::{is_blank, length};

/// What a request may carry around the question, in characters.
const ROOM: usize = 60_000;
/// What Antigravity adds to the message on its command line.
const COMMAND_MARGIN: usize = 6_000;
/// The most that a model may count for an image.
const IMAGE_TOKENS: usize = 1_600;

/// What goes before the files.
const FILES_RULE: &str = "\n\nUse only the attached context. Do not call tools or open files. If you need more information, request \
    the exact file and line numbers.\n\nAttached context (verifiable references):\n";

/// What a chat or a project asks the models for, at the end of the message.
const MEMORY_RULE: &str = "\n\nProject memory: if you discover a verifiable decision, blocker, next action, or measured finding another \
    agent should know, add one line per fact at the end. Use the exact format MEMORIA(next|decision|blocker|evidence): text. Each \
    proposal requires approval.";

/// What is said on the side while the answer comes.
pub struct Notes<'a> {
    pub theme: &'a Theme,
    pub lines: Vec<String>,
}

impl Notes<'_> {
    pub fn add(&mut self, text: &str, tone: Tone) {
        self.lines.extend(self.theme.wrap(text, 2, tone));
    }

    pub fn say(&mut self) {
        let end = if cfg!(windows) { "\r\n" } else { "\n" };
        let text: String = self.lines.drain(..).map(|line| line + end).collect();
        let _ = stderr().lock().write_all(text.as_bytes());
    }
}

/// The question with what goes around it.
struct Message {
    text: String,
    history: Option<History>,
    excerpts: Vec<Value>,
    /// The notes of the memory that were attached.
    notes: Value,
    /// What to say about each part.
    said: Vec<String>,
    /// Character counts per context part, for `--estimate`.
    inst_chars: usize,
    mem_chars: usize,
    kn_chars: usize,
    hist_chars: usize,
}

impl Message {
    /// `beside` is what goes right after the question, and `names_files` whether it is about some files.
    fn new(args: &AskArgs, session: &Session, home: &Path, question: &str, beside: &str, names_files: bool) -> Option<Self> {
        let texts = session.texts;
        let mut out = Message {
            text: String::new(),
            history: None,
            excerpts: Vec::new(),
            notes: Value::Null,
            said: Vec::new(),
            inst_chars: 0,
            mem_chars: 0,
            kn_chars: 0,
            hist_chars: 0,
        };
        let mut before = Vec::new();
        if let Some(chat) = args.session {
            let project = args.project();
            let parts = project::memory_parts(session, home, project, question)?;
            out.inst_chars = parts.inst_chars();
            out.mem_chars = parts.mem_chars();
            let memory = parts.joined(&args.left_out);
            if args.has("history") {
                let history = history(session, project, chat, question, Budget::chosen(args.history, session)?, &memory)?;
                out.hist_chars = history.history_chars();
                if !history.text.is_empty() {
                    let share = history.share().map(|share| texts.with("cli_session_ratio", &[("pct", &share)])).unwrap_or_default();
                    let chars = length(&history.text);
                    let (tokens, chars) = ((chars / 4).to_string(), chars.to_string());
                    let fields = [("project", project), ("session", chat), ("chars", &chars), ("tokens", &tokens), ("ratio", &share)];
                    out.said.push(texts.with("cli_session_summary", &fields));
                    before.push(history.text.clone());
                }
                out.history = Some(history);
            } else if !memory.is_empty() {
                before.push(memory);
            }
            if args.has("knowledge") {
                let found = project::knowledge(session, home, project, question, names_files)?;
                out.kn_chars = length(&found.text);
                if !found.text.is_empty() {
                    let (count, chars) = (found.excerpts.len() as i64, length(&found.text).to_string());
                    out.said.push(texts.count_with("cli_project_knowledge_attached", count, &[("chars", &chars)]));
                    out.excerpts = found.excerpts;
                    before.push(found.text);
                }
            }
        }
        if !before.is_empty() {
            out.text = format!("{}\n\n## Current question\n", before.join("\n\n"));
        }
        if let Some(handoff) = args.handoff() {
            out.text += &format!("Previous step summary:\n{handoff}\n\nTask:\n");
        }
        out.text += question;
        out.text += beside;
        let budget = session.settings.get("memory_char_budget").map_or(Some(3000), Value::as_i64)?;
        match args.memory {
            Some(project) if args.has("memory") => {
                let notes = memory::bundle(session, project, Some(question), budget)?;
                out.mem_chars += length(&notes.text);
                let (inside, total) = (notes.included.len(), notes.included.len() as i64 + notes.left_out);
                let tokens = (length(&notes.text) / 4).to_string();
                let fields = [("included", inside.to_string()), ("total", total.to_string()), ("tokens", tokens)];
                out.said.push(texts.with("cli_memory_attached", &fields.each_ref().map(|(name, value)| (*name, value.as_str()))));
                out.text += &format!("\n\n{}{MEMORY_RULE}", notes.text);
                out.notes = json!({"project": project, "notes": notes.included.iter().map(|note| note.id).collect::<Vec<_>>()});
            }
            None if args.session.is_some() => out.text += MEMORY_RULE,
            _ => {}
        }
        Some(out)
    }
}

/// Characters that memory, history and project knowledge add around the question (read-only, 0 tokens).
fn around_chars(args: &AskArgs, session: &Session, home: &Path, question: &str) -> Option<usize> {
    let mut total = args.handoff.map_or(0, length);
    if args.memory.is_some() && args.has("memory") {
        let budget = session.settings.get("memory_char_budget").map_or(Some(3000), Value::as_i64)?;
        total += usize::try_from(budget).ok()?;
    }
    if let Some(chat) = args.session {
        let project = args.project();
        let memory = project::memory(session, home, project, question, &args.left_out)?;
        if args.has("history") {
            let hist = history(session, project, chat, question, Budget::chosen(args.history, session)?, &memory)?;
            total += length(&hist.text);
        } else {
            total += length(&memory);
        }
        if args.has("knowledge") {
            let found = project::knowledge(session, home, project, question, false)?;
            total += length(&found.text);
        }
    }
    Some(total)
}

/// Resolve `--continue ATTEMPT` into `(provider_name, native_id)` before any send.
/// Missing attempts, attempts without a native session, failed attempts, or provider mismatches return `None` for Python.
fn resolve_continue(args: &AskArgs, session: &Session, notes: &mut Notes) -> Option<Option<(String, String)>> {
    let Some(attempt_id) = args.continue_from else { return Some(None) };
    let rows = session.db.query("SELECT provider, native_id, status FROM attempts WHERE id=?", &[attempt_id.into()]).ok()?;
    let row = rows.first()?;
    let (provider, native_id, status) = (row[0].text(), row[1].text(), row[2].text());
    if native_id.is_empty() || status != "succeeded" {
        return None;
    }
    if !args.providers.is_empty() && args.providers != [provider] {
        return None;
    }
    if matches!(provider, "agy" | "agy-claude") {
        notes.add(session.texts.get("cli_warn_agy_resume"), Tone::Warn);
    }
    Some(Some((provider.to_owned(), native_id.to_owned())))
}

/// A client with everything decided about its call.
pub struct Chosen {
    pub client: Client,
    pub model: Option<String>,
    source: &'static str,
}

/// Optional streaming hook used by the interactive console for single-provider answers.
pub type StreamRunner<'a> = &'a mut dyn FnMut(&Session, &Task, &Attempt);

pub fn ask(args: &AskArgs, home: &Path, plain: bool) -> Option<ExitCode> {
    ask_with(args, home, plain, false, None)
}

/// Shared `ask` implementation supporting console quiet output and live single-attempt streaming.
pub fn ask_with(args: &AskArgs, home: &Path, plain: bool, quiet: bool, stream_runner: Option<StreamRunner<'_>>) -> Option<ExitCode> {
    let session = Session::open(home)?;
    let (texts, settings) = (session.texts, &session.settings);
    let around = Around::look(&session.db)?;
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let base_prompt = match args.template {
        Some(name) => {
            let values = templates::cli_values(&args.vars)?;
            templates::expand(&session.db, args.project(), name, &values)?
        }
        None => args.prompt.to_owned(),
    };
    if is_blank(&base_prompt) {
        return None;
    }
    let question = AskArgs::group_questions(&base_prompt, &args.more);
    if !args.more.is_empty() {
        notes.add(&texts.with("cli_grouped_questions", &[("count", &(args.more.len() + 1).to_string())]), Tone::Muted);
    }
    let continued = resolve_continue(args, &session, &mut notes)?;
    let (mut names, resume): (Vec<String>, Option<String>) = match continued {
        Some((provider, native_id)) => (vec![provider], Some(native_id)),
        None => (args.providers.iter().map(|&name| name.to_owned()).collect(), None),
    };
    let rules = Rules::read(home)?;
    let images = images::load(&session, &rules, &args.images)?;
    if !images.is_empty() {
        let all: Vec<String> = images.iter().map(Image::about).collect();
        notes.lines.push(texts.with("cli_images_attached", &[("items", &all.join(", "))]));
    }
    let data = args.data.unwrap_or("personal");
    let work = if names.len() > 1 { "council" } else { "ask" };
    if args.model.is_some() && names.len() > 1 {
        return None;
    }
    let known = plans::providers(&session, home)?;
    let client_of = |name: &str| {
        if name.starts_with("fake") {
            return Some(Client::fake(name));
        }
        Client::new(known.iter().find(|provider| provider.name == name)?.clone(), &session)
    };
    let auditor_client = match args.auditor {
        Some(name) => Some(client_of(name)?),
        None => None,
    };
    if !images.is_empty() && auditor_client.as_ref().is_some_and(|client| !client.provider.vision) {
        return None;
    }
    let conditions = Conditions {
        session: &session,
        home,
        around,
        data,
        use_reserve: args.use_reserve,
        is_alone: names.len() == 1 && auditor_client.is_none(),
    };
    let needs_around =
        args.is_automatic() || names.len() > 1 || names.first().is_some_and(|name| matches!(name.as_str(), "agy" | "agy-claude"));
    let around_len = if needs_around { around_chars(args, &session, home, &question)? } else { 0 };
    let asked = length(&question);
    let mut route = Value::Null;
    if args.is_automatic() {
        for name in ["agy", "claude"].iter().filter(|_| settings.get("auto_commercial") == Some(&Value::Bool(true))) {
            let provider = known.iter().find(|provider| provider.name == *name)?;
            if plans::installed(name) {
                notes.lines.extend(quota::refresh(&session, provider)?);
            }
        }
        let file_chars =
            if args.has("files") { attach(&rules, &args.files, &question, Path::new(args.repo.unwrap_or(".")))?.length() } else { 0 };
        let wish = Wish {
            work: "ask",
            data,
            prefer: args.prefer.unwrap_or("auto"),
            length: asked + around_len + file_chars,
            has_images: !images.is_empty(),
        };
        let Route { name, reasons } = choose(&session, home, &known, &wish)?;
        notes.add(&texts.with("cli_routed", &[("reasons", &reasons.join("; "))]), Tone::Muted);
        (names, route) = (vec![name], reasons.into());
    }
    let clients = names.iter().map(|name| client_of(name)).collect::<Option<Vec<_>>>()?;
    if !images.is_empty() && !clients.iter().all(|client| client.provider.vision) {
        return None;
    }
    // Reject unauthorized providers cheaply before scanning the repo or running checks.
    let admitted = |client: &Client| {
        client.is_simulated()
            || if args.estimate {
                plans::allowed_data_for_estimate(&session, &client.provider).contains(&data)
            } else {
                plans::allowed_data(&session, &client.provider).contains(&data)
            }
    };
    if !clients.iter().chain(&auditor_client).all(admitted) {
        return None;
    }
    if args.estimate && settings.get("allow_commercial") != Some(&Value::Bool(true)) {
        for client in auditor_client.iter().chain(&clients) {
            if !client.is_simulated() && client.provider.commercial {
                notes.add(&texts.with("cli_estimate_paid_disabled_note", &[("provider", &client.provider.name)]), Tone::Warn);
            }
        }
    }
    let base_room = settings.get("context_char_budget").map_or(Some(ROOM), |v| v.as_u64().and_then(|n| usize::try_from(n).ok()))?;
    if base_room == 0 {
        return None;
    }
    let mut ctx_notes = Notes { theme: &theme, lines: Vec::new() };
    let takes_any_length = |client: &Client| client.provider.client != Some("agy");
    let room = if clients.iter().chain(&auditor_client).all(takes_any_length) {
        base_room
    } else {
        let left = LONGEST_COMMAND.saturating_sub(COMMAND_MARGIN + asked + around_len).max(2000);
        let capped = base_room.min(left).max(2000);
        if capped < base_room {
            ctx_notes.add(&texts.with("cli_context_capped_agy", &[("budget", &capped.to_string())]), Tone::Warn);
        }
        capped
    };
    let gathered = ask_context::gather(args, home, &rules, texts, &question, room, &mut ctx_notes)?;
    let mut beside = String::new();
    if !gathered.text.is_empty() {
        beside += FILES_RULE;
        beside += &gathered.text;
    }
    if !images.is_empty() {
        beside += &images::note(&images);
    }
    let message = Message::new(args, &session, home, &question, &beside, gathered.names_files)?;
    let classes = message.history.iter().flat_map(|history| &history.classes);
    let may_have = |client: &Client, class: &String| {
        client.is_simulated() || plans::allowed_data(&session, &client.provider).contains(&class.as_str())
    };
    if !classes.into_iter().all(|class| clients.iter().chain(&auditor_client).all(|client| may_have(client, class))) {
        return None;
    }
    for text in &message.said {
        ctx_notes.add(text, Tone::Muted);
    }
    // With the files at hand, a paid model has less to think about.
    let is_eased = args.effort.is_none() && !gathered.text.is_empty() && clients.iter().any(|client| client.provider.commercial);
    let effort = if is_eased {
        let usual = settings.get("context_effort").map_or(Some("low"), Value::as_str);
        Some(usual.filter(|effort| EFFORTS.contains(effort))?)
    } else {
        args.effort
    };
    if let Some(effort) = effort.filter(|_| is_eased) {
        ctx_notes.add(&texts.with("cli_effort_context_rule", &[("effort", effort)]), Tone::Muted);
    }
    let mut chosen = Vec::new();
    for client in clients {
        let (model, source) = client.choose_model(&session, work, args.model, effort)?;
        chosen.push(Chosen { client, model, source });
    }
    for one in chosen.iter().filter(|one| one.client.provider.commercial) {
        let model = one.model.as_deref().unwrap_or(texts.get("cli_model_client_choice"));
        let fields = [("provider", one.client.provider.name.as_str()), ("model", model), ("source", one.source)];
        ctx_notes.add(&texts.with("cli_model_chosen", &fields), Tone::Muted);
    }
    let auditor = match auditor_client {
        Some(client) => {
            let (model, source) = client.choose_model(&session, "critique", args.auditor_model, effort)?;
            let is_other_provider = client.provider.name != chosen[0].client.provider.name;
            let is_other_model = model.is_some() && chosen[0].model.is_some() && model != chosen[0].model;
            if !is_other_provider && !is_other_model {
                return None;
            }
            Some(Chosen { client, model, source })
        }
        None => None,
    };
    if args.estimate {
        if auditor.is_some() {
            ctx_notes.add(texts.get("cli_audit_estimate_note"), Tone::Muted);
        }
        notes.lines.extend(ctx_notes.lines);
        let row = |key, chars, excluded| BreakdownRow { key, chars: if excluded { 0 } else { chars }, excluded };
        let breakdown = [
            row("instructions", message.inst_chars, !args.has("instructions")),
            row("memory", message.mem_chars, !args.has("memory")),
            row("knowledge", message.kn_chars, !args.has("knowledge")),
            row("history", message.hist_chars, !args.has("history")),
            BreakdownRow { key: "files", chars: length(&gathered.text), excluded: !args.has("files") },
            BreakdownRow { key: "prompt", chars: asked, excluded: false },
        ];
        notes.lines.extend(ask_estimate::render_breakdown(&breakdown, texts, &theme));
        if let Some(cost) = ask_estimate::expected_cost(&session, &chosen, length(&message.text))? {
            notes.lines.push(String::new());
            notes.lines.extend(theme.summary(&texts.with("consumo_preview_prefix", &[("detail", &cost)]), Tone::Cream));
        }
        notes.say();
        return Some(ExitCode::SUCCESS);
    }
    let content = Content { text: &message.text, images: &images };
    let calls = chosen.iter().map(|one| one.client.call_with_resume(&session, &content, one.model.as_deref(), effort, resume.as_deref()));
    let calls = calls.collect::<Option<Vec<_>>>()?;
    let planned = chosen.iter().filter(|one| one.client.provider.commercial).count();
    let tokens = (asked + ROOM) / 4 + IMAGE_TOKENS * images.len();
    if let Some(auditor) = &auditor {
        notes.lines.extend(conditions.check(&auditor.client, 1, 0)?);
    }
    for one in &chosen {
        notes.lines.extend(conditions.check(&one.client, planned, tokens)?);
    }
    notes.lines.extend(ctx_notes.lines);
    if let Some(cost) = ask_estimate::expected_cost(&session, &chosen, length(&message.text))? {
        notes.add(&texts.with("consumo_preview_prefix", &[("detail", &cost)]), Tone::Muted);
    }
    let accounts = chosen.iter().filter(|one| one.client.provider.commercial).map(|one| {
        let account = plans::account(&session.db, &one.client.provider.account)?;
        Some((one.client.provider.name.clone(), account.map_or(Value::Null, |(label, ..)| label)))
    });
    let models = chosen.iter().map(|one| (one.client.provider.name.clone(), json!({"model": one.model, "source": one.source})));
    let seen: Vec<Value> = images.iter().map(Image::record).collect();
    let mut meta = json!({
        "data": data, "context_refs": gathered.records, "images": Some(seen).filter(|seen| !seen.is_empty()), "prompt": message.text,
        "resumed_native": resume, "effort": effort, "route": route,
        "accounts": accounts.collect::<Option<Map<_, _>>>()?, "models": models.collect::<Map<_, _>>(), "continue_from": args.continue_from,
        "selection": gathered.selection, "memory": message.notes, "project": args.session.map(|_| args.project()), "session": args.session,
        "session_history": message.history.as_ref().map(|history| history.record(message.excerpts)), "herramientas": null,
    });
    if let Some(handoff) = args.handoff() {
        meta["handoff"] = handoff.into();
    }
    if let Some(Chosen { client, model, .. }) = &auditor {
        meta["audit"] = json!({"provider": client.provider.name, "model": model, "status": "pending"});
    }
    let patience = args.timeout.or_else(|| settings.get("timeout_s")?.as_f64()).unwrap_or(600.0);
    let patience = Duration::try_from_secs_f64(patience).ok()?;
    let attempts: Vec<_> = chosen
        .iter()
        .map(|one| store::NewAttempt {
            provider: &one.client.provider.name,
            model: one.model.as_deref(),
            simulated: one.client.is_simulated(),
        })
        .collect();
    gathered.write_map().ok()?;
    if let (Some(chat), Some(history)) = (args.session, &message.history) {
        history.keep_summary(&session.db, args.project(), chat).ok()?;
    }
    let new = store::NewTask { kind: work, objective: &question, parent: None, attempts: &attempts, prompt: &message.text, meta: &meta };
    let (id, ids) = store::create(&session.db, &new).ok()?;

    // From here on the question is recorded, so this program sees it through.
    process::prepare();
    if !quiet {
        notes.add(&texts.count_with("cli_task_created", ids.len() as i64, &[("task", &id)]), Tone::Muted);
    }
    notes.say();
    let names: Vec<&str> = chosen.iter().map(|one| model_name(&one.client.provider.name)).collect();
    let streams = chosen.iter().any(|one| one.client.streams());
    let progress = Progress { theme: &theme, texts, names: names.join(", "), streams, home, attempts: &ids, work: Work::Answer };
    let running: Vec<Attempt> =
        ids.iter().zip(&chosen).zip(calls).map(|((id, one), call)| Attempt { id, client: &one.client, call }).collect();
    let task_ctx = Task { id: &id, home, prompt: &message.text, patience, texts };
    let used_stream = match stream_runner {
        Some(runner) if running.len() == 1 && auditor.is_none() && !args.json => {
            runner(&session, &task_ctx, &running[0]);
            true
        }
        _ => {
            progress.during(!args.json && !plain, || run::all(&task_ctx, &running));
            false
        }
    };
    if resume.is_some()
        && chosen[0].client.provider.name == "agy"
        && let Some(prev) = args.continue_from
    {
        let _ = store::turn_usage_from_cumulative(&session.db, &ids[0], prev);
    }
    let project = args.memory.or(args.session.map(|_| args.project())).unwrap_or("chorastra");
    let proposed = send::keep_proposals(&session.db, &id, project).unwrap_or(0);
    let ended = if let Some(auditor) = &auditor {
        let chat = args.session.map(|chat| (args.project(), chat));
        let (images, json) = (&images[..], args.json);
        Audit { conditions: &conditions, auditor, effort, images, chat, patience, json, plain }.finish(&id, &message.text, &mut notes)
    } else if used_stream {
        let state = session.db.query("SELECT status FROM tasks WHERE id=?", &[id.as_str().into()]).ok();
        let completed = state.is_some_and(|rows| rows.first().is_some_and(|row| row[0].text() == "completed"));
        if completed { ExitCode::SUCCESS } else { ExitCode::from(3) }
    } else {
        let out_theme = Theme::for_stdout(plain);
        let printed = match args.json.then(|| show::json(&id, &session)).flatten() {
            Some(text) => print(&text),
            None if quiet => show::print_task_compact(&id, &session, &out_theme),
            None => show::print_task(&id, &session, &out_theme),
        };
        let state = session.db.query("SELECT status FROM tasks WHERE id=?", &[id.as_str().into()]).ok();
        let completed = state.is_some_and(|rows| rows.first().is_some_and(|row| row[0].text() == "completed"));
        if completed { printed } else { ExitCode::from(3) }
    };
    if proposed > 0 && !quiet {
        notes.add(&texts.count("cli_pending_proposals_hint", proposed), Tone::Warn);
        notes.say();
    }
    Some(ended)
}

/// What decides whether a question can be sent.
pub struct Conditions<'a> {
    pub session: &'a Session,
    pub home: &'a Path,
    around: Around,
    pub data: &'a str,
    pub use_reserve: bool,
    /// Whether only one provider gets the question.
    is_alone: bool,
}

impl<'a> Conditions<'a> {
    /// The ones of a call that is alone.
    pub fn of_one(session: &'a Session, home: &'a Path, around: Around, data: &'a str, use_reserve: bool) -> Self {
        Conditions { session, home, around, data, use_reserve, is_alone: true }
    }

    /// Everything has to be right before a provider gets the question, one of so many paid calls that may read so many
    /// tokens each. Inside, a warning to show.
    pub fn check(&self, client: &Client, planned: usize, tokens: usize) -> Option<Option<String>> {
        if client.is_simulated() {
            return Some(None);
        }
        let (session, provider) = (self.session, &client.provider);
        let must = |right: bool| right.then_some(());
        must(plans::allowed_data(session, provider).contains(&self.data))?;
        let Some(program) = provider.client else {
            // The engine starts the servers that need it.
            let has_launcher = plans::launcher(session, self.home, &provider.name)?.is_some();
            must(!has_launcher || self.is_alone && client.is_up())?;
            return Some(None);
        };
        must(!self.around.is_inside(program))?;
        must(has_room(session, provider, planned, tokens)?)?;
        // The client answers both questions by itself, so they are asked at the same time.
        let (signed_out, warning) = std::thread::scope(|scope| {
            let signed_out = scope.spawn(|| quota::access(program) == Access::SignedOut);
            let warning = quota::refresh(session, provider);
            (signed_out.join().unwrap_or(false), warning)
        });
        must(!signed_out)?;
        let warning = warning?;
        must(quota::is_above_reserve(session, provider, self.use_reserve)?)?;
        Some(warning)
    }
}
