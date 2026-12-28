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
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return None;
    }
    let texts = Texts::of(config::language(home));
    if commands::has_running() || worker.has_children()? {
        return Some(Response::error(400, texts.get("err_restart_commands")));
    }
    let tid = asked.get("task").and_then(Value::as_str).filter(|tid| !is_blank(tid))?;
    let force = asked.get("force") == Some(&Value::Bool(true));

    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let rows = session.db.query("SELECT kind, status, meta FROM tasks WHERE id=?", &[tid.into()]).ok()?;
    let row = rows.first()?;
    if row[0].text() != "agent" {
        return None;
    }
    let status = row[1].text();
    let meta = object(&row[2])?;
    let wc = meta.get("workcopy")?.as_object()?;
    let work_str = wc.get("work")?.as_str().filter(|path| !path.is_empty())?;
    let work_root = resolve_folder(&home.join("work"))?;
    let work_res = resolve_folder(Path::new(work_str))?;
    if work_res == work_root || !work_res.starts_with(&work_root) {
        return None;
    }
    let folder_str = wc.get("folder")?.as_str().filter(|path| !path.is_empty())?;
    let folder = real(Path::new(folder_str))?;
    let root = real(&engine::package_root()?)?;
    if folder != root || !has_own_python_changes(&meta) {
        return None;
    }
    if has_active_attempts(&session)? {
        return None;
    }

    if force {
        let previous = meta.get("pruebas")?.as_object()?.get("real")?.as_object()?;
        let rc = previous.get("rc")?;
        if !(rc.is_null() || rc.as_i64().is_some_and(|code| code != 0)) {
            return None;
        }
    } else {
        if matches!(status, "queued" | "starting" | "running") {
            return None;
        }
        if !is_set(meta.get("applied").and_then(|applied| applied.get("applied"))) {
            return None;
        }
        let rel = wc.get("rel").map_or(Some(""), Value::as_str)?;
        let cwd = real(&folder.join(rel))?;
        if !cwd.is_dir() || !rules.allows(&cwd) {
            return None;
        }
        let project = ["project", "proyecto"]
            .iter()
            .find_map(|key| meta.get(*key).and_then(Value::as_str).filter(|name| !name.is_empty()))
            .unwrap_or("general");
        let project = permissions::name(project)?;
        let Some(tests) = Tests::of(&permissions::of(&permissions::read(home)?, project))? else {
            return Some(Response::json(200, &json!({"restart": false, "error": session.texts.get("err_restart_command")})));
        };
        let kept = std::env::temp_dir().join(format!("chorastra-restart-tests-{}.txt", unique().ok()?));
        let result = tests.run(&cwd, &kept, session.texts);
        store::add_tests(&session.db, tid, "real", &result).ok()?;
        if result["rc"] != 0 {
            return Some(Response::json(
                200,
                &json!({
                    "restart": false,
                    "force_allowed": true,
                    "error": session.texts.get("err_restart_tests_failed"),
                    "resultado": result,
                }),
            ));
        }
        // Re-check running commands and attempts after running the test command so we never interrupt work started meanwhile.
        if commands::has_running() || worker.has_children()? {
            return Some(Response::error(400, session.texts.get("err_restart_commands")));
        }
        if has_active_attempts(&session)? {
            return Some(Response::error(400, session.texts.get("err_restart_attempts")));
        }
    }

    worker.start();
    Some(Response::json(200, &worker.status()))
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
