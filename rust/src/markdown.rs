//! Markdown answers drawn for reading in a terminal: headings, code, lists, quotes and tables.

use crate::term::{Theme, Tone, cut_at_spaces, visible_len};
use crate::text::{expand_tabs, is_blank, is_digit, is_space, lines};

struct Span {
    text: String,
    tone: Tone,
    bold: bool,
}

impl Span {
    fn new(text: &str, tone: Tone, bold: bool) -> Self {
        Span { text: text.to_owned(), tone, bold }
    }
}

/// `text` as an answer, indented two cells. Empty when there is nothing to read.
pub fn render(theme: &Theme, text: &str) -> String {
    if is_blank(text) {
        return String::new();
    }
    let mut view = MarkdownView::new(theme, 2);
    let mut out = Vec::new();
    for line in lines(text) {
        out.extend(view.feed(line));
    }
    out.extend(view.close());
    out.join("\n")
}

/// Stateful Markdown renderer that accepts one source line at a time and previews unfinished lines without changing state.
pub struct MarkdownView<'a> {
    theme: &'a Theme,
    indent: usize,
    pad: String,
    width: usize,
    fence: Option<String>,
    table: Vec<String>,
}

impl<'a> MarkdownView<'a> {
    pub fn new(theme: &'a Theme, indent: usize) -> Self {
        let width = theme.width.saturating_sub(1).min(100).saturating_sub(indent).max(16);
        Self { theme, indent, pad: " ".repeat(indent), width, fence: None, table: Vec::new() }
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn in_fence(&self) -> bool {
        self.fence.is_some()
    }

    /// Return the finished rows for one complete source line.
    pub fn feed(&mut self, line: &str) -> Vec<String> {
        let mut out = Vec::new();
        if self.fence.is_none() && self.is_table(line) {
            let cells = line.trim_matches(is_space);
            self.table.push(cells[1..cells.len() - 1].to_owned());
            return out;
        }
        self.finish_table(&mut out);
        self.line(&self.theme.safe(&expand_tabs(line, 4)), &mut out);
        out
    }

    /// Return rows for an unfinished line still arriving, without mutating parser state.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn preview(&self, partial: &str) -> Vec<String> {
        let mut scratch = Self {
            theme: self.theme,
            indent: self.indent,
            pad: self.pad.clone(),
            width: self.width,
            fence: self.fence.clone(),
            table: self.table.clone(),
        };
        let mut out = Vec::new();
        if scratch.fence.is_none() && (!scratch.table.is_empty() || scratch.is_table(partial)) {
            if scratch.is_table(partial) {
                let cells = partial.trim_matches(is_space);
                scratch.table.push(cells[1..cells.len() - 1].to_owned());
            }
            scratch.finish_table(&mut out);
            return out;
        }
        scratch.line(&self.theme.safe(&expand_tabs(partial, 4)), &mut out);
        out
    }

    /// Return rows still pending at the end of the text.
    pub fn close(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.finish_table(&mut out);
        if self.fence.take().is_some() {
            out.push(self.edge("└"));
        }
        out
    }

    fn is_table(&self, line: &str) -> bool {
        let cells = line.trim_matches(is_space);
        self.theme.has_color() && cells.chars().count() > 2 && cells.starts_with('|') && cells.ends_with('|')
    }

    fn edge(&self, corner: &str) -> String {
        format!("{}{}", self.pad, self.theme.style(&format!("{corner}──"), Tone::Faint))
    }

    fn line(&mut self, line: &str, out: &mut Vec<String>) {
        let theme = self.theme;
        let pad = &self.pad;
        let mark = fence(line);
        if let Some(open) = &self.fence {
            if mark.is_some_and(|(marks, language)| marks.starts_with(open.as_str()) && language.is_empty()) {
                self.fence = None;
                out.push(self.edge("└"));
            } else {
                // Whole-line comments are toned down. Every character stays, so that code can be copied.
                let code = line.trim_start_matches(is_space);
                let comment = ["#", "//", "/*"].iter().any(|start| code.starts_with(start))
                    || code.strip_prefix("--").is_some_and(|rest| rest.starts_with(is_space));
                let tone = if comment { Tone::Muted } else { Tone::Cyan };
                out.push(format!("{pad}{} {}", theme.style("│", Tone::Faint), theme.style(line, tone)));
            }
            return;
        }
        if let Some((marks, language)) = mark {
            self.fence = Some(marks.to_owned());
            let edge = self.edge("┌");
            out.push(if language.is_empty() { edge } else { format!("{edge} {}", theme.style(language, Tone::Brass)) });
            return;
        }
        let clean = line.trim_matches(is_space);
        if clean.is_empty() {
            out.push(String::new());
        } else if is_rule(clean) {
            out.push(theme.rule_with("", self.indent, None, Tone::Faint));
        } else if let Some((level, title)) = heading(clean) {
            let tone = match level {
                1 => Tone::BrassBright,
                2 => Tone::Brass,
                _ => Tone::Cyan,
            };
            out.extend(self.wrap(title, self.width, tone, true).into_iter().map(|row| format!("{pad}{row}")));
        } else if let Some(quote) = clean.strip_prefix('>') {
            let bar = theme.style("│", Tone::Brass);
            let quote = quote.strip_prefix(is_space).unwrap_or(quote);
            out.extend(self.wrap(quote, self.width - 2, Tone::Muted, false).into_iter().map(|row| format!("{pad}{bar} {row}")));
        } else if let Some((nest, mark, text)) = item(line) {
            let mark = if theme.has_color() && matches!(mark, "-" | "*" | "+") { "•" } else { mark };
            let lead = format!("{pad}{}{} ", " ".repeat(nest.min(8)), theme.style(mark, Tone::Brass));
            let hang = visible_len(&lead);
            let rows = self.wrap(text, (self.width + self.indent).saturating_sub(hang), Tone::Cream, false);
            out.extend(rows.into_iter().enumerate().map(|(n, row)| if n == 0 { format!("{lead}{row}") } else { " ".repeat(hang) + &row }));
        } else {
            out.extend(self.wrap(clean, self.width, Tone::Cream, false).into_iter().map(|row| format!("{pad}{row}")));
        }
    }

    /// Wrap one line at spaces, keeping its styles across line breaks.
    fn wrap(&self, text: &str, width: usize, tone: Tone, bold: bool) -> Vec<String> {
        let text = self.theme.safe(text);
        let spans = if self.theme.has_color() { spans(&text, tone) } else { vec![Span::new(&text, tone, false)] };
        let cells: Vec<(char, Tone, bool)> =
            spans.iter().flat_map(|span| span.text.chars().map(|ch| (ch, span.tone, span.bold || bold))).collect();
        let row = |(start, end): (usize, usize)| {
            let groups = cells[start..end].chunk_by(|a, b| (a.1, a.2) == (b.1, b.2));
            groups
                .map(|group| {
                    let text: String = group.iter().map(|cell| cell.0).collect();
                    if group[0].2 { self.theme.bold(&text, group[0].1) } else { self.theme.style(&text, group[0].1) }
                })
                .collect()
        };
        let chars: Vec<char> = cells.iter().map(|cell| cell.0).collect();
        cut_at_spaces(&chars, width.max(1)).into_iter().map(row).collect()
    }

    fn finish_table(&mut self, out: &mut Vec<String>) {
        if self.table.is_empty() {
            return;
        }
        let mut grid: Vec<Vec<String>> = std::mem::take(&mut self.table).iter().map(|row| split_cells(row)).collect();
        let has_head = grid.len() > 1 && grid[1].iter().all(|cell| cell.is_empty() || is_head_rule(cell));
        if has_head {
            grid.remove(1);
        }
        let columns = grid.iter().map(Vec::len).max().unwrap_or(0);
        for row in &mut grid {
            row.resize(columns, String::new());
        }
        let plain = |cell: &String| spans(&self.theme.safe(cell), Tone::Cream).iter().map(|span| visible_len(&span.text)).sum::<usize>();
        let mut widths: Vec<usize> = (0..columns).map(|at| grid.iter().map(|row| plain(&row[at])).max().unwrap_or(0).max(1)).collect();
        let room = (self.width as isize - 3 * (columns as isize - 1)).max(columns as isize * 4) as usize;
        while widths.iter().sum::<usize>() > room {
            let widest = widths.iter().max().copied().unwrap_or(0);
            if let Some(width) = widths.iter_mut().find(|width| **width == widest) {
                *width -= 1;
            }
        }
        let gap = self.theme.style(" │ ", Tone::Faint);
        for (n, row) in grid.iter().enumerate() {
            let is_head = has_head && n == 0;
            let tone = if is_head { Tone::Brass } else { Tone::Cream };
            let cells: Vec<Vec<String>> = row.iter().zip(&widths).map(|(cell, &width)| self.wrap(cell, width, tone, is_head)).collect();
            for k in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
                let parts: Vec<String> = cells
                    .iter()
                    .zip(&widths)
                    .map(|(cell, width)| {
                        let part = cell.get(k).map_or("", String::as_str);
                        format!("{part}{}", " ".repeat(width.saturating_sub(visible_len(part))))
                    })
                    .collect();
                out.push(format!("{}{}", self.pad, parts.join(&gap)).trim_end_matches(is_space).to_owned());
            }
            if is_head {
                let rule: Vec<String> = widths.iter().map(|&width| "─".repeat(width)).collect();
                out.push(format!("{}{}", self.pad, self.theme.style(&rule.join("───"), Tone::Faint)));
            }
        }
    }
}

/// The marks that open or close a code block, and the language after them.
fn fence(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches(is_space);
    let mark = line.chars().next().filter(|ch| matches!(ch, '`' | '~'))?;
    let rest = line.trim_start_matches(mark);
    let marks = &line[..line.len() - rest.len()];
    let language = rest.trim_start_matches(is_space).split(is_space).next().unwrap_or_default();
    (marks.len() >= 3).then_some((marks, language))
}

fn is_rule(clean: &str) -> bool {
    let mark = clean.chars().next().unwrap_or(' ');
    matches!(mark, '-' | '*' | '_') && clean.chars().all(|ch| ch == mark || is_space(ch)) && clean.matches(mark).count() >= 3
}

fn heading(clean: &str) -> Option<(usize, &str)> {
    let rest = clean.trim_start_matches('#');
    let level = clean.len() - rest.len();
    let title = rest.trim_start_matches(is_space);
    if !(1..=6).contains(&level) || title.len() == rest.len() {
        return None;
    }
    // Closing marks are decoration, unless the title is made only of them.
    let kept = title.trim_end_matches('#').trim_end_matches(is_space);
    Some((level, if kept.is_empty() { &title[..title.chars().next().map_or(0, char::len_utf8)] } else { kept }))
}

/// The indent, the mark and the text of a list item.
fn item(line: &str) -> Option<(usize, &str, &str)> {
    let rest = line.trim_start_matches(is_space);
    let indent = line[..line.len() - rest.len()].chars().count();
    let number = rest.trim_start_matches(is_digit);
    let digits = rest.len() - number.len();
    let marked = if digits > 0 { number.starts_with(['.', ')']) } else { rest.starts_with(['-', '*', '+']) };
    if !marked {
        return None;
    }
    let (mark, after) = rest.split_at(digits + 1);
    let text = after.trim_start_matches(is_space);
    if !text.is_empty() {
        return (text.len() < after.len()).then_some((indent, mark, text));
    }
    // An item with two spaces or more and no text shows the last one.
    let (at, _) = after.char_indices().next_back().filter(|&(at, _)| at > 0)?;
    Some((indent, mark, &after[at..]))
}

fn is_head_rule(cell: &str) -> bool {
    let dashes = cell.strip_prefix(':').unwrap_or(cell);
    let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
    !dashes.is_empty() && dashes.bytes().all(|b| b == b'-')
}

/// The cells of a table row. A bar after a backslash is part of the text.
fn split_cells(row: &str) -> Vec<String> {
    let (mut out, mut start, mut before) = (Vec::new(), 0, ' ');
    for (at, ch) in row.char_indices() {
        if ch == '|' && before != '\\' {
            out.push(&row[start..at]);
            start = at + 1;
        }
        before = ch;
    }
    out.push(&row[start..]);
    out.into_iter().map(|cell| cell.trim_matches(is_space).to_owned()).collect()
}

/// Split inline Markdown into styled parts without its marks.
fn spans(text: &str, tone: Tone) -> Vec<Span> {
    let (mut out, mut start, mut at) = (Vec::new(), 0, 0);
    while let Some(found) = text[at..].find(['`', '*', '[']) {
        at += found;
        let Some((length, parts)) = inline(&text[at..], tone) else {
            at += 1;
            continue;
        };
        out.push(Span::new(&text[start..at], tone, false));
        out.extend(parts);
        at += length;
        start = at;
    }
    out.push(Span::new(&text[start..], tone, false));
    out.retain(|span| !span.text.is_empty());
    out
}

/// The `code`, **bold** or [link](https://…) at the start of `text`, and how long it is.
fn inline(text: &str, tone: Tone) -> Option<(usize, Vec<Span>)> {
    if let Some(rest) = text.strip_prefix('`') {
        let code = &rest[..rest.find('`').filter(|&end| end > 0)?];
        return Some((code.len() + 2, vec![Span::new(code, Tone::Cyan, false)]));
    }
    if let Some(rest) = text.strip_prefix("**") {
        let bold = &rest[..rest.find('*').filter(|&end| end > 0 && rest[end..].starts_with("**"))?];
        return Some((bold.len() + 4, vec![Span::new(bold, tone, true)]));
    }
    let rest = text.strip_prefix('[')?;
    let label = &rest[..rest.find(']').filter(|&end| end > 0)?];
    let link = rest[label.len()..].strip_prefix("](")?;
    let address = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://"))?;
    let end = address.find(|ch| ch == ')' || is_space(ch)).filter(|&end| end > 0 && address[end..].starts_with(')'))?;
    let link = &link[..link.len() - address.len() + end];
    Some((label.len() + link.len() + 4, vec![Span::new(label, tone, true), Span::new(&format!(" ({link})"), Tone::Muted, false)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_recognized_only_when_complete() {
        assert_eq!(fence("  ```` rust title"), Some(("````", "rust")));
        assert_eq!(fence("``x"), None);
        assert_eq!(heading("## Title ##"), Some((2, "Title")));
        assert_eq!(heading("# ##"), Some((1, "#")));
        assert_eq!(heading("#hashtag"), None);
        assert_eq!(item("  12) text"), Some((2, "12)", "text")));
        assert_eq!(item("-no"), None);
        let texts = |text| spans(text, Tone::Cream).into_iter().map(|span| span.text).collect::<Vec<_>>();
        assert_eq!(texts("a `b` **c** [d](https://e.f) **g*"), ["a ", "b", " ", "c", " ", "d", " (https://e.f)", " **g*"]);
    }

    #[test]
    fn preview_does_not_mutate_fence_or_table_state() {
        let theme = Theme::new(crate::term::Color::Full, true, 80);
        let mut view = MarkdownView::new(&theme, 2);
        assert!(!view.in_fence());
        let open_preview = view.preview("```py");
        assert!(!open_preview.is_empty());
        assert!(!view.in_fence(), "preview must not leave fence open");
        assert!(view.feed("| A | B |").is_empty());
        let tbl_preview = view.preview("| 1 | 2 |");
        assert_eq!(tbl_preview.len(), 2);
        assert_eq!(view.close().len(), 1, "original buffered table row must remain intact");
    }
}
