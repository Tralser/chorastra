//! What the window saves as a file: a chat as text, and the bundle of a project.

use std::path::Path;

use serde_json::Value;

use crate::bundle::export::{Bundle, OPTIONAL};
use crate::bundle::import;
use crate::chats;
use crate::server::http::Response;
use crate::session::Session;

pub fn answer(home: &Path, path: &str, field: &dyn Fn(&str) -> Option<String>) -> Option<Response> {
    let project = field("project").filter(|_| matches!(path, "/api/export" | "/api/project-bundle"))?;
    let session = Session::open(home)?;
    let (content, kind, name) = if path == "/api/export" {
        let chat = field("session")?;
        let text = chats::text(&session, home, &project, &chat)?;
        (text.into_bytes(), "text/markdown; charset=utf-8", format!("{}.md", safe(&format!("{project}-{chat}"), "chat")))
    } else {
        let bundle = Bundle::of(&session, home, &project, &left_out(field))?;
        if field("confirm").as_deref() != Some("1") || bundle.is_empty() {
            return None;
        }
        (bundle.pack().ok()?, "application/zip", format!("{}-chorastra.zip", safe(&project, "project")))
    };
    let mut answer = Response::new(200, kind, content, None);
    answer.headers.push(("Content-Disposition".into(), format!("attachment; filename=\"{name}\"")));
    Some(answer)
}

/// What the bundle of a project would have.
pub fn preview(home: &Path, field: &dyn Fn(&str) -> Option<String>) -> Option<Value> {
    Some(Bundle::of(&Session::open(home)?, home, &field("project")?, &left_out(field))?.preview)
}

/// Add the bundle that the window sends to a project.
pub fn import(home: &Path, content: &[u8], project: Option<&str>) -> Option<Response> {
    import::import(&Session::open(home)?, home, content, project).map(|added| Response::json(200, &added))
}

fn left_out(field: &dyn Fn(&str) -> Option<String>) -> Vec<&'static str> {
    let asked = field("exclude").unwrap_or_default();
    OPTIONAL.into_iter().filter(|part| asked.split(',').any(|word| word.trim() == *part)).collect()
}

/// A name that every system takes for a file.
fn safe(name: &str, other: &str) -> String {
    let name: String = name.chars().map(|ch| if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') { ch } else { '_' }).collect();
    let name = name.trim_matches(['.', '_', '-']);
    if name.is_empty() { other.to_owned() } else { name.to_owned() }
}
