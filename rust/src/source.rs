//! An outline of Python code: what a file says about itself and the functions and classes at its top level. It reads
//! just enough of the language to find them, and notices the usual mistakes that keep a file from compiling.

use crate::text::expand_tabs;
use crate::unicode_tables::{MARKS, contains};

/// What a file declares.
#[derive(Debug, PartialEq)]
pub enum Outline {
    Broken,
    Of { purpose: String, symbols: Vec<String> },
}

/// A function or a class, wherever it is.
pub struct Definition<'a> {
    pub name: &'a str,
    /// The line of its first decorator, if it has any.
    pub first_line: usize,
    pub last_line: usize,
    /// The first line of the text that explains it.
    pub purpose: String,
}

/// A statement with all the lines it takes, up to the colon that opens a block if it has one.
struct Statement {
    indent: usize,
    first_line: usize,
    last_line: usize,
    start: usize,
    opens: bool,
    /// What follows its first colon outside brackets.
    body: usize,
}

/// Why the reading stopped.
enum Stop {
    /// The file does not compile.
    Broken,
    /// It may be right, but it has something that is not read here.
    Unknown,
}

const PREFIXES: [&str; 11] = ["r", "u", "b", "f", "t", "br", "rb", "fr", "rf", "tr", "rt"];
/// The words of the language, which may come next to a name.
const KEYWORDS: [&str; 39] = [
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else",
    "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "lazy", "match", "nonlocal", "not", "or", "pass",
    "raise", "return", "try", "type", "while", "with", "yield",
];

/// The outline of a file. Nothing when only the engine can tell.
pub fn outline(text: &str) -> Option<Outline> {
    let mut reader = Reader { text, at: 0, line: 1 };
    let statements = match reader.statements() {
        Ok(statements) => statements,
        Err(Stop::Broken) => return Some(Outline::Broken),
        Err(Stop::Unknown) => return None,
    };
    let purpose = match statements.first().map(|first| opening_text(text, first.start)) {
        Some(Ok(purpose)) => purpose,
        Some(Err(Stop::Broken)) => return Some(Outline::Broken),
        Some(Err(Stop::Unknown)) => return None,
        None => String::new(),
    };
    let mut symbols = Vec::new();
    for (n, statement) in statements.iter().enumerate().filter(|(_, statement)| statement.indent == 0) {
        let Some((kind, name)) = definition(&text[statement.start..]) else { continue };
        if !name.is_ascii() {
            return None; // such names have several spellings
        }
        let body: Vec<&Statement> = statements[n + 1..].iter().take_while(|inner| inner.indent > 0).collect();
        let last_line = body.last().map_or(statement.last_line, |last| last.last_line);
        let lines = format!("{name}:{}-{last_line}", statement.first_line);
        if kind != "class" {
            symbols.push(lines);
            continue;
        }
        let depth = body.first().map_or(0, |first| first.indent);
        let methods: Vec<&str> = body
            .iter()
            .filter(|inner| inner.indent == depth)
            .filter_map(|inner| definition(&text[inner.start..]).filter(|(kind, _)| *kind == "def"))
            .map(|(_, name)| name)
            .filter(|name| !name.starts_with("__") || *name == "__init__")
            .collect();
        if methods.iter().any(|name| !name.is_ascii()) {
            return None;
        }
        symbols.push(if methods.is_empty() { format!("class {lines}") } else { format!("class {lines} [{}]", methods.join(" ")) });
    }
    Some(Outline::Of { purpose, symbols })
}

/// Every function and class of a file. Inside, nothing when it does not compile. Outside, when only the engine can tell.
pub fn definitions(text: &str) -> Option<Option<Vec<Definition<'_>>>> {
    let statements = match (Reader { text, at: 0, line: 1 }).statements() {
        Ok(statements) => statements,
        Err(Stop::Broken) => return Some(None),
        Err(Stop::Unknown) => return None,
    };
    let mut out = Vec::new();
    for (n, statement) in statements.iter().enumerate() {
        let Some((_, name)) = definition(&text[statement.start..]) else { continue };
        if !name.is_ascii() {
            return None; // such names have several spellings
        }
        let body = statements[n + 1..].iter().take_while(|inner| inner.indent > statement.indent);
        let decorators = statements[..n].iter().rev().take_while(|before| text[before.start..].starts_with('@'));
        let opening = if statement.opens { statements.get(n + 1)?.start } else { statement.body };
        let purpose = match opening_text(text, opening) {
            Ok(purpose) => purpose,
            Err(Stop::Broken) => return Some(None),
            Err(Stop::Unknown) => return None,
        };
        out.push(Definition {
            name,
            first_line: decorators.last().map_or(statement.first_line, |first| first.first_line),
            last_line: body.last().map_or(statement.last_line, |last| last.last_line),
            purpose: first_line(&purpose),
        });
    }
    Some(Some(out))
}

/// The first line that says something in a text whose other lines carry the indent of the code.
fn first_line(text: &str) -> String {
    let text = expand_tabs(text, 8);
    let lines: Vec<&str> = text.split('\n').collect();
    let first = lines[0].trim_start_matches(' ');
    if !first.is_empty() {
        return first.to_owned();
    }
    let indent = |line: &&str| line.len() - line.trim_start_matches(' ').len();
    let margin = lines[1..].iter().filter(|line| indent(line) < line.len()).map(indent).min().unwrap_or(0);
    lines[1..].iter().find_map(|line| line.get(margin..).filter(|line| !line.is_empty())).unwrap_or_default().to_owned()
}

/// Whether a statement defines a function or a class, and its name.
fn definition(statement: &str) -> Option<(&'static str, &str)> {
    let word = |text: &str| text.find(|ch| !is_word(ch)).unwrap_or(text.len());
    let next = |text: &'_ str| text.len() - text.trim_start_matches([' ', '\t', '\u{c}']).len();
    let (mut at, mut kind) = (0, &statement[..word(statement)]);
    if kind == "async" {
        at = kind.len() + next(&statement[kind.len()..]);
        kind = &statement[at..at + word(&statement[at..])];
        if kind != "def" {
            return None;
        }
    }
    let kind = ["def", "class"].into_iter().find(|known| *known == kind)?;
    at += kind.len();
    at += next(&statement[at..]);
    Some((kind, &statement[at..at + word(&statement[at..])])).filter(|(_, name)| !name.is_empty())
}

fn is_word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

/// The text that opens a file and explains it, if it does.
fn opening_text(text: &str, start: usize) -> Result<String, Stop> {
    let mut reader = Reader { text, at: start, line: 1 };
    let mut out = String::new();
    loop {
        reader.skip_spaces();
        match reader.peek() {
            Some('(') if out.is_empty() && reader.may_open_a_text() => return Err(Stop::Unknown),
            None | Some('\n' | '#' | ';') => return Ok(out),
            Some('\'' | '"') => out += &reader.literal("")?,
            Some(ch) if is_word(ch) => {
                let word = reader.word().to_lowercase();
                if !matches!(word.as_str(), "r" | "u") || !matches!(reader.peek(), Some('\'' | '"')) {
                    return Ok(String::new());
                }
                out += &reader.literal(&word)?;
            }
            Some(_) => return Ok(String::new()),
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    line: usize,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.at += ch.len_utf8();
        self.line += usize::from(ch == '\n');
        Some(ch)
    }

    fn eat(&mut self, expected: &str) -> bool {
        let found = self.text[self.at..].starts_with(expected);
        if found {
            self.at += expected.len();
        }
        found
    }

    fn word(&mut self) -> &'a str {
        let rest = &self.text[self.at..];
        // A letter may be followed by the marks that change it.
        let end = rest.find(|ch: char| !is_word(ch) && (ch.is_ascii() || !contains(&MARKS, ch))).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn skip_spaces(&mut self) {
        loop {
            if self.eat("\\\n") {
                self.line += 1;
            } else if matches!(self.peek(), Some(' ' | '\t' | '\u{c}')) {
                self.at += 1;
            } else {
                return;
            }
        }
    }

    /// Whether some brackets may have only a text inside.
    fn may_open_a_text(&self) -> bool {
        let inside = self.text[self.at..].trim_start_matches(['(', ' ', '\t', '\u{c}', '\n']);
        let text = inside.strip_prefix(['r', 'R', 'u', 'U']).unwrap_or(inside);
        text.starts_with(['\'', '"']) || inside.starts_with(['#', '\\'])
    }

    fn skip_comment(&mut self) {
        let rest = &self.text[self.at..];
        self.at += rest.find('\n').unwrap_or(rest.len());
    }

    /// Every statement, with its blocks checked.
    fn statements(&mut self) -> Result<Vec<Statement>, Stop> {
        if self.text.contains('\0') {
            return Err(Stop::Broken);
        }
        let mut out: Vec<Statement> = Vec::new();
        let mut levels = vec![(0, 0)];
        loop {
            // Tabs and spaces may be mixed only when it makes no difference how wide a tab is.
            let (mut indent, mut narrow) = (0, 0);
            while let Some(ch @ (' ' | '\t' | '\u{c}')) = self.peek() {
                self.at += 1;
                (indent, narrow) = match ch {
                    ' ' => (indent + 1, narrow + 1),
                    '\t' => ((indent / 8 + 1) * 8, narrow + 1),
                    _ => (0, 0),
                };
            }
            match self.peek() {
                None => break,
                Some('#') => {
                    self.skip_comment();
                    continue;
                }
                Some('\n') => {
                    self.next();
                    continue;
                }
                Some(_) => {}
            }
            let opened = out.last().is_some_and(|last| last.opens);
            let (level, narrow_level) = levels.last().copied().unwrap_or((0, 0));
            if opened != (indent > level) || indent.cmp(&level) != narrow.cmp(&narrow_level) {
                return Err(Stop::Broken);
            }
            if opened {
                levels.push((indent, narrow));
            }
            levels.retain(|&(level, _)| level <= indent);
            if levels.last() != Some(&(indent, narrow)) {
                return Err(Stop::Broken);
            }
            let (first_line, start) = (self.line, self.at);
            let (opens, last_line, body) = self.statement()?;
            out.push(Statement { indent, first_line, last_line, start, opens, body });
        }
        if out.last().is_some_and(|last| last.opens) { Err(Stop::Broken) } else { Ok(out) }
    }

    /// Go past a statement. Whether it ends with a colon, the line of its last word, and what follows its first colon.
    fn statement(&mut self) -> Result<(bool, usize, usize), Stop> {
        let (mut open, mut opens, mut last_line, mut body) = (Vec::new(), false, self.line, None);
        loop {
            match self.peek() {
                None if open.is_empty() => return Ok((opens, last_line, body.unwrap_or(self.at))),
                None => return Err(Stop::Broken),
                Some('\n') => {
                    let end = self.at;
                    self.next();
                    if open.is_empty() {
                        return Ok((opens, last_line, body.unwrap_or(end)));
                    }
                }
                Some('#') => self.skip_comment(),
                Some(' ' | '\t' | '\u{c}') => self.at += 1,
                Some('\\') => {
                    if !self.eat("\\\n") {
                        return Err(Stop::Broken);
                    }
                    self.line += 1;
                }
                Some(ch) => {
                    self.token(ch, &mut open)?;
                    (opens, last_line) = (ch == ':' && open.is_empty(), self.line);
                    if opens {
                        body.get_or_insert(self.at);
                    }
                }
            }
        }
    }

    /// Go past a word, a text or a sign, and keep the brackets that are still open.
    fn token(&mut self, ch: char, open: &mut Vec<char>) -> Result<(), Stop> {
        match ch {
            '\'' | '"' => self.string(""),
            _ if is_word(ch) => {
                let word = self.word();
                let prefix = PREFIXES.into_iter().find(|prefix| word.eq_ignore_ascii_case(prefix));
                if matches!(self.peek(), Some('\'' | '"')) && prefix.is_some() {
                    return self.string(prefix.unwrap_or_default());
                }
                // Nothing joins two names, or a name and a text.
                let is_whole = word.bytes().all(|b| b.is_ascii_digit());
                let is_name = !KEYWORDS.contains(&word) && (is_whole || !ch.is_ascii_digit());
                self.skip_spaces();
                let after = self.at;
                let next = self.word();
                self.at = after;
                let is_text = next.is_empty() && matches!(self.peek(), Some('\'' | '"'));
                let is_loose = is_text || !next.is_empty() && !KEYWORDS.contains(&next);
                if is_name && is_loose { Err(Stop::Broken) } else { Ok(()) }
            }
            '(' | '[' | '{' => {
                self.next();
                open.push(ch);
                Ok(())
            }
            ')' | ']' | '}' => {
                self.next();
                let opening = match ch {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if open.pop() == Some(opening) { Ok(()) } else { Err(Stop::Broken) }
            }
            '$' | '?' | '`' => Err(Stop::Broken),
            _ if !ch.is_ascii() => Err(Stop::Broken),
            _ => {
                self.next();
                Ok(())
            }
        }
    }

    /// The marks that open a text, which also close it.
    fn quotes(&mut self) -> Result<&'static str, Stop> {
        let marks = ["\"\"\"", "'''", "\"", "'"];
        marks.into_iter().find(|marks| self.eat(marks)).ok_or(Stop::Broken)
    }

    fn string(&mut self, prefix: &str) -> Result<(), Stop> {
        let quotes = self.quotes()?;
        if prefix.contains(['f', 't']) {
            return self.pieces(quotes, prefix.contains('r'), false);
        }
        while !self.eat(quotes) {
            match self.next() {
                None => return Err(Stop::Broken),
                Some('\n') if quotes.len() == 1 => return Err(Stop::Broken),
                Some('\\') => drop(self.next()),
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// Go past a text with expressions inside, or past the format of one of them, which ends at its bracket.
    fn pieces(&mut self, quotes: &str, raw: bool, is_format: bool) -> Result<(), Stop> {
        loop {
            if is_format && self.peek() == Some('}') {
                return Ok(());
            }
            if self.eat(quotes) {
                return if is_format { Err(Stop::Broken) } else { Ok(()) };
            }
            if !is_format && (self.eat("{{") || self.eat("}}")) {
                continue;
            }
            match self.next() {
                None => return Err(Stop::Broken),
                Some('\n') if quotes.len() == 1 => return Err(Stop::Broken),
                Some('\\') => match self.peek() {
                    Some('{' | '}') => {}
                    Some('N') if !raw && self.eat("N{") => {
                        while !self.eat("}") {
                            self.next().filter(|&ch| ch != '\n').ok_or(Stop::Broken)?;
                        }
                    }
                    _ => drop(self.next()),
                },
                Some('{') => self.expression(quotes, raw)?,
                Some('}') => return Err(Stop::Broken),
                Some(_) => {}
            }
        }
    }

    /// Go past an expression inside a text, with its closing bracket.
    fn expression(&mut self, quotes: &str, raw: bool) -> Result<(), Stop> {
        let mut open = Vec::new();
        loop {
            match self.peek() {
                None => return Err(Stop::Broken),
                Some('}') if open.is_empty() => {
                    self.next();
                    return Ok(());
                }
                Some(':') if open.is_empty() => {
                    self.next();
                    self.pieces(quotes, raw, true)?;
                }
                Some('#') => self.skip_comment(),
                Some(' ' | '\t' | '\u{c}' | '\n') => drop(self.next()),
                Some('\\') => {
                    if !self.eat("\\\n") {
                        return Err(Stop::Broken);
                    }
                    self.line += 1;
                }
                Some(ch) => self.token(ch, &mut open)?,
            }
        }
    }

    /// What a text says.
    fn literal(&mut self, prefix: &str) -> Result<String, Stop> {
        let quotes = self.quotes()?;
        let mut out = String::new();
        while !self.eat(quotes) {
            let ch = self.next().ok_or(Stop::Broken)?;
            if ch != '\\' || prefix == "r" {
                out.push(ch);
                if ch == '\\' {
                    out.extend(self.next());
                }
                continue;
            }
            let escaped = self.next().ok_or(Stop::Broken)?;
            let digits = match escaped {
                '\n' => continue,
                'x' => 2,
                'u' => 4,
                'U' => 8,
                'N' => return Err(Stop::Unknown),
                '0'..='7' => {
                    let mut code = escaped.to_digit(8).unwrap_or(0);
                    for _ in 0..2 {
                        let Some(digit) = self.peek().and_then(|ch| ch.to_digit(8)) else { break };
                        self.next();
                        code = code * 8 + digit;
                    }
                    out.push(char::from_u32(code).ok_or(Stop::Unknown)?);
                    continue;
                }
                _ => {
                    match escaped {
                        '\\' | '\'' | '"' => out.push(escaped),
                        'a' => out.push('\u{7}'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'v' => out.push('\u{b}'),
                        _ => out.extend(['\\', escaped]),
                    }
                    continue;
                }
            };
            let code = self.text.get(self.at..self.at + digits).and_then(|code| u32::from_str_radix(code, 16).ok()).ok_or(Stop::Unknown)?;
            self.at += digits;
            out.push(char::from_u32(code).ok_or(Stop::Unknown)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> (String, Vec<String>) {
        match outline(text) {
            Some(Outline::Of { purpose, symbols }) => (purpose, symbols),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn definitions_end_with_their_last_statement() {
        let text = "'''Doc'''\n@wraps(\n  x)\ndef one(a,\n  b): # note\n    return '''\n\n'''\n\n    # after\n\nasync def two(): pass\nclass A(B):\n    x = 1\n    def f(self):\n        def g(): pass\n    if x:\n        def h(self): pass\n    def __eq__(self, o): pass\n    async def __init__(self): \\\n        pass\ny = [\n1]\n";
        assert_eq!(of(text), ("Doc".into(), ["one:4-8", "two:12-12", "class A:13-21 [f __init__]"].map(String::from).to_vec()));
    }

    #[test]
    fn texts_may_have_expressions_inside() {
        let text = "x = f\"{a[\"}\"]:>{w}} {{ \\N{DASH} {b!r}\" + rf'\\{c}'\ndef f(): return f'''{\n{'a': 1}['a'] # }\n}'''\n";
        assert_eq!(of(text), (String::new(), vec!["f:2-4".into()]));
    }

    #[test]
    fn the_opening_text_is_read_as_written() {
        assert_eq!(of("# x\n\n\"a\\tb\\x41\\\n\" r'\\n' ; x = 1").0, "a\tbA\\n");
        for text in ["f'a'", "b'a'", "'a'.join(x)", "'a' + 'b'", "x = 'a'"] {
            assert_eq!(of(text).0, "", "{text}");
        }
    }

    #[test]
    fn mistakes_are_noticed() {
        for text in [
            "x = (",
            "x = )",
            "(]",
            "'a\nb'",
            "if x:\ny = 1",
            "x = 1\n  y = 2",
            "if x:\n    a\n  b",
            "print 'x'",
            "a ? b",
            "def f():",
            "'''",
            "f'{a'",
        ] {
            assert_eq!(outline(text), Some(Outline::Broken), "{text}");
        }
    }
}
