//! What the window saves as a file: a chat as text, and the bundle of a project.

use std::path::Path;

use serde_json::Value;

use crate::bundle::export::{Bundle, OPTIONAL};
use crate::bundle::import;
use crate::chats;
use crate::config;
use crate::messages::Texts;
use crate::outcome::py_repr_str;
use crate::server::http::Response;

pub fn answer(home: &Path, path: &str, field: &dyn Fn(&str) -> Option<String>) -> Option<Response> {
    if !matches!(path, "/api/export" | "/api/project-bundle") {
        return None;
    }
    let install_texts = Texts::of(config::language(home));
    if path == "/api/project-bundle" && field("confirm").as_deref() != Some("1") {
        return Some(Response::error(400, install_texts.get("err_bundle_confirm")));
    }
    let session = match super::open_session(home) {
        Ok(session) => session,
        Err(err) => return err.into_response(),
    };
    let project = field("project").unwrap_or_default();
    if chats::is_invalid_name(&project) {
        let shown = py_repr_str(&project)?;
        return Some(Response::error(400, &install_texts.with("err_project", &[("name", &shown)])));
    }
    if !chats::is_name(&project) {
        return None;
    }
    let (content, kind, name) = if path == "/api/export" {
        let chat = field("session").unwrap_or_default();
        if chats::is_invalid_name(&chat) {
            let shown = py_repr_str(&chat)?;
            return Some(Response::error(400, &install_texts.with("err_chat", &[("name", &shown)])));
        }
        if !chats::is_name(&chat) {
            return None;
        }
        let text = chats::text(&session, home, &project, &chat)?;
        (text.into_bytes(), "text/markdown; charset=utf-8", format!("{}.md", safe(&format!("{project}-{chat}"), "chat")))
    } else {
        let bundle = Bundle::of(&session, home, &project, &left_out(field))?;
        if bundle.is_empty() {
            return Some(Response::error(400, &session.texts.with("cli_bundle_err_empty_project", &[("project", &project)])));
        }
        let packed = match bundle.pack() {
            Ok(bytes) => bytes,
            Err(error) => return Some(Response::error(500, &install_texts.with("err_unexpected", &[("detail", &error.to_string())]))),
        };
        (packed, "application/zip", format!("{}-chorastra.zip", safe(&project, "project")))
    };
    let mut answer = Response::new(200, kind, content, None);
    answer.headers.push(("Content-Disposition".into(), format!("attachment; filename=\"{name}\"")));
    Some(answer)
}

/// What the bundle of a project would have.
pub fn preview(home: &Path, field: &dyn Fn(&str) -> Option<String>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let project = field("project").unwrap_or_default();
    if chats::is_invalid_name(&project) {
        let shown = py_repr_str(&project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(session.texts, "err_project", &[("name", &shown)]));
    }
    if !chats::is_name(&project) {
        return Err(super::ApiErr::Defer);
    }
    let bundle = Bundle::of(&session, home, &project, &left_out(field)).ok_or(super::ApiErr::Defer)?;
    Ok(bundle.preview)
}

/// Add the bundle that the window sends to a project.
pub fn import(home: &Path, content: &[u8], project: Option<&str>) -> Option<Response> {
    super::to_response(import_inner(home, content, project))
}

fn import_inner(home: &Path, content: &[u8], project: Option<&str>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    import::import_checked(&session, home, content, project).map_err(super::ApiErr::from_stop)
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
