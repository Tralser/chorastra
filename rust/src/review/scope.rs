//! Which files an agent may change, as its project or its task say.

use std::path::Path;

use serde_json::{Value, json};

use crate::outcome::{Answer, Stop};
use crate::text::is_space;

/// A file out of reach, and the pattern that decides it.
pub struct Blocked {
    pub path: String,
    pub is_denied: bool,
    pub pattern: String,
}

impl Blocked {
    pub fn json(&self) -> Value {
        json!({"path": self.path, "reason": if self.is_denied { "denied_pattern" } else { "outside_allowed" }, "pattern": self.pattern})
    }
}

fn relative(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").to_owned()
}

/// Checked version of `normalize` matching `workcopy.normalize_patterns`.
pub fn normalize_checked<'a>(home: &Path, patterns: impl IntoIterator<Item = &'a str>) -> Answer<Vec<String>> {
    let mut out = Vec::new();
    for raw in patterns {
        if raw.contains('\0') {
            return Err(Stop::install(home, "scope_err_invalid_pattern", &[("pattern", raw)]));
        }
        let mut pattern = raw.trim_matches(is_space).replace('\\', "/");
        while let Some(rest) = pattern.strip_prefix("./") {
            pattern = rest.to_owned();
        }
        if pattern.is_empty() || pattern.starts_with('/') || pattern.split('/').any(|part| part == "..") {
            return Err(Stop::install(home, "scope_err_invalid_pattern", &[("pattern", raw)]));
        }
        if !out.contains(&pattern) {
            out.push(pattern);
        }
    }
    Ok(out)
}

/// Match a single `[seq]` / `[!seq]` character class matching Python `fnmatch.fnmatchcase`.
/// Returns `(matched, next_pattern_index)` when `pattern[start] == '['` has a closing `]`.
fn match_class(ch: char, pattern: &[char], start: usize) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negate = pattern.get(i) == Some(&'!');
    if negate {
        i += 1;
    }
    let body_start = i;
    if pattern.get(i) == Some(&']') {
        i += 1;
    }
    while i < pattern.len() && pattern[i] != ']' {
        i += 1;
    }
    if i >= pattern.len() {
        return None;
    }
    let end = i;
    let mut inside = false;
    let mut j = body_start;
    while j < end {
        if j + 2 < end && pattern[j + 1] == '-' {
            let (lo, hi) = (pattern[j], pattern[j + 2]);
            if lo <= ch && ch <= hi {
                inside = true;
            }
            j += 3;
        } else {
            if pattern[j] == ch {
                inside = true;
            }
            j += 1;
        }
    }
    Some((if negate { !inside } else { inside }, end + 1))
}

/// `*` matches any text (including `/`), `?` any character, and `[seq]`/`[!seq]` Python `fnmatch` classes.
fn fits(text: &[char], pattern: &[char]) -> bool {
    let (mut at, mut next, mut star) = (0, 0, None);
    while at < text.len() {
        match pattern.get(next) {
            Some('*') => {
                star = Some((next, at));
                next += 1;
            }
            Some('[') => {
                if let Some((ok, after)) = match_class(text[at], pattern, next) {
                    if ok {
                        (at, next) = (at + 1, after);
                    } else if let Some((from, taken)) = star {
                        star = Some((from, taken + 1));
                        (at, next) = (taken + 1, from + 1);
                    } else {
                        return false;
                    }
                } else if text[at] == '[' {
                    (at, next) = (at + 1, next + 1);
                } else if let Some((from, taken)) = star {
                    star = Some((from, taken + 1));
                    (at, next) = (taken + 1, from + 1);
                } else {
                    return false;
                }
            }
            Some(&ch) if ch == '?' || ch == text[at] => (at, next) = (at + 1, next + 1),
            _ => {
                let Some((from, taken)) = star else { return false };
                star = Some((from, taken + 1));
                (at, next) = (taken + 1, from + 1);
            }
        }
    }
    pattern[next..].iter().all(|&ch| ch == '*')
}

/// Case-insensitive glob match matching `workcopy._glob_match`.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let (path, pattern) = (path.to_lowercase(), pattern.to_lowercase());
    let chars = |text: &str| text.chars().collect::<Vec<_>>();
    let is_like = |pattern: &str| fits(&chars(&path), &chars(pattern));
    let folder = pattern.strip_suffix("/**");
    is_like(&pattern)
        || pattern.strip_prefix("**/").is_some_and(is_like)
        || folder.is_some_and(|folder| path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

fn covers(pattern: &str, path: &str) -> bool {
    glob_matches(pattern, path)
}

pub fn blocked<'a>(paths: impl IntoIterator<Item = &'a str>, allowed: &[String], denied: &[String]) -> Vec<Blocked> {
    let mut out = Vec::new();
    for path in paths {
        let own = relative(path);
        if let Some(pattern) = denied.iter().find(|pattern| covers(pattern, &own)) {
            out.push(Blocked { path: path.to_owned(), is_denied: true, pattern: pattern.clone() });
        } else if !allowed.is_empty() && !allowed.iter().any(|pattern| covers(pattern, &own)) {
            out.push(Blocked { path: path.to_owned(), is_denied: false, pattern: allowed.join(", ") });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_cover_files_and_folders() {
        for (pattern, path, expected) in [
            ("*.py", "src/a.PY", true),
            ("src/**", "src", true),
            ("src/**", "srcs/a", false),
            ("**/a.md", "a.md", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("*a*b", "xxaybzb", true),
            ("*a*b", "xxaybz", false),
            ("", "", true),
        ] {
            assert_eq!(covers(pattern, path), expected, "{pattern} {path}");
        }
        let home = Path::new(".");
        assert_eq!(normalize_checked(home, [" .\\src\\* ", "./src/*", "b"]), Ok(vec!["src/*".to_owned(), "b".to_owned()]));
        for wrong in ["", " ", "/a", "a/../b", "./", "a\0b"] {
            assert!(matches!(normalize_checked(home, [wrong]), Err(Stop::Refuse(_))), "{wrong}");
        }
        assert_eq!(normalize_checked(home, ["a[b]"]), Ok(vec!["a[b]".to_owned()]));
        assert!(covers("file[0-9].py", "file7.py"));
        assert!(!covers("file[0-9].py", "filea.py"));
        assert!(covers("file[!0-9].py", "filea.py"));
        assert!(covers("file[]a].py", "file].py"));
        assert!(covers("file[unclosed", "file[unclosed"));
    }
}
