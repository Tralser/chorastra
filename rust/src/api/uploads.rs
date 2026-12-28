//! Images and texts that are added to a question. They are kept by their content.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::json;

use crate::chats;
use crate::config;
use crate::disk;
use crate::knowledge;
use crate::messages::Texts;
use crate::outcome::py_repr_str;
use crate::send::{files, hash, project};
use crate::server::http::{Response, unquote};
use crate::text;

const MAX_IMAGE_BYTES: usize = 5_000_000;
const MAX_ATTACHMENT_BYTES: usize = 200_000;
const MAX_NAME_CHARACTERS: usize = 120;

const ATTACH_SECRETS: [(&str, &str); 5] = [
    ("secret_pem", r"-----BEGIN [^\r\n]*PRIVATE KEY"),
    ("secret_aws", r"AKIA[0-9A-Z]{16}"),
    ("secret_github", r"gh[pousr]_[A-Za-z0-9]{30,}"),
    ("secret_api", r"sk-[A-Za-z0-9_-]{20,}"),
    ("secret_slack", r"xox[bp]-"),
];

static ATTACH_SECRET_PATTERNS: LazyLock<Vec<(&'static str, Regex)>> =
    LazyLock::new(|| ATTACH_SECRETS.iter().map(|(kind, pat)| (*kind, Regex::new(pat).expect("a fixed pattern"))).collect());

pub fn image(home: &Path, body: &[u8]) -> Option<Response> {
    let texts = Texts::of(config::language(home));
    let Some((mime, extension)) = sniff(body).filter(|_| body.len() <= MAX_IMAGE_BYTES) else {
        return Some(Response::error(400, &texts.with("err_image_upload", &[("limit", &MAX_IMAGE_BYTES.to_string())])));
    };
    if !home.is_dir() {
        return None;
    }
    let digest = hash::short(body);
    let file = home.join("adjuntos").join(format!("{digest}{extension}"));
    if !file.exists() {
        disk::replace(&file, body).ok()?;
    }
    Some(Response::json(
        200,
        &json!({
            "sha256_16": digest,
            "mime": mime,
            "bytes": body.len(),
        }),
    ))
}

pub fn attach(home: &Path, name: Option<&str>, project_name: Option<&str>, body: &[u8]) -> Option<Response> {
    let texts = Texts::of(config::language(home));
    let decoded = unquote(name.unwrap_or(""));
    if let Err(why) = validate_name(&decoded, texts) {
        return Some(Response::error(400, &why));
    }
    if let Err(why) = validate_content(body, texts) {
        return Some(Response::error(400, &why));
    }
    let digest = hash::short(body);
    let folder = home.join("adjuntos").join(&digest);
    let saved_name = match existing_file(&folder)? {
        Some(previous) => previous,
        None => {
            disk::replace(&folder.join(&decoded), body).ok()?;
            decoded
        }
    };
    let mut payload = json!({
        "sha256_16": digest,
        "nombre": saved_name,
        "bytes": body.len(),
    });
    if let Some(proj) = project_name.filter(|value| !value.is_empty()) {
        let added = match add_to_knowledge(home, proj, &folder.join(&saved_name), body, texts) {
            Ok(info) => info,
            Err(err) => return err.into_response(),
        };
        payload["conocimiento"] = added;
    }
    Some(Response::json(200, &payload))
}

fn validate_name(name: &str, texts: &Texts) -> Result<(), String> {
    if name.is_empty() {
        return Err(texts.get("err_attach_name_empty").to_owned());
    }
    if text::length(name) > MAX_NAME_CHARACTERS {
        return Err(texts.get("err_attach_name_long").to_owned());
    }
    let forbidden = |ch: char| matches!(ch, '/' | '\\' | ':' | '\u{00}'..='\u{1f}' | '\u{7f}'..='\u{9f}');
    if name.chars().any(forbidden) {
        return Err(texts.get("err_attach_name_chars").to_owned());
    }
    if matches!(name, "." | "..") {
        return Err(texts.get("err_attach_name").to_owned());
    }
    if knowledge::is_private_name(name) {
        return Err(texts.get("err_attach_credential").to_owned());
    }
    if !knowledge::is_known_kind(name) {
        return Err(texts.get("err_attach_extension").to_owned());
    }
    Ok(())
}

fn validate_content(body: &[u8], texts: &Texts) -> Result<(), String> {
    if body.is_empty() {
        return Err(texts.get("err_attach_empty").to_owned());
    }
    if body.len() > MAX_ATTACHMENT_BYTES {
        return Err(texts.with("err_attach_size", &[("limit", &MAX_ATTACHMENT_BYTES.to_string())]));
    }
    if body.contains(&0) {
        return Err(texts.get("err_attach_null").to_owned());
    }
    let Ok(content) = std::str::from_utf8(body) else {
        return Err(texts.get("err_attach_utf8").to_owned());
    };
    for (kind, re) in ATTACH_SECRET_PATTERNS.iter() {
        if re.is_match(content) {
            return Err(texts.with("err_attach_secret", &[("kind", texts.get(kind))]));
        }
    }
    Ok(())
}

fn add_to_knowledge(home: &Path, proj: &str, src: &Path, body: &[u8], texts: &Texts) -> super::ApiAnswer<serde_json::Value> {
    if chats::is_invalid_name(proj) {
        let shown = py_repr_str(proj).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    if !chats::is_name(proj) {
        return Err(super::ApiErr::Defer);
    }
    let rules = files::Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let name = src.file_name().and_then(|n| n.to_str()).ok_or(super::ApiErr::Defer)?;
    let resolved = files::real(src).ok_or(super::ApiErr::Defer)?;
    if !rules.allows(src) || !rules.allows(&resolved) || rules.is_credential(&resolved) {
        return Err(super::ApiErr::bad(texts, "sec_credential_file_rejected", &[("name", name)]));
    }
    let content = std::str::from_utf8(body).map_err(|_| super::ApiErr::bad(texts, "err_attach_utf8", &[]))?;
    if files::has_secret(content) {
        return Err(super::ApiErr::bad(texts, "sec_secret_content_rejected", &[("name", name)]));
    }
    let dest_dir = project::knowledge_folder_checked(home, proj).map_err(super::ApiErr::from_stop)?;
    let dest = dest_dir.join(name);
    if dest.is_symlink() {
        return Err(super::ApiErr::bad(texts, "sec_symlink_rejected", &[("path", &dest.to_string_lossy())]));
    }
    disk::replace(&dest, body).map_err(|_| super::ApiErr::Defer)?;
    Ok(json!({
        "nombre": name,
        "bytes": body.len(),
        "sha256_16": hash::short(body),
    }))
}

fn sniff(body: &[u8]) -> Option<(&'static str, &'static str)> {
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("image/png", ".png"));
    }
    if body.starts_with(b"\xff\xd8\xff") {
        return Some(("image/jpeg", ".jpg"));
    }
    if body.starts_with(b"RIFF") && body.get(8..12) == Some(b"WEBP".as_slice()) {
        return Some(("image/webp", ".webp"));
    }
    None
}

/// Reuses the first file already saved for the same hash, since lookup expects a single file.
fn existing_file(folder: &Path) -> Option<Option<String>> {
    if !folder.is_dir() {
        return Some(None);
    }
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        if entry.path().is_file() {
            return Some(Some(entry.file_name().into_string().ok()?));
        }
    }
    Some(None)
}
