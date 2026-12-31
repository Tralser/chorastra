//! Take secrets and personal folders out of a text before it leaves this computer.

use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::send::files::real;

const HIDDEN: &str = "[REDACTED]";
const SPACE: &str = r"\s\x1c-\x1f";

/// Every kind of secret with what goes in its place, in the order they are looked for.
static SECRETS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    let kinds = [
        r"-----BEGIN [^\r\n]*PRIVATE KEY",
        r"AKIA[0-9A-Z]{16}",
        r"gh[pousr]_[A-Za-z0-9]{30,}",
        r"sk-[A-Za-z0-9_-]{20,}",
        r"xox[bp]-",
        r"AIza[0-9A-Za-z_-]{30,}",
        r"xox[abprs]-[A-Za-z0-9-]{10,}",
        &format!(r"\bBearer[{SPACE}]+[A-Za-z0-9._~+/-]{{20,}}=*"),
        r"\beyJ[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}\b",
        r"\bnpm_[A-Za-z0-9]{20,}\b",
        r"\bhf_[A-Za-z0-9]{20,}\b",
    ];
    let names = "ap[iıİ][_-]?key|access[_-]?token|refresh[_-]?token|cl[iıİ]ent[_-]?secret|secret[_-]?key|password|passwd";
    let given = format!(r#"(?i)(\b(?:{names})[{SPACE}]*[:=][{SPACE}]*['"]?)([^{SPACE}'",;]{{8,}})(['"]?)"#);
    let known = |pattern: &str| Regex::new(pattern).expect("the patterns are checked by the tests");
    kinds.map(|kind| (known(kind), HIDDEN)).into_iter().chain([(known(&given), "${1}[REDACTED]${3}")]).collect()
});

/// The folders of any person, in the ways that the systems write them.
static FOLDERS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let end = format!(r#":*?"<>|{SPACE}'"#);
    let folders = [
        format!(r"[A-Za-z]:\\Users\\[^\\/{end}]+"),
        format!(r"[A-Za-z]:/Users/[^/{end}]+"),
        format!(r"/[a-z]/Users/[^/{end}]+"),
        r"/Users/[A-Za-z0-9._-]+".into(),
        r"/home/[A-Za-z0-9._-]+".into(),
    ];
    folders.map(|folder| Regex::new(&folder).expect("the patterns are checked by the tests")).into()
});

/// The first folders end at a character of their own. After the others there must be one of these, or nothing.
const FREE_END: usize = 3;

/// A text without the secrets inside, with the same lines. Nothing when some may be left.
pub fn without_secrets(text: &str) -> Option<String> {
    const TAKEN: &str = "[...]";
    let is_key = |line: &str| {
        let bare = line.trim_matches(|ch: char| ch.is_whitespace() || "\"',\\".contains(ch));
        bare.len() >= 16 && bare.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
    };
    let mut in_key = false;
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        if let Some(at) = line.find("-----BEGIN ").filter(|&at| line[at..].contains("PRIVATE KEY")) {
            in_key = true;
            out.push(format!("{}{TAKEN}", &line[..at]));
        } else if in_key && is_key(line) {
            out.push(String::new());
        } else {
            in_key = in_key && line.trim().is_empty();
            out.push(line.to_owned());
        }
    }
    let mut out = out.join("\n");
    for (kind, instead) in &*SECRETS {
        let instead = if *instead == HIDDEN { TAKEN } else { "${1}[...]${3}" };
        out = kind.replace_all(&out, instead).into_owned();
    }
    (!crate::send::files::has_secret(&out)).then_some(out)
}

fn ends(rest: &str) -> bool {
    rest.chars().next().is_none_or(|ch| crate::text::is_space(ch) || "/'\":;,)]".contains(ch))
}

/// It counts what it takes out.
pub struct Cleaner {
    own: Vec<(Regex, &'static str)>,
    pub secrets: usize,
    pub paths: usize,
}

impl Cleaner {
    /// Nothing when a folder cannot be told.
    pub fn new(home: &Path) -> Option<Self> {
        let mut own = Vec::new();
        for (folder, name) in [(home, "<CHORASTRA_HOME>"), (&std::env::home_dir()?, "<HOME>")] {
            for written in ways(folder)? {
                own.push((Regex::new(&any_case(&written)).ok()?, name));
            }
        }
        Some(Cleaner { own, secrets: 0, paths: 0 })
    }

    pub fn clean(&mut self, text: &str) -> String {
        let mut out = text.to_owned();
        for (kind, instead) in &*SECRETS {
            self.secrets += swap(&mut out, kind, instead, |_| true);
        }
        for (folder, instead) in &self.own {
            self.paths += swap(&mut out, folder, instead, |_| true);
        }
        for (at, folder) in FOLDERS.iter().enumerate() {
            self.paths += swap(&mut out, folder, "<HOME>", |rest| at < FREE_END || ends(rest));
        }
        out
    }
}

/// Put something in the place of what is found, if what comes after it allows it. Tells how many times.
fn swap(text: &mut String, wanted: &Regex, instead: &str, allowed: impl Fn(&str) -> bool) -> usize {
    let mut count = 0;
    let new = wanted.replace_all(text, |found: &Captures| {
        let whole = found.get_match();
        if !allowed(&text[whole.end()..]) {
            return whole.as_str().to_owned();
        }
        count += 1;
        let mut out = String::new();
        found.expand(instead, &mut out);
        out
    });
    if count > 0 {
        *text = new.into_owned();
    }
    count
}

/// How a folder can be written, the longest first.
fn ways(folder: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let abs = std::path::absolute(folder).ok()?;
    let resolved = real(folder).unwrap_or_else(|| abs.clone());
    for folder in [abs, resolved] {
        let Some(folder) = folder.to_str() else { continue };
        let slashed = folder.replace('\\', "/");
        if let Some((drive, rest)) = slashed.split_once(':').filter(|(drive, _)| drive.len() == 1) {
            out.push(format!("/{}{rest}", drive));
        }
        out.extend([folder.to_owned(), slashed]);
    }
    out.retain(|written| written.chars().count() >= 4);
    out.sort_by_key(|written| (std::cmp::Reverse(written.chars().count()), written.clone()));
    out.dedup();
    Some(out)
}

/// The dotless `i` and the dotted capital count as the same letter.
fn any_case(text: &str) -> String {
    format!("(?i){}", regex::escape(text).replace(['i', 'I'], "[iıİ]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_lines_without_its_secrets() {
        let kind = "PRIVATE KEY";
        let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC";
        let text =
            format!("a\nkey = \"-----BEGIN RSA {kind}-----\n{key}\n{key}\n-----END RSA {kind}-----\npassword = 'correcthorse'\nb = 1");
        let clean = without_secrets(&text).unwrap();
        assert!(!clean.contains("MII") && clean.contains("a\nkey = \"[...]") && clean.ends_with("password = '[...]'\nb = 1"), "{clean}");
        assert_eq!(clean.lines().count(), text.lines().count());
        assert_eq!(without_secrets("nothing here").as_deref(), Some("nothing here"));
    }

    #[test]
    fn secrets_and_folders_are_taken_out() {
        let mut cleaner = Cleaner { own: vec![(Regex::new(&any_case(r"C:\Data.i")).unwrap(), "<CHORASTRA_HOME>")], secrets: 0, paths: 0 };
        let long = "a1".repeat(20);
        for (text, clean) in [
            (format!("x ghp_{long}!"), "x [REDACTED]!"),
            (format!("Authorization: Bearer {long}=="), "Authorization: [REDACTED]"),
            (format!("eyJ{long}.{long}.{long}"), "[REDACTED]"),
            ("API_KEY = 'hunter2hunter2', PassWord:short".into(), "API_KEY = '[REDACTED]', PassWord:short"),
            (format!("password=sk-{long}"), "password=[REDACTED]"),
            (r"c:\data.İ\x and C:\Datax".into(), r"<CHORASTRA_HOME>\x and C:\Datax"),
            (r"D:\Users\ana\x, d:/Users/ana b, /c/Users/ana".into(), r"<HOME>\x, <HOME> b, <HOME>"),
            ("/home/ana/x /home/ana. /home/ana! /Users/a-b)".into(), "<HOME>/x <HOME> /home/ana! <HOME>)"),
        ] {
            assert_eq!(cleaner.clean(&text), clean, "{text}");
        }
        assert_eq!((cleaner.secrets, cleaner.paths), (6, 7));
        assert_eq!(cleaner.clean(""), "");
    }
}
