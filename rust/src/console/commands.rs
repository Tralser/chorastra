//! Console session container, interactive pickers, autocomplete suggestions, and slash commands.
//!
//! Normal CLI subcommands run in-process via `crate::commands::run` first, falling back to `crate::engine::run_code`
//! whenever Rust does not handle an option or refusal — keeping the console decoupled from which commands are ported.

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;

use super::banner::{quota_row, render_banner, render_help_box};
use super::mentions::list_mention_candidates;
use super::state::{ConsoleState, local_profiles, mode_label, provider_display, provider_label};
use super::{COMMANDS, DATA_LEVELS, MODES, close_match, mode_alias};
use crate::chats::is_name;
use crate::clock::{compact, now};
use crate::commands::lists::list_chats;
use crate::commands::review::{apply_code, undo_code};
use crate::commands::setup::save_language;
use crate::db::Db;
use crate::plans;
use crate::send::files::{Rules, real};
use crate::server::access::AccessCache;
use crate::server::quotas::QuotaReader;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::tui::editor::{LineEditor, ReadOptions};
use crate::tui::keys::KeySource;
use crate::tui::menu::{Choice, Menu, Picked, Picker, pick_with_lines};

#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
const YES_TOKENS: [&str; 5] = ["y", "yes", "s", "si", "sí"];

type InputFn = Box<dyn FnMut(&str) -> io::Result<Option<String>>>;
type CliRunner = Box<dyn FnMut(&[String]) -> u8>;

/// Tokenize slash-command arguments identically to Python `[a.strip('"') for a in shlex.split(tail, posix=False)]`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
pub fn split_command_args(tail: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut token = String::new();
    let mut state: Option<char> = None; // None = between tokens, Some('a') = unquoted word, Some('"'|'\'') = quoted
    for ch in tail.chars() {
        match state {
            None => {
                if ch.is_whitespace() {
                    continue;
                }
                if ch == '"' || ch == '\'' {
                    state = Some(ch);
                    token.push(ch);
                } else {
                    state = Some('a');
                    token.push(ch);
                }
            }
            Some('a') => {
                if ch.is_whitespace() {
                    out.push(token.trim_matches('"').to_owned());
                    token.clear();
                    state = None;
                } else {
                    token.push(ch);
                }
            }
            Some(quote) => {
                token.push(ch);
                if ch == quote {
                    state = Some('a');
                }
            }
        }
    }
    match state {
        Some('"') | Some('\'') => Err("No closing quotation".into()),
        Some(_) => {
            out.push(token.trim_matches('"').to_owned());
            Ok(out)
        }
        None => Ok(out),
    }
}

/// Latest task id in SQLite, optionally filtered by `kind`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
pub fn latest_task_id(db: &Db, kind: Option<&str>) -> Option<String> {
    let cell = kind.map_or(crate::db::Cell::Null, crate::db::Cell::from);
    let rows = db
        .query("SELECT id FROM tasks WHERE ? IS NULL OR kind=? ORDER BY created_at DESC, rowid DESC LIMIT 1", &[cell.clone(), cell])
        .ok()?;
    rows.first().map(|r| r[0].text().to_owned()).filter(|s| !s.is_empty())
}

/// Expand leading `~` and resolve a user-supplied folder path.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
pub fn resolve_folder_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches('"');
    let expanded = if trimmed == "~" {
        std::env::home_dir().unwrap_or_else(|| PathBuf::from(trimmed))
    } else if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        std::env::home_dir().map_or_else(|| PathBuf::from(trimmed), |h| h.join(rest))
    } else {
        PathBuf::from(trimmed)
    };
    real(&expanded).unwrap_or_else(|| {
        if expanded.is_absolute() { expanded } else { std::env::current_dir().map_or(expanded.clone(), |cwd| cwd.join(&expanded)) }
    })
}

/// Interactive or plain-input console session.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
pub struct Console<K: KeySource, W: Write> {
    pub home: PathBuf,
    pub session: Session,
    pub state: ConsoleState,
    pub plain: bool,
    pub keys: Option<K>,
    pub editor: Option<LineEditor>,
    pub out: W,
    pub access: Arc<AccessCache>,
    pub quota: Option<Arc<QuotaReader>>,
    #[expect(dead_code, reason = "used by console background quota loop in the next commit")]
    pub quota_names: Vec<&'static str>,
    #[expect(dead_code, reason = "used by console background quota loop in the next commit")]
    quota_cache: Option<(Instant, String)>,
    theme_override: Option<Box<dyn FnMut() -> Theme>>,
    lines_fn: Box<dyn Fn() -> usize>,
    input_fn: InputFn,
    cli_override: Option<CliRunner>,
}

#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
impl<K: KeySource, W: Write> Console<K, W> {
    pub fn new(
        home: PathBuf,
        session: Session,
        state: ConsoleState,
        plain: bool,
        keys: Option<K>,
        out: W,
        input_fn: impl FnMut(&str) -> io::Result<Option<String>> + 'static,
    ) -> Self {
        let editor = keys.as_ref().map(|_| {
            let mut ed = LineEditor::new();
            let sql = "SELECT objective, max(created_at) at FROM tasks WHERE json_extract(meta,'$.project')=? \
                       AND kind IN ('ask','council') GROUP BY objective ORDER BY at DESC LIMIT 50";
            if let Ok(rows) = session.db.query(sql, &[state.project.as_str().into()]) {
                ed.history = rows.into_iter().rev().map(|r| r[0].text().to_owned()).collect();
            }
            ed
        });
        Self {
            home,
            session,
            state,
            plain,
            keys,
            editor,
            out,
            access: Arc::default(),
            quota: None,
            quota_names: Vec::new(),
            quota_cache: None,
            theme_override: None,
            lines_fn: Box::new(crate::term::terminal_lines),
            input_fn: Box::new(input_fn),
            cli_override: None,
        }
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by tests and the debug TUI harness"))]
    pub fn set_theme_fn(&mut self, f: impl FnMut() -> Theme + 'static) {
        self.theme_override = Some(Box::new(f));
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by tests and the debug TUI harness"))]
    pub fn set_lines_fn(&mut self, f: impl Fn() -> usize + 'static) {
        self.lines_fn = Box::new(f);
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by unit tests"))]
    pub fn set_cli_override(&mut self, f: impl FnMut(&[String]) -> u8 + 'static) {
        self.cli_override = Some(Box::new(f));
    }

    pub fn theme(&mut self) -> Theme {
        match &mut self.theme_override {
            Some(f) => f(),
            None => Theme::for_stdout(self.plain),
        }
    }

    pub fn t(&self, key: &str) -> &'static str {
        self.session.texts.get(key)
    }

    pub fn tw(&self, key: &str, fields: &[(&str, &str)]) -> String {
        self.session.texts.with(key, fields)
    }

    pub fn writeln(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }

    pub fn say(&mut self, key: &str, fields: &[(&str, &str)], tone: Tone, icon: Icon) {
        let th = self.theme();
        let text = if fields.is_empty() { self.t(key).to_owned() } else { self.tw(key, fields) };
        let line = format!("{} {text}", th.sym(icon));
        let wrapped = th.wrap_sub(&line, 2, 4, tone).join("\n");
        self.writeln(&wrapped);
    }

    pub fn warn(&mut self, key: &str, fields: &[(&str, &str)]) {
        self.say(key, fields, Tone::Warn, Icon::Warn);
    }

    pub fn refuse(&self, why: &str) {
        let th = Theme::for_stderr(self.plain);
        let look = Row { name_width: 9, name_tone: Tone::Error, detail_tone: Tone::Cream };
        let rows = th.row(&th.icon(Icon::Error), self.t("cli_rejected_word"), why, &look);
        let _ = writeln!(io::stderr(), "{}", rows.join("\n"));
    }

    /// Run a normal CLI command in-process first via `commands::run`, falling back to `engine::run_code`.
    pub fn cli(&mut self, argv: &[String]) -> u8 {
        let _ = self.out.flush();
        if let Some(runner) = &mut self.cli_override {
            return runner(argv);
        }
        let mut full: Vec<String> = Vec::with_capacity(argv.len() + usize::from(self.plain));
        if self.plain && !argv.iter().any(|a| a == "--plain") {
            full.push("--plain".into());
        }
        full.extend(argv.iter().cloned());
        let refs: Vec<&str> = full.iter().map(String::as_str).collect();
        if let Some(first) = argv.first().map(String::as_str) {
            let tail: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
            if first == "apply"
                && let Some(code) = apply_code(&tail, &self.home, self.plain)
            {
                return code;
            }
            if first == "undo"
                && let Some(code) = undo_code(&tail, &self.home, self.plain)
            {
                return code;
            }
        }
        if let Some(code) = crate::commands::run(&refs) {
            return if code == std::process::ExitCode::SUCCESS { 0 } else { 1 };
        }
        crate::engine::run_code("chorastra", &full)
    }

    #[expect(dead_code, reason = "used by console status bar in the next commit")]
    pub fn quota_text(&mut self) -> String {
        if self.quota.is_none() {
            return String::new();
        }
        let refresh = self.quota_cache.as_ref().is_none_or(|(at, _)| at.elapsed().as_secs_f64() > 2.0);
        if refresh {
            let th = self.theme();
            let text = quota_row(&self.session, &self.home, &self.quota_names, Some(&self.access), &th);
            self.quota_cache = Some((Instant::now(), text));
        }
        self.quota_cache.as_ref().map(|(_, s)| s.clone()).unwrap_or_default()
    }

    /// Interactive picker; returns `None` when not interactive, cancelled, or empty choices.
    pub fn pick(&mut self, title: &str, choices: &[Choice], current: Option<&str>, many: Option<&[String]>) -> Option<Picked> {
        if self.keys.is_none() || choices.is_empty() {
            return None;
        }
        let th = self.theme();
        let hint = self.t(if many.is_some() { "console_pick_many_hint" } else { "console_pick_hint" });
        let options = Picker { title, hint, current, many };
        let lines_fn = self.lines_fn.as_ref();
        let keys = self.keys.as_mut()?;
        pick_with_lines(keys, &mut self.out, &th, choices, &options, lines_fn).ok().flatten()
    }

    pub fn pick_one(&mut self, title: &str, choices: &[Choice], current: Option<&str>) -> Option<String> {
        match self.pick(title, choices, current, None)? {
            Picked::One(val) => Some(val),
            Picked::Many(mut vals) => vals.drain(..).next(),
        }
    }

    pub fn ask_text(&mut self, title: &str) -> Option<String> {
        if self.editor.is_none() || self.keys.is_none() {
            return None;
        }
        let th = self.theme();
        let hint = th.style(self.t("console_text_hint"), Tone::Faint);
        let options = ReadOptions { placeholder: title, remember: false, initial: "" };
        let mut theme_fn = || self.theme_override.as_mut().map_or_else(|| Theme::for_stdout(self.plain), |f| f());
        let mut complete = |_: &str, _: usize| None;
        let mut status_fn = || vec![hint.clone(), String::new()];
        let mut on_backtab = || {};
        let lines_fn = self.lines_fn.as_ref();
        let keys = self.keys.as_mut()?;
        let editor = self.editor.as_mut()?;
        let res = editor
            .read_with_lines(keys, &mut self.out, &mut theme_fn, &mut complete, &mut status_fn, &mut on_backtab, &options, lines_fn)
            .ok()
            .flatten()?;
        let trimmed = res.trim().to_owned();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    pub fn confirm(&mut self, question_key: &str, yes_key: &str) -> bool {
        if self.keys.is_some() {
            let choices = vec![
                Choice { value: "yes".into(), label: self.t(yes_key).into(), detail: String::new(), more: false },
                Choice { value: "no".into(), label: self.t("console_not_now").into(), detail: String::new(), more: false },
            ];
            return self.pick_one(self.t(question_key), &choices, None).as_deref() == Some("yes");
        }
        let prompt = format!("  {} {} ", self.t(question_key), self.t("console_yes_no"));
        match (self.input_fn)(&prompt) {
            Ok(Some(line)) => YES_TOKENS.contains(&line.trim().to_lowercase().as_str()),
            _ => false,
        }
    }

    pub fn provider_choices(&mut self, include_auto: bool) -> Vec<Choice> {
        let th = self.theme();
        let mut rows = Vec::new();
        if include_auto {
            rows.push(Choice { value: "auto".into(), label: "auto".into(), detail: self.t("console_auto_detail").into(), more: false });
        }
        for (name, model) in local_profiles(&self.session, &self.home) {
            rows.push(Choice {
                value: name.clone(),
                label: name,
                detail: format!("{model} {} {}", th.separator(), self.t("console_free")),
                more: false,
            });
        }
        if self.session.settings.get("allow_commercial") == Some(&Value::Bool(true))
            && let Some(providers) = plans::providers(&self.session, &self.home)
        {
            for p in providers {
                if p.commercial && !plans::is_off(&self.session, &p.name) && p.client.is_none_or(plans::installed) {
                    rows.push(Choice {
                        value: p.name.clone(),
                        label: provider_label(&p.name).into(),
                        detail: self.t("console_your_plan").into(),
                        more: false,
                    });
                }
            }
        }
        rows
    }

    pub fn pick_providers(&mut self, many: bool) -> bool {
        let choices = self.provider_choices(!many);
        let title = self.t(if many { "console_pick_council" } else { "console_pick_provider" });
        let current = self.state.providers.first().cloned();
        let selected: Vec<String> = self.state.providers.iter().filter(|p| p.as_str() != "auto").cloned().collect();
        let chosen = self.pick(title, &choices, current.as_deref(), many.then_some(selected.as_slice()));
        match chosen {
            None => false,
            Some(Picked::One(name)) => {
                self.state.providers = vec![name];
                self.state.model = None;
                true
            }
            Some(Picked::Many(names)) => {
                if names.len() < 2 {
                    self.warn("console_need_two_providers", &[]);
                    return false;
                }
                self.state.providers = names;
                self.state.model = None;
                true
            }
        }
    }

    pub fn pick_folder(&mut self) -> bool {
        let rules = Rules::read(&self.home);
        let mut known = Vec::new();
        if let Ok(cwd) = std::env::current_dir() {
            known.push(cwd.to_string_lossy().into_owned());
        }
        let sql = "SELECT json_extract(meta,'$.workcopy.folder') f, max(created_at) at FROM tasks \
                   WHERE kind='agent' AND f IS NOT NULL GROUP BY f ORDER BY at DESC LIMIT 20";
        if let Ok(rows) = self.session.db.query(sql, &[]) {
            for r in rows {
                let f = r[0].text();
                if !f.is_empty() && !known.iter().any(|k| k == f) {
                    known.push(f.to_owned());
                }
            }
        }
        let mut choices: Vec<Choice> = known
            .into_iter()
            .filter(|f| {
                let p = Path::new(f);
                p.is_dir() && rules.as_ref().is_none_or(|r| r.allows(p))
            })
            .take(8)
            .map(|f| {
                let label = Path::new(&f)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| f.clone());
                Choice { value: f.clone(), label, detail: f, more: false }
            })
            .collect();
        choices.push(Choice { value: "\0type".into(), label: self.t("console_other_folder").into(), detail: String::new(), more: false });
        let cur = self.state.folder.clone();
        let chosen = self.pick_one(self.t("console_pick_folder"), &choices, cur.as_deref());
        let chosen = match chosen.as_deref() {
            Some("\0type") => self.ask_text(self.t("console_type_folder")),
            Some(_) => chosen,
            None => None,
        };
        chosen.is_some_and(|path| self.set_folder(&path))
    }

    pub fn set_folder(&mut self, raw: &str) -> bool {
        let path = resolve_folder_path(raw);
        let text = path.to_string_lossy().into_owned();
        if !path.is_dir() {
            self.warn("console_folder_missing", &[("folder", &text)]);
            return false;
        }
        self.state.folder = Some(text.clone());
        self.say("console_set_folder", &[("folder", &text)], Tone::Cream, Icon::Local);
        true
    }

    pub fn suggest(&self, text: &str, cursor: usize) -> Option<Menu> {
        let before: String = text.chars().take(cursor).collect();
        if before.starts_with('/') && !before.contains('\n') {
            if let Some((cmd, arg)) = before.split_once(' ') {
                let q = arg.to_lowercase();
                let items: Vec<Choice> = match cmd {
                    "/mode" => MODES
                        .into_iter()
                        .filter(|m| m.starts_with(&q))
                        .map(|m| Choice { value: m.into(), label: m.into(), detail: mode_label(m, &self.session), more: false })
                        .collect(),
                    "/data" => DATA_LEVELS
                        .into_iter()
                        .filter(|d| d.starts_with(&q))
                        .map(|d| Choice { value: d.into(), label: d.into(), detail: String::new(), more: false })
                        .collect(),
                    "/lang" => [("en", "English"), ("es", "Español")]
                        .into_iter()
                        .filter(|(v, _)| v.starts_with(&q))
                        .map(|(v, d)| Choice { value: v.into(), label: v.into(), detail: d.into(), more: false })
                        .collect(),
                    _ => Vec::new(),
                };
                return Some(Menu { start: cmd.chars().count() + 1, items });
            }
            let q = before[1..].to_lowercase();
            let all: Vec<(&str, &str, bool)> = COMMANDS.iter().flat_map(|(_, group)| group.iter().map(|&(c, _, d, m)| (c, d, m))).collect();
            let mut seen = HashSet::new();
            let mut items = Vec::new();
            for &(c, d, more) in all
                .iter()
                .filter(|&&(c, ..)| c[1..].starts_with(&q))
                .chain(all.iter().filter(|&&(c, ..)| !q.is_empty() && c.len() > 2 && c[2..].contains(&q)))
            {
                if seen.insert(c) {
                    items.push(Choice { value: c.into(), label: c.into(), detail: self.t(d).into(), more });
                }
            }
            return Some(Menu { start: 0, items });
        }
        let word = before.rsplit([' ', '\n']).next().unwrap_or_default();
        if word.starts_with('@') {
            let folder = self.state.folder.as_deref().map(Path::new);
            let rules = Rules::read(&self.home);
            let items = list_mention_candidates(folder, word, self.session.texts, rules.as_ref());
            return Some(Menu { start: cursor.saturating_sub(word.chars().count()), items });
        }
        None
    }

    pub fn cycle_mode(&mut self) {
        let idx = MODES.iter().position(|&m| m == self.state.mode).unwrap_or(0);
        self.state.mode = MODES[(idx + 1) % MODES.len()].to_owned();
    }

    #[expect(dead_code, reason = "used by console editor status bar in the next commit")]
    pub fn status(&mut self) -> Vec<String> {
        let th = self.theme();
        let mut parts = vec![
            th.bold(&mode_label(&self.state.mode, &self.session), Tone::BrassBright),
            th.style(&provider_display(&self.state, &self.session, &self.home), Tone::Cyan),
            th.style(&format!("{}/{}", self.state.project, self.state.session), Tone::Muted),
        ];
        if let Some(folder) = &self.state.folder {
            let name = Path::new(folder).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder.clone());
            parts.push(th.style(&name, Tone::Muted));
        }
        let left = parts.join(&th.dot());
        let right = th.style(self.t("console_status_hint"), Tone::Faint);
        let quota = self.quota_text();
        let mut rows = vec![left, right];
        if !quota.is_empty() {
            rows.push(quota);
        }
        rows
    }

    /// Build `ask` CLI arguments for the current state.
    pub fn ask_argv(&self, prompt: &str, extra: &[&str], providers: Option<&[String]>) -> Vec<String> {
        let chosen = providers.unwrap_or(&self.state.providers);
        let mut argv = vec![
            "ask".into(),
            "--project".into(),
            self.state.project.clone(),
            "--session".into(),
            self.state.session.clone(),
            "--data".into(),
            self.state.data.clone(),
        ];
        argv.extend(extra.iter().map(|&s| s.to_owned()));
        for name in chosen {
            argv.push("-p".into());
            argv.push(name.clone());
        }
        if let Some(model) = &self.state.model
            && chosen.len() == 1
            && chosen[0] != "auto"
        {
            argv.push("-m".into());
            argv.push(model.clone());
        }
        if let Some(folder) = &self.state.folder {
            argv.push("--repo".into());
            argv.push(folder.clone());
        }
        argv.push("--".into());
        argv.push(prompt.to_owned());
        argv
    }

    /// Execute one slash command. Returns `false` when the user asks to exit the console.
    pub fn command(&mut self, line: &str) -> bool {
        let (raw_cmd, raw_tail) = line.split_once(' ').unwrap_or((line, ""));
        let cmd = raw_cmd.to_lowercase();
        let tail = raw_tail.trim();
        let args = match split_command_args(tail) {
            Ok(args) => args,
            Err(err) => {
                self.say("console_err_generic", &[("error", &err)], Tone::Error, Icon::Error);
                return true;
            }
        };
        let short = cmd.strip_prefix('/').unwrap_or(&cmd);
        let name = match short {
            "quit" | "q" => "exit",
            "?" => "help",
            "cls" => "clear",
            "status" => "check",
            "provider" => "p",
            other => other,
        };
        if name == "exit" {
            self.say("console_bye", &[], Tone::Muted, Icon::Brand);
            return false;
        }
        if matches!(name, "ask" | "council" | "audit" | "plan" | "agent") {
            if name == "plan" && args.first().is_some_and(|a| matches!(a.to_lowercase().as_str(), "run" | "ejecutar")) {
                self.cmd_run(&args[1..]);
            } else if !tail.is_empty() {
                let mode = if name == "ask" { "chat" } else { name };
                self.send_via_cli(tail, mode);
            } else {
                self.warn("console_need_prompt", &[("cmd", &cmd)]);
            }
            return true;
        }
        match name {
            "help" => self.cmd_help(),
            "clear" => self.cmd_clear(),
            "check" => {
                self.cli(&["check".into()]);
            }
            "models" => {
                self.cli(&["models".into()]);
            }
            "setup" => {
                self.cli(&["setup".into(), "--check".into()]);
            }
            "quota" => {
                let mut argv = vec!["quota".into()];
                if args.first().map(String::as_str) == Some("refresh") {
                    argv.push("--refresh".into());
                }
                self.cli(&argv);
            }
            "usage" => {
                let mut argv = vec!["usage".into()];
                if let Some(days) = args.first() {
                    argv.push("--days".into());
                    argv.push(days.clone());
                }
                self.cli(&argv);
            }
            "list" => {
                let mut argv = vec!["list".into()];
                if let Some(n) = args.first() {
                    argv.push("-n".into());
                    argv.push(n.clone());
                }
                self.cli(&argv);
            }
            "brief" => {
                let update = args.first().is_some_and(|a| matches!(a.to_lowercase().as_str(), "update" | "actualizar"));
                self.cli(&["brief".into(), self.state.project.clone(), if update { "update" } else { "view" }.into()]);
            }
            "memory" => {
                let query = if tail.is_empty() { self.state.project.clone() } else { tail.to_owned() };
                self.cli(&["memory".into(), "brief".into(), query, "--project".into(), self.state.project.clone()]);
            }
            "show" => self.cmd_show(&args),
            "mode" => self.cmd_mode(&args),
            "p" => self.cmd_p(&args),
            "model" => self.cmd_model(&args),
            "auditor" => self.cmd_auditor(&args),
            "project" => self.cmd_project(&args),
            "session" => self.cmd_session(&args),
            "new" => self.cmd_new(&args),
            "folder" => self.cmd_folder(tail),
            "data" => self.cmd_data(&args),
            "lang" => self.cmd_lang(&args),
            "estimate" => {
                if !tail.is_empty() {
                    let argv = self.ask_argv(tail, &["--estimate"], None);
                    self.cli(&argv);
                } else {
                    self.warn("console_need_prompt", &[("cmd", "/estimate")]);
                }
            }
            "changes" => {
                let tid = args
                    .first()
                    .cloned()
                    .or_else(|| self.state.last_agent_task.clone())
                    .or_else(|| latest_task_id(&self.session.db, Some("agent")));
                match tid {
                    Some(tid) => {
                        self.cli(&["changes".into(), tid]);
                    }
                    None => self.warn("console_need_task", &[]),
                }
            }
            "run" => self.cmd_run(&args),
            "apply" => self.cmd_apply(&args),
            "undo" => self.gated("undo", &args, "console_confirm_undo", "console_undo_now"),
            _ => {
                let all = COMMANDS.iter().flat_map(|(_, group)| group.iter().map(|(c, ..)| *c));
                if let Some(close) = close_match(&cmd, all, 0.5) {
                    self.warn("console_unknown_close", &[("cmd", &cmd), ("close", close)]);
                } else {
                    self.warn("console_unknown_cmd", &[("cmd", &cmd)]);
                }
            }
        }
        true
    }

    fn send_via_cli(&mut self, text: &str, mode: &str) {
        let argv = match mode {
            "council" => {
                let auto_two = [String::from("auto"), String::from("2")];
                let providers = (self.state.providers == ["auto"]).then_some(&auto_two[..]);
                self.ask_argv(text, &[], providers)
            }
            "audit" => {
                let Some(auditor) = self.state.auditor.clone() else {
                    self.warn("console_need_auditor", &[]);
                    return;
                };
                self.ask_argv(text, &["--auditor", &auditor], None)
            }
            _ => self.ask_argv(text, &[], None),
        };
        self.cli(&argv);
    }

    fn cmd_help(&mut self) {
        let th = self.theme();
        let box_text = render_help_box(&self.session, &th);
        self.writeln(&box_text);
    }

    fn cmd_clear(&mut self) {
        let th = self.theme();
        let _ = write!(self.out, "{}", th.clear_screen());
        let banner = render_banner(&self.state, &self.session, &self.home, Some(&self.access), &th);
        self.writeln(&banner);
    }

    fn cmd_show(&mut self, args: &[String]) {
        let mut tid = args.first().cloned().or_else(|| self.state.last_task.clone());
        if args.is_empty() && self.keys.is_some() {
            let rows =
                self.session.db.query("SELECT id, kind, objective FROM tasks ORDER BY created_at DESC LIMIT 30", &[]).unwrap_or_default();
            let choices: Vec<Choice> = rows
                .iter()
                .map(|r| {
                    let obj: String = r[2].text().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
                    Choice { value: r[0].text().to_owned(), label: obj, detail: r[1].text().to_owned(), more: false }
                })
                .collect();
            tid = self.pick_one(self.t("console_pick_task"), &choices, None);
            if tid.is_none() && !rows.is_empty() {
                return;
            }
        }
        match tid {
            Some(tid) => {
                self.cli(&["show".into(), tid]);
            }
            None => self.warn("console_need_task", &[]),
        }
    }

    fn cmd_mode(&mut self, args: &[String]) {
        let want = if let Some(first) = args.first() {
            first.to_lowercase()
        } else if self.keys.is_none() {
            let label = mode_label(&self.state.mode, &self.session);
            self.say("console_set_mode", &[("mode", &label)], Tone::Cream, Icon::Local);
            return;
        } else {
            let choices: Vec<Choice> = MODES
                .into_iter()
                .map(|m| Choice {
                    value: m.into(),
                    label: mode_label(m, &self.session),
                    detail: self.t(&format!("console_mode_{m}_detail")).into(),
                    more: false,
                })
                .collect();
            let cur = self.state.mode.clone();
            let Some(chosen) = self.pick_one(self.t("console_pick_mode"), &choices, Some(&cur)) else { return };
            chosen
        };
        let canonical = mode_alias(&want);
        if !MODES.contains(&canonical) {
            self.warn("console_invalid_mode", &[]);
            return;
        }
        self.state.mode = canonical.to_owned();
        let label = mode_label(canonical, &self.session);
        self.say("console_set_mode", &[("mode", &label)], Tone::Cream, Icon::Local);
    }

    fn cmd_p(&mut self, args: &[String]) {
        let joined = args.join(" ").replace(',', " ");
        let names: Vec<String> = joined.split_whitespace().map(str::to_owned).collect();
        if names.is_empty() {
            if self.keys.is_some() && !self.pick_providers(self.state.mode == "council") {
                return;
            }
        } else {
            let mut known: HashSet<String> = HashSet::from(["auto".to_owned(), "fake".to_owned()]);
            if let Some(providers) = plans::providers(&self.session, &self.home) {
                known.extend(providers.into_iter().map(|p| p.name));
            }
            for (n, name) in names.iter().enumerate() {
                let base = name.split(':').next().unwrap_or(name);
                let auto_count = n > 0 && names[0] == "auto" && name.bytes().all(|b| b.is_ascii_digit());
                if !known.contains(base) && !auto_count {
                    let candidates = known.iter().filter(|k| k.as_str() != "fake").map(String::as_str);
                    let close = close_match(name, candidates, 0.4).unwrap_or("auto");
                    self.warn("console_unknown_provider", &[("name", name), ("close", close)]);
                    return;
                }
            }
            self.state.providers = names;
            self.state.model = None;
        }
        let shown = provider_display(&self.state, &self.session, &self.home);
        self.say("console_set_provider", &[("provider", &shown)], Tone::Cream, Icon::Local);
    }

    fn cmd_model(&mut self, args: &[String]) {
        let name = args.first().cloned().or_else(|| self.ask_text(self.t("console_type_model")));
        if let Some(name) = name {
            self.state.model = (!matches!(name.to_lowercase().as_str(), "default" | "none" | "off" | "auto")).then_some(name);
        }
        let shown = self.state.model.clone().unwrap_or_else(|| self.t("console_model_default").to_owned());
        self.say("console_set_model", &[("model", &shown)], Tone::Cream, Icon::Local);
    }

    fn cmd_auditor(&mut self, args: &[String]) {
        let name = if let Some(first) = args.first() {
            Some(first.clone())
        } else {
            let choices = self.provider_choices(false);
            let cur = self.state.auditor.clone();
            self.pick_one(self.t("console_pick_auditor"), &choices, cur.as_deref())
        };
        if let Some(name) = name {
            self.state.auditor = (!matches!(name.to_lowercase().as_str(), "off" | "none" | "apagado")).then_some(name);
        }
        let shown = self.state.auditor.clone().unwrap_or_else(|| self.t("console_auditor_off").to_owned());
        self.say("console_set_auditor", &[("auditor", &shown)], Tone::Cream, Icon::Local);
    }

    fn cmd_project(&mut self, args: &[String]) {
        let mut name = args.first().cloned();
        if name.is_none() && self.keys.is_some() {
            let mut names: Vec<String> = Vec::new();
            for (proj, ..) in list_chats(&self.session.db) {
                if !proj.is_empty() && !names.contains(&proj) {
                    names.push(proj);
                }
            }
            let folder = self.home.join("proyectos");
            if let Ok(entries) = std::fs::read_dir(&folder) {
                let mut dirs: Vec<String> =
                    entries.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                dirs.sort();
                for dir in dirs {
                    if !names.contains(&dir) {
                        names.push(dir);
                    }
                }
            }
            if !names.iter().any(|n| n == "general") {
                names.push("general".into());
            }
            let mut choices: Vec<Choice> =
                names.into_iter().map(|n| Choice { value: n.clone(), label: n, detail: String::new(), more: false }).collect();
            choices.push(Choice { value: "\0new".into(), label: self.t("console_new_project").into(), detail: String::new(), more: false });
            let cur = self.state.project.clone();
            let picked = self.pick_one(self.t("console_pick_project"), &choices, Some(&cur));
            name = match picked.as_deref() {
                Some("\0new") => self.ask_text(self.t("console_type_project")),
                Some(_) => picked,
                None => return,
            };
            if name.is_none() {
                return;
            }
        }
        if let Some(name) = name
            && name != self.state.project
        {
            if !is_name(&name) {
                self.refuse(self.t("cli_err_invalid_project_or_session"));
                return;
            }
            self.state.project = name;
            self.state.session = "main".into();
            self.state.folder = None;
        }
        let proj = self.state.project.clone();
        self.say("console_set_project", &[("project", &proj)], Tone::Cream, Icon::Local);
    }

    fn cmd_session(&mut self, args: &[String]) {
        let mut name = args.first().cloned();
        if name.is_none() && self.keys.is_some() {
            let mut choices: Vec<Choice> = list_chats(&self.session.db)
                .into_iter()
                .filter(|(proj, ..)| proj == &self.state.project)
                .map(|(_, sess, title)| {
                    let label: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(48).collect();
                    Choice { value: sess.clone(), label, detail: sess, more: false }
                })
                .collect();
            choices.push(Choice { value: "\0new".into(), label: self.t("console_new_chat").into(), detail: String::new(), more: false });
            let cur = self.state.session.clone();
            let Some(picked) = self.pick_one(self.t("console_pick_session"), &choices, Some(&cur)) else { return };
            if picked == "\0new" {
                self.cmd_new(&[]);
                return;
            }
            name = Some(picked);
        }
        if let Some(name) = name {
            if !is_name(&name) {
                self.refuse(self.t("cli_err_invalid_project_or_session"));
                return;
            }
            self.state.session = name;
        }
        let sess = self.state.session.clone();
        self.say("console_set_session", &[("session", &sess)], Tone::Cream, Icon::Local);
    }

    fn cmd_new(&mut self, args: &[String]) {
        let name = match args.first() {
            Some(given) => given.clone(),
            None => format!("chat-{}", compact(now()).unwrap_or_else(|| "00000000-000000".into())),
        };
        if !is_name(&name) {
            self.refuse(self.t("cli_err_invalid_project_or_session"));
            return;
        }
        self.state.session = name.clone();
        let proj = self.state.project.clone();
        self.say("console_new_session", &[("project", &proj), ("session", &name)], Tone::Cream, Icon::Local);
    }

    fn cmd_folder(&mut self, tail: &str) {
        if matches!(tail.to_lowercase().as_str(), "off" | "none" | "clear") {
            self.state.folder = None;
            self.say("console_folder_cleared", &[], Tone::Muted, Icon::Off);
        } else if !tail.is_empty() {
            self.set_folder(tail);
        } else if self.keys.is_some() {
            self.pick_folder();
        } else {
            let shown = self.state.folder.clone().unwrap_or_else(|| self.t("console_no_folder").to_owned());
            self.say("console_set_folder", &[("folder", &shown)], Tone::Cream, Icon::Local);
        }
    }

    fn cmd_data(&mut self, args: &[String]) {
        let value = if let Some(first) = args.first() {
            first.to_lowercase()
        } else if self.keys.is_some() {
            let choices: Vec<Choice> = DATA_LEVELS
                .into_iter()
                .map(|d| Choice { value: d.into(), label: d.into(), detail: self.t(&format!("console_data_{d}")).into(), more: false })
                .collect();
            let cur = self.state.data.clone();
            let Some(chosen) = self.pick_one(self.t("console_pick_data"), &choices, Some(&cur)) else { return };
            chosen
        } else {
            self.state.data.clone()
        };
        if !DATA_LEVELS.contains(&value.as_str()) {
            self.warn("console_invalid_data", &[]);
            return;
        }
        self.state.data = value.clone();
        self.say("console_set_data", &[("data", &value)], Tone::Cream, Icon::Local);
    }

    fn cmd_lang(&mut self, args: &[String]) {
        let current = crate::config::language(&self.home);
        let lang = if let Some(first) = args.first() {
            first.to_lowercase()
        } else if self.keys.is_some() {
            let choices = vec![
                Choice { value: "en".into(), label: "English".into(), detail: String::new(), more: false },
                Choice { value: "es".into(), label: "Español".into(), detail: String::new(), more: false },
            ];
            let Some(chosen) = self.pick_one(self.t("console_pick_language"), &choices, Some(current)) else { return };
            chosen
        } else {
            current.to_owned()
        };
        if !matches!(lang.as_str(), "en" | "es") {
            let msg = self.tw("cli_settings_err_language", &[("value", &lang)]);
            self.refuse(&msg);
            return;
        }
        if save_language(&self.home, &lang).is_none() {
            let msg = self.tw("cli_settings_err_language", &[("value", &lang)]);
            self.refuse(&msg);
            return;
        }
        if let Some(reloaded) = Session::open(&self.home) {
            self.session = reloaded;
        } else {
            self.session.texts = crate::messages::Texts::of(&lang);
            self.session.settings.insert("language".into(), Value::String(lang.clone()));
        }
        if let Some(reader) = &self.quota {
            reader.retry_failures();
        }
        self.say("console_lang_changed", &[("lang", &lang)], Tone::Cream, Icon::Local);
    }

    fn cmd_run(&mut self, args: &[String]) {
        let tid =
            args.first().cloned().or_else(|| self.state.last_plan_task.clone()).or_else(|| latest_task_id(&self.session.db, Some("plan")));
        let Some(tid) = tid else {
            self.warn("console_need_task", &[]);
            return;
        };
        let mut argv = vec!["plan".into(), "run".into(), tid];
        argv.extend(args.iter().skip(1).cloned());
        self.cli(&argv);
    }

    fn cmd_apply(&mut self, args: &[String]) {
        let tid = args.iter().find(|a| !a.starts_with('-')).cloned().or_else(|| self.state.last_agent_task.clone());
        let Some(tid) = tid else {
            self.warn("console_need_task", &[]);
            return;
        };
        let mut forwarded = vec![tid.clone()];
        forwarded.extend(args.iter().filter(|a| *a != &tid).cloned());
        self.gated("apply", &forwarded, "console_confirm_apply", "console_apply_now");
    }

    fn gated(&mut self, name: &str, args: &[String], question_key: &str, yes_key: &str) {
        let mut argv = vec![name.to_owned()];
        argv.extend(args.iter().cloned());
        if self.cli(&argv) == 3 && !args.iter().any(|a| a == "--yes") {
            if self.confirm(question_key, yes_key) {
                argv.push("--yes".into());
                self.cli(&argv);
            } else {
                self.say("console_aborted", &[], Tone::Muted, Icon::Off);
            }
        }
    }
}

/// Ensure a string has no leading/trailing whitespace artifacts in tests.
#[cfg(test)]
fn _strip(s: &str) -> String {
    s.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::time::Duration;

    use super::*;
    use crate::term::Color;
    use crate::tui::keys::Key;

    struct FakeKeys(VecDeque<Key>);
    impl KeySource for FakeKeys {
        fn start(&mut self, _signals: bool) -> io::Result<()> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn get(&mut self, _timeout: Option<Duration>) -> Option<Key> {
            self.0.pop_front().or(Some(Key::Esc))
        }
    }

    fn test_console(keys: Option<Vec<Key>>, state: ConsoleState) -> (Console<FakeKeys, Vec<u8>>, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "chorastra-console-cmd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            r#"{"language":"en","local_models":[{"name":"big","url":"http://127.0.0.1:9","model":"qwen3.5:9b","style":"ollama","vision":false},{"name":"small","url":"http://127.0.0.1:9","model":"qwen3.5:4b","style":"ollama","vision":false}]}"#,
        )
        .unwrap();
        let db = Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        db.query("CREATE TABLE IF NOT EXISTS tasks (id TEXT, kind TEXT, status TEXT, objective TEXT, meta TEXT, created_at REAL)", &[])
            .unwrap();
        db.query("CREATE TABLE IF NOT EXISTS session_fork (project TEXT, session TEXT, created_at REAL)", &[]).unwrap();
        let settings = crate::config::read(&dir).unwrap();
        let session = Session { db, texts: crate::messages::Texts::of("en"), settings };
        let mut console = Console::new(dir.clone(), session, state, true, keys.map(|k| FakeKeys(k.into())), Vec::new(), |_| Ok(None));
        console.set_theme_fn(|| Theme::new(Color::None, true, 80));
        console.set_lines_fn(|| 24);
        console.set_cli_override(|_| 0);
        (console, dir)
    }

    #[test]
    fn shlex_non_posix_matches_python_quotes_and_windows_paths() {
        assert_eq!(split_command_args(r#"C:\Users\a\b "my dir\x""#).unwrap(), [r"C:\Users\a\b", r"my dir\x"]);
        assert_eq!(split_command_args(r#"--f="a b""#).unwrap(), [r#"--f="a"#, "b"]);
        assert!(split_command_args(r#"a "unclosed"#).is_err());
    }

    #[test]
    fn commands_pick_suggest_and_report_misspellings() {
        let (mut c, dir) = test_console(Some(vec![Key::Down, Key::Enter]), ConsoleState::default());
        assert!(c.command("/mode"));
        assert_eq!(c.state.mode, "council");
        assert!(!c.command("/exit"));

        let (mut c2, dir2) = test_console(None, ConsoleState::default());
        assert!(c2.command("/p bgi"));
        let out = String::from_utf8(c2.out.clone()).unwrap();
        assert!(out.contains("big"), "{out}");
        assert!(c2.command("/chek"));
        let out = String::from_utf8(c2.out.clone()).unwrap();
        assert!(out.contains("/check"), "{out}");

        let menu = c2.suggest("/mo", 3).unwrap();
        let vals: Vec<&str> = menu.items.iter().map(|i| i.value.as_str()).collect();
        assert_eq!(&vals[..2], ["/mode", "/model"]);
        let arg_menu = c2.suggest("/mode a", 7).unwrap();
        let arg_vals: Vec<&str> = arg_menu.items.iter().map(|i| i.value.as_str()).collect();
        assert_eq!(arg_vals, ["audit", "agent"]);
        assert!(c2.suggest("hello", 5).is_none());
        c2.cycle_mode();
        assert_eq!(c2.state.mode, "council");
        assert_eq!(_strip("  ok  "), "ok");

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }
}
