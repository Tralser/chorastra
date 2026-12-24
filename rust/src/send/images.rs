//! Images that go with a question. They are told by their content and only their name and fingerprint are recorded.

use std::path::Path;

use serde_json::{Value, json};

use super::files::{Rules, real};
use super::hash;
use crate::session::Session;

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

pub fn load(session: &Session, rules: &Rules, paths: &[&str]) -> Option<Vec<Image>> {
    let limit = |key: &str, usual: u64| session.settings.get(key).map_or(Some(usual), Value::as_u64);
    let (count, size) = (limit("image_max_count", 4)?, limit("image_max_bytes", 5_000_000)?);
    let mut out: Vec<Image> = Vec::new();
    for path in paths {
        let path = real(Path::new(path)).filter(|path| rules.allows(path))?;
        let about = path.metadata().ok()?;
        if !about.is_file() || about.len() > size || out.len() as u64 >= count {
            return None;
        }
        let raw = std::fs::read(&path).ok()?;
        let (kind, print) = (kind(&raw)?, hash::short(&raw));
        if out.iter().any(|image| image.print == print) {
            return None;
        }
        out.push(Image { kind, raw, path: path.to_str()?.to_owned(), name: path.file_name()?.to_str()?.to_owned(), print });
    }
    Some(out)
}

impl Image {
    /// To tell the user what goes along.
    pub fn about(&self) -> String {
        format!("{} {} {} B sha256:{}", self.name, self.kind, self.raw.len(), self.print)
    }

    pub fn record(&self) -> Value {
        json!({"path": self.path, "name": self.name, "mime": self.kind, "bytes": self.raw.len(), "sha256_16": self.print})
    }

    /// Its content in letters and digits.
    pub fn base64(&self) -> String {
        const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(self.raw.len().div_ceil(3) * 4);
        for three in self.raw.chunks(3) {
            let bits = three.iter().fold(0u32, |bits, &byte| bits << 8 | u32::from(byte)) << (8 * (3 - three.len()));
            for n in 0..4 {
                out.push(if n <= three.len() { char::from(DIGITS[(bits >> (18 - 6 * n)) as usize & 63]) } else { '=' });
            }
        }
        out
    }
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
