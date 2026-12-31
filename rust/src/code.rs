//! The functions and classes of a file, in the languages that mark their blocks with braces, and in Python. It reads just
//! enough of each language to tell the code from its texts and comments, and to find where a block ends.

use std::sync::LazyLock;

use regex::Regex;

use crate::source::{self, Definition};
use crate::text::{first, is_space};

/// What a language calls its parts, and how it writes what is not code.
struct Language {
    endings: &'static [&'static str],
    /// Each one names a part with `name`, and with `kind` when it has others inside.
    parts: &'static str,
    /// A comment that goes to the end of its line.
    comment: &'static str,
    /// The signs around a text, besides `"`.
    quotes: &'static str,
    /// A statement can end with its line.
    ends_with_line: bool,
}

const LANGUAGES: [Language; 5] = [
    Language {
        endings: &["rs"],
        parts: concat!(
            r#"^[ \t]*(?:pub(?:\([^)\n]*\))?[ \t]+)?(?:(?:default|const|async|unsafe|extern(?:[ \t]+"[^"\n]*")?)[ \t]+)*"#,
            r"(?:fn[ \t]+(?P<name>\w+)|(?P<kind>struct|enum|trait|union|mod)[ \t]+(?P<name2>\w+)|macro_rules![ \t]*(?P<name3>\w+))",
            r"|^[ \t]*(?:unsafe[ \t]+)?(?P<kind2>impl)(?:<[^{;]*?>)?[ \t]+(?:[^{;]*?[ \t]for[ \t]+)?&?(?P<name4>\w+)",
        ),
        comment: "//",
        quotes: "",
        ends_with_line: false,
    },
    Language {
        endings: &["js", "mjs", "cjs", "jsx", "ts", "tsx", "mts", "vue", "svelte"],
        parts: concat!(
            r"^[ \t]*(?:export[ \t]+)?(?:(?:default|declare|abstract|async)[ \t]+)*",
            r"(?:function\*?[ \t]+(?P<name>[\w$]+)|(?P<kind>class|interface|enum|namespace)[ \t]+(?P<name2>[\w$]+)",
            r"|(?:const|let|var)[ \t]+(?P<name3>[\w$]+)[^=\n]*=[ \t]*(?:async[ \t]*)?(?:function\b|\([^\n]*=>|[\w$]+[ \t]*=>|\([^)\n]*$))",
            r"|^[ \t]+(?:(?:static|async|get|set|public|private|protected|readonly|override)[ \t]+)*[*#]?(?P<name4>[\w$]+)\([^;\n]*\)[^;=\n]*\{[ \t]*$",
        ),
        comment: "//",
        quotes: "'`",
        ends_with_line: true,
    },
    Language {
        endings: &["go"],
        parts: r"^func[ \t]+(?:\([^)\n]*\)[ \t]*)?(?P<name>\w+)|^(?P<kind>type)[ \t]+(?P<name2>\w+)",
        comment: "//",
        quotes: "`'",
        ends_with_line: true,
    },
    Language {
        endings: &["java", "cs", "kt", "kts", "swift", "c", "h", "cc", "cpp", "hpp", "cxx", "php", "dart", "scala"],
        parts: concat!(
            r"^[ \t]*(?:[\w@]+[ \t]+)*?(?P<kind>class|interface|enum|struct|record|trait|object|protocol|extension|namespace)[ \t]+(?P<name>\w+)",
            r"|^[ \t]*(?:[\w@]+[ \t]+)*?(?:fun|func|function)[ \t]+(?:\w+\.)?(?P<name2>\w+)",
            r"|^[ \t]*(?:[\w:<>,\[\]*&~?@.]+[ \t]+)*[*&]*(?:\w+::)*(?P<name3>~?\w+)[ \t]*\([^;{}]*\)[^;{}=()]*\{",
        ),
        comment: "//",
        quotes: "'",
        ends_with_line: true,
    },
    Language {
        endings: &["ps1", "psm1", "sh", "bash"],
        parts: r"^[ \t]*(?:(?i:function|filter)[ \t]+(?P<name>[\w:-]+)|(?P<name2>[\w-]+)[ \t]*\(\)[ \t]*\{)",
        comment: "#",
        quotes: "'",
        ends_with_line: true,
    },
];

/// Words that come before brackets and are not the name of anything.
const NOT_NAMES: [&str; 20] = [
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "return",
    "else",
    "new",
    "using",
    "lock",
    "foreach",
    "function",
    "do",
    "try",
    "when",
    "match",
    "sizeof",
    "throw",
    "await",
    "synchronized",
];

/// Whether the parts of a file can be told, by its name.
pub fn is_known(path: &str) -> bool {
    ending(path) == "py" || language(path).is_some()
}

fn ending(path: &str) -> String {
    path.rsplit_once('.').map(|(_, ending)| ending.to_lowercase()).unwrap_or_default()
}

fn language(path: &str) -> Option<usize> {
    let ending = ending(path);
    LANGUAGES.iter().position(|language| language.endings.contains(&ending.as_str()))
}

/// Every function and class of a file, in its order. None for a language that is not known. Its lines end with `\n`.
pub fn definitions<'a>(path: &str, text: &'a str) -> Vec<Definition<'a>> {
    if ending(path) == "py" {
        return source::definitions(text);
    }
    language(path).map(|at| found(at, text).into_iter().map(|(_, one)| one).collect()).unwrap_or_default()
}

/// The parts at the top level of a file as the map shows them: the name with its lines, and what is inside.
pub fn outline(path: &str, text: &str) -> Vec<String> {
    let Some(at) = language(path) else { return Vec::new() };
    let all = found(at, text);
    let mut out = Vec::new();
    let mut end = 0;
    for (n, (kind, one)) in all.iter().enumerate().filter(|(_, (_, one))| one.name != "tests") {
        if one.first_line <= end {
            continue;
        }
        end = one.last_line;
        let lines = format!("{}:{}-{}", one.name, one.first_line, one.last_line);
        let Some(kind) = kind else {
            out.push(lines);
            continue;
        };
        let inside: Vec<&str> = all[n + 1..].iter().take_while(|(_, inner)| inner.first_line <= end).map(|(_, inner)| inner.name).collect();
        out.push(if inside.is_empty() { format!("{kind} {lines}") } else { format!("{kind} {lines} [{}]", inside.join(" ")) });
    }
    out
}

fn found(at: usize, text: &str) -> Vec<(Option<&'static str>, Definition<'_>)> {
    static PARTS: LazyLock<[Regex; 5]> = LazyLock::new(|| {
        LANGUAGES.map(|language| Regex::new(&format!("(?m){}", language.parts)).expect("the pattern is checked by the tests"))
    });
    let language = &LANGUAGES[at];
    let code = without_texts(language, text);
    let starts: Vec<usize> = std::iter::once(0).chain(code.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let line_of = |at: usize| starts.partition_point(|start| *start <= at);
    let mut out: Vec<(Option<&'static str>, Definition)> = Vec::new();
    let mut hidden = 0;
    for part in PARTS[at].captures_iter(&code) {
        let named = |names: &[&str]| names.iter().find_map(|name| part.name(name));
        let Some(name) = named(&["name", "name2", "name3", "name4"]).filter(|name| !NOT_NAMES.contains(&name.as_str())) else { continue };
        let kind =
            ["kind", "kind2"].iter().filter(|kind| PARTS[at].capture_names().any(|own| own == Some(kind))).find_map(|kind| part.name(kind));
        let kind = kind.and_then(|kind| KINDS.into_iter().find(|known| *known == kind.as_str()));
        let from = line_of(name.start());
        let last = end(language, &code, name.end());
        // It only says that the module is in another file.
        if kind == Some("mod") && code.as_bytes().get(last) == Some(&b';') {
            continue;
        }
        let to = line_of(last).max(from);
        // The tests that a file has inside say nothing about what it does.
        if kind == Some("mod") && name.as_str() == "tests" {
            hidden = to;
        }
        if from <= hidden {
            continue;
        }
        let (first_line, purpose) = above(text, &starts, from, language.comment);
        out.push((kind, Definition { name: &text[name.range()], first_line, last_line: to, purpose }));
    }
    out
}

const KINDS: [&str; 17] = [
    "struct",
    "enum",
    "trait",
    "union",
    "mod",
    "impl",
    "class",
    "interface",
    "namespace",
    "type",
    "record",
    "object",
    "protocol",
    "extension",
    "function",
    "module",
    "package",
];

/// Where the comments and marks right above a line start, and the first line that says something in them.
fn above(text: &str, starts: &[usize], line: usize, comment: &str) -> (usize, String) {
    let said = |line: usize| text[starts[line - 1]..].lines().next().unwrap_or_default().trim_matches(is_space);
    // What a file says about itself at its start is not about what comes next.
    let is_about = |said: &str| {
        let is_open = ["#[", "@", "/*", "* ", "*/"].iter().any(|mark| said.starts_with(mark)) || said.starts_with(comment) || said == "*";
        is_open && !said.starts_with("//!")
    };
    let mut from = line;
    while from > 1 && is_about(said(from - 1)) {
        from -= 1;
    }
    let bare = |line: usize| said(line).trim_start_matches(['/', '*', '#', '!']).trim_end_matches("*/").trim_matches(is_space);
    let is_mark = |line: usize| said(line).starts_with("#[") || said(line).starts_with('@');
    let purpose = (from..line).filter(|line| !is_mark(*line)).map(bare).find(|said| !said.is_empty()).unwrap_or_default();
    (from, first(purpose, 200).to_owned())
}

/// Where a part ends: with its block, or with its statement when it has none.
fn end(language: &Language, code: &str, from: usize) -> usize {
    let code = code.as_bytes();
    let (mut depth, mut blocks, mut last) = (0_usize, 0_usize, b' ');
    for (at, &sign) in code.iter().enumerate().skip(from) {
        match sign {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'{' if depth == 0 => blocks += 1,
            b'}' if depth == 0 => {
                blocks = blocks.saturating_sub(1);
                if blocks == 0 {
                    return at;
                }
            }
            b';' if depth == 0 && blocks == 0 => return at,
            b'\n' if language.ends_with_line && depth == 0 && blocks == 0 && !b"=,&|+?:>(".contains(&last) => {
                let next = code[at..].trim_ascii_start();
                if !["{", ":", "=", ".", "throws", "where", "extends", "implements"].iter().any(|word| next.starts_with(word.as_bytes())) {
                    return at.saturating_sub(1).max(from);
                }
            }
            _ => {}
        }
        // Inside brackets a block can be an argument, and it must not close the one around it.
        if !sign.is_ascii_whitespace() {
            last = sign;
        }
    }
    code.len().saturating_sub(1)
}

/// The same text with spaces in the place of comments and of what is written between quotes, so that only the code is left.
fn without_texts(language: &Language, text: &str) -> String {
    let raw = text.as_bytes();
    let mut out = raw.to_vec();
    let hide = |out: &mut Vec<u8>, from: usize, to: usize| {
        out[from..to].iter_mut().filter(|byte| **byte != b'\n').for_each(|byte| *byte = b' ');
    };
    let is_rust = language.endings[0] == "rs";
    let is_script = language.quotes.contains('`') && language.ends_with_line && language.endings[0] != "go";
    let (mut at, mut before) = (0, b'\n');
    while at < raw.len() {
        let (sign, rest) = (raw[at], &raw[at..]);
        let is_loose = !(before.is_ascii_alphanumeric() || before == b'_');
        if rest.starts_with(language.comment.as_bytes()) && (language.comment != "#" || before != b'$' && is_loose) {
            let to = at + rest.iter().position(|byte| *byte == b'\n').unwrap_or(rest.len());
            hide(&mut out, at, to);
            at = to;
            continue;
        }
        if language.comment == "//" && rest.starts_with(b"/*") {
            let to = text[at + 2..].find("*/").map_or(raw.len(), |end| at + 2 + end + 2);
            hide(&mut out, at, to);
            at = to;
            continue;
        }
        if is_rust && sign == b'r' && is_loose_text(rest) && (is_loose || before == b'b') {
            let marks = rest[1..].iter().take_while(|byte| **byte == b'#').count();
            let close = format!("\"{}", "#".repeat(marks));
            let start = at + 2 + marks;
            let to = text[start..].find(&close).map_or(raw.len(), |end| start + end + close.len());
            hide(&mut out, start, to.saturating_sub(close.len()).max(start));
            (at, before) = (to, b'"');
            continue;
        }
        let is_letter = is_rust && sign == b'\'' && letter(text, at).is_some();
        // In a script, a bar after a sign opens a pattern.
        let is_pattern = is_script && sign == b'/' && b"(,=:[!&|?{};\n>+-*%".contains(&before);
        if sign == b'"' || language.quotes.as_bytes().contains(&sign) || is_letter || is_pattern {
            let has_lines = sign == b'`' || is_rust || language.comment == "#";
            let escapes = !(language.endings[0] == "go" && sign == b'`' || language.comment == "#" && sign == b'\'');
            let (mut to, mut in_class) = (at + 1, false);
            while to < raw.len() {
                match raw[to] {
                    b'\\' if escapes => to += 1,
                    b'\n' if !has_lines => break,
                    b'[' if is_pattern => in_class = true,
                    b']' if is_pattern => in_class = false,
                    byte if byte == sign && !in_class => break,
                    _ => {}
                }
                to += 1;
            }
            let to = to.min(raw.len());
            hide(&mut out, at + 1, to);
            (at, before) = (to + 1, b'"');
            continue;
        }
        if !matches!(sign, b' ' | b'\t' | b'\r') {
            before = sign;
        }
        at += 1;
    }
    // A sign that takes several bytes is never cut: it goes whole, or stays whole.
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// A text of Rust without escapes: `r"` or `r#"`.
fn is_loose_text(rest: &[u8]) -> bool {
    rest[1..].iter().find(|byte| **byte != b'#') == Some(&b'"')
}

/// A letter between quotes, which is not the name of a lifetime.
fn letter(text: &str, at: usize) -> Option<()> {
    let mut signs = text[at + 1..].chars();
    match signs.next()? {
        '\\' => Some(()),
        _ => signs.next().filter(|sign| *sign == '\'').map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(path: &str, text: &str) -> Vec<String> {
        definitions(path, text)
            .into_iter()
            .map(|one| format!("{}:{}-{} {}", one.name, one.first_line, one.last_line, one.purpose).trim_end().to_owned())
            .collect()
    }

    #[test]
    fn rust_has_functions_and_types() {
        let text = r##"//! About it.
/// What a "thing" { is.
#[derive(Debug)]
pub struct Thing<'a> {
    name: &'a str,
}

struct Small(char);

impl<'a> Thing<'a> {
    /// Says it.
    pub(crate) const fn say(&self) -> char {
        if self.name == "}" { '}' } else { '\'' }
    }
}

impl<T: Into<String>> From<T> for Small {
    fn from(_: T) -> Self { Self(r#"}"{"#.len() as u8 as char) }
}

fn many(
    a: [u8; 2],
) -> bool
where
    u8: Copy,
{
    /* } */ true // }
}

#[cfg(test)]
mod tests {
    fn hidden() {}
}
"##;
        assert_eq!(
            told("a.rs", text),
            [
                "Thing:2-6 What a \"thing\" { is.",
                "Small:8-8",
                "Thing:10-15",
                "say:11-14 Says it.",
                "Small:17-19",
                "from:18-18",
                "many:21-28"
            ]
        );
        assert_eq!(
            outline("a.rs", text),
            ["struct Thing:2-6", "struct Small:8-8", "impl Thing:10-15 [say]", "impl Small:17-19 [from]", "many:21-28"]
        );
    }

    #[test]
    fn scripts_have_functions_and_classes() {
        let text = "// Adds.\nexport async function add(a, {b} = {}) {\n  return `}${a}{` + /[/}\"]{/.test(b);\n}\n\
            const twice = (x) => x * 2\nconst long = async (x) => {\n  if (x) { return '}' }\n}\nconst value = 3\n\
            /**\n * A box.\n */\nexport default class Box extends Base {\n  static of(x) {\n    for (const y of x) {\n    }\n  }\n}\n\
            interface Shape { x: number }\n";
        assert_eq!(told("a.ts", text), ["add:1-4 Adds.", "twice:5-5", "long:6-8", "Box:10-18 A box.", "of:14-17", "Shape:19-19"]);
    }

    #[test]
    fn other_languages_are_read_too() {
        assert_eq!(
            told("a.go", "// Run it.\nfunc (s *Server) Run(a int) error {\n\treturn nil\n}\ntype Age int\ntype Box struct {\n\tx int\n}\n"),
            ["Run:1-4 Run it.", "Age:5-5", "Box:6-8"]
        );
        assert_eq!(
            told(
                "A.java",
                "public final class A {\n  @Override\n  public int go(List<String> a) throws X {\n    if (a) { return 1; }\n    return '}';\n  }\n}\n"
            ),
            ["A:1-7", "go:2-6"]
        );
        assert_eq!(told("a.c", "int x = 2;\nstatic char *name(int a,\n    int b)\n{\n  while (a) { b(); }\n}\n"), ["name:2-6"]);
        assert_eq!(told("a.ps1", "function Get-It($a) { # }\n  $a.Count\n}\n"), ["Get-It:1-3"]);
        assert_eq!(told("a.sh", "go() {\n  echo \"}\" $#\n}\n"), ["go:1-3"]);
        assert_eq!(told("a.kt", "data class P(val x: Int)\nfun P.area(): Int = x\n"), ["P:1-1", "area:2-2"]);
        assert!(told("a.txt", "fn a() {}").is_empty() && told("a.rs", "").is_empty() && told("a.rs", "fn a(").len() == 1);
        assert_eq!(told("a.py", "def f():\n    pass\n"), ["f:1-2"]);
    }
}
