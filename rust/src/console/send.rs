//! Message sending, mode preparation, agent launch, and background quota refresh for the interactive console.

use std::io::Write;
use std::sync::Arc;

use serde_json::Value;

use super::commands::{Console, latest_task_id};
use super::stream::stream_single_attempt;
use crate::commands::ask::{self};
use crate::commands::ask_args::AskArgs;
use crate::help::understood;
use crate::outcome::finish;
use crate::permissions;
use crate::plans;
use crate::send::client::executable;
use crate::server::quotas::QuotaReader;
use crate::tui::keys::KeySource;
use crate::tui::menu::Choice;

/// Stop reading quotas in the background after 15 minutes of inactivity, matching `chorastra.console.QUOTA_IDLE_S`.
pub const QUOTA_IDLE_S: f64 = 900.0;

/// The words of a command of the console, in the form that the commands read.
fn typed(argv: &[String]) -> Option<Vec<String>> {
    understood(&argv.iter().map(String::as_str).collect::<Vec<_>>())
}

impl<K: KeySource, W: Write> Console<K, W> {
    /// Start background official quota polling (0 tokens, non-blocking startup).
    pub fn start_quota(&mut self) {
        let every = self.session.settings.get("quota_auto_s").and_then(Value::as_f64).unwrap_or(300.0);
        if every <= 0.0 || self.session.settings.get("allow_commercial") != Some(&Value::Bool(true)) {
            return;
        }
        let clients: Vec<&'static str> = ["claude", "codex", "agy"]
            .into_iter()
            .filter(|&name| !plans::is_off(&self.session, name) && executable(name).is_some())
            .collect();
        if clients.is_empty() {
            return;
        }
        self.quota_names = clients.clone();
        let reader = QuotaReader::start_with_idle(self.home.clone(), every, QUOTA_IDLE_S, Arc::clone(&self.access), clients);
        reader.heartbeat();
        self.quota = Some(reader);
    }

    /// Stop the background quota reader promptly when leaving the console.
    pub fn stop_quota(&mut self) {
        if let Some(reader) = self.quota.take() {
            reader.stop();
        }
    }

    /// Ask for whatever the mode still needs (second provider, auditor, folder, agent provider).
    /// Returns `false` when the user backs out. Matches `chorastra.console.Console.prepare`.
    pub fn prepare(&mut self, mode: &str) -> bool {
        if mode == "council" && self.state.providers.len() < 2 && self.state.providers != ["auto"] {
            if self.keys.is_none() {
                self.warn("console_need_two_providers", &[]);
                return false;
            }
            if !self.pick_providers(true) {
                return false;
            }
        }
        if mode == "audit" && self.state.auditor.is_none() {
            let choices: Vec<Choice> =
                self.provider_choices(false).into_iter().filter(|c| !self.state.providers.contains(&c.value)).collect();
            self.state.auditor = self.pick_one(self.t("console_pick_auditor"), &choices, None);
            if self.state.auditor.is_none() {
                self.warn("console_need_auditor", &[]);
                return false;
            }
        }
        if mode == "agent" {
            if self.state.folder.is_none() && !self.pick_folder() {
                self.warn("console_need_folder", &[]);
                return false;
            }
            if self.state.providers.first().map(String::as_str) == Some("auto")
                && self.keys.is_some()
                && (!self.pick_providers(false) || self.state.providers.first().map(String::as_str) == Some("auto"))
            {
                self.warn("console_need_agent_provider", &[]);
                return false;
            }
        }
        true
    }

    /// Send one prompt in the given or current mode, streaming live in interactive `chat` mode.
    /// Returns `Some((mode, task_id))` when a new task was recorded.
    pub fn send(&mut self, text: &str, mode_override: Option<&str>) -> Option<(String, String)> {
        let mode = mode_override.unwrap_or(&self.state.mode).to_owned();
        if !self.prepare(&mode) {
            return None;
        }
        let before = latest_task_id(&self.session.db, None);
        let interactive = self.keys.is_some();

        if mode == "chat" && interactive {
            self.send_streamed_chat(text);
        } else if matches!(mode.as_str(), "chat" | "council" | "audit") {
            let auto_two = [String::from("auto"), String::from("2")];
            let providers = (mode == "council" && self.state.providers == ["auto"]).then_some(&auto_two[..]);
            let auditor = self.state.auditor.clone();
            let extra: Vec<&str> = match (&mode[..], auditor.as_deref()) {
                ("audit", Some(aud)) => vec!["--auditor", aud],
                _ => Vec::new(),
            };
            let argv = self.ask_argv(text, &extra, providers);
            if interactive {
                let words = typed(&argv);
                let refs: Option<Vec<&str>> = words.as_ref().map(|words| words.iter().map(String::as_str).collect());
                let parsed = refs.as_deref().and_then(AskArgs::parse);
                if let Some(parsed) = parsed {
                    let _ = finish(ask::ask_with(&parsed, &self.home, self.plain, true, None), &self.home, self.plain);
                } else {
                    self.cli(&argv);
                }
            } else {
                self.cli(&argv);
            }
        } else if mode == "plan" {
            let mut argv = vec![
                "plan".into(),
                "--project".into(),
                self.state.project.clone(),
                "--session".into(),
                self.state.session.clone(),
                "--data".into(),
                self.state.data.clone(),
            ];
            if let Some(folder) = &self.state.folder {
                argv.push("--folder".into());
                argv.push(folder.clone());
            }
            if let Some(first) = self.state.providers.first().filter(|p| p.as_str() != "auto") {
                argv.push("--chain".into());
                argv.push(first.clone());
                argv.push("--executors".into());
                argv.push(self.state.providers.join(","));
            }
            argv.push("--".into());
            argv.push(text.to_owned());
            self.cli(&argv);
        } else {
            self.run_agent(text);
        }

        let after = latest_task_id(&self.session.db, None)?;
        if before.as_deref() == Some(after.as_str()) {
            return None;
        }
        self.state.last_task = Some(after.clone());
        match mode.as_str() {
            "plan" => {
                self.state.last_plan_task = Some(after.clone());
                self.offer_plan(&after);
            }
            "agent" => {
                self.state.last_agent_task = Some(after.clone());
                self.offer_changes(&after);
            }
            _ => self.mention_notes(),
        }
        Some((mode, after))
    }

    fn send_streamed_chat(&mut self, text: &str) {
        let argv = self.ask_argv(text, &[], None);
        let words = typed(&argv).unwrap_or_default();
        let Some(parsed) = AskArgs::parse(&words.iter().map(String::as_str).collect::<Vec<_>>()) else {
            self.cli(&argv);
            return;
        };
        let th = self.theme();
        let is_tty = self.is_tty;
        let home = self.home.clone();
        let out = &mut self.out;
        let keys = self.keys.as_mut();
        let lines_fn = self.lines_fn.as_ref();
        let mut keys_slot = keys;
        let mut runner = |session: &crate::session::Session, task: &crate::send::run::Task<'_>, attempt: &crate::send::run::Attempt<'_>| {
            stream_single_attempt(session, task, attempt, &home, out, &th, is_tty, keys_slot.as_deref_mut(), lines_fn);
        };
        let done = ask::ask_with(&parsed, &self.home, self.plain, true, Some(&mut runner));
        let _ = finish(done, &self.home, self.plain);
    }

    /// Launch an agent task on `state.folder`, asking for read vs edit access when the project mode does not write.
    pub fn run_agent(&mut self, text: &str) {
        let Some(folder) = self.state.folder.clone() else { return };
        let provider = match self.state.providers.first().map(String::as_str) {
            Some(name) if name != "auto" => name.to_owned(),
            _ => "claude".to_owned(),
        };
        let mut argv = vec![
            "agent".into(),
            "--project".into(),
            self.state.project.clone(),
            "--session".into(),
            self.state.session.clone(),
            "--data".into(),
            self.state.data.clone(),
            "-p".into(),
            provider,
        ];
        if let Some(model) = &self.state.model {
            argv.push("-m".into());
            argv.push(model.clone());
        }
        let writes = permissions::read(&self.home)
            .map(|all| permissions::of(&all, &self.state.project))
            .is_some_and(|rules| rules.get("modo").and_then(Value::as_str) == Some("edicion"));
        if self.keys.is_some() && !writes {
            let choices = vec![
                Choice {
                    value: "edit".into(),
                    label: self.t("console_agent_edit").into(),
                    detail: self.t("console_agent_edit_detail").into(),
                    more: false,
                },
                Choice {
                    value: "plan".into(),
                    label: self.t("console_agent_look").into(),
                    detail: self.t("console_agent_look_detail").into(),
                    more: false,
                },
            ];
            let Some(chosen) = self.pick_one(self.t("console_agent_access"), &choices, None) else { return };
            argv.push("--mode".into());
            argv.push(chosen);
        }
        argv.push("--".into());
        argv.push(folder);
        argv.push(text.to_owned());
        self.cli(&argv);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io;
    use std::time::Duration;

    use super::*;
    use crate::console::state::ConsoleState;
    use crate::db::Db;
    use crate::session::Session;
    use crate::term::{Color, Theme};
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

    #[test]
    fn prepare_asks_for_missing_auditor_and_backs_out_on_esc() {
        let dir = std::env::temp_dir().join(format!("chorastra-console-send-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            r#"{"language":"en","local_models":[{"name":"big","url":"http://127.0.0.1:9","model":"m1","style":"ollama","vision":false},{"name":"small","url":"http://127.0.0.1:9","model":"m2","style":"ollama","vision":false}]}"#,
        )
        .unwrap();
        let db = Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        db.query("CREATE TABLE IF NOT EXISTS tasks (id TEXT, kind TEXT, status TEXT, objective TEXT, meta TEXT, created_at REAL)", &[])
            .unwrap();
        let settings = crate::config::read(&dir).unwrap();
        let session = Session { db, texts: crate::messages::Texts::of("en"), settings };
        let state = ConsoleState { providers: vec!["big".into()], ..ConsoleState::default() };

        let mut c = Console::new(dir.clone(), session, state, true, Some(FakeKeys(vec![Key::Enter].into())), Vec::new(), |_| Ok(None));
        c.set_theme_fn(|| Theme::new(Color::None, true, 80));
        c.set_lines_fn(|| 24);
        assert!(c.prepare("audit"));
        assert_eq!(c.state.auditor.as_deref(), Some("small"));

        // Backing out on council with Esc returns false.
        c.keys = Some(FakeKeys(vec![Key::Esc].into()));
        assert!(!c.prepare("council"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
