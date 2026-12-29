//! `POST /api/app-restart`: decide safely whether the Python worker may be replaced after changes to Chorastra itself.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::agent::tests::Tests;
use crate::assistant::resolve_folder;
use crate::config;
use crate::disk::unique;
use crate::engine;
use crate::json::{is_set, object};
use crate::messages::Texts;
use crate::permissions;
use crate::send::files::{Rules, real};
use crate::send::store;
use crate::server::commands;
use crate::server::http::Response;
use crate::server::worker::Worker;
use crate::session::Session;
use crate::text::is_blank;

/// Validate preconditions, run real-folder tests unless forced after a prior failure, and restart the worker
/// only when neither the Rust server nor the Python worker has launched commands still running.
pub fn act(home: &Path, body: &[u8], worker: &Worker) -> Option<Response> {
    super::to_response(act_inner(home, body, worker))
}

fn act_inner(home: &Path, body: &[u8], worker: &Worker) -> super::ApiAnswer<Value> {
    let texts = Texts::of(config::language(home));
    let asked: Map<String, Value> = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return Err(super::ApiErr::bad(texts, "err_restart_confirm", &[]));
    }
    if commands::has_running() || worker.has_children().ok_or(super::ApiErr::Defer)? {
        return Err(super::ApiErr::bad(texts, "err_restart_commands", &[]));
    }
    let Some(tid) = asked.get("task").and_then(Value::as_str).filter(|tid| !is_blank(tid)) else {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    };
    let force = asked.get("force") == Some(&Value::Bool(true));

    let session = super::open_session(home)?;
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let rows = session
        .db
        .query("SELECT kind, status, meta FROM tasks WHERE id=?", &[tid.into()])
        .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    let Some(row) = rows.first() else {
        return Err(super::ApiErr::not_found(texts, "cli_err_task_not_found", &[("task", tid)]));
    };
    let status = row[1].text();
    let meta = object(&row[2]).ok_or(super::ApiErr::Defer)?;
    let wc = meta.get("workcopy").and_then(Value::as_object);
    let work_str = wc.and_then(|w| w.get("work")).and_then(Value::as_str).filter(|path| !path.is_empty());
    let Some(work_str) = work_str.filter(|_| row[0].text() == "agent") else {
        return Err(super::ApiErr::not_found(texts, "agent_err_not_workcopy", &[("task", tid)]));
    };
    let work_root = resolve_folder(&home.join("work")).ok_or(super::ApiErr::Defer)?;
    let work_res = resolve_folder(Path::new(work_str)).ok_or(super::ApiErr::Defer)?;
    if work_res == work_root || !work_res.starts_with(&work_root) {
        return Err(super::ApiErr::not_found(texts, "sec_workcopy_outside_home", &[("path", work_str)]));
    }
    let folder_str = wc.and_then(|w| w.get("folder")).and_then(Value::as_str).unwrap_or("");
    let folder = if folder_str.is_empty() { None } else { real(Path::new(folder_str)) };
    let root = engine::package_root().and_then(|p| real(&p));
    if folder.is_none() || folder != root || !has_own_python_changes(&meta) {
        return Err(super::ApiErr::bad(texts, "err_restart_not_own", &[]));
    }
    let folder = folder.ok_or(super::ApiErr::Defer)?;
    if has_active_attempts(&session).ok_or(super::ApiErr::Defer)? {
        return Err(super::ApiErr::bad(texts, "err_restart_attempts", &[]));
    }

    if force {
        let rc =
            meta.get("pruebas").and_then(Value::as_object).and_then(|p| p.get("real")).and_then(Value::as_object).and_then(|r| r.get("rc"));
        let had_failure = rc.is_some_and(|rc| rc.is_null() || rc.as_i64().is_some_and(|code| code != 0));
        if !had_failure {
            return Err(super::ApiErr::bad(texts, "err_restart_test_first", &[]));
        }
    } else {
        if matches!(status, "queued" | "starting" | "running") {
            return Err(super::ApiErr::bad(texts, "err_agent_running", &[]));
        }
        if !is_set(meta.get("applied").and_then(|applied| applied.get("applied"))) {
            return Err(super::ApiErr::bad(texts, "err_tests_apply_first", &[]));
        }
        let rel = wc.and_then(|w| w.get("rel")).map_or(Some(""), Value::as_str).ok_or(super::ApiErr::Defer)?;
        let Some(cwd) = real(&folder.join(rel)).filter(|p| p.is_dir() && rules.allows(p)) else {
            return Err(super::ApiErr::bad(texts, "err_tests_folder", &[]));
        };
        let project = ["project", "proyecto"]
            .iter()
            .find_map(|key| meta.get(*key).and_then(Value::as_str).filter(|name| !name.is_empty()))
            .unwrap_or("general");
        if permissions::is_invalid_name(project) {
            let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
            return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
        }
        let project = permissions::name(project).ok_or(super::ApiErr::Defer)?;
        let all_perms = permissions::read_checked(home).map_err(super::ApiErr::from_stop)?;
        let Some(tests) = Tests::of_checked(&permissions::of(&all_perms, project), texts).map_err(super::ApiErr::from_stop)? else {
            return Ok(json!({"restart": false, "error": session.texts.get("err_restart_command")}));
        };
        let kept = std::env::temp_dir().join(format!("chorastra-restart-tests-{}.txt", unique().ok().ok_or(super::ApiErr::Defer)?));
        let result = tests.run(&cwd, &kept, session.texts);
        store::add_tests(&session.db, tid, "real", &result).map_err(|e| super::ApiErr::unexpected(texts, e))?;
        if result["rc"] != 0 {
            return Ok(json!({
                "restart": false,
                "force_allowed": true,
                "error": session.texts.get("err_restart_tests_failed"),
                "resultado": result,
            }));
        }
        // Re-check running commands and attempts after running the test command so we never interrupt work started meanwhile.
        if commands::has_running() || worker.has_children().ok_or(super::ApiErr::Defer)? {
            return Err(super::ApiErr::bad(session.texts, "err_restart_commands", &[]));
        }
        if has_active_attempts(&session).ok_or(super::ApiErr::Defer)? {
            return Err(super::ApiErr::bad(session.texts, "err_restart_attempts", &[]));
        }
    }

    worker.start();
    Ok(worker.status())
}

fn has_active_attempts(session: &Session) -> Option<bool> {
    let active = session.db.query("SELECT id FROM attempts WHERE status IN ('starting', 'running') LIMIT 1", &[]).ok()?;
    Some(!active.is_empty())
}

fn has_own_python_changes(meta: &Map<String, Value>) -> bool {
    let Some(items) = meta.get("applied").and_then(|applied| applied.get("applied")).and_then(Value::as_array) else {
        return false;
    };
    items.iter().filter_map(Value::as_str).any(is_own_python_path)
}

/// Mirror `Path(name).suffix == ".py" and PurePosixPath(name).parts[:1] == ("chorastra",)`.
fn is_own_python_path(name: &str) -> bool {
    if name.starts_with('/') {
        return false;
    }
    let mut parts = name.split('/').filter(|part| !part.is_empty() && *part != ".");
    if parts.next() != Some("chorastra") {
        return false;
    }
    let leaf = if cfg!(windows) {
        name.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("")
    } else {
        name.trim_end_matches('/').rsplit('/').next().unwrap_or("")
    };
    leaf.rfind('.').is_some_and(|at| at > 0 && at + 1 < leaf.len() && &leaf[at..] == ".py")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_python_path_matches_python_pathlib_rules() {
        assert!(is_own_python_path("chorastra/app.py"));
        assert!(is_own_python_path("chorastra/sub/mod.py"));
        assert!(is_own_python_path("./chorastra/app.py"));
        assert!(is_own_python_path("chorastra//a.b.py"));
        assert!(is_own_python_path("chorastra/..py"));

        assert!(!is_own_python_path("/chorastra/app.py"));
        assert!(!is_own_python_path("chorastra\\app.py"));
        assert!(!is_own_python_path("chorastra/app.PY"));
        assert!(!is_own_python_path("chorastra/.py"));
        assert!(!is_own_python_path("chorastra/app.js"));
        assert!(!is_own_python_path("tests/test_app.py"));
        assert!(!is_own_python_path("rust/src/main.rs"));
    }
}
