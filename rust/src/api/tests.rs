//! The tests that the user approved for a project, run by themselves over the work of an agent.

use std::path::Path;

use serde_json::{Value, json};

use crate::agent::tests::Tests;
use crate::disk::unique;
use crate::json::is_set;
use crate::permissions;
use crate::review::copy::Work;
use crate::send::files::{Rules, real};
use crate::send::store;
use crate::session::Session;

/// Run them in the copy of the agent or in the real folder. Without any, suggest the usual ones of Python.
pub fn run(home: &Path, body: &[u8]) -> Option<Value> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let (task, scope) = (asked.get("task")?.as_str()?, asked.get("scope")?.as_str()?);
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let work = Work::of(&session.db, home, &rules, task)?;
    let status = session.db.query("SELECT status FROM tasks WHERE id=?", &[task.into()]).ok()?;
    if matches!(status.first()?[0].text(), "queued" | "starting" | "running") {
        return None;
    }
    let about = work.meta.get("workcopy")?;
    let folder = match scope {
        "copia" if !is_set(work.meta.get("discarded")) => real(Path::new(about.get("cwd")?.as_str()?))?,
        "real" if is_set(work.meta.get("applied").and_then(|applied| applied.get("applied"))) => {
            real(&work.folder.join(about.get("rel").map_or(Some(""), Value::as_str)?))?
        }
        _ => return None,
    };
    if !folder.is_dir() || !rules.allows(&folder) {
        return None;
    }
    let project = permissions::name(work.project()?)?;
    let Some(tests) = Tests::of(&permissions::of(&permissions::read(home)?, project))? else {
        let usual = json!(["python", "-B", "-m", "unittest", "discover", "-s", "tests", "-q"]);
        let suggested = if folder.join("tests").is_dir() && has_python(&folder)? { usual } else { Value::Null };
        return Some(json!({"project": project, "sugerencia": suggested}));
    };
    let kept = std::env::temp_dir().join(format!("chorastra-tests-{}.txt", unique().ok()?));
    let result = tests.run(&folder, &kept, session.texts);
    store::add_tests(&session.db, task, scope, &result).ok()?;
    Some(json!({"project": project, "resultado": result}))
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
