//! `POST /api/checks`: run the project's user-approved test command and return a sanitized failure summary (0 tokens).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::assistant::expand_user;
use crate::chats::is_name;
use crate::engine;
use crate::failures::{CheckRun, run_project_checks};
use crate::permissions;
use crate::send::files::Rules;
use crate::server::http::Response;
use crate::session::Session;
use crate::text::is_space;

/// Run only the approved `pruebas` command configured for `project` in `permisos.json`, never a command from the request.
pub fn run(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let project = match asked.get("project") {
        None | Some(Value::Null) => "general",
        Some(Value::String(raw)) => {
            let trimmed = raw.trim_matches(is_space);
            if trimmed.is_empty() { "general" } else { trimmed }
        }
        Some(_) => return None,
    };
    if !is_name(project) || permissions::name(project).is_none() {
        return None;
    }
    let folder = match asked.get("repo") {
        None | Some(Value::Null) => engine::package_root()?,
        Some(Value::String(raw)) => {
            let trimmed = raw.trim_matches(is_space);
            if trimmed.is_empty() { engine::package_root()? } else { expand_user(trimmed)? }
        }
        Some(_) => return None,
    };
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let payload = match run_project_checks(home, project, &folder, session.texts, &rules)? {
        CheckRun::Unconfigured => json!({
            "configured": false, "ok": Value::Null, "summary": "", "command": "", "rc": Value::Null, "duration_s": 0.0,
        }),
        CheckRun::Passed { command, duration_s } => json!({
            "configured": true, "ok": true, "summary": "", "command": command, "rc": 0, "duration_s": duration_s,
        }),
        CheckRun::Failed { command, rc, duration_s, summary } => json!({
            "configured": true, "ok": false, "summary": summary, "command": command, "rc": rc, "duration_s": duration_s,
        }),
    };
    Some(Response::json(200, &payload))
}
