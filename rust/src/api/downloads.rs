//! What the window saves as a file: a chat as text, and the bundle of a project.

use std::path::Path;

use serde_json::Value;

use crate::bundle::export::{Bundle, OPTIONAL};
use crate::bundle::import;
use crate::chats;
use crate::config;
use crate::messages::Texts;
use crate::outcome::OrUnexpected;
use crate::server::http::Response;

pub fn answer(home: &Path, path: &str, field: &dyn Fn(&str) -> Option<String>) -> super::ApiAnswer<Response> {
    let install_texts = Texts::of(config::language(home));
    if path == "/api/project-bundle" && field("confirm").as_deref() != Some("1") {
        return Err(super::ApiErr::bad(install_texts, "err_bundle_confirm", &[]));
    }
    let session = super::open_session(home)?;
    let project = field("project").unwrap_or_default();
    chats::check_name(home, &project, "err_project")?;
    let (content, kind, name) = if path == "/api/export" {
        let chat = field("session").unwrap_or_default();
        chats::check_name(home, &chat, "err_chat")?;
        let text = chats::text(&session, home, &project, &chat).or_unexpected()?;
        (text.into_bytes(), "text/markdown; charset=utf-8", format!("{}.md", safe(&format!("{project}-{chat}"), "chat")))
    } else {
        let bundle = Bundle::of(&session, home, &project, &left_out(field)).or_unexpected()?;
        if bundle.is_empty() {
            return Err(super::ApiErr::bad(session.texts, "cli_bundle_err_empty_project", &[("project", &project)]));
        }
        let packed = bundle.pack().map_err(|error| super::ApiErr::unexpected(install_texts, error))?;
        (packed, "application/zip", format!("{}-chorastra.zip", safe(&project, "project")))
    };
    let mut answer = Response::new(200, kind, content, None);
    answer.headers.push(("Content-Disposition".into(), format!("attachment; filename=\"{name}\"")));
    Ok(answer)
}

/// What the bundle of a project would have.
pub fn preview(home: &Path, field: &dyn Fn(&str) -> Option<String>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let project = field("project").unwrap_or_default();
    chats::check_name(home, &project, "err_project")?;
    let bundle = Bundle::of(&session, home, &project, &left_out(field)).or_unexpected()?;
    Ok(bundle.preview)
}

/// Add the bundle that the window sends to a project.
pub fn import(home: &Path, content: &[u8], project: Option<&str>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    import::import_checked(&session, home, content, project).map_err(super::ApiErr::from)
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
