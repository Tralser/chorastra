//! The safety copies, as the window shows them and asks for them.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::copies::{self, Copy};

pub fn list(home: &Path) -> Value {
    copies::all(home).iter().map(Copy::value).collect()
}

/// Make a copy, or go back to one.
pub fn act(home: &Path, asked: &Map<String, Value>) -> super::ApiAnswer<Value> {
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
            match copies::restore_checked(&session.db, home, name, session.texts)? {
                Ok(undo) => Ok(json!({"restored": name, "undo": undo})),
                Err(error) => Err(super::ApiErr::bad(session.texts, "backup_err_failed", &[("error", &error.to_string())])),
            }
        }
        _ => Err(super::ApiErr::bad(session.texts, "cmd_err_unknown_action", &[])),
    }
}
