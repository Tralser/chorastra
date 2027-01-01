//! The differences that Git shows, file by file and block by block.

use std::sync::LazyLock;

use regex::bytes::{Captures, Regex};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Status {
    Added,
    Deleted,
    Modified,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Added => "added",
            Status::Deleted => "deleted",
            Status::Modified => "modified",
        }
    }
}

pub struct Hunk {
    pub id: i64,
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub header: String,
    /// Each line after its sign: `+`, `-`, a space, or `\` for the note about the last end of line.
    pub lines: Vec<(u8, Vec<u8>)>,
}

impl Hunk {
    pub fn count(&self, sign: u8) -> usize {
        self.lines.iter().filter(|line| line.0 == sign).count()
    }
}

pub struct File {
    pub path: String,
    pub status: Status,
    pub is_binary: bool,
    pub is_link: bool,
    /// Another repository inside this one.
    pub is_module: bool,
    /// Whether it can be run from now on, when that changes.
    pub runs: Option<bool>,
    pub hunks: Vec<Hunk>,
}

impl File {
    pub fn count(&self, sign: u8) -> usize {
        self.hunks.iter().map(|hunk| hunk.count(sign)).sum()
    }

    fn mode(&mut self, line: &[u8]) {
        self.is_link |= line.ends_with(b" 120000");
        self.is_module |= line.ends_with(b" 160000");
        if line.starts_with(b"new ") {
            self.runs = Some(line.ends_with(b" 100755")).filter(|runs| *runs || line.starts_with(b"new mode 100644"));
        }
    }

    pub fn json(&self) -> Value {
        let lines = |hunk: &Hunk| -> Vec<Value> {
            hunk.lines.iter().map(|(sign, text)| json!([char::from(*sign).to_string(), shown(text)])).collect()
        };
        let hunk = |hunk: &Hunk| {
            json!({"id": hunk.id, "old_start": hunk.old_start, "old_count": hunk.old_count, "new_start": hunk.new_start, "new_count": hunk.new_count,
                   "header": hunk.header, "lines": lines(hunk)})
        };
        json!({"path": self.path, "status": self.status.name(), "binary": self.is_binary, "symlink": self.is_link, "plus": self.count(b'+'),
               "minus": self.count(b'-'), "hunks": self.hunks.iter().map(hunk).collect::<Vec<_>>()})
    }
}

pub fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}

/// A name as it is on disk. Git quotes the ones with odd characters.
fn name(text: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(text).ok()?;
    let Some(quoted) = text.strip_prefix('"').and_then(|text| text.strip_suffix('"')) else { return Some(text.to_owned()) };
    let (mut out, mut chars) = (String::new(), quoted.chars());
    while let Some(ch) = chars.next() {
        out.push(match ch {
            '\\' => match chars.next()? {
                'a' => '\u{7}',
                'b' => '\u{8}',
                't' => '\t',
                'n' => '\n',
                'v' => '\u{b}',
                'f' => '\u{c}',
                'r' => '\r',
                first @ '0'..='7' => {
                    let code =
                        [first, chars.next()?, chars.next()?].iter().try_fold(0, |code, digit| Some(code * 8 + digit.to_digit(8)?))?;
                    char::from_u32(code)?
                }
                other => other,
            },
            _ => ch,
        });
    }
    Some(out)
}

/// The changed files in the order of their names. Nothing when a name is not text.
pub fn parse(diff: &[u8]) -> Option<Vec<File>> {
    static HUNK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^@@ -([0-9]+)(?:,([0-9]+))? \+([0-9]+)(?:,([0-9]+))? @@").expect("the pattern is checked by the tests")
    });
    let mut files: Vec<File> = Vec::new();
    let mut in_hunk = false;
    for line in diff.split(|&byte| byte == b'\n') {
        if let Some(names) = line.strip_prefix(b"diff --git ") {
            // Without renames both halves name the same file.
            let path = name(names.get(names.len() / 2 + 1..)?)?;
            let path = path.strip_prefix("b/").map_or(path.clone(), str::to_owned);
            files.push(File {
                path,
                status: Status::Modified,
                is_binary: false,
                is_link: false,
                is_module: false,
                runs: None,
                hunks: Vec::new(),
            });
            in_hunk = false;
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if in_hunk && let [sign @ (b'+' | b'-' | b' '), text @ ..] = line {
            file.hunks.last_mut()?.lines.push((*sign, text.to_vec()));
        } else if in_hunk && line.starts_with(b"\\") {
            file.hunks.last_mut()?.lines.push((b'\\', line.to_vec()));
        } else if line.starts_with(b"new file mode ") {
            file.status = Status::Added;
            file.mode(line);
        } else if line.starts_with(b"deleted file mode ") {
            file.status = Status::Deleted;
            file.mode(line);
        } else if [b"old mode ".as_slice(), b"new mode ", b"index "].iter().any(|start| line.starts_with(start)) {
            file.mode(line);
        } else if line.starts_with(b"Binary files ") && line.ends_with(b" differ") {
            file.is_binary = true;
        } else if line.starts_with(b"@@ ") {
            let Some(found) = HUNK.captures(line) else { continue };
            let number =
                |found: &Captures, n| found.get(n).map_or(Some(1), |digits| std::str::from_utf8(digits.as_bytes()).ok()?.parse().ok());
            file.hunks.push(Hunk {
                id: file.hunks.len() as i64,
                old_start: number(&found, 1)?,
                old_count: number(&found, 2)?,
                new_start: number(&found, 3)?,
                new_count: number(&found, 4)?,
                header: shown(line),
                lines: Vec::new(),
            });
            in_hunk = true;
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_as_they_are_on_disk() {
        let read = |text: &str| name(text.as_bytes());
        assert_eq!(read("b/two words").as_deref(), Some("b/two words"));
        assert_eq!(read(r#""b/a\"\\\t\001ñ""#).as_deref(), Some("b/a\"\\\t\u{1}ñ"));
        assert_eq!((read("\"").as_deref(), name(b"b/\xff")), (Some("\""), None));
    }

    #[test]
    fn a_file_that_can_be_run_is_known() {
        let text = "diff --git a/a b/a\nold mode 100644\nnew mode 100755\ndiff --git a/b b/b\nold mode 100755\nnew mode 100644\n\
                    diff --git a/c b/c\nnew file mode 100755\nindex 0..1\ndiff --git a/d b/d\nnew file mode 100644\nindex 0..1\n\
                    diff --git a/e b/e\nindex 1..2 100755\n";
        let files = parse(text.as_bytes()).unwrap();
        assert_eq!(files.iter().map(|file| file.runs).collect::<Vec<_>>(), [Some(true), Some(false), Some(true), None, None]);
    }

    #[test]
    fn a_difference_is_read_whole() {
        let text = "diff --git a/x b/y b/x b/y\nindex 1..2 100644\n--- a/x b/y\t\n+++ b/x b/y\t\n@@ -1 +1,2 @@ fn a()\n-a\n+--- b\n+c\r\n\\ No newline\n@@ -9,0 +11 @@\n+z\n\
                    diff --git a/l b/l\nnew file mode 120000\nindex 0..1\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+x\n\
                    diff --git a/b b/b\ndeleted file mode 100644\nindex 1..0\nBinary files a/b and /dev/null differ\n";
        let files = parse(text.as_bytes()).unwrap();
        assert_eq!(
            files.iter().map(|file| (file.path.as_str(), file.status)).collect::<Vec<_>>(),
            [("b", Status::Deleted), ("l", Status::Added), ("x b/y", Status::Modified)]
        );
        assert!(files[0].is_binary && files[1].is_link && !files[2].is_link);
        let hunk = &files[2].hunks[0];
        assert_eq!((hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count, hunk.lines.len()), (1, 1, 1, 2, 4));
        assert_eq!((files[2].count(b'+'), files[2].count(b'-'), files[2].hunks[1].old_count), (3, 1, 0));
    }
}
