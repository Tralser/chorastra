//! Post-run console menus: agent working-copy changes, plan execution with spend confirmation, and proposed notes.
//!
//! Every irreversible action (applying changes, discarding a copy, running a plan, exceeding a spend threshold)
//! requires an explicit user choice; nothing is pre-accepted.

use std::io::Write;

use serde_json::Value;

use super::commands::Console;
use crate::commands::plan_run::spend_warnings;
use crate::json::object;
use crate::review::copy::Work;
use crate::send::store;
use crate::term::{Icon, Tone};
use crate::tui::keys::KeySource;
use crate::tui::menu::Choice;

impl<K: KeySource, W: Write> Console<K, W> {
    /// After an agent finished: offer to apply, keep for later, or discard its working copy.
    /// Matches `chorastra.console.Console.offer_changes`.
    pub fn offer_changes(&mut self, tid: &str) {
        let completed = self
            .session
            .db
            .query("SELECT status FROM tasks WHERE id=?", &[tid.into()])
            .ok()
            .is_some_and(|rows| rows.first().is_some_and(|r| r[0].text() == "completed"));
        if !completed || !Work::has_changes(&self.session.db, &self.home, tid) {
            return;
        }
        if self.keys.is_none() {
            let th = self.theme();
            let msg = self.tw("console_hint_agent_done", &[("task", tid)]);
            self.writeln(&th.summary(&msg, Tone::Muted).join("\n"));
            return;
        }
        let choices = vec![
            Choice {
                value: "apply".into(),
                label: self.t("console_apply_now").into(),
                detail: self.state.folder.clone().unwrap_or_default(),
                more: false,
            },
            Choice {
                value: "keep".into(),
                label: self.t("console_keep").into(),
                detail: self.t("console_keep_detail").into(),
                more: false,
            },
            Choice {
                value: "discard".into(),
                label: self.t("console_discard").into(),
                detail: self.t("console_discard_detail").into(),
                more: false,
            },
        ];
        self.writeln("");
        match self.pick_one(self.t("console_changes_ready"), &choices, None).as_deref() {
            Some(action @ ("apply" | "discard")) => {
                self.cli(&[action.into(), tid.into(), "--yes".into()]);
            }
            _ => self.say("console_kept", &[], Tone::Muted, Icon::Local),
        }
    }

    /// After a plan is ready: show invalid-step or spend warnings and let the user run it or keep it for later.
    /// Matches `chorastra.console.Console.offer_plan`.
    pub fn offer_plan(&mut self, tid: &str) {
        let rows = self.session.db.query("SELECT meta FROM tasks WHERE id=?", &[tid.into()]).unwrap_or_default();
        let Some(meta) = rows.first().and_then(|r| object(&r[0])) else { return };
        let steps = meta.get("plan").and_then(|p| p.get("pasos")).and_then(Value::as_array).cloned().unwrap_or_default();
        let valid_count = steps.iter().filter(|p| p.get("valido").and_then(Value::as_bool) == Some(true)).count();
        if valid_count == 0 {
            return;
        }
        if self.keys.is_none() {
            let th = self.theme();
            let msg = self.tw("console_hint_plan_done", &[("task", tid)]);
            self.writeln(&th.summary(&msg, Tone::Muted).join("\n"));
            return;
        }

        let mut argv = vec!["plan".into(), "run".into(), tid.into(), "--yes".into()];
        let count_s = valid_count.to_string();
        let label = if valid_count < steps.len() {
            argv.push("--skip-invalid".into());
            let skipped_s = (steps.len() - valid_count).to_string();
            self.tw("console_run_valid", &[("count", &count_s), ("skipped", &skipped_s)])
        } else {
            self.tw("console_run_plan", &[("count", &count_s)])
        };
        let spend = spend_warnings(&self.session, &self.home, tid);
        let th = self.theme();
        for warning in &spend {
            self.writeln(&th.wrap(warning, 2, Tone::Warn).join("\n"));
        }
        if !spend.is_empty() {
            argv.push("--confirm-spend".into());
        }
        if let Some(folder) = &self.state.folder {
            argv.push("--folder".into());
            argv.push(folder.clone());
        }
        self.writeln("");
        let choices = vec![
            Choice {
                value: "run".into(),
                label,
                detail: if spend.is_empty() { String::new() } else { self.t("console_run_spends").into() },
                more: false,
            },
            Choice { value: "later".into(), label: self.t("console_not_now").into(), detail: String::new(), more: false },
        ];
        if self.pick_one(self.t("console_plan_ready"), &choices, None).as_deref() != Some("run") {
            self.say("console_plan_kept", &[], Tone::Muted, Icon::Local);
            return;
        }
        self.cli(&argv);

        // If any executed step was an agent task, offer to apply its working copy.
        let updated = self.session.db.query("SELECT meta FROM tasks WHERE id=?", &[tid.into()]).unwrap_or_default();
        let Some(meta) = updated.first().and_then(|r| object(&r[0])) else { return };
        let mut last_agent = None;
        for step_res in meta.get("step_results").and_then(Value::as_array).into_iter().flatten() {
            let Some(step_tid) = step_res.get("task_id").and_then(Value::as_str) else { continue };
            let is_agent = self
                .session
                .db
                .query("SELECT kind FROM tasks WHERE id=?", &[step_tid.into()])
                .ok()
                .is_some_and(|rows| rows.first().is_some_and(|r| r[0].text() == "agent"));
            if is_agent {
                last_agent = Some(step_tid.to_owned());
            }
        }
        if let Some(agent_tid) = last_agent {
            self.state.last_agent_task = Some(agent_tid.clone());
            self.offer_changes(&agent_tid);
        }
    }

    pub fn proposed_notes(&self) -> Vec<(i64, String)> {
        self.session
            .db
            .query("SELECT id, text FROM notes WHERE state='proposed' AND project=? ORDER BY id", &[self.state.project.as_str().into()])
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r[0].int(), r[1].text().to_owned()))
            .collect()
    }

    /// Quietly note after an interactive answer that memory proposals await review via `/memory`.
    pub fn mention_notes(&mut self) {
        if self.keys.is_none() {
            return;
        }
        let rows = self.proposed_notes();
        if !rows.is_empty() {
            let th = self.theme();
            let msg = self.session.texts.count("console_notes_waiting", rows.len() as i64);
            self.writeln(&format!("  {}", th.style(&msg, Tone::Faint)));
        }
    }

    /// Review proposed notes one by one, accepting or rejecting each explicitly.
    pub fn review_notes(&mut self) {
        for (id, text) in self.proposed_notes() {
            let choices = vec![
                Choice { value: "active".into(), label: self.t("console_remember").into(), detail: String::new(), more: false },
                Choice { value: "rejected".into(), label: self.t("console_forget").into(), detail: String::new(), more: false },
            ];
            let Some(chosen) = self.pick_one(&text, &choices, None) else { return };
            let _ = store::change(&self.session.db, || {
                self.session
                    .db
                    .query("UPDATE notes SET state=? WHERE id=? AND state='proposed'", &[chosen.as_str().into(), crate::db::Cell::Int(id)])
                    .map(drop)
            });
        }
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
    fn review_notes_accepts_and_rejects_proposed_notes_only_on_explicit_choice() {
        let dir = std::env::temp_dir().join(format!("chorastra-console-after-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        db.query("CREATE TABLE notes (id INTEGER PRIMARY KEY, project TEXT, kind TEXT, text TEXT, state TEXT)", &[]).unwrap();
        db.query("CREATE TABLE tasks (id TEXT, kind TEXT, status TEXT, objective TEXT, meta TEXT, created_at REAL)", &[]).unwrap();
        db.query("INSERT INTO notes VALUES (1, 'general', 'next', 'Keep A', 'proposed')", &[]).unwrap();
        db.query("INSERT INTO notes VALUES (2, 'general', 'next', 'Drop B', 'proposed')", &[]).unwrap();
        db.query("INSERT INTO notes VALUES (3, 'general', 'next', 'Leave C', 'proposed')", &[]).unwrap();

        let session = Session { db, texts: crate::messages::Texts::of("en"), settings: serde_json::Map::new() };
        let keys = FakeKeys(vec![Key::Enter, Key::Down, Key::Enter, Key::Esc].into());
        let mut c = Console::new(dir.clone(), session, ConsoleState::default(), true, Some(keys), Vec::new(), |_| Ok(None));
        c.set_theme_fn(|| Theme::new(Color::None, true, 80));
        c.set_lines_fn(|| 24);
        c.review_notes();

        let states: Vec<String> =
            c.session.db.query("SELECT state FROM notes ORDER BY id", &[]).unwrap().into_iter().map(|r| r[0].text().to_owned()).collect();
        assert_eq!(states, ["active", "rejected", "proposed"]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
