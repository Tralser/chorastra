//! Console read/event loop, CLI option parsing (`chorastra console` / `consola`), and bare TTY launch.

use std::io::{self, BufRead, IsTerminal, Write, stdin, stdout};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::Ordering;

use super::MODES;
use super::banner::{format_prompt, quota_row, render_banner};
use super::commands::{Console, cycle_mode_state, resolve_folder_path, status_for, suggest_for};
use super::state::{ConsoleState, default_providers, remember, remembered};
use crate::chats::is_name;
use crate::commands::given::Given;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::{process, run};
use crate::session::Session;
use crate::term::{Icon, Theme, Tone};
use crate::tui::editor::ReadOptions;
use crate::tui::keys::{KeySource, Keys};

/// Parsed arguments for `chorastra console` (mirrors `cli_help.py`'s `console` subparser).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConsoleArgs<'a> {
    pub project: Option<&'a str>,
    pub session: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub providers: Vec<&'a str>,
    pub folder: Option<&'a str>,
}

impl<'a> ConsoleArgs<'a> {
    /// Parse `console` options. Unknown flags (including `-h`/`--help`) return `None` so `help` explains them.
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let known = [
            ("--project", "project", true),
            ("--session", "session", true),
            ("--mode", "mode", true),
            ("-p", "provider", true),
            ("--provider", "provider", true),
            ("--folder", "folder", true),
        ];
        let given = Given::parse(words, 0..=0, &known)?;
        let mode = match given.one("mode") {
            Some(mode) if MODES.contains(&mode) => Some(mode),
            Some(_) => return None,
            None => None,
        };
        Some(ConsoleArgs {
            project: given.one("project").filter(|s| !s.is_empty()),
            session: given.one("session").filter(|s| !s.is_empty()),
            mode,
            providers: given.all("provider").collect(),
            folder: given.one("folder").filter(|s| !s.is_empty()),
        })
    }
}

impl<K: KeySource, W: Write> Console<K, W> {
    /// Read one prompt from the interactive `LineEditor` or from plain/redirected input (joining `\` continuations).
    /// Matches `chorastra.console.Console.read`.
    pub fn read(&mut self) -> Option<String> {
        if let Some(reader) = &self.quota {
            reader.heartbeat();
        }
        if self.editor.is_some() && self.keys.is_some() {
            self.writeln("");
            let placeholder = self.t("console_placeholder");
            let options = ReadOptions { placeholder, remember: true, initial: "" };
            let mut editor = self.editor.take()?;
            let mut keys = self.keys.take()?;
            let res = {
                let state = std::cell::RefCell::new(self.state.clone());
                let quota_cache = std::cell::RefCell::new(self.quota_cache.clone());
                let theme_override = std::cell::RefCell::new(self.theme_override.take());
                let make_theme = || match theme_override.borrow_mut().as_mut() {
                    Some(f) => f(),
                    None => Theme::for_stdout(self.plain),
                };
                let mut theme_fn = || make_theme();
                let mut complete = |text: &str, cursor: usize| suggest_for(&self.session, &self.home, &state.borrow(), text, cursor);
                let mut status_fn = || {
                    let th = make_theme();
                    let quota = if self.quota.is_none() {
                        String::new()
                    } else {
                        let mut cache = quota_cache.borrow_mut();
                        let refresh = cache.as_ref().is_none_or(|(at, _)| at.elapsed().as_secs_f64() > 2.0);
                        if refresh {
                            let text = quota_row(&self.session, &self.home, &self.quota_names, Some(&self.access), &th);
                            *cache = Some((std::time::Instant::now(), text));
                        }
                        cache.as_ref().map(|(_, s)| s.clone()).unwrap_or_default()
                    };
                    status_for(&state.borrow(), &self.session, &self.home, &th, &quota)
                };
                let mut on_backtab = || cycle_mode_state(&mut state.borrow_mut());
                let res = editor.read_with_lines(
                    &mut keys,
                    &mut self.out,
                    &mut theme_fn,
                    &mut complete,
                    &mut status_fn,
                    &mut on_backtab,
                    &options,
                    self.lines_fn.as_ref(),
                );
                self.state = state.into_inner();
                self.quota_cache = quota_cache.into_inner();
                self.theme_override = theme_override.into_inner();
                res
            };
            self.keys = Some(keys);
            self.editor = Some(editor);
            let text = res.ok().flatten();
            if let Some(entered) = &text
                && !entered.is_empty()
                && entered != "/clear"
            {
                let th = self.theme();
                let chev = th.bold("›", Tone::BrassBright);
                let wrap_w = th.width.saturating_sub(6).clamp(1, 96);
                let mut rows = Vec::new();
                for line in entered.split('\n') {
                    rows.extend(th.wrap_plain(line, wrap_w, Tone::Cream, true));
                }
                let formatted: Vec<String> =
                    rows.into_iter().enumerate().map(|(n, row)| format!("  {} {row}", if n == 0 { chev.as_str() } else { " " })).collect();
                self.writeln(&formatted.join("\n"));
            }
            return text;
        }

        let th = self.theme();
        let tty = self.is_tty;
        let mut lines = Vec::new();
        let mut prompt = if tty { format_prompt(&self.state, &self.session, &th) } else { String::new() };
        loop {
            process::IS_WAITING.store(true, Ordering::Relaxed);
            let entered = (self.input_fn)(&prompt);
            process::IS_WAITING.store(false, Ordering::Relaxed);
            match entered {
                Ok(Some(mut line)) => {
                    if line.ends_with('\n') {
                        line.pop();
                    }
                    if line.ends_with('\r') {
                        line.pop();
                    }
                    if let Some(stripped) = line.strip_suffix('\\') {
                        lines.push(stripped.to_owned());
                        prompt = if tty { format!("  {} ", th.safe("…")) } else { String::new() };
                    } else {
                        lines.push(line);
                        return Some(lines.join("\n"));
                    }
                }
                Ok(None) => return (!lines.is_empty()).then(|| lines.join("\n")),
                Err(_) => return None,
            }
        }
    }

    /// Run the console loop until `/exit`, Ctrl+D, Ctrl+C on an empty prompt, or EOF.
    /// Matches `chorastra.console.Console.loop`.
    pub fn loop_run(&mut self) -> u8 {
        let th = self.theme();
        let banner = render_banner(&self.state, &self.session, &self.home, Some(&self.access), &th);
        self.writeln(&banner);
        loop {
            let Some(raw) = self.read() else {
                self.say("console_bye", &[], Tone::Muted, Icon::Brand);
                return 0;
            };
            let trimmed = raw.trim();
            if trimmed.starts_with('/') {
                if !self.command(trimmed) {
                    return 0;
                }
            } else if !trimmed.is_empty() {
                self.send(trimmed, None);
            }
            if run::INTERRUPTED.swap(false, Ordering::Relaxed) {
                self.writeln("");
                self.warn("console_cancelled", &[]);
            }
        }
    }
}

/// CLI handler for `chorastra console`, `chorastra consola`, and bare `chorastra` inside a terminal.
pub fn cmd_console(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let args = ConsoleArgs::parse(words).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let saved = remembered(home, &session);

    let project = args.project.map(str::to_owned).or_else(|| saved.project.clone()).unwrap_or_else(|| "general".into());
    let session_name = args.session.unwrap_or("main").to_owned();
    if !is_name(&project) || !is_name(&session_name) {
        return Err(Stop::refuse(session.texts, "cli_err_invalid_project_or_session", &[]));
    }

    let folder = match args.folder {
        Some(raw) => Some(raw.to_owned()),
        None if saved.project.as_deref() == Some(project.as_str()) => saved.folder.clone(),
        None => None,
    };
    let folder = match folder {
        Some(raw) => {
            let resolved = resolve_folder_path(&raw);
            if !resolved.is_dir() {
                let shown = resolved.to_string_lossy().into_owned();
                return Err(Stop::refuse(session.texts, "console_folder_missing", &[("folder", &shown)]));
            }
            Some(resolved.to_string_lossy().into_owned())
        }
        None => None,
    };

    let mode = args.mode.map(str::to_owned).or(saved.mode).unwrap_or_else(|| "chat".into());
    let providers = if !args.providers.is_empty() {
        args.providers.into_iter().map(str::to_owned).collect()
    } else if let Some(prev) = saved.providers {
        prev
    } else {
        default_providers(&session, home)
    };

    let state = ConsoleState { project, session: session_name, mode, providers, folder, ..ConsoleState::default() };
    let tty_both = stdin().is_terminal() && stdout().is_terminal();
    let interactive = !plain && tty_both && Theme::for_stdout(plain).has_color();

    let mut stdin_reader = io::BufReader::new(stdin());
    let input_fn = move |prompt: &str| -> io::Result<Option<String>> {
        if !prompt.is_empty() {
            let mut out = stdout().lock();
            out.write_all(prompt.as_bytes())?;
            out.flush()?;
        }
        let mut line = String::new();
        let n = stdin_reader.read_line(&mut line)?;
        if n == 0 { Ok(None) } else { Ok(Some(line)) }
    };

    let keys = interactive.then(Keys::new);
    let mut console = Console::new(home.to_path_buf(), session, state, plain, keys, stdout(), input_fn);
    console.is_tty = tty_both;

    // Ctrl+C stops what is running and the console stays.
    process::prepare();
    if interactive {
        console.start_quota();
    }
    let code = console.loop_run();
    console.stop_quota();
    if interactive {
        remember(home, &console.state);
    }
    Ok(ExitCode::from(code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::given::typed;

    fn parse(words: &[&str]) -> Option<ConsoleArgs<'static>> {
        ConsoleArgs::parse(&typed("console", words)?)
    }

    #[test]
    fn console_args_parses_known_options_and_defers_unknowns() {
        assert_eq!(
            parse(&["--project", "demo", "--session=s1", "--mode", "plan", "-p", "fake", "--provider=big", "--folder", "."]),
            Some(ConsoleArgs {
                project: Some("demo"),
                session: Some("s1"),
                mode: Some("plan"),
                providers: vec!["fake", "big"],
                folder: Some("."),
            })
        );
        assert_eq!(parse(&["--help"]), None);
        assert_eq!(parse(&["--mode", "invalid"]), None);
        assert_eq!(parse(&["--unknown"]), None);
    }

    #[test]
    fn redirected_read_joins_trailing_backslashes_and_ends_on_eof() {
        let dir = std::env::temp_dir().join(format!("chorastra-console-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        let session = Session { db, texts: crate::messages::Texts::of("en"), settings: serde_json::Map::new() };
        let mut lines =
            std::collections::VecDeque::from(["first line\\\r\n".to_owned(), "second line\r\n".to_owned(), "trailing\\\n".to_owned()]);
        let mut c: Console<Keys, Vec<u8>> =
            Console::new(dir.clone(), session, ConsoleState::default(), true, None, Vec::new(), move |_| Ok(lines.pop_front()));
        assert_eq!(c.read().as_deref(), Some("first line\nsecond line"));
        assert_eq!(c.read().as_deref(), Some("trailing"));
        assert_eq!(c.read(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
