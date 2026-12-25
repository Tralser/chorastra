//! Images and texts that are added to a question. They are kept by their content.

use crate::disk;
use crate::knowledge;
use crate::send::{files, hash};
use crate::server::http::{Response, unquote};
use crate::text;
use serde_json::json;
use std::fs;
use std::path::Path;

const MAX_IMAGE_BYTES: usize = 5_000_000;
const MAX_ATTACHMENT_BYTES: usize = 200_000;
const MAX_NAME_CHARACTERS: usize = 120;

pub fn image(home: &Path, body: &[u8]) -> Option<Response> {
    let (mime, extension) = sniff(body)?;
    if body.len() > MAX_IMAGE_BYTES || !home.is_dir() {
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

pub fn attach(home: &Path, name: Option<&str>, project: Option<&str>, body: &[u8]) -> Option<Response> {
    if project.is_some_and(|value| !value.is_empty()) {
        return None;
    }
    let decoded = unquote(name?);
    if !is_valid_name(&decoded) || body.is_empty() || body.len() > MAX_ATTACHMENT_BYTES || body.contains(&0) {
        return None;
    }
    let content = std::str::from_utf8(body).ok()?;
    if files::has_secret(content) {
        return None;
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
    Some(Response::json(
        200,
        &json!({
            "sha256_16": digest,
            "nombre": saved_name,
            "bytes": body.len(),
        }),
    ))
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

fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || text::length(name) > MAX_NAME_CHARACTERS || matches!(name, "." | "..") {
        return false;
    }
    let forbidden = |character: char| matches!(character, '/' | '\\' | ':' | '\u{00}'..='\u{1f}' | '\u{7f}'..='\u{9f}');
    !name.chars().any(forbidden) && !knowledge::is_private_name(name) && knowledge::is_known_kind(name)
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
