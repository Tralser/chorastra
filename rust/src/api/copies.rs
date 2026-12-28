//! The safety copies, as the window shows them and asks for them.

use std::path::Path;

use serde_json::{Value, json};

use crate::copies::{self, Copy};
use crate::server::http::Response;

pub fn list(home: &Path) -> Value {
    copies::all(home).iter().map(Copy::value).collect()
}

/// Make a copy, or go back to one.
pub fn act(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(act_inner(home, body))
}

fn act_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let session = super::open_session(home)?;
    match asked.get("action").and_then(Value::as_str) {
        Some("now") => {
            let copy = copies::make(home, false)
                .map_err(|e| super::ApiErr::bad(session.texts, "backup_err_failed", &[("error", &e.to_string())]))?;
            // The new copy is made. The old ones can go the next time.
            let _ = copies::prune(home);
            Ok(copy.value())
        }
        Some("restore") => {
            if asked.get("confirm") != Some(&Value::Bool(true)) {
                return Err(super::ApiErr::bad(session.texts, "backup_err_confirm", &[]));
            }
            let name = match asked.get("name") {
                Some(Value::String(name)) => name.as_str(),
                _ => "",
            };
            match copies::restore_checked(&session.db, home, name, session.texts).map_err(super::ApiErr::from_stop)? {
                Ok(undo) => Ok(json!({"restored": name, "undo": undo})),
                Err(error) => Err(super::ApiErr::bad(session.texts, "backup_err_failed", &[("error", &error.to_string())])),
            }
        }
        _ => Err(super::ApiErr::bad(session.texts, "cmd_err_unknown_action", &[])),
    }
}
