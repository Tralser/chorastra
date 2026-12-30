//! The tests that the user approved for a project, run by themselves over the work of an agent.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::agent::tests::Tests;
use crate::disk::unique;
use crate::json::is_set;
use crate::outcome::{OrUnexpected, py_repr_value};
use crate::permissions;
use crate::review::copy::Work;
use crate::send::files::{Rules, real};
use crate::send::store;

/// Run them in the copy of the agent or in the real folder. Without any, suggest the usual ones of Python.
pub fn run(home: &Path, asked: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    let scope = asked.get("scope").and_then(Value::as_str).unwrap_or("");
    if !matches!(scope, "copia" | "real") {
        return Err(super::ApiErr::bad(texts, "err_tests_scope", &[]));
    }
    let task = match asked.get("task").unwrap_or(&Value::Null) {
        Value::String(task) => task.clone(),
        other => py_repr_value(other),
    };
    let task = task.as_str();
    let rules = Rules::read_checked(home)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, true)?;
    let status =
        session.db.query("SELECT status FROM tasks WHERE id=?", &[task.into()]).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    if status.first().is_some_and(|r| matches!(r[0].text(), "queued" | "starting" | "running")) {
        return Err(super::ApiErr::bad(texts, "err_agent_running", &[]));
    }
    let about = work.meta.get("workcopy").or_unexpected()?;
    let folder_candidate = match scope {
        "copia" => {
            if is_set(work.meta.get("discarded")) {
                return Err(super::ApiErr::bad(texts, "err_copy_discarded", &[]));
            }
            Path::new(about.get("cwd").and_then(Value::as_str).or_unexpected()?).to_path_buf()
        }
        _ => {
            if !is_set(work.meta.get("applied").and_then(|applied| applied.get("applied"))) {
                return Err(super::ApiErr::bad(texts, "err_tests_apply_first", &[]));
            }
            let rel = about.get("rel").map_or(Some(""), Value::as_str).or_unexpected()?;
            work.folder.join(rel)
        }
    };
    let Some(folder) = real(&folder_candidate).filter(|p| p.is_dir() && rules.allows(p)) else {
        return Err(super::ApiErr::bad(texts, "err_tests_folder", &[]));
    };
    let project = work.project().or_unexpected()?;
    let project = permissions::check_project(home, project)?;
    let all_perms = permissions::read_checked(home)?;
    let Some(tests) = Tests::of(&permissions::of(&all_perms, project), texts)? else {
        let usual = json!(["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]);
        let suggested = if folder.join("tests").is_dir() && has_python(&folder).or_unexpected()? { usual } else { Value::Null };
        return Ok(json!({"project": project, "sugerencia": suggested}));
    };
    let kept = std::env::temp_dir().join(format!("chorastra-tests-{}.txt", unique().or_unexpected()?));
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
