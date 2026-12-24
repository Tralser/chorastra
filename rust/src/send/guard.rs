//! The checks before spending: no attempt starts another one, no client calls itself, and there is a brake on how much
//! is sent. A failed check only says so: the engine repeats it and explains it.

use std::env;
use std::ffi::OsString;

use serde_json::Value;

use super::client::LEAN;
use super::process::{ancestors, attempt_around};
use crate::clock::now;
use crate::db::{Cell, Db};
use crate::json::is_set;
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
    /// Nothing when this program is part of an attempt, or when that cannot be told.
    pub fn look(db: &Db) -> Option<Self> {
        let marked = DEPTH.iter().any(|name| env::var_os(name).is_some_and(|depth| !depth.is_empty() && depth != "0"));
        if marked || attempt_around().ok()?.is_some() {
            return None;
        }
        let above = ancestors().ok()?;
        let running = db.query("SELECT pid FROM attempts WHERE status IN ('running','starting') AND pid IS NOT NULL", &[]).ok()?;
        let inside = running.iter().any(|row| above.iter().any(|process| i64::from(process.id) == row[0].int()));
        (!inside).then(|| Around { names: above.into_iter().map(|process| process.name).collect() })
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
    fn an_attempt_carries_its_mark() {
        let env = attempt_environment(&[("OWN".into(), "x".into())], "T-1", "A-1");
        let value = |name: &str| env.iter().rfind(|(known, _)| known == name).map(|(_, value)| value.to_str().unwrap());
        assert_eq!([value("CHORASTRA_DEPTH"), value("CHORASTRA_TASK"), value("OWN")], [Some("1"), Some("T-1"), Some("x")]);
    }
}
