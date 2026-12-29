//! `POST /api/checks`: run the project's user-approved test command and return a sanitized failure summary (0 tokens).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::assistant::expand_user;
use crate::chats::is_name;
use crate::engine;
use crate::failures::{CheckRun, run_project_checks_checked};
use crate::outcome::py_text;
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
    let named = py_text(asked.get("project")).ok_or(super::ApiErr::Defer)?;
    let project = Some(named.trim_matches(is_space)).filter(|name| !name.is_empty()).unwrap_or("general");
    if !is_name(project) {
        return Err(super::ApiErr::bad(session.texts, "err_project_invalid", &[]));
    }
    let place = py_text(asked.get("repo")).ok_or(super::ApiErr::Defer)?;
    let folder = match place.trim_matches(is_space) {
        "" => engine::work_dir(home),
        place => expand_user(place).ok_or(super::ApiErr::Defer)?,
    };
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    if permissions::name(project).is_none() {
        // Folder check runs before permissions.get in Python project_tests.project_failures.
        let resolved = crate::send::files::real(&folder);
        if resolved.as_ref().is_none_or(|p| !p.is_dir() || !rules.allows(p)) {
            return Err(super::ApiErr::bad(session.texts, "err_tests_folder", &[]));
        }
    }
    permissions::check_project(home, project).map_err(super::ApiErr::from_stop)?;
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
