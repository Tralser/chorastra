//! A question to one model or to several at once, alone or as part of a chat.
//! Every pre-send safety barrier runs in Python's exact order before any task is created or client launched.

use std::collections::HashSet;
use std::io::{Write, stderr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::ask_args::{AskArgs, EFFORTS};
use super::ask_audit::Audit;
use super::ask_context::{self, Gathered};
use super::ask_estimate::{self, BreakdownRow};
use super::{model_name, print, refuse, show};
use crate::chats::is_name;
use crate::config;
use crate::memory;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::plans::{self, Provider};
use crate::send::checks;
use crate::send::client::{Client, Content, LONGEST_COMMAND, choose_model_for_provider};
use crate::send::files::{Rules, file_chars_checked};
use crate::send::guard::{Around, has_room};
use crate::send::history::{Budget, History, history};
use crate::send::images::{self, Image};
use crate::send::progress::{Progress, Work};
use crate::send::quota::Access;
use crate::send::route::{Wish, route_n_checked};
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
    /// What to say about each part (suppressed in console quiet mode).
    said: Vec<String>,
    /// Character counts per context part, for `--estimate`.
    inst_chars: usize,
    mem_chars: usize,
    kn_chars: usize,
    hist_chars: usize,
}

impl Message {
    /// `beside` is what goes right after the question, and `names_files` whether it is about some files.
    #[allow(clippy::too_many_arguments)]
    fn new_checked(
        args: &AskArgs,
        session: &Session,
        home: &Path,
        question: &str,
        beside: &str,
        names_files: bool,
        destinations: &[&Provider],
    ) -> Answer<Self> {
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
        if let Some(chat) = args.session_name() {
            let project = args.project();
            if !(is_name(chat) && is_name(project)) {
                return Err(Stop::refuse(texts, "cli_err_invalid_project_or_session", &[]));
            }
            let parts = project::memory_parts(session, home, project, question).defer()?;
            out.inst_chars = parts.inst_chars();
            out.mem_chars = parts.mem_chars();
            let memory = parts.joined(&args.left_out);
            if args.has("history") {
                let budget = Budget::chosen(args.history, session).defer()?;
                let history = history(session, project, chat, question, budget, &memory).defer()?;
                if !history.classes.is_empty() {
                    let mut classes = history.classes.clone();
                    classes.sort();
                    classes.dedup();
                    for &dest in destinations {
                        if !dest.name.starts_with("fake") {
                            for class in &classes {
                                plans::admit_checked(session, dest, class, 0, false)?;
                            }
                        }
                    }
                }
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
                let found = project::knowledge(session, home, project, question, names_files).defer()?;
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
        let budget = session.settings.get("memory_char_budget").map_or(Some(3000), Value::as_i64).defer()?;
        match args.memory {
            Some(project) if args.has("memory") => {
                let notes = memory::bundle(session, project, Some(question), budget).defer()?;
                out.mem_chars += length(&notes.text);
                let (inside, total) = (notes.included.len(), notes.included.len() as i64 + notes.left_out);
                let tokens = (length(&notes.text) / 4).to_string();
                let fields = [("included", inside.to_string()), ("total", total.to_string()), ("tokens", tokens)];
                out.said.push(texts.with("cli_memory_attached", &fields.each_ref().map(|(name, value)| (*name, value.as_str()))));
                out.text += &format!("\n\n{}{MEMORY_RULE}", notes.text);
                out.notes = json!({"project": project, "notes": notes.included.iter().map(|note| note.id).collect::<Vec<_>>()});
            }
            None if args.session_name().is_some() => out.text += MEMORY_RULE,
            _ => {}
        }
        Ok(out)
    }
}

/// Characters that memory, history and project knowledge add around the question (read-only, 0 tokens).
fn around_chars(args: &AskArgs, session: &Session, home: &Path, question: &str) -> Option<usize> {
    let mut total = args.handoff.map_or(0, length);
    if args.memory.is_some() && args.has("memory") {
        let budget = session.settings.get("memory_char_budget").map_or(Some(3000), Value::as_i64)?;
        total += usize::try_from(budget).ok()?;
    }
    if let Some(chat) = args.session_name()
        && is_name(chat)
        && is_name(args.project())
    {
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

/// Resolve the prompt from positional text or `--template`/`--var` in Python's exact order.
fn resolve_prompt_checked(args: &AskArgs, session: &Session) -> Answer<String> {
    let texts = session.texts;
    let base = if let Some(name) = args.template {
        if args.prompt.is_some() {
            return Err(Stop::refuse(texts, "template_prompt_conflict", &[]));
        }
        let values = templates::cli_values_checked(&args.vars, texts)?;
        templates::expand_checked(&session.db, args.project(), name, &values, texts)?
    } else if !args.vars.is_empty() {
        return Err(Stop::refuse(texts, "template_var_requires_template", &[]));
    } else if args.prompt == Some("-") {
        return Err(Stop::Defer);
    } else {
        args.prompt.unwrap_or("").to_owned()
    };
    if is_blank(&base) {
        return Err(Stop::refuse(texts, "cli_err_empty_prompt", &[]));
    }
    Ok(base)
}

/// Resolve `--continue ATTEMPT` into `(providers, resume_native_id)` matching `cli_ask.py`.
fn resolve_continue_checked(args: &AskArgs, session: &Session, notes: &mut Notes) -> Answer<(Vec<String>, Option<String>)> {
    let Some(attempt_id) = args.continue_id() else {
        return Ok((args.providers.iter().map(|&name| name.to_owned()).collect(), None));
    };
    let rows = session.db.query("SELECT provider, native_id, status FROM attempts WHERE id=?", &[attempt_id.into()]).defer()?;
    let Some(row) = rows.first() else {
        return Err(Stop::refuse(session.texts, "cli_err_no_native_session", &[("attempt", attempt_id)]));
    };
    let (provider, native_id, status) = (row[0].text(), row[1].text(), row[2].text());
    if native_id.is_empty() {
        return Err(Stop::refuse(session.texts, "cli_err_no_native_session", &[("attempt", attempt_id)]));
    }
    if !args.providers.is_empty() && args.providers != [provider] {
        return Err(Stop::refuse(session.texts, "cli_err_resume_same_provider", &[]));
    }
    if status != "succeeded" {
        return Err(Stop::Defer);
    }
    if matches!(provider, "agy" | "agy-claude") {
        notes.add(session.texts.get("cli_warn_agy_resume"), Tone::Warn);
    }
    Ok((vec![provider.to_owned()], Some(native_id.to_owned())))
}

/// Resolve destination providers from `-p auto [N]` or explicit names, checking vision, admission, tools and quota.
#[allow(clippy::too_many_arguments)]
fn resolve_providers_checked(
    args: &AskArgs,
    session: &Session,
    home: &Path,
    around: &Around,
    rules: &Rules,
    known: &[Provider],
    names: &[String],
    question: &str,
    around_len: usize,
    base_room: usize,
    images: &[Image],
    data: &str,
    quiet: bool,
    notes: &mut Notes,
) -> Answer<(Vec<Provider>, Value)> {
    let (texts, settings) = (session.texts, &session.settings);
    let mut route = Value::Null;
    let providers: Vec<Provider> = if names[0] == "auto" {
        let n = names.get(1).and_then(|s| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<usize>().ok()).flatten()).unwrap_or(1);
        if settings.get("auto_commercial") == Some(&Value::Bool(true)) {
            if settings.get("account_check") != Some(&Value::Bool(false))
                && plans::installed("agy")
                && let Some(p) = known.iter().find(|p| p.name == "agy")
            {
                notes.lines.extend(quota::refresh(session, p).defer()?);
            }
            if plans::installed("claude")
                && let Some(p) = known.iter().find(|p| p.name == "claude")
            {
                notes.lines.extend(quota::refresh(session, p).defer()?);
            }
        }
        let repo = Path::new(args.repo.unwrap_or("."));
        let file_chars = if args.has("files") { file_chars_checked(home, rules, &args.files, question, repo, base_room)? } else { 0 };
        let wish = Wish {
            work: if n > 1 { "council" } else { "ask" },
            data,
            prefer: args.prefer.unwrap_or("auto"),
            length: length(question) + around_len + file_chars,
            has_images: !images.is_empty(),
        };
        let (picked, reasons) = route_n_checked(session, home, known, &wish, n)?;
        if !quiet {
            notes.add(&texts.with("cli_routed", &[("reasons", &reasons.join("; "))]), Tone::Muted);
        }
        route = reasons.into();
        picked.into_iter().map(|name| known.iter().find(|p| p.name == name).cloned()).collect::<Option<Vec<_>>>().defer()?
    } else {
        names.iter().map(|name| checks::resolve_provider_checked(session, home, known, name)).collect::<Answer<Vec<_>>>()?
    };
    if !args.tools.is_empty() {
        for provider in &providers {
            let notice = checks::tools_checked(home, rules, &provider.name, &args.tools)?;
            notes.lines.push(notice);
        }
    }
    let planned = providers.iter().filter(|p| p.commercial).count();
    let est_tokens = (length(question) + ROOM) / 4 + IMAGE_TOKENS * images.len();
    for provider in &providers {
        plans::check_vision(session, provider, images.len())?;
        if !provider.name.starts_with("fake") {
            plans::admit_checked(session, provider, data, images.len(), args.estimate)?;
            if !args.estimate {
                checks::pre_send_checked(
                    session,
                    home,
                    around,
                    provider,
                    args.use_reserve,
                    args.allow_self,
                    planned,
                    est_tokens,
                    &mut notes.lines,
                )?;
            } else if provider.commercial && settings.get("allow_commercial") != Some(&Value::Bool(true)) {
                notes.add(&texts.with("cli_estimate_paid_disabled_note", &[("provider", &provider.name)]), Tone::Warn);
            }
        }
    }
    Ok((providers, route))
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
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let mut pending_map: Option<(PathBuf, Vec<u8>)> = None;
    match ask_checked(args, home, plain, quiet, stream_runner, &mut notes, &mut pending_map) {
        Ok(code) => Some(code),
        Err(Stop::Defer) => None,
        Err(Stop::Refuse(why)) => {
            if let Some((path, bytes)) = pending_map {
                let _ = ask_context::write_pending_map(&path, &bytes);
            }
            notes.say();
            Some(refuse(&why, Texts::of(config::language(home)), plain))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn ask_checked(
    args: &AskArgs,
    home: &Path,
    plain: bool,
    quiet: bool,
    stream_runner: Option<StreamRunner<'_>>,
    notes: &mut Notes,
    pending_map: &mut Option<(PathBuf, Vec<u8>)>,
) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    let (texts, settings) = (session.texts, &session.settings);
    let around = Around::look_checked(&session.db, home)?;
    let base_prompt = resolve_prompt_checked(args, &session)?;
    let question = AskArgs::group_questions(&base_prompt, &args.more);
    if !args.more.is_empty() && !quiet {
        notes.add(&texts.with("cli_grouped_questions", &[("count", &(args.more.len() + 1).to_string())]), Tone::Muted);
    }
    let (names, resume) = resolve_continue_checked(args, &session, notes)?;
    if names.is_empty() {
        return Err(Stop::refuse(texts, "cli_err_choose_provider", &[]));
    }
    if names.iter().collect::<HashSet<_>>().len() != names.len() {
        return Err(Stop::refuse(texts, "cli_err_duplicate_provider", &[]));
    }
    let rules = Rules::read_checked(home)?;
    let images = images::load_checked(&session, home, &rules, &args.images)?;
    if !images.is_empty() {
        let all: Vec<String> = images.iter().map(Image::about).collect();
        notes.lines.push(texts.with("cli_images_attached", &[("items", &all.join(", "))]));
    }
    let data = args.data.unwrap_or("personal");
    let known = plans::providers_checked(&session, home)?;
    if args.auditor_model_name().is_some() && args.auditor_name().is_none() {
        return Err(Stop::refuse(texts, "cli_err_auditor_model_needs_auditor", &[]));
    }
    let auditor_provider = match args.auditor_name() {
        Some(aud_name) => {
            if names.len() != 1 || names[0] == "auto" || resume.is_some() {
                return Err(Stop::refuse(texts, "cli_err_audit_needs_explicit", &[]));
            }
            let p = checks::resolve_provider_checked(&session, home, &known, aud_name)?;
            plans::check_vision(&session, &p, images.len())?;
            if !p.name.starts_with("fake") {
                plans::admit_checked(&session, &p, data, images.len(), args.estimate)?;
                if !args.estimate {
                    checks::pre_send_checked(&session, home, &around, &p, args.use_reserve, args.allow_self, 1, 0, &mut notes.lines)?;
                } else if p.commercial && settings.get("allow_commercial") != Some(&Value::Bool(true)) {
                    notes.add(&texts.with("cli_estimate_paid_disabled_note", &[("provider", &p.name)]), Tone::Warn);
                }
            }
            Some(p)
        }
        None => None,
    };
    let needs_around = names[0] == "auto" || matches!(names[0].as_str(), "agy" | "agy-claude") || names.len() > 1;
    let around_len = if needs_around { around_chars(args, &session, home, &question).defer()? } else { 0 };
    let asked = length(&question);
    let base_room = settings.get("context_char_budget").map_or(Some(ROOM), |v| v.as_u64().and_then(|n| usize::try_from(n).ok())).defer()?;
    if base_room == 0 {
        return Err(Stop::Defer);
    }
    let (providers, route) = resolve_providers_checked(
        args, &session, home, &around, &rules, &known, &names, &question, around_len, base_room, &images, data, quiet, notes,
    )?;
    let any_agy = providers.iter().chain(&auditor_provider).any(|p| p.client == Some("agy"));
    let room = if !any_agy {
        base_room
    } else {
        let left = LONGEST_COMMAND.saturating_sub(COMMAND_MARGIN + asked + around_len).max(2000);
        let capped = base_room.min(left).max(2000);
        if capped < base_room {
            notes.add(&texts.with("cli_context_capped_agy", &[("budget", &capped.to_string())]), Tone::Warn);
        }
        capped
    };
    let gathered = ask_context::gather_checked(args, home, &rules, texts, &question, room, quiet, notes, pending_map)?;
    let mut beside = String::new();
    if !gathered.text.is_empty() {
        beside += FILES_RULE;
        beside += &gathered.text;
    }
    if !images.is_empty() {
        beside += &images::note(&images);
    }
    let destinations: Vec<&Provider> = providers.iter().chain(&auditor_provider).collect();
    let message = Message::new_checked(args, &session, home, &question, &beside, gathered.names_files, &destinations)?;
    if !quiet {
        for text in &message.said {
            notes.add(text, Tone::Muted);
        }
    }
    let is_eased = args.effort.is_none() && !gathered.text.is_empty() && providers.iter().any(|p| p.commercial);
    let effort = if is_eased {
        let usual = settings.get("context_effort").map_or(Some("low"), Value::as_str);
        Some(usual.filter(|effort| EFFORTS.contains(effort)).defer()?)
    } else {
        args.effort
    };
    if let Some(effort) = effort.filter(|_| is_eased && !quiet) {
        notes.add(&texts.with("cli_effort_context_rule", &[("effort", effort)]), Tone::Muted);
    }
    if args.model_name().is_some() && providers.len() > 1 {
        return Err(Stop::refuse(texts, "cli_err_model_single_provider", &[]));
    }
    let work = if providers.len() > 1 { "council" } else { "ask" };
    let mut picked_models = Vec::new();
    for provider in &providers {
        let (model, source) = choose_model_for_provider(home, &session, provider, work, args.model_name(), effort)?;
        if provider.commercial && !quiet {
            let shown_model = model.as_deref().unwrap_or(texts.get("cli_model_client_choice"));
            let fields = [("provider", provider.name.as_str()), ("model", shown_model), ("source", source)];
            notes.add(&texts.with("cli_model_chosen", &fields), Tone::Muted);
        }
        picked_models.push((model, source));
    }
    let auditor_model = match &auditor_provider {
        Some(aud) => {
            let (model, source) = choose_model_for_provider(home, &session, aud, "critique", args.auditor_model_name(), effort)?;
            let is_other_provider = aud.name != providers[0].name;
            let is_other_model = model.is_some() && picked_models[0].0.is_some() && model != picked_models[0].0;
            if !is_other_provider && !is_other_model {
                return Err(Stop::refuse(texts, "cli_err_audit_different_model", &[]));
            }
            Some((model, source))
        }
        None => None,
    };
    let to_client = |provider: Provider| {
        if provider.name.starts_with("fake") { Some(Client::fake(&provider.name)) } else { Client::new(provider, &session) }
    };
    if args.estimate {
        if !args.tools.is_empty() || providers.iter().any(|p| p.client == Some("codex")) {
            return Err(Stop::Defer);
        }
        let chosen: Vec<Chosen> = providers
            .into_iter()
            .zip(picked_models)
            .map(|(p, (model, source))| Some(Chosen { client: to_client(p)?, model, source }))
            .collect::<Option<Vec<_>>>()
            .defer()?;
        if auditor_provider.is_some() && !quiet {
            notes.add(texts.get("cli_audit_estimate_note"), Tone::Muted);
        }
        let row = |key, chars, excluded| BreakdownRow { key, chars: if excluded { 0 } else { chars }, excluded };
        let breakdown = [
            row("instructions", message.inst_chars, !args.has("instructions")),
            row("memory", message.mem_chars, !args.has("memory")),
            row("knowledge", message.kn_chars, !args.has("knowledge")),
            row("history", message.hist_chars, !args.has("history")),
            BreakdownRow { key: "files", chars: length(&gathered.text), excluded: !args.has("files") },
            BreakdownRow { key: "prompt", chars: asked, excluded: false },
        ];
        notes.lines.extend(ask_estimate::render_breakdown(&breakdown, texts, notes.theme));
        if let Some(cost) = ask_estimate::expected_cost(&session, &chosen, length(&message.text)).defer()? {
            notes.lines.push(String::new());
            notes.lines.extend(notes.theme.summary(&texts.with("consumo_preview_prefix", &[("detail", &cost)]), Tone::Cream));
        }
        notes.say();
        return Ok(ExitCode::SUCCESS);
    }
    checks::start_local_checked(&session, home, &providers)?;
    if !args.tools.is_empty() {
        return Err(Stop::Defer);
    }
    let chosen: Vec<Chosen> = providers
        .into_iter()
        .zip(picked_models)
        .map(|(p, (model, source))| Some(Chosen { client: to_client(p)?, model, source }))
        .collect::<Option<Vec<_>>>()
        .defer()?;
    let auditor = match (auditor_provider, auditor_model) {
        (Some(p), Some((model, source))) => Some(Chosen { client: to_client(p).defer()?, model, source }),
        _ => None,
    };
    let conditions = Conditions {
        session: &session,
        home,
        around,
        data,
        use_reserve: args.use_reserve,
        allow_self: args.allow_self,
        is_alone: chosen.len() == 1 && auditor.is_none(),
    };
    commit_and_run(
        args,
        &session,
        home,
        &conditions,
        work,
        &question,
        &message,
        &gathered,
        &images,
        chosen,
        auditor,
        resume,
        effort,
        route,
        plain,
        quiet,
        stream_runner,
        notes,
    )
}

#[allow(clippy::too_many_arguments)]
fn commit_and_run(
    args: &AskArgs,
    session: &Session,
    home: &Path,
    conditions: &Conditions<'_>,
    work: &str,
    question: &str,
    message: &Message,
    gathered: &Gathered,
    images: &[Image],
    chosen: Vec<Chosen>,
    auditor: Option<Chosen>,
    resume: Option<String>,
    effort: Option<&str>,
    route: Value,
    plain: bool,
    quiet: bool,
    stream_runner: Option<StreamRunner<'_>>,
    notes: &mut Notes,
) -> Answer<ExitCode> {
    let (texts, settings) = (session.texts, &session.settings);
    let content = Content { text: &message.text, images };
    let calls = chosen
        .iter()
        .map(|one| one.client.call_with_resume(session, &content, one.model.as_deref(), effort, resume.as_deref()))
        .collect::<Option<Vec<_>>>()
        .defer()?;
    if let Some(cost) = ask_estimate::expected_cost(session, &chosen, length(&message.text)).defer()?
        && !quiet
    {
        notes.add(&texts.with("consumo_preview_prefix", &[("detail", &cost)]), Tone::Muted);
    }
    let accounts = chosen.iter().filter(|one| one.client.provider.commercial).map(|one| {
        let account = plans::account(&session.db, &one.client.provider.account)?;
        Some((one.client.provider.name.clone(), account.map_or(Value::Null, |(label, ..)| label)))
    });
    let models = chosen.iter().map(|one| (one.client.provider.name.clone(), json!({"model": one.model, "source": one.source})));
    let seen: Vec<Value> = images.iter().map(Image::record).collect();
    let mut meta = json!({
        "data": conditions.data, "context_refs": gathered.records, "images": Some(seen).filter(|seen| !seen.is_empty()),
        "prompt": message.text, "resumed_native": resume, "effort": effort, "route": route,
        "accounts": accounts.collect::<Option<Map<_, _>>>().defer()?, "models": models.collect::<Map<_, _>>(),
        "continue_from": args.continue_id(), "selection": gathered.selection, "memory": message.notes,
        "project": args.session_name().map(|_| args.project()), "session": args.session_name(),
        "session_history": message.history.as_ref().map(|history| history.record(message.excerpts.clone())), "herramientas": null,
    });
    if let Some(handoff) = args.handoff() {
        meta["handoff"] = handoff.into();
    }
    if let Some(Chosen { client, model, .. }) = &auditor {
        meta["audit"] = json!({"provider": client.provider.name, "model": model, "status": "pending"});
    }
    let patience = args.timeout.or_else(|| settings.get("timeout_s")?.as_f64()).unwrap_or(600.0);
    let patience = Duration::try_from_secs_f64(patience).ok().defer()?;
    let attempts: Vec<_> = chosen
        .iter()
        .map(|one| store::NewAttempt {
            provider: &one.client.provider.name,
            model: one.model.as_deref(),
            simulated: one.client.is_simulated(),
        })
        .collect();
    gathered.write_map().ok().defer()?;
    if let (Some(chat), Some(history)) = (args.session_name(), &message.history) {
        history.keep_summary(&session.db, args.project(), chat).ok().defer()?;
    }
    let new = store::NewTask { kind: work, objective: question, parent: None, attempts: &attempts, prompt: &message.text, meta: &meta };
    let (id, ids) = store::create(&session.db, &new).ok().defer()?;

    // From here on the question is recorded, so this program sees it through.
    process::prepare();
    if !quiet {
        notes.add(&texts.count_with("cli_task_created", ids.len() as i64, &[("task", &id)]), Tone::Muted);
    }
    notes.say();
    let names: Vec<&str> = chosen.iter().map(|one| model_name(&one.client.provider.name)).collect();
    let streams = chosen.iter().any(|one| one.client.streams());
    let progress = Progress { theme: notes.theme, texts, names: names.join(", "), streams, home, attempts: &ids, work: Work::Answer };
    let running: Vec<Attempt> =
        ids.iter().zip(&chosen).zip(calls).map(|((id, one), call)| Attempt { id, client: &one.client, call }).collect();
    let task_ctx = Task { id: &id, home, prompt: &message.text, patience, texts };
    let used_stream = match stream_runner {
        Some(runner) if running.len() == 1 && auditor.is_none() && !args.json => {
            runner(session, &task_ctx, &running[0]);
            true
        }
        _ => {
            progress.during(!args.json && !plain, || run::all(&task_ctx, &running));
            false
        }
    };
    if resume.is_some()
        && chosen[0].client.provider.name == "agy"
        && let Some(prev) = args.continue_id()
    {
        let _ = store::turn_usage_from_cumulative(&session.db, &ids[0], prev);
    }
    let project = args.memory.or(args.session_name().map(|_| args.project())).unwrap_or("chorastra");
    let proposed = send::keep_proposals(&session.db, &id, project).unwrap_or(0);
    let ended = if let Some(auditor) = &auditor {
        let chat = args.session_name().map(|chat| (args.project(), chat));
        let (json, images) = (args.json, images);
        Audit { conditions, auditor, effort, images, chat, patience, json, plain, quiet }.finish(&id, &message.text, notes)
    } else if used_stream {
        let state = session.db.query("SELECT status FROM tasks WHERE id=?", &[id.as_str().into()]).ok();
        let completed = state.is_some_and(|rows| rows.first().is_some_and(|row| row[0].text() == "completed"));
        if completed { ExitCode::SUCCESS } else { ExitCode::from(3) }
    } else {
        let out_theme = Theme::for_stdout(plain);
        let printed = match args.json.then(|| show::json(&id, session)).flatten() {
            Some(text) => print(&text),
            None if quiet => show::print_task_compact(&id, session, &out_theme),
            None => show::print_task(&id, session, &out_theme),
        };
        let state = session.db.query("SELECT status FROM tasks WHERE id=?", &[id.as_str().into()]).ok();
        let completed = state.is_some_and(|rows| rows.first().is_some_and(|row| row[0].text() == "completed"));
        if completed { printed } else { ExitCode::from(3) }
    };
    if proposed > 0 && !quiet {
        notes.add(&texts.count("cli_pending_proposals_hint", proposed), Tone::Warn);
        notes.say();
    }
    Ok(ended)
}

/// What decides whether a question can be sent.
pub struct Conditions<'a> {
    pub session: &'a Session,
    pub home: &'a Path,
    around: Around,
    pub data: &'a str,
    pub use_reserve: bool,
    pub allow_self: bool,
    /// Whether only one provider gets the question.
    is_alone: bool,
}

impl<'a> Conditions<'a> {
    /// The ones of a call that is alone.
    pub fn of_one(session: &'a Session, home: &'a Path, around: Around, data: &'a str, use_reserve: bool) -> Self {
        Conditions { session, home, around, data, use_reserve, allow_self: false, is_alone: true }
    }

    /// Checked pre-send checks for a single provider, matching `cli_common.pre_send_checks`.
    pub fn check_checked(&self, provider: &Provider, planned: usize, tokens: usize, warnings: &mut Vec<String>) -> Answer<()> {
        checks::pre_send_checked(
            self.session,
            self.home,
            &self.around,
            provider,
            self.use_reserve,
            self.allow_self,
            planned,
            tokens,
            warnings,
        )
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
