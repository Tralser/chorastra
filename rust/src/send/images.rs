//! Images that go with a question. They are told by their content and only their name and fingerprint are recorded.

use std::path::Path;

use serde_json::{Value, json};

use super::files::{Rules, real};
use super::hash;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::session::Session;

#[derive(Clone)]
pub struct Image {
    pub kind: &'static str,
    pub raw: Vec<u8>,
    path: String,
    name: String,
    print: String,
}

fn kind(raw: &[u8]) -> Option<&'static str> {
    match raw {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// Checked image loader matching `images.load_images` exact 6-step order and installation language.
pub fn load_checked(session: &Session, home: &Path, rules: &Rules, paths: &[&str]) -> Answer<Vec<Image>> {
    let limit = |key: &str, usual: u64| session.settings.get(key).map_or(Some(usual), Value::as_u64);
    let (count, size) = (limit("image_max_count", 4).or_unexpected()?, limit("image_max_bytes", 5_000_000).or_unexpected()?);
    if paths.len() as u64 > count {
        return Err(Stop::install(home, "err_image_count", &[("limit", &count.to_string()), ("count", &paths.len().to_string())]));
    }
    let mut out: Vec<Image> = Vec::new();
    for raw_spec in paths {
        let raw_path = Path::new(raw_spec);
        let path = real(raw_path).or_else(|| std::path::absolute(raw_path).ok()).or_unexpected()?;
        let shown = path.to_str().or_unexpected()?;
        if !rules.allows(&path) {
            return Err(Stop::install(home, "err_path_protected", &[("path", shown)]));
        }
        let Ok(about) = path.metadata() else {
            return Err(Stop::install(home, "err_not_file", &[("path", shown)]));
        };
        if !about.is_file() {
            return Err(Stop::install(home, "err_not_file", &[("path", shown)]));
        }
        let name = path.file_name().and_then(|n| n.to_str()).or_unexpected()?;
        if about.len() > size {
            return Err(Stop::install(
                home,
                "err_image_size",
                &[("name", name), ("size", &about.len().to_string()), ("limit", &size.to_string())],
            ));
        }
        let raw = std::fs::read(&path).or_unexpected()?;
        let Some(mime) = kind(&raw) else {
            return Err(Stop::install(home, "err_image_format", &[("name", name)]));
        };
        let print = hash::short(&raw);
        if out.iter().any(|image| image.print == print) {
            return Err(Stop::install(home, "err_image_repeated", &[("name", name)]));
        }
        out.push(Image { kind: mime, raw, path: shown.to_owned(), name: name.to_owned(), print });
    }
    Ok(out)
}

/// An image of a folder that may be read, if it is one and not too large.
pub fn of_folder(rules: &Rules, folder: &Path, inner: &str) -> Option<Image> {
    const MOST: u64 = 5_000_000;
    let path = real(&folder.join(inner))?;
    if !path.starts_with(real(folder)?) || !rules.allows(&path) || rules.is_private(&path) || path.metadata().ok()?.len() > MOST {
        return None;
    }
    let raw = std::fs::read(&path).ok()?;
    let (kind, print) = (kind(&raw)?, hash::short(&raw));
    Some(Image { kind, raw, path: path.to_str()?.to_owned(), name: path.file_name()?.to_str()?.to_owned(), print })
}

impl Image {
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Re-read the image from disk and verify its hash has not changed, matching `images.read_image`.
    pub fn verify_current(&self, home: &Path) -> Result<Vec<u8>, String> {
        verify_ref_fields(home, &self.path, &self.name, &self.print)
    }

    /// To tell the user what goes along.
    pub fn about(&self) -> String {
        format!("{} {} {} B sha256:{}", self.name, self.kind, self.raw.len(), self.print)
    }

    pub fn record(&self) -> Value {
        json!({"path": self.path, "name": self.name, "mime": self.kind, "bytes": self.raw.len(), "sha256_16": self.print})
    }

    /// Its content in letters and digits.
    pub fn base64(&self) -> String {
        to_base64(&self.raw)
    }
}

/// The letters and digits that stand for six bits each.
pub const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn to_base64(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len().div_ceil(3) * 4);
    for three in raw.chunks(3) {
        let bits = three.iter().fold(0u32, |bits, &byte| bits << 8 | u32::from(byte)) << (8 * (3 - three.len()));
        for n in 0..4 {
            out.push(if n <= three.len() { char::from(DIGITS[(bits >> (18 - 6 * n)) as usize & 63]) } else { '=' });
        }
    }
    out
}

/// Re-read a stored image reference (from `tasks.meta.images`) and verify its SHA-256 prefix, matching `images.read_image`.
pub fn read_stored_ref(home: &Path, kept: &Value) -> Result<Image, String> {
    let path = kept.get("path").and_then(Value::as_str).unwrap_or("");
    let name = kept.get("name").and_then(Value::as_str).unwrap_or("None");
    let print = kept.get("sha256_16").and_then(Value::as_str).unwrap_or("");
    let raw = verify_ref_fields(home, path, name, print)?;
    let mime = match kept.get("mime").and_then(Value::as_str) {
        Some("image/png") => "image/png",
        Some("image/jpeg") => "image/jpeg",
        Some("image/webp") => "image/webp",
        _ => kind(&raw).unwrap_or("image/png"),
    };
    Ok(Image { kind: mime, raw, path: path.to_owned(), name: name.to_owned(), print: print.to_owned() })
}

fn verify_ref_fields(home: &Path, path: &str, name: &str, expected_print: &str) -> Result<Vec<u8>, String> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let raw = std::fs::read(path).map_err(|e| texts.with("err_image_read", &[("name", name), ("detail", &e.to_string())]))?;
    if hash::short(&raw) != expected_print {
        return Err(texts.with("err_image_changed", &[("name", name)]));
    }
    Ok(raw)
}

/// The line that names the images to the model.
pub fn note(images: &[Image]) -> String {
    let names: Vec<String> = images.iter().map(|image| format!("{} (sha256:{})", image.name, image.print)).collect();
    format!("\n\nAttached images ({}): {}", images.len(), names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_becomes_text() {
        let text =
            |raw: &[u8]| Image { kind: "", raw: raw.into(), path: String::new(), name: String::new(), print: String::new() }.base64();
        assert_eq!([&b""[..], b"f", b"fo", b"foo", b"foob"].map(text), ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
        assert_eq!(text(&[0xff, 0xfe, 0xfb]), "//77");
    }

    #[test]
    fn the_content_tells_the_kind() {
        assert_eq!(kind(b"RIFF1234WEBPx"), Some("image/webp"));
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!((kind(b"GIF89a"), kind(b"RIFF1234WAVE")), (None, None));
    }
}
