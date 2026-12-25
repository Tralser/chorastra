//! The safety copies, as the window shows them and asks for them.

use std::path::Path;

use serde_json::{Value, json};

use crate::copies::{self, Copy};
use crate::server::http::Response;
use crate::session::Session;

pub fn list(home: &Path) -> Value {
    copies::all(home).iter().map(Copy::value).collect()
}

/// Make a copy, or go back to one.
pub fn act(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let session = Session::open(home)?;
    match asked.get("action")?.as_str()? {
        "now" => {
            let copy = copies::make(home, false).ok()?;
            // The new copy is made. The old ones can go the next time.
            let _ = copies::prune(home);
            Some(Response::json(200, &copy.value()))
        }
        "restore" if asked.get("confirm") == Some(&Value::Bool(true)) => {
            let name = asked.get("name")?.as_str()?;
            Some(match copies::restore(&session.db, home, name)? {
                Ok(undo) => Response::json(200, &json!({"restored": name, "undo": undo})),
                Err(error) => Response::error(400, &session.texts.with("backup_err_failed", &[("error", &error.to_string())])),
            })
        }
        _ => None,
    }
}
