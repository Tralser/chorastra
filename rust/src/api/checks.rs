//! `POST /api/checks`: run the project's user-approved test command and return a sanitized failure summary (0 tokens).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::assistant::expand_user;
use crate::chats::{is_invalid_name, is_name};
use crate::engine;
use crate::failures::{CheckRun, run_project_checks_checked};
use crate::outcome::py_repr_str;
use crate::permissions;
use crate::send::files::Rules;
use crate::server::http::Response;
use crate::text::is_space;

/// Run only the approved `pruebas` command configured for `project` in `permisos.json`, never a command from the request.
pub fn run(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(run_inner(home, body))
}

fn run_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let asked: Map<String, Value> = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let session = super::open_session(home)?;
    let project = match asked.get("project") {
        None | Some(Value::Null) => "general",
        Some(Value::String(raw)) => {
            let trimmed = raw.trim_matches(is_space);
            if trimmed.is_empty() { "general" } else { trimmed }
        }
        Some(_) => return Err(super::ApiErr::Defer),
    };
    if is_invalid_name(project) {
        return Err(super::ApiErr::bad(session.texts, "err_project_invalid", &[]));
    }
    if !is_name(project) {
        return Err(super::ApiErr::Defer);
    }
    let folder = match asked.get("repo") {
        None | Some(Value::Null) => engine::package_root().ok_or(super::ApiErr::Defer)?,
        Some(Value::String(raw)) => {
            let trimmed = raw.trim_matches(is_space);
            if trimmed.is_empty() {
                engine::package_root().ok_or(super::ApiErr::Defer)?
            } else {
                expand_user(trimmed).ok_or(super::ApiErr::Defer)?
            }
        }
        Some(_) => return Err(super::ApiErr::Defer),
    };
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    if permissions::is_invalid_name(project) {
        // Folder check runs before permissions.get in Python project_tests.project_failures.
        let resolved = crate::send::files::real(&folder);
        if resolved.as_ref().is_none_or(|p| !p.is_dir() || !rules.allows(p)) {
            return Err(super::ApiErr::bad(session.texts, "err_tests_folder", &[]));
        }
        let shown = py_repr_str(project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(session.texts, "err_project", &[("name", &shown)]));
    }
    if permissions::name(project).is_none() {
        return Err(super::ApiErr::Defer);
    }
    let check_run = run_project_checks_checked(home, project, &folder, session.texts, &rules).map_err(super::ApiErr::from_stop)?;
    let payload = match check_run {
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
    Ok(payload)
}
