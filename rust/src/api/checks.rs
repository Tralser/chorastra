//! `POST /api/checks`: run the project's user-approved test command and return a sanitized failure summary (0 tokens).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::agent::tests::Tests;
use crate::assistant::expand_user;
use crate::chats::is_name;
use crate::clean::Cleaner;
use crate::disk::unique;
use crate::engine;
use crate::failures;
use crate::permissions;
use crate::send::files::{Rules, real};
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
    let cwd = real(&folder)?;
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    if !cwd.is_dir() || !rules.allows(&cwd) {
        return None;
    }
    let settings = permissions::of(&permissions::read(home)?, project);
    let Some(tests) = Tests::of(&settings)? else {
        return Some(Response::json(
            200,
            &json!({
                "configured": false,
                "ok": Value::Null,
                "summary": "",
                "command": "",
                "rc": Value::Null,
                "duration_s": 0.0,
            }),
        ));
    };
    let kept = std::env::temp_dir().join(format!("chorastra-checks-{}.txt", unique().ok()?));
    let result = tests.run(&cwd, &kept, session.texts);
    let command = tests.command();
    let rc = result.get("rc").cloned().unwrap_or(Value::Null);
    let duration_s = result.get("duracion").cloned().unwrap_or_else(|| json!(0.0));
    if rc == 0 {
        return Some(Response::json(
            200,
            &json!({
                "configured": true,
                "ok": true,
                "summary": "",
                "command": command,
                "rc": 0,
                "duration_s": duration_s,
            }),
        ));
    }
    let raw = failures::extract(result["salida"].as_str().unwrap_or_default(), failures::MAX_CHARS);
    let summary = Cleaner::new(home)?.clean(&raw);
    Some(Response::json(
        200,
        &json!({
            "configured": true,
            "ok": false,
            "summary": summary,
            "command": command,
            "rc": rc,
            "duration_s": duration_s,
        }),
    ))
}
