//! Selectable menus and interactive single/multi pickers.

use std::collections::HashSet;
use std::io::{self, Write};

use super::keys::{Key, KeySource};
use super::region::Region;
use crate::term::{self, Icon, Theme, Tone, visible_len};
use crate::text::{is_digit, is_printable};

/// One selectable row in an inline completion menu or picker.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub detail: String,
    /// True when choosing this item still requires the user to type an argument after it.
    pub more: bool,
}

impl Choice {
    #[expect(dead_code, reason = "used by the interactive console in the next port step")]
    pub fn new(value: impl Into<String>) -> Self {
        Self { value: value.into(), label: String::new(), detail: String::new(), more: false }
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn shown_label(&self) -> &str {
        if self.label.is_empty() { &self.value } else { &self.label }
    }
}

/// Suggestions for the text between character offset `start` and the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct Menu {
    pub start: usize,
    pub items: Vec<Choice>,
}

/// Result returned by `pick`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub enum Picked {
    One(String),
    Many(Vec<String>),
}

/// Pure case-insensitive filter matching `query` against `"{label} {value} {detail}"`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn filter_choices<'a>(choices: &'a [Choice], query: &str) -> Vec<&'a Choice> {
    let needle = casefold(query);
    choices
        .iter()
        .filter(|choice| {
            let hay = casefold(&format!("{} {} {}", choice.label, choice.value, choice.detail));
            hay.contains(&needle)
        })
        .collect()
}

fn casefold(text: &str) -> String {
    text.to_lowercase().replace('ß', "ss")
}

/// Pure rendering of menu rows, matching `chorastra.tui._menu_rows`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn menu_rows(
    theme: &Theme,
    items: &[Choice],
    index: usize,
    limit: usize,
    width: usize,
    marks: Option<&HashSet<String>>,
) -> Vec<String> {
    let first = index.saturating_sub(limit / 2).min(items.len().saturating_sub(limit));
    let shown = &items[first..items.len().min(first + limit)];
    let label_w = shown.iter().map(|c| visible_len(c.shown_label())).max().unwrap_or(0).min((width / 2).max(12));
    let mut rows = Vec::with_capacity(shown.len() + 1);
    for (offset, item) in shown.iter().enumerate() {
        let n = first + offset;
        let on = n == index;
        let mark = if on { theme.bold("›", Tone::BrassBright) } else { " ".to_owned() };
        let check = match marks {
            Some(selected) => format!("{} ", theme.icon(if selected.contains(&item.value) { Icon::Paid } else { Icon::Off })),
            None => String::new(),
        };
        let label = theme.truncate(item.shown_label(), label_w);
        let gap = " ".repeat(label_w.saturating_sub(visible_len(&label)) + 2);
        let styled_label = if on { theme.bold(&label, Tone::BrassBright) } else { theme.style(&label, Tone::Cream) };
        let row = format!("  {mark} {check}{styled_label}{gap}{}", theme.style(&item.detail, Tone::Muted));
        rows.push(theme.truncate(&row, width));
    }
    if items.len() > limit {
        rows.push(format!("    {}", theme.style(&format!("{}/{}", index + 1, items.len()), Tone::Faint)));
    }
    rows
}

/// Interactive picker options matching `chorastra.tui.pick`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct Picker<'a> {
    pub title: &'a str,
    pub hint: &'a str,
    pub current: Option<&'a str>,
    pub many: Option<&'a [String]>,
}

/// Let the user choose with arrows, digits (for <10 single-select choices), or live filtering (>5 choices).
/// Returns `Ok(None)` on Esc, Ctrl+C, or Ctrl+D, matching `chorastra.tui.pick`.
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub fn pick<K: KeySource, W: Write>(
    keys: &mut K,
    stream: W,
    theme: &Theme,
    choices: &[Choice],
    options: &Picker<'_>,
) -> io::Result<Option<Picked>> {
    pick_with_lines(keys, stream, theme, choices, options, term::terminal_lines)
}

#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by tests and pick"))]
pub fn pick_with_lines<K: KeySource, W: Write>(
    keys: &mut K,
    stream: W,
    theme: &Theme,
    choices: &[Choice],
    options: &Picker<'_>,
    lines_fn: impl Fn() -> usize,
) -> io::Result<Option<Picked>> {
    let mut index = options.current.and_then(|cur| choices.iter().position(|c| c.value == cur)).unwrap_or(0);
    let mut marks: Option<HashSet<String>> = options.many.map(|selected| selected.iter().cloned().collect());
    let mut query = String::new();
    let mut region = Region::new(stream);
    let width = theme.width.saturating_sub(1).min(100);
    keys.start(false)?;
    let result = (|| -> io::Result<Option<Picked>> {
        loop {
            let shown_refs = filter_choices(choices, &query);
            let shown: Vec<Choice> = shown_refs.into_iter().cloned().collect();
            index = index.min(shown.len().saturating_sub(1));
            let limit = lines_fn().saturating_sub(6).clamp(3, 10);
            let find = if query.is_empty() { String::new() } else { theme.style(&format!("  {query}"), Tone::Cyan) };
            let mut rows = Vec::with_capacity(shown.len() + 4);
            rows.push(String::new());
            rows.push(format!("  {}{find}", theme.bold(options.title, Tone::Brass)));
            rows.extend(menu_rows(theme, &shown, index, limit, width, marks.as_ref()));
            rows.push(format!("    {}", theme.style(&theme.truncate(options.hint, width.saturating_sub(4)), Tone::Faint)));
            let fitted: Vec<String> = rows.into_iter().map(|row| theme.truncate(&row, width)).collect();
            region.draw(&fitted, None, &[])?;

            let Some(key) = keys.get(None) else {
                region.close(&[])?;
                return Ok(None);
            };
            match key {
                Key::Esc | Key::CtrlC | Key::CtrlD => {
                    region.close(&[])?;
                    return Ok(None);
                }
                Key::Up | Key::Down if !shown.is_empty() => {
                    index = if key == Key::Down { (index + 1) % shown.len() } else { (index + shown.len() - 1) % shown.len() };
                }
                Key::Enter if !shown.is_empty() => {
                    region.close(&[])?;
                    if let Some(selected) = &marks {
                        let kept: Vec<String> = choices.iter().filter(|c| selected.contains(&c.value)).map(|c| c.value.clone()).collect();
                        return Ok(Some(Picked::Many(if kept.is_empty() { vec![shown[index].value.clone()] } else { kept })));
                    }
                    return Ok(Some(Picked::One(shown[index].value.clone())));
                }
                Key::Char(' ') if marks.is_some() && !shown.is_empty() => {
                    if let Some(selected) = marks.as_mut() {
                        let val = &shown[index].value;
                        if !selected.remove(val) {
                            selected.insert(val.clone());
                        }
                    }
                }
                Key::Backspace => {
                    query.pop();
                }
                Key::Char(ch) if is_printable(ch) => {
                    if is_digit(ch) && query.is_empty() && choices.len() < 10 && marks.is_none() {
                        if let Some(digit) = ch.to_digit(10).map(|d| d as usize)
                            && digit > 0
                            && digit <= shown.len()
                        {
                            region.close(&[])?;
                            return Ok(Some(Picked::One(shown[digit - 1].value.clone())));
                        }
                    } else if choices.len() > 5 {
                        query.push(ch);
                        index = 0;
                    }
                }
                _ => {}
            }
        }
    })();
    keys.stop();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Color;

    #[test]
    fn menu_rows_shows_window_counter_and_marks() {
        let theme = Theme::new(Color::None, true, 80);
        let items: Vec<Choice> =
            (1..=6).map(|n| Choice { value: format!("v{n}"), label: format!("Option {n}"), detail: "d".into(), more: false }).collect();
        let marks = HashSet::from(["v2".to_owned()]);
        let rows = menu_rows(&theme, &items, 1, 4, 60, Some(&marks));
        assert_eq!(rows.len(), 5);
        assert!(rows[1].contains("›") && rows[1].contains("●") && rows[1].contains("Option 2"));
        assert_eq!(rows[4], "    2/6");
    }

    #[test]
    fn filter_choices_matches_case_insensitively_across_fields() {
        let items = [
            Choice { value: "claude".into(), label: "Claude".into(), detail: "Anthropic".into(), more: false },
            Choice { value: "mine".into(), label: "Local".into(), detail: "Tamaño".into(), more: false },
        ];
        assert_eq!(filter_choices(&items, "anth").len(), 1);
        assert_eq!(filter_choices(&items, "TAMAÑO")[0].value, "mine");
    }
}
