//! The files that a project knows.

use std::io;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::disk;

pub const FILE_MAX: usize = 512 * 1024;
const KINDS: [&str; 13] = ["md", "txt", "py", "json", "csv", "toml", "yaml", "yml", "html", "js", "ts", "css", "sql"];

/// Whether a project can know a file, by the end of its name.
pub fn is_known_kind(name: &str) -> bool {
    Path::new(name).extension().and_then(|kind| kind.to_str()).is_some_and(|kind| KINDS.contains(&kind.to_lowercase().as_str()))
}

/// Whether a file may hold credentials, by its name.
pub fn is_private_name(name: &str) -> bool {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        let parts = r"^\.env|^[iıİ]d_(rsa|ed25519|ecdsa)|credent[iıİ]al|secret|token|password|passwd|\.pem$|\.key$|auth\.json$|\.netrc$|\.npmrc$|\.pyp[iıİ]rc$";
        Regex::new(&format!("(?i){parts}")).expect("the pattern is checked by the tests")
    });
    PRIVATE.is_match(name)
}

/// A small text without anything strange.
pub fn as_text(content: &[u8]) -> Option<&str> {
    let is_sound = !content.is_empty() && content.len() <= FILE_MAX && !content.contains(&0);
    std::str::from_utf8(content).ok().filter(|_| is_sound)
}

/// Save a file with its name, or with a number when another one has it.
pub fn keep(folder: &Path, name: &str, content: &[u8]) -> io::Result<String> {
    let (stem, end) = name.rsplit_once('.').unwrap_or((name, ""));
    let mut free = name.to_owned();
    let mut number = 1;
    loop {
        let path = folder.join(&free);
        if !path.exists() {
            disk::replace(&path, content)?;
            return Ok(free);
        }
        if path.is_file() && std::fs::read(&path)? == content {
            return Ok(free);
        }
        number += 1;
        free = format!("{stem}-{number}.{end}");
    }
}

/// All of them, by name.
pub fn list(folder: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten() {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| io::ErrorKind::InvalidData)?;
        if entry.file_type()?.is_file() && !name.starts_with('.') {
            out.push((name, std::fs::read(entry.path())?));
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_by_their_names() {
        assert!(["a.md", "b.C.PY", "año.Yml"].into_iter().all(is_known_kind));
        assert!(!["md", ".md", "a.", "a.exe"].into_iter().any(is_known_kind));
        assert!(
            [".env.md", "ID_rsa", "my-Secrets.md", "CREDENTİALS.txt", "x.key", "auth.json", "a.npmrc"].into_iter().all(is_private_name)
        );
        assert!(!["env.md", "x.key.md", "an_id_rsa.txt", "author.json"].into_iter().any(is_private_name));
    }
}
