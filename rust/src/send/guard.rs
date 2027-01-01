//! The checks before spending: no attempt starts another one, no client calls itself, and there is a brake on how much
//! is sent. A failed check says why.

use std::env;
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write, stdin, stdout};
use std::path::Path;

use serde_json::Value;

use super::client::LEAN;
use super::process::{ancestors, attempt_around};
use crate::clock::now;
use crate::config;
use crate::db::{Cell, Db};
use crate::json::{float, is_set};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plans::Provider;
use crate::session::Session;

/// Keys that would bill apart instead of using the plan of the signed-in client, and other secrets.
const BILLED_APART: [&str; 25] = [
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENAI_API_BASE",
    "OPENAI_ORG_ID",
    "OPENAI_PROJECT",
    "AZURE_OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_GEMINI_BASE_URL",
    "VERTEX_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GITHUB_TOKEN",
    "GH_TOKEN",
];
const NESTED: [&str; 3] = ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"];
/// Variables of other sessions, which never reach an attempt.
const OF_A_SESSION: [&str; 18] = [
    "CLAUDE",
    "ANTHROPIC_",
    "CHORASTRA_",
    "ORQ_",
    "CODEX_",
    "ANTIGRAVITY_",
    "AGY_",
    "OPENAI_",
    "GEMINI_",
    "GOOGLE_",
    "VERTEX_",
    "AZURE_",
    "AWS_",
    "MCP_",
    "GH_",
    "GITHUB_",
    "CURSOR_",
    "VSCODE_",
];
const SENSITIVE: [&str; 9] = ["TOKEN", "SECRET", "PASSW", "APIKEY", "API_KEY", "CREDENTIAL", "PRIVATE_KEY", "SESSION_ID", "COOKIE"];
const DEPTH: [&str; 2] = ["CHORASTRA_DEPTH", "ORQ_DEPTH"];
/// No setting raises the brake above this.
const MOST_CALLS: f64 = 40.0;

/// The environment to ask a client about itself.
pub fn client_environment() -> Vec<(OsString, OsString)> {
    env::vars_os()
        .filter(|(name, _)| {
            let name = name.to_string_lossy().to_uppercase();
            !BILLED_APART.contains(&name.as_str()) && !NESTED.contains(&name.as_str())
        })
        .collect()
}

fn reaches_an_attempt(name: &str) -> bool {
    let name = name.to_uppercase();
    let chosen_by_the_user = matches!(name.as_str(), "CODEX_HOME" | "CHORASTRA_HOME");
    chosen_by_the_user
        || LEAN.iter().any(|(own, _)| *own == name)
        || !OF_A_SESSION.iter().any(|start| name.starts_with(start)) && !SENSITIVE.iter().any(|part| name.contains(part))
}

/// The environment of an attempt, with the mark that keeps it from starting another one.
pub fn attempt_environment(own: &[(String, String)], task: &str, attempt: &str) -> Vec<(OsString, OsString)> {
    let mut out = client_environment();
    out.retain(|(name, _)| reaches_an_attempt(&name.to_string_lossy()));
    let marks = [("CHORASTRA_DEPTH", "1"), ("CHORASTRA_TASK", task), ("CHORASTRA_ATTEMPT", attempt)];
    out.extend(own.iter().map(|(name, value)| (name.into(), value.into())));
    out.extend(marks.map(|(name, value)| (name.into(), value.into())));
    out
}

/// Where this program runs.
pub struct Around {
    names: Vec<String>,
}

impl Around {
    /// Only what this program is inside of, even when it is part of an attempt.
    pub fn above() -> Answer<Self> {
        Ok(Around { names: ancestors().or_unexpected()?.into_iter().map(|process| process.name).collect() })
    }

    /// Everything around this program, or why it may not send: it is part of an attempt, or that cannot be told.
    pub fn look_checked(db: &Db, home: &Path) -> Answer<Self> {
        let nested = DEPTH
            .iter()
            .any(|name| env::var(name).ok().filter(|raw| !raw.is_empty()).is_some_and(|raw| raw.trim().parse::<i64>() != Ok(0)));
        if nested {
            let attempt = env::var("CHORASTRA_ATTEMPT").unwrap_or_else(|_| "?".into());
            return Err(Stop::install(home, "err_nested_attempt", &[("attempt", &attempt)]));
        }
        match attempt_around() {
            Ok(Some(pid)) => return Err(Stop::install(home, "err_nested_job", &[("pid", &pid.to_string())])),
            Ok(None) => {}
            Err(_) => return Err(Stop::install(home, "err_job_read", &[])),
        }
        let above = ancestors().or_unexpected()?;
        let running =
            db.query("SELECT id, pid FROM attempts WHERE status IN ('running','starting') AND pid IS NOT NULL", &[]).or_unexpected()?;
        if let Some(hit) = running.iter().find(|row| above.iter().any(|process| i64::from(process.id) == row[1].int())) {
            return Err(Stop::install(home, "err_nested_inside", &[("attempt", hit[0].text())]));
        }
        Ok(Around { names: above.into_iter().map(|process| process.name).collect() })
    }

    /// Checked self-call guard matching `guard.check_self_call`. Never weakens the Claude-from-Claude-Code check.
    /// `--allow-self` works ONLY in an interactive TTY with typed confirmation (`YES` / `SI` / `SÍ`).
    pub fn check_self(&self, home: &Path, provider: &Provider, allow_self: bool) -> Answer<()> {
        let mut ask_tty = |prompt: &str| -> Option<String> {
            let mut out = stdout().lock();
            out.write_all(prompt.as_bytes()).and_then(|()| out.flush()).ok()?;
            let mut line = String::new();
            match stdin().lock().read_line(&mut line) {
                Ok(0) | Err(_) => None,
                Ok(_) => Some(line),
            }
        };
        self.check_self_with(home, provider, allow_self, stdin().is_terminal(), &mut ask_tty)
    }

    pub fn check_self_with(
        &self,
        home: &Path,
        provider: &Provider,
        allow_self: bool,
        interactive: bool,
        ask: &mut impl FnMut(&str) -> Option<String>,
    ) -> Answer<()> {
        if !(provider.commercial && self.is_inside(&provider.account)) {
            return Ok(());
        }
        if allow_self {
            if interactive {
                let texts = Texts::of(config::language(home));
                let question = texts.with("guard_self_confirm", &[("name", &provider.name), ("same", &provider.name)]);
                if let Some(reply) = ask(&question)
                    && matches!(reply.trim().to_uppercase().as_str(), "YES" | "SI" | "SÍ")
                {
                    return Ok(());
                }
            }
            return Err(Stop::install(home, "err_allow_self", &[]));
        }
        Err(Stop::install(home, "err_self_call", &[("name", &provider.name)]))
    }

    /// Whether this program runs inside a client. The desktop app of Claude has the name of the client, so only the
    /// environment tells for it.
    pub fn is_inside(&self, client: &str) -> bool {
        let (variables, programs): (&[&str], &[&str]) = match client {
            "claude" => (&["CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_ENTRYPOINT"], &[]),
            "codex" => (&["CODEX_SANDBOX", "CODEX_THREAD_ID", "CODEX_SANDBOX_NETWORK_DISABLED"], &["codex.exe", "codex"]),
            "agy" => (&["ANTIGRAVITY_AGENT", "AGY_SESSION_ID"], &["agy.exe", "agy", "antigravity.exe"]),
            _ => return false,
        };
        variables.iter().any(|name| env::var_os(name).is_some()) || self.names.iter().any(|name| programs.contains(&name.as_str()))
    }
}

/// Checked spend brake matching `guard.check_spend` (`err_burst`, `err_daily_budget`).
pub fn check_spend(session: &Session, home: &Path, provider: &Provider, planned: usize, tokens: usize) -> Answer<()> {
    if !provider.commercial {
        return Ok(());
    }
    let fmt_num =
        |val: &Value| -> Option<String> { if let Some(i) = val.as_i64() { Some(i.to_string()) } else { val.as_f64().map(float) } };
    let window_val = session.settings.get("burst_window_s");
    let window = window_val.map_or(Some(600.0), Value::as_f64).or_unexpected()?;
    let limit_val = session.settings.get("burst_max_commercial");
    let raw_limit = limit_val.map_or(Some(15.0), Value::as_f64).or_unexpected()?;
    let limit = raw_limit.min(MOST_CALLS);
    let at = now();
    let sql = "SELECT count(*) FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND \
               a.provider IN ('codex','agy','agy-claude','claude') AND COALESCE(a.started_at, t.created_at)>?";
    let sent = session.db.query(sql, &[Cell::Real(at - window)]).or_unexpected()?.first().or_unexpected()?[0].int();
    if sent as f64 + planned as f64 > limit {
        let minutes = match window_val.and_then(Value::as_i64) {
            Some(w) => w.div_euclid(60).to_string(),
            None if window_val.is_none() => "10".to_owned(),
            None => float((window / 60.0).floor()),
        };
        let limit_text = if raw_limit >= MOST_CALLS {
            (MOST_CALLS as i64).to_string()
        } else {
            limit_val.and_then(fmt_num).unwrap_or_else(|| "15".to_owned())
        };
        let used = sent.to_string();
        let planned_text = planned.to_string();
        return Err(Stop::install(
            home,
            "err_burst",
            &[("used", &used), ("minutes", &minutes), ("planned", &planned_text), ("limit", &limit_text)],
        ));
    }
    let budgets = session.settings.get("daily_input_budget").filter(|budgets| is_set(Some(budgets)));
    let budget = match budgets {
        Some(budgets) => budgets.as_object().or_unexpected()?.get(&provider.name).filter(|budget| is_set(Some(budget))),
        None => None,
    };
    let Some(budget) = budget else { return Ok(()) };
    let budget_num = budget.as_f64().or_unexpected()?;
    let sql = "SELECT COALESCE(sum(COALESCE(json_extract(usage,'$.input_total'), prompt_chars/4)),0) FROM attempts \
               WHERE provider=? AND simulated=0 AND COALESCE(started_at, ?)>?";
    let cells = [provider.name.as_str().into(), Cell::Real(at), Cell::Real(at - 86_400.0)];
    let row = session.db.query(sql, &cells).or_unexpected()?;
    let cell = &row.first().or_unexpected()?[0];
    let used_num = cell.number().or_unexpected()?;
    if used_num + tokens as f64 > budget_num {
        let install_texts = Texts::of(config::language(home));
        let fmt_sep = |val: f64| -> Option<String> {
            let text = float(val);
            let (int_part, frac_part) = text.split_once('.')?;
            let whole: i64 = int_part.parse().ok()?;
            let mut out = format!("{}.{frac_part}", crate::text::thousands(whole));
            if config::language(home) == "es" {
                out = out
                    .chars()
                    .map(|c| match c {
                        ',' => '.',
                        '.' => ',',
                        other => other,
                    })
                    .collect();
            }
            Some(out)
        };
        let used_text = match cell {
            Cell::Int(i) => install_texts.number(*i),
            Cell::Real(r) => fmt_sep(*r).or_unexpected()?,
            _ => return Err(Stop::unexpected()),
        };
        let estimate = install_texts.number(i64::try_from(tokens).ok().or_unexpected()?);
        let budget_text = match budget.as_i64() {
            Some(i) => install_texts.number(i),
            None => fmt_sep(budget.as_f64().or_unexpected()?).or_unexpected()?,
        };
        return Err(Stop::install(
            home,
            "err_daily_budget",
            &[("name", &provider.name), ("used:,", &used_text), ("estimate:,", &estimate), ("budget:,", &budget_text)],
        ));
    }
    Ok(())
}

/// Whether the calls of the last minutes and the tokens of the last day leave room for these. Nothing when a setting is
/// not a number.
pub fn has_room(session: &Session, provider: &Provider, planned: usize, tokens: usize) -> Option<bool> {
    let number = |key: &str, usual: f64| session.settings.get(key).map_or(Some(usual), Value::as_f64);
    let (window, limit) = (number("burst_window_s", 600.0)?, number("burst_max_commercial", 15.0)?.min(MOST_CALLS));
    let at = now();
    let sql = "SELECT count(*) FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND \
               a.provider IN ('codex','agy','agy-claude','claude') AND COALESCE(a.started_at, t.created_at)>?";
    let sent = session.db.query(sql, &[Cell::Real(at - window)]).ok()?.first()?[0].number()?;
    if sent + planned as f64 > limit {
        return Some(false);
    }
    let budgets = session.settings.get("daily_input_budget").filter(|budgets| is_set(Some(budgets)));
    let budget = match budgets {
        Some(budgets) => budgets.as_object()?.get(&provider.name).filter(|budget| is_set(Some(budget))),
        None => None,
    };
    let Some(budget) = budget else { return Some(true) };
    let sql = "SELECT COALESCE(sum(COALESCE(json_extract(usage,'$.input_total'), prompt_chars/4)),0) FROM attempts \
               WHERE provider=? AND simulated=0 AND COALESCE(started_at, ?)>?";
    let cells = [provider.name.as_str().into(), Cell::Real(at), Cell::Real(at - 86_400.0)];
    let used = session.db.query(sql, &cells).ok()?.first()?[0].number()?;
    Some(used + tokens as f64 <= budget.as_f64()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_and_sessions_stay_out_of_an_attempt() {
        for name in ["PATH", "Path", "CODEX_HOME", "CHORASTRA_HOME", "FORCE_PROMPT_CACHING_5M", "claude_code_disable_auto_memory", "LANG"] {
            assert!(reaches_an_attempt(name), "{name}");
        }
        for name in
            ["ANTHROPIC_API_KEY", "my_token", "Db_Password", "CLAUDE_CONFIG_DIR", "GH_HOST", "SOME_APIKEY", "CHORASTRA_DEPTH", "X_COOKIE"]
        {
            assert!(!reaches_an_attempt(name), "{name}");
        }
    }

    #[test]
    fn allow_self_requires_interactive_typed_confirmation() {
        let home = std::env::temp_dir().join(format!("chorastra_self_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.json"), "{\"language\":\"en\"}\n").unwrap();
        let around = Around { names: vec!["codex.exe".into()] };
        let codex = Provider {
            name: "codex".into(),
            account: "codex".into(),
            client: Some("codex"),
            family: None,
            commercial: true,
            vision: true,
            max_chars: None,
            models: Vec::new(),
        };
        assert!(matches!(around.check_self_with(&home, &codex, false, true, &mut |_| Some("YES".into())), Err(Stop::Refuse(_))));
        assert!(matches!(around.check_self_with(&home, &codex, true, false, &mut |_| Some("YES".into())), Err(Stop::Refuse(_))));
        assert!(matches!(around.check_self_with(&home, &codex, true, true, &mut |_| Some("no".into())), Err(Stop::Refuse(_))));
        assert!(matches!(around.check_self_with(&home, &codex, true, true, &mut |_| None), Err(Stop::Refuse(_))));
        for ok_reply in ["YES", " yes ", "si", "SÍ"] {
            assert!(around.check_self_with(&home, &codex, true, true, &mut |_| Some(ok_reply.into())).is_ok(), "{ok_reply}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_attempt_carries_its_mark() {
        let env = attempt_environment(&[("OWN".into(), "x".into())], "T-1", "A-1");
        let value = |name: &str| env.iter().rfind(|(known, _)| known == name).map(|(_, value)| value.to_str().unwrap());
        assert_eq!([value("CHORASTRA_DEPTH"), value("CHORASTRA_TASK"), value("OWN")], [Some("1"), Some("T-1"), Some("x")]);
    }
}
