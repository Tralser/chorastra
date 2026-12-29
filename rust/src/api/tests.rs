//! The tests that the user approved for a project, run by themselves over the work of an agent.

use std::path::Path;

use serde_json::{Value, json};

use crate::agent::tests::Tests;
use crate::disk::unique;
use crate::json::is_set;
use crate::outcome::py_repr_str;
use crate::permissions;
use crate::review::copy::Work;
use crate::send::files::{Rules, real};
use crate::send::store;
use crate::server::http::Response;

/// Run them in the copy of the agent or in the real folder. Without any, suggest the usual ones of Python.
pub fn run(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(run_inner(home, body))
}

fn run_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let session = super::open_session(home)?;
    let texts = session.texts;
    let scope = asked.get("scope").and_then(Value::as_str).unwrap_or("");
    if !matches!(scope, "copia" | "real") {
        return Err(super::ApiErr::bad(texts, "err_tests_scope", &[]));
    }
    let task = asked.get("task").and_then(Value::as_str).unwrap_or("");
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, true).map_err(super::ApiErr::from_stop)?;
    let status =
        session.db.query("SELECT status FROM tasks WHERE id=?", &[task.into()]).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    if status.first().is_some_and(|r| matches!(r[0].text(), "queued" | "starting" | "running")) {
        return Err(super::ApiErr::bad(texts, "err_agent_running", &[]));
    }
    let about = work.meta.get("workcopy").ok_or(super::ApiErr::Defer)?;
    let folder_candidate = match scope {
        "copia" => {
            if is_set(work.meta.get("discarded")) {
                return Err(super::ApiErr::bad(texts, "err_copy_discarded", &[]));
            }
            Path::new(about.get("cwd").and_then(Value::as_str).ok_or(super::ApiErr::Defer)?).to_path_buf()
        }
        _ => {
            if !is_set(work.meta.get("applied").and_then(|applied| applied.get("applied"))) {
                return Err(super::ApiErr::bad(texts, "err_tests_apply_first", &[]));
            }
            let rel = about.get("rel").map_or(Some(""), Value::as_str).ok_or(super::ApiErr::Defer)?;
            work.folder.join(rel)
        }
    };
    let Some(folder) = real(&folder_candidate).filter(|p| p.is_dir() && rules.allows(p)) else {
        return Err(super::ApiErr::bad(texts, "err_tests_folder", &[]));
    };
    let project = work.project().ok_or(super::ApiErr::Defer)?;
    if permissions::is_invalid_name(project) {
        let shown = py_repr_str(project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    let project = permissions::name(project).ok_or(super::ApiErr::Defer)?;
    let all_perms = permissions::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let Some(tests) = Tests::of_checked(&permissions::of(&all_perms, project), texts).map_err(super::ApiErr::from_stop)? else {
        let usual = json!(["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]);
        let suggested = if folder.join("tests").is_dir() && has_python(&folder).ok_or(super::ApiErr::Defer)? { usual } else { Value::Null };
        return Ok(json!({"project": project, "sugerencia": suggested}));
    };
    let kept = std::env::temp_dir().join(format!("chorastra-tests-{}.txt", unique().ok().ok_or(super::ApiErr::Defer)?));
    let result = tests.run(&folder, &kept, texts);
    store::add_tests(&session.db, task, scope, &result).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    Ok(json!({"project": project, "resultado": result}))
}

/// Whether there is code in Python here or one folder below, apart from the tests.
fn has_python(folder: &Path) -> Option<bool> {
    let is_code =
        |path: &Path| path.extension().is_some_and(|kind| if cfg!(windows) { kind.eq_ignore_ascii_case("py") } else { kind == "py" });
    for entry in std::fs::read_dir(folder).ok()? {
        let path = entry.ok()?.path();
        let inside = || std::fs::read_dir(&path).into_iter().flatten().flatten().any(|entry| is_code(&entry.path()));
        if is_code(&path) || path.file_name().is_some_and(|name| name != "tests") && path.is_dir() && inside() {
            return Some(true);
        }
    }
    Some(false)
}
