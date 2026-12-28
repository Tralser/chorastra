//! Multi-line prompt editor in a rounded box with history, inline suggestions, and status rows.
//!
//! Character offsets (`cursor`, `Menu.start`, `rows_of`) count Unicode scalar values rather than UTF-8 bytes so
//! accents, combining marks, CJK wide characters, and emoji match Python's `chorastra.tui` behavior identically.

use std::io::{self, Write};
use std::time::Duration;

use super::keys::{Key, KeySource};
use super::menu::{Choice, Menu, menu_rows};
use super::region::Region;
use crate::term::{self, Theme, Tone, cut_at_spaces, visible_len};
use crate::text::{is_blank, is_space};

/// How often status rows are re-checked while idle.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub const IDLE_REFRESH: Duration = Duration::from_secs(3);

/// Return the visual wrapped rows of a multi-line text as `(start, end)` character offsets.
/// Matches `chorastra.tui._rows_of`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn rows_of(text: &str, width: usize) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let mut base = 0;
    let width = width.max(1);
    for line in text.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        for (start, end) in cut_at_spaces(&chars, width) {
            rows.push((base + start, base + end));
        }
        base += chars.len() + 1;
    }
    rows
}

/// Move `cursor` up (`step = -1`) or down (`step = 1`) one visual row, keeping the column offset.
/// Returns `None` when moving past the first or last row. Matches `chorastra.tui._move_row`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn move_row(spans: &[(usize, usize)], cursor: usize, step: isize) -> Option<usize> {
    let row = spans.iter().position(|&(_, end)| cursor <= end)?;
    let target = usize::try_from(row as isize + step).ok()?;
    let &(start, end) = spans.get(target)?;
    Some(end.min(start + cursor.saturating_sub(spans[row].0)))
}

/// Apply one pure editing key to `(text, cursor)` and return the updated `(text, cursor)`.
/// Matches `chorastra.tui.edit` across Unicode, newlines, word navigation, and line clearing.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn edit(text: &str, cursor: usize, key: &Key) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let before = &chars[..cursor];
    let after = &chars[cursor..];
    let line_start = before.iter().rposition(|&ch| ch == '\n').map_or(0, |pos| pos + 1);
    let join = |left: &[char], mid: Option<char>, right: &[char]| -> String { left.iter().chain(mid.iter()).chain(right.iter()).collect() };
    match key {
        Key::Newline => (join(before, Some('\n'), after), cursor + 1),
        Key::Char(ch) => (join(before, Some(*ch), after), cursor + 1),
        Key::Tab => (text.to_owned(), cursor),
        Key::Backspace => {
            if cursor == 0 {
                (text.to_owned(), 0)
            } else {
                (join(&before[..cursor - 1], None, after), cursor - 1)
            }
        }
        Key::Delete => {
            if after.is_empty() {
                (text.to_owned(), cursor)
            } else {
                (join(before, None, &after[1..]), cursor)
            }
        }
        Key::Left => (text.to_owned(), cursor.saturating_sub(1)),
        Key::Right => (text.to_owned(), (cursor + 1).min(chars.len())),
        Key::Home => (text.to_owned(), line_start),
        Key::End => {
            let stop = after.iter().position(|&ch| ch == '\n').map_or(chars.len(), |pos| cursor + pos);
            (text.to_owned(), stop)
        }
        Key::CtrlU => (join(&before[..line_start], None, after), line_start),
        Key::WordLeft | Key::CtrlW => {
            let mut at = cursor;
            while at > 0 && is_space(chars[at - 1]) {
                at -= 1;
            }
            while at > 0 && !is_space(chars[at - 1]) {
                at -= 1;
            }
            if *key == Key::CtrlW { (join(&chars[..at], None, after), at) } else { (text.to_owned(), at) }
        }
        Key::WordRight => {
            let mut at = cursor;
            while at < chars.len() && is_space(chars[at]) {
                at += 1;
            }
            while at < chars.len() && !is_space(chars[at]) {
                at += 1;
            }
            (text.to_owned(), at)
        }
        _ => (text.to_owned(), cursor),
    }
}

/// Inputs to the pure prompt-box layout helper.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct LayoutInput<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub placeholder: &'a str,
    pub status: &'a [String],
    pub items: &'a [Choice],
    pub pick: usize,
    pub term_lines: usize,
}

/// Output of the pure prompt-box layout helper: rendered rows, visual character spans, and `(row, col)` cursor position.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct Layout {
    pub rows: Vec<String>,
    pub spans: Vec<(usize, usize)>,
    pub cursor: (usize, usize),
}

/// Pure layout computation for the rounded prompt box, matching `LineEditor._layout`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn layout(theme: &Theme, input: &LayoutInput<'_>) -> Layout {
    let width = theme.width.saturating_sub(1).min(100);
    let inner = width.saturating_sub(8).max(10);
    let spans = rows_of(input.text, inner);
    let row = spans.iter().position(|&(_, end)| input.cursor <= end).unwrap_or_else(|| spans.len().saturating_sub(1));
    let limit = input.term_lines.saturating_sub(6).clamp(1, 10);
    let first = row.saturating_sub(limit / 2).min(spans.len().saturating_sub(limit));
    let line = theme.safe("─");
    let mut out =
        vec![format!("  {}", theme.style(&format!("{}{}{}", theme.safe("╭"), line.repeat(inner + 4), theme.safe("╮")), Tone::Brass))];
    let bar = theme.style("│", Tone::Brass);
    let chars: Vec<char> = input.text.chars().collect();
    for (offset, &(start, end)) in spans[first..spans.len().min(first + limit)].iter().enumerate() {
        let n = first + offset;
        let lead = if n == 0 { theme.bold("›", Tone::BrassBright) } else { " ".to_owned() };
        let body: String = chars[start.min(chars.len())..end.min(chars.len())].iter().collect();
        let shown = if !input.text.is_empty() {
            theme.style(&theme.safe(&body), Tone::Cream)
        } else {
            theme.style(&theme.truncate(input.placeholder, inner), Tone::Faint)
        };
        let pad = " ".repeat(inner.saturating_sub(visible_len(&shown)));
        out.push(format!("  {bar} {lead} {shown}{pad} {bar}"));
    }
    out.push(format!("  {}", theme.style(&format!("{}{}{}", theme.safe("╰"), line.repeat(inner + 4), theme.safe("╯")), Tone::Brass)));
    if !input.items.is_empty() {
        let menu_limit = input.term_lines.saturating_sub(out.len() + 2).clamp(2, 8);
        out.extend(menu_rows(theme, input.items, input.pick, menu_limit, width, None));
    } else {
        let left = input.status.first().map(String::as_str).unwrap_or("");
        let right = input.status.get(1).map(String::as_str).unwrap_or("");
        let gap = width as isize - 4 - visible_len(left) as isize - visible_len(right) as isize;
        let footer = if gap >= 2 { format!("    {left}{}{right}", " ".repeat(gap as usize)) } else { format!("    {left}") };
        out.push(theme.truncate(&footer, width));
        for extra in input.status.iter().skip(2) {
            out.push(theme.truncate(&format!("    {extra}"), width));
        }
    }
    let before_cursor: String = chars[spans[row].0.min(chars.len())..input.cursor.min(chars.len())].iter().collect();
    let col = 6 + visible_len(&before_cursor);
    Layout { rows: out, spans, cursor: (1 + row - first, col) }
}

/// Options for one `LineEditor::read` prompt session.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct ReadOptions<'a> {
    pub placeholder: &'a str,
    pub remember: bool,
    pub initial: &'a str,
}

impl Default for ReadOptions<'_> {
    fn default() -> Self {
        Self { placeholder: "", remember: true, initial: "" }
    }
}

/// Multi-line prompt editor with persistent history across reads.
#[derive(Default)]
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct LineEditor {
    pub history: Vec<String>,
}

#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
impl LineEditor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read one prompt from the terminal, returning `Ok(None)` when cancelled with Esc/Ctrl+C/Ctrl+D.
    #[expect(dead_code, reason = "used by the interactive console in the next port step")]
    #[expect(clippy::too_many_arguments, reason = "callbacks separate pure prompt state from console rendering and input")]
    pub fn read<K: KeySource, W: Write>(
        &mut self,
        keys: &mut K,
        stream: W,
        theme_fn: &mut impl FnMut() -> Theme,
        complete: &mut impl FnMut(&str, usize) -> Option<Menu>,
        status_fn: &mut impl FnMut() -> Vec<String>,
        on_backtab: &mut impl FnMut(),
        options: &ReadOptions<'_>,
    ) -> io::Result<Option<String>> {
        self.read_with_lines(keys, stream, theme_fn, complete, status_fn, on_backtab, options, term::terminal_lines)
    }

    #[expect(clippy::too_many_arguments, reason = "injectable terminal height enables deterministic testing without a console")]
    pub fn read_with_lines<K: KeySource, W: Write>(
        &mut self,
        keys: &mut K,
        stream: W,
        theme_fn: &mut impl FnMut() -> Theme,
        complete: &mut impl FnMut(&str, usize) -> Option<Menu>,
        status_fn: &mut impl FnMut() -> Vec<String>,
        on_backtab: &mut impl FnMut(),
        options: &ReadOptions<'_>,
        lines_fn: impl Fn() -> usize,
    ) -> io::Result<Option<String>> {
        let mut text = options.initial.to_owned();
        let mut cursor = text.chars().count();
        let mut pick = 0usize;
        let mut hidden = false;
        let mut past = self.history.len();
        let mut draft = String::new();
        let mut region = Region::new(stream);

        keys.start(false)?;
        let result = (|| -> io::Result<Option<String>> {
            loop {
                let th = theme_fn();
                let menu = if hidden { None } else { complete(&text, cursor) };
                let items: &[Choice] = menu.as_ref().map_or(&[], |m| m.items.as_slice());
                pick = pick.min(items.len().saturating_sub(1));
                let shown_status = status_fn();
                let view = layout(
                    &th,
                    &LayoutInput {
                        text: &text,
                        cursor,
                        placeholder: options.placeholder,
                        status: &shown_status,
                        items,
                        pick,
                        term_lines: lines_fn(),
                    },
                );
                let spans = view.spans;
                region.draw(&view.rows, Some(view.cursor), &[])?;

                let key = loop {
                    match keys.get(Some(IDLE_REFRESH)) {
                        Some(key) => break Some(key),
                        None if status_fn() != shown_status => break None,
                        None => {}
                    }
                };
                let Some(key) = key else { continue };

                if matches!(key, Key::Up | Key::Down) && !items.is_empty() {
                    pick = if key == Key::Down { (pick + 1) % items.len() } else { (pick + items.len() - 1) % items.len() };
                    continue;
                }
                if matches!(key, Key::Tab | Key::Enter)
                    && let Some(menu) = &menu
                    && !items.is_empty()
                {
                    let item = &items[pick];
                    let current_slice: String = text.chars().skip(menu.start).take(cursor.saturating_sub(menu.start)).collect();
                    if key == Key::Tab || item.more || current_slice != item.value {
                        let stay = key == Key::Tab || item.more || item.value.starts_with('@');
                        let chars: Vec<char> = text.chars().collect();
                        let prefix: String = chars[..menu.start.min(chars.len())].iter().collect();
                        let suffix: String = chars[cursor.min(chars.len())..].iter().collect();
                        text = format!("{prefix}{}{}{suffix}", item.value, if stay { " " } else { "" });
                        cursor = menu.start + item.value.chars().count() + usize::from(stay);
                        pick = 0;
                        if stay {
                            continue;
                        }
                    }
                }
                if key == Key::Enter {
                    if is_blank(&text) {
                        continue;
                    }
                    region.close(&[])?;
                    if options.remember && self.history.last() != Some(&text) {
                        self.history.push(text.clone());
                    }
                    return Ok(Some(text));
                }
                hidden = false;
                match key {
                    Key::Esc => {
                        if !items.is_empty() {
                            hidden = true;
                        } else if !text.is_empty() {
                            text.clear();
                            cursor = 0;
                        } else if !options.remember {
                            region.close(&[])?;
                            return Ok(None);
                        }
                    }
                    Key::CtrlC | Key::CtrlD => {
                        if text.is_empty() || !options.remember {
                            region.close(&[])?;
                            return Ok(None);
                        }
                        if key == Key::CtrlC {
                            text.clear();
                            cursor = 0;
                        }
                    }
                    Key::CtrlL => {
                        region.close(&[])?;
                        return Ok(Some("/clear".to_owned()));
                    }
                    Key::BackTab => on_backtab(),
                    Key::Up | Key::Down => {
                        let step = if key == Key::Up { -1 } else { 1 };
                        if let Some(moved) = move_row(&spans, cursor, step) {
                            cursor = moved;
                        } else if let Ok(next) = usize::try_from(past as isize + step)
                            && next <= self.history.len()
                        {
                            if past == self.history.len() {
                                draft = text.clone();
                            }
                            past = next;
                            text = if past == self.history.len() { draft.clone() } else { self.history[past].clone() };
                            cursor = text.chars().count();
                            hidden = true;
                        }
                    }
                    other => {
                        (text, cursor) = edit(&text, cursor, &other);
                        pick = 0;
                    }
                }
            }
        })();
        keys.stop();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keys_handle_unicode_words_and_lines() {
        assert_eq!(edit("one two", 7, &Key::CtrlW), ("one ".into(), 4));
        assert_eq!(edit("one two", 7, &Key::WordLeft), ("one two".into(), 4));
        assert_eq!(edit("one two", 0, &Key::WordRight), ("one two".into(), 3));
        assert_eq!(edit("a\nbc", 4, &Key::Home), ("a\nbc".into(), 2));
        assert_eq!(edit("a\nbc", 0, &Key::End), ("a\nbc".into(), 1));
        assert_eq!(edit("a\nbc", 4, &Key::CtrlU), ("a\n".into(), 2));
        assert_eq!(edit("ab", 1, &Key::Newline), ("a\nb".into(), 2));
        assert_eq!(edit("ab", 1, &Key::Delete), ("a".into(), 1));
        assert_eq!(edit("", 0, &Key::Backspace), ("".into(), 0));
        assert_eq!(edit("ñ😀", 1, &Key::Char('é')), ("ñé😀".into(), 2));
        assert_eq!(edit("ñé😀", 2, &Key::Backspace), ("ñ😀".into(), 1));
    }

    #[test]
    fn rows_of_and_move_row_track_wide_and_multiline_text() {
        let spans = rows_of("hello world\n日本語", 6);
        assert_eq!(spans, [(0, 5), (6, 11), (12, 15)]);
        assert_eq!(move_row(&spans, 8, -1), Some(2));
        assert_eq!(move_row(&spans, 8, 1), Some(14));
        assert_eq!(move_row(&spans, 2, -1), None);
        assert_eq!(move_row(&spans, 14, 1), None);
        assert!(LineEditor::new().history.is_empty());
    }
}
