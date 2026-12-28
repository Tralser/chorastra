//! How everything looks in the terminal: color, symbols, wrapping and aligned rows.
//! No other module writes escape sequences.

use std::env;
use std::io::{IsTerminal, stderr, stdout};
use std::time::Duration;

use crate::text::{is_space, lines, wrap};
use crate::unicode_tables::{WIDE, ZERO_WIDTH, contains};

const RESET: &str = "\x1b[0m";
pub const NAME_WIDTH: usize = 12;
pub const DETAIL_COLUMN: usize = NAME_WIDTH + 5;

/// Cursor and paste control sequences for interactive views. Only this module writes escape sequences.
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub const ESCAPE: &str = "\x1b";
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub const HIDE_CURSOR: &str = "\x1b[?25l";
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub const SHOW_CURSOR: &str = "\x1b[?25h";
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub const CLEAR_DOWN: &str = "\x1b[J";
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub const PASTE_ON: &str = "\x1b[?2004h";
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub const PASTE_OFF: &str = "\x1b[?2004l";

/// Move the cursor up by `rows`, or return an empty string for zero rows.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn cursor_up(rows: usize) -> String {
    if rows > 0 { format!("\x1b[{rows}A") } else { String::new() }
}

/// Move the cursor right by `cells`, or return an empty string for zero cells.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn cursor_right(cells: usize) -> String {
    if cells > 0 { format!("\x1b[{cells}C") } else { String::new() }
}

/// Remove ANSI SGR escape sequences (`\x1b[...m`) from `text`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if let Some(length) = escape_len(rest) {
            rest = &rest[length..];
            continue;
        }
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    BrassBright,
    Brass,
    Cyan,
    Cream,
    Muted,
    Faint,
    Warn,
    Error,
    Ok,
}

impl Tone {
    /// The 24-bit and the 16-color codes. Cream is the terminal's own color, readable on light and dark themes.
    fn codes(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Tone::BrassBright | Tone::Warn => ("38;2;240;176;70", "93"),
            Tone::Brass => ("38;2;201;164;92", "33"),
            Tone::Cyan => ("38;2;90;210;198", "96"),
            Tone::Muted => ("38;2;168;154;124", "90"),
            Tone::Faint => ("38;2;138;127;102", "90"),
            Tone::Error => ("38;2;232;115;94", "91"),
            Tone::Ok => ("38;2;156;201;138", "32"),
            Tone::Cream => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Brand,
    Local,
    Paid,
    Warn,
    Off,
    Error,
    Summary,
}

impl Icon {
    fn look(self) -> (&'static str, Tone) {
        match self {
            Icon::Brand => ("◉", Tone::Cream),
            Icon::Local => ("○", Tone::Cyan),
            Icon::Paid => ("●", Tone::Cyan),
            Icon::Warn => ("◐", Tone::Warn),
            Icon::Off => ("◌", Tone::Muted),
            Icon::Error => ("✗", Tone::Error),
            Icon::Summary => ("✦", Tone::BrassBright),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Color {
    None,
    Basic,
    Full,
}

/// Styling options for `Theme::boxed`, matching `chorastra.term.Theme.box`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct BoxStyle<'a> {
    pub title: &'a str,
    pub right: &'a str,
    pub indent: usize,
    pub max_width: usize,
    pub border: Tone,
    pub title_tone: Tone,
    pub right_tone: Tone,
}

impl Default for BoxStyle<'_> {
    fn default() -> Self {
        Self { title: "", right: "", indent: 2, max_width: 86, border: Tone::Brass, title_tone: Tone::BrassBright, right_tone: Tone::Muted }
    }
}

pub struct Theme {
    color: Color,
    unicode: bool,
    pub width: usize,
}

fn given(name: &str) -> String {
    env::var(name).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq)]
enum Stream {
    Out,
    Err,
}

fn color_support(stream: Stream, forced: bool) -> Color {
    let terminal = if stream == Stream::Out { stdout().is_terminal() } else { stderr().is_terminal() };
    if !given("NO_COLOR").is_empty() || !(forced || terminal) {
        return Color::None;
    }
    if terminal && !console::enable_colors(stream) && !forced {
        return Color::None;
    }
    let (depth, program, name) = (given("COLORTERM").to_lowercase(), given("TERM_PROGRAM").to_lowercase(), given("TERM").to_lowercase());
    let full = matches!(depth.as_str(), "truecolor" | "24bit")
        || env::var_os("WT_SESSION").is_some()
        || matches!(program.as_str(), "vscode" | "iterm.app" | "wezterm" | "hyper" | "ghostty" | "alacritty")
        || name.contains("truecolor")
        || name.contains("24bit")
        || (cfg!(windows) && terminal);
    if full { Color::Full } else { Color::Basic }
}

fn columns() -> usize {
    let asked = given("COLUMNS").trim().parse().ok().filter(|&n: &usize| n > 0);
    asked.or_else(console::columns).filter(|&n| n > 0).unwrap_or(80).max(40)
}

/// Resolve terminal height in rows, matching `shutil.get_terminal_size((80, 24)).lines`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
pub fn terminal_lines() -> usize {
    let asked = given("LINES").trim().parse().ok().filter(|&n: &usize| n > 0);
    asked.or_else(console::rows).filter(|&n| n > 0).unwrap_or(24)
}

pub fn char_cells(ch: char) -> usize {
    match ch {
        ..'\u{300}' => 1,
        _ if contains(&ZERO_WIDTH, ch) => 0,
        _ if contains(&WIDE, ch) => 2,
        _ => 1,
    }
}

/// Cells that `text` takes on screen, without counting escape sequences.
pub fn visible_len(text: &str) -> usize {
    let (mut cells, mut rest) = (0, text);
    while let Some(ch) = rest.chars().next() {
        if let Some(length) = escape_len(rest) {
            rest = &rest[length..];
            continue;
        }
        cells += char_cells(ch);
        rest = &rest[ch.len_utf8()..];
    }
    cells
}

/// The length of the color sequence at the start of `text`, if there is one.
fn escape_len(text: &str) -> Option<usize> {
    let body = text.strip_prefix("\x1b[")?;
    let end = body.find(|ch: char| !(ch.is_ascii_digit() || ch == ';'))?;
    body[end..].starts_with('m').then_some(end + 3)
}

fn ascii(ch: char) -> Option<&'static str> {
    Some(match ch {
        '◉' | '●' | '✦' => "*",
        '○' => "o",
        '◐' => "~",
        '◌' | '−' | '—' | '–' | '─' | '•' => "-",
        '✗' | '×' => "x",
        '✓' => "v",
        '·' | '│' => "|",
        '…' => "...",
        '→' => "->",
        '«' | '»' | '“' | '”' => "\"",
        '≥' => ">=",
        '┌' | '└' | '╭' | '╮' | '╰' | '╯' => "+",
        '›' => ">",
        _ => return None,
    })
}

fn spaces(count: usize) -> String {
    " ".repeat(count)
}

/// Where each row starts and ends when the line is wrapped by cells, at spaces when possible.
pub fn cut_at_spaces(line: &[char], width: usize) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let (mut start, mut used, mut space, mut at) = (0, 0, None, 0);
    while at < line.len() {
        let ch = line[at];
        let cells = char_cells(ch);
        if used + cells > width && at > start {
            let (end, next) = match space.filter(|&space| space > start) {
                _ if ch == ' ' => (at, at + 1),
                Some(space) => (space, space + 1),
                None => (at, at),
            };
            rows.push((start, end));
            (start, used, space, at) = (next, 0, None, next);
            continue;
        }
        if ch == ' ' {
            space = Some(at);
        }
        used += cells;
        at += 1;
    }
    rows.push((start, line.len()));
    rows
}

/// How one row of a list is laid out.
pub struct Row {
    pub name_width: usize,
    pub name_tone: Tone,
    pub detail_tone: Tone,
}

impl Theme {
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn new(color: Color, unicode: bool, width: usize) -> Self {
        Theme { color, unicode, width: width.max(20) }
    }

    pub fn for_stdout(plain: bool) -> Self {
        Self::of(Stream::Out, plain)
    }

    pub fn for_stderr(plain: bool) -> Self {
        Self::of(Stream::Err, plain)
    }

    fn of(stream: Stream, plain: bool) -> Self {
        let color = if plain { Color::None } else { color_support(stream, !given("FORCE_COLOR").is_empty()) };
        Theme { color, unicode: true, width: columns() }
    }

    /// The host of a status line reads UTF-8 and shows color from a pipe, so both are on unless they are turned off.
    pub fn for_status_line(plain: bool) -> Self {
        Theme { color: if plain { Color::None } else { color_support(Stream::Out, true) }, unicode: !plain, width: 200 }
    }

    pub fn has_unicode(&self) -> bool {
        self.unicode
    }

    pub fn has_color(&self) -> bool {
        self.color != Color::None
    }

    /// The same text with symbols the terminal can show.
    pub fn safe(&self, text: &str) -> String {
        if self.unicode || text.is_ascii() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            match ascii(ch) {
                Some(simple) => out.push_str(simple),
                None => out.push(ch),
            }
        }
        out
    }

    fn paint(&self, text: &str, tone: Tone, bold: bool) -> String {
        let text = self.safe(text);
        let color = match self.color {
            Color::None => return text,
            Color::Full => tone.codes().map(|codes| codes.0),
            Color::Basic => tone.codes().map(|codes| codes.1),
        };
        let codes: Vec<&str> = bold.then_some("1").into_iter().chain(color).collect();
        if text.is_empty() || codes.is_empty() { text } else { format!("\x1b[{}m{text}{RESET}", codes.join(";")) }
    }

    pub fn style(&self, text: &str, tone: Tone) -> String {
        self.paint(text, tone, false)
    }

    pub fn bold(&self, text: &str, tone: Tone) -> String {
        self.paint(text, tone, true)
    }

    /// The same symbol in another tone.
    pub fn icon_in(&self, icon: Icon, tone: Tone) -> String {
        self.style(icon.look().0, tone)
    }

    pub fn icon(&self, icon: Icon) -> String {
        let (symbol, tone) = icon.look();
        let mark = self.style(symbol, tone);
        if icon == Icon::Brand && self.unicode && self.color != Color::None { mark + &self.style("˙", Tone::BrassBright) } else { mark }
    }

    /// Plain Unicode or ASCII fallback glyph for `icon`, without ANSI color codes.
    #[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
    pub fn sym(&self, icon: Icon) -> String {
        self.safe(icon.look().0)
    }

    pub fn separator(&self) -> String {
        self.safe("·")
    }

    pub fn dot(&self) -> String {
        self.style(" · ", Tone::Faint)
    }

    /// The sign that something is in progress, which moves ten times a second.
    pub fn spinner(&self, elapsed: Duration) -> String {
        let frame = (elapsed.as_millis() / 100 % 10) as usize;
        self.style(["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][frame], Tone::BrassBright)
    }

    /// Erase a line of so many cells and go back to its start.
    pub fn clear_line(&self, cells: usize) -> String {
        if self.has_color() { "\r\x1b[2K".into() } else { format!("\r{}\r", spaces(cells)) }
    }

    pub fn status(&self, status: &str) -> (String, Tone) {
        let (icon, tone) = match status.trim().to_lowercase().as_str() {
            "completed" | "succeeded" | "active" => (Icon::Local, Tone::Cyan),
            "running" | "starting" | "queued" | "partial" | "waiting_quota" | "proposed" => (Icon::Warn, Tone::Warn),
            "failed" | "timeout" | "rate_limited" | "interrupted" | "rejected" => (Icon::Error, Tone::Error),
            _ => (Icon::Off, Tone::Muted),
        };
        (self.icon(icon), tone)
    }

    /// Calm above the reserve, amber near it and red below it.
    pub fn quota_tone(&self, left: f64, reserve: f64) -> Tone {
        if left < reserve {
            Tone::Error
        } else if left <= (reserve * 3.0).max(reserve + 10.0) {
            Tone::Warn
        } else {
            Tone::Cyan
        }
    }

    /// Cut to `limit` cells without breaking a color sequence.
    pub fn truncate(&self, text: &str, limit: usize) -> String {
        let text = self.safe(text);
        if visible_len(&text) <= limit {
            return text;
        }
        let ellipsis = self.safe("…");
        let marks = ellipsis.chars().count();
        if limit <= marks {
            return ellipsis.chars().take(limit).collect();
        }
        let (mut out, mut seen, mut open, mut rest) = (String::new(), 0, false, text.as_str());
        while let Some(ch) = rest.chars().next().filter(|_| seen < limit - marks) {
            let length = escape_len(rest).unwrap_or(ch.len_utf8());
            if escape_len(rest).is_some() {
                open = &rest[..length] != RESET;
            } else {
                seen += 1;
            }
            out.push_str(&rest[..length]);
            rest = &rest[length..];
        }
        if open {
            out.push_str(RESET);
        }
        out + &self.style(&ellipsis, Tone::Faint)
    }

    /// Cut a line to the width of the terminal.
    pub fn fit(&self, line: &str) -> String {
        self.truncate(line, self.width)
    }

    pub fn header(&self, title: &str, right: &str) -> String {
        let left = format!(
            "  {} {}  {}  {}",
            self.icon(Icon::Brand),
            self.bold("Chorastra", Tone::BrassBright),
            self.style("·", Tone::Faint),
            self.style(title, Tone::Cream)
        );
        if right.is_empty() {
            return self.truncate(&left, self.width);
        }
        let right = self.style(right, Tone::Muted);
        let used = visible_len(&left) + visible_len(&right);
        let gap = self.width.min(84).saturating_sub(used);
        if gap >= 2 {
            return self.truncate(&format!("{left}{}{right}", spaces(gap)), self.width);
        }
        if used + 2 <= self.width { format!("{left}  {right}") } else { self.truncate(&left, self.width) }
    }

    pub fn section(&self, title: &str) -> String {
        self.truncate(&format!("  {}", self.bold(title, Tone::Brass)), self.width)
    }

    #[expect(dead_code, reason = "used by the interactive console in the next port step")]
    pub fn rule(&self) -> String {
        format!("  {}", self.style(&"─".repeat(self.width.min(84) - 2), Tone::Faint))
    }

    /// Horizontal rule with optional brass label, matching `chorastra.term.Theme.rule`.
    pub fn rule_with(&self, label: &str, indent: usize, width: Option<usize>, tone: Tone) -> String {
        let ch = self.safe("─");
        let cap = self.width.min(width.unwrap_or(84));
        let span = cap.saturating_sub(indent).max(8);
        let prefix = spaces(indent);
        let clean = self.safe(label);
        let clean = clean.trim_matches(is_space);
        if clean.is_empty() {
            return format!("{prefix}{}", self.style(&ch.repeat(span), tone));
        }
        let tag = format!(" {} ", self.bold(clean, Tone::Brass));
        let rem = span.saturating_sub(2 + visible_len(&tag)).max(2);
        let full = format!("{prefix}{}{tag}{}", self.style(&ch.repeat(2), tone), self.style(&ch.repeat(rem), tone));
        self.truncate(&full, self.width)
    }

    /// Rounded frame bounded cleanly to terminal width, matching `chorastra.term.Theme.box`.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn boxed(&self, body_lines: &[String], style: &BoxStyle<'_>) -> Vec<String> {
        let pad = spaces(style.indent);
        let outer = self.width.min(style.max_width).saturating_sub(style.indent).max(24);
        let inner = outer.saturating_sub(4).max(18);
        let (tl, tr, bl, br) = (self.safe("╭"), self.safe("╮"), self.safe("╰"), self.safe("╯"));
        let (h, v) = (self.safe("─"), self.safe("│"));
        let top_inner = outer - 2;
        let left_tag = if style.title.is_empty() { String::new() } else { format!(" {} ", style.title) };
        let right_tag = if style.right.is_empty() { String::new() } else { format!(" {} ", style.right) };
        let (left_w, right_w) = (visible_len(&left_tag), visible_len(&right_tag));
        let styled_left = if left_tag.contains("\x1b[") { left_tag.clone() } else { self.bold(&left_tag, style.title_tone) };
        let styled_right = if right_tag.contains("\x1b[") { right_tag.clone() } else { self.style(&right_tag, style.right_tone) };
        let top = if !left_tag.is_empty() && !right_tag.is_empty() && left_w + right_w + 4 <= top_inner {
            let fill = top_inner - 1 - left_w - right_w - 1;
            format!(
                "{}{styled_left}{}{styled_right}{}",
                self.style(&format!("{tl}{h}"), style.border),
                self.style(&h.repeat(fill), style.border),
                self.style(&format!("{h}{tr}"), style.border),
            )
        } else if !left_tag.is_empty() && left_w + 3 <= top_inner {
            let fill = top_inner - 1 - left_w;
            format!(
                "{}{styled_left}{}",
                self.style(&format!("{tl}{h}"), style.border),
                self.style(&format!("{}{tr}", h.repeat(fill)), style.border),
            )
        } else {
            self.style(&format!("{tl}{}{tr}", h.repeat(top_inner)), style.border)
        };
        let mut out = vec![format!("{pad}{top}")];
        let v_styled = self.style(&v, style.border);
        for raw in body_lines {
            let mut line = self.safe(raw);
            let mut vis = visible_len(&line);
            if vis > inner {
                line = self.truncate(&line, inner);
                vis = visible_len(&line);
            }
            out.push(format!("{pad}{v_styled} {line}{} {v_styled}", spaces(inner.saturating_sub(vis))));
        }
        out.push(format!("{pad}{}", self.style(&format!("{bl}{}{br}", h.repeat(top_inner)), style.border)));
        out
    }

    /// Sequence to clear the screen, or empty string when color is off.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn clear_screen(&self) -> &'static str {
        if self.has_color() { "\x1b[2J\x1b[H" } else { "" }
    }

    /// A bar of ten cells and its percentage.
    pub fn quota_meter(&self, left: f64, reserve: f64) -> String {
        let left = left.clamp(0.0, 100.0);
        let filled = if left > 0.0 { ((left / 100.0 * 10.0).round_ties_even() as usize).clamp(1, 10) } else { 0 };
        let bar = match filled {
            0 => String::new(),
            1 => "▌".into(),
            _ => format!("▐{}▌", "█".repeat(filled - 2)),
        };
        let tone = self.quota_tone(left, reserve);
        let number = if left == 0.0 || left >= 1.0 { format!("{:>3}%", left.round_ties_even()) } else { format!("{left:>3.1}%") };
        let number_tone = if tone == Tone::Cyan { Tone::Cream } else { tone };
        format!("{}{} {}", self.style(&bar, tone), self.style(&"░".repeat(10 - filled), Tone::Faint), self.style(&number, number_tone))
    }

    /// A proportional weight bar without quota-depletion alarm tones.
    pub fn prop_bar(&self, value: usize, total: usize, cells: usize, tone: Tone) -> String {
        self.prop_bar_f64(value as f64, total as f64, cells, tone)
    }

    /// Floating-point proportional weight bar, matching `chorastra.term.Theme.prop_bar`.
    pub fn prop_bar_f64(&self, value: f64, total: f64, cells: usize, tone: Tone) -> String {
        let ratio = if total <= 0.0 || value <= 0.0 { 0.0 } else { (value / total).min(1.0) };
        let filled = if ratio <= 0.0 { 0 } else { ((ratio * cells as f64).round_ties_even() as usize).clamp(1, cells) };
        let empty = cells.saturating_sub(filled);
        if !self.unicode {
            let left = self.style("[", Tone::Muted);
            let body = format!("{}{}", self.style(&"#".repeat(filled), tone), self.style(&"-".repeat(empty), Tone::Faint));
            let right = self.style("]", Tone::Muted);
            return format!("{left}{body}{right}");
        }
        let fill = match filled {
            0 => String::new(),
            1 => "▌".into(),
            2 => "▐▌".into(),
            _ => format!("▐{}▌", "█".repeat(filled - 2)),
        };
        format!("{}{}", self.style(&fill, tone), self.style(&"░".repeat(empty), Tone::Faint))
    }

    /// An aligned row cut to one line, for a detail that already has its colors.
    pub fn item(&self, symbol: &str, name: &str, tone: Tone, detail: &str) -> String {
        let pad = spaces(NAME_WIDTH.saturating_sub(visible_len(name)).max(1));
        self.truncate(&format!("  {symbol} {}{pad} {detail}", self.style(name, tone)), self.width)
    }

    /// A line under the detail of the row above.
    pub fn subitem(&self, detail: &str) -> String {
        self.truncate(&format!("{}{detail}", spaces(DETAIL_COLUMN)), self.width)
    }

    /// Wrap plain text to the width of the terminal without losing any of it.
    pub fn wrap(&self, text: &str, indent: usize, tone: Tone) -> Vec<String> {
        self.wrap_sub(text, indent, indent, tone)
    }

    /// Wrap plain text with distinct first-line and continuation indentation, matching `Theme.wrap(indent, subindent)`.
    pub fn wrap_sub(&self, text: &str, indent: usize, subindent: usize, tone: Tone) -> Vec<String> {
        let mut out = Vec::new();
        let first = spaces(indent);
        let cont = spaces(subindent);
        for paragraph in lines(&self.safe(text)) {
            if paragraph.chars().all(is_space) {
                out.push(String::new());
                continue;
            }
            for line in wrap(paragraph, self.width, &first, &cont, true) {
                let words = line.trim_start_matches(' ');
                out.push(format!("{}{}", &line[..line.len() - words.len()], self.style(words, tone)));
            }
        }
        out
    }

    /// Word-wrap literal text to `width` cells without parsing Markdown, matching `Theme.wrap_plain`.
    #[expect(dead_code, reason = "used by the interactive console prompt echo")]
    pub fn wrap_plain(&self, text: &str, width: usize, tone: Tone, bold: bool) -> Vec<String> {
        let clean = self.safe(text);
        let chars: Vec<char> = clean.chars().collect();
        cut_at_spaces(&chars, width.max(1))
            .into_iter()
            .map(|(a, b)| {
                let slice: String = chars[a..b].iter().collect();
                self.paint(&slice, tone, bold)
            })
            .collect()
    }

    /// An aligned row whose detail continues below when it is long.
    pub fn row(&self, symbol: &str, name: &str, detail: &str, look: &Row) -> Vec<String> {
        let name = self.safe(name);
        let pad = look.name_width.saturating_sub(visible_len(&name)).max(1);
        let head = match &*name {
            "" => format!("  {symbol}"),
            _ => format!("  {symbol} {}{}", self.style(&name, look.name_tone), spaces(pad)),
        };
        if detail.is_empty() {
            return vec![head.trim_end_matches(is_space).to_owned()];
        }
        let detail = self.safe(detail);
        let column = visible_len(&head) + 1;
        if detail.contains("\x1b[") {
            let line = format!("{head} {detail}");
            return if visible_len(&line) <= self.width {
                vec![line]
            } else {
                vec![head.trim_end_matches(is_space).to_owned(), format!("    {detail}")]
            };
        }
        if self.width < column + 22 {
            let mut out = vec![head.trim_end_matches(is_space).to_owned()];
            out.extend(self.wrap(&detail, 4, look.detail_tone));
            return out;
        }
        self.hang(&format!("{head} "), column, &detail, look.detail_tone)
    }

    /// The closing line of a command.
    pub fn summary(&self, text: &str, tone: Tone) -> Vec<String> {
        let head = format!("  {} ", self.icon(Icon::Summary));
        if text.contains("\x1b[") {
            return vec![self.truncate(&(head + text), self.width)];
        }
        self.hang(&head, 4, &self.safe(text), tone)
    }

    /// The closing line of a command, cut to one line, for a text that already has its colors.
    pub fn last_line(&self, text: &str) -> String {
        self.truncate(&format!("  {} {text}", self.icon(Icon::Summary)), self.width)
    }

    /// A label and its value, which continues below when it is long.
    pub fn pair(&self, label: &str, value: &str, tone: Tone) -> Vec<String> {
        self.pair_at(14, label, value, tone)
    }

    /// The same with the value in another column.
    pub fn pair_at(&self, column: usize, label: &str, value: &str, tone: Tone) -> Vec<String> {
        let label = self.safe(label);
        let head = format!("  {}{}", self.style(&label, Tone::Muted), spaces(column.saturating_sub(visible_len(&label)).max(1)));
        let column = visible_len(&head) + 1;
        if self.width < column + 20 {
            let mut out = vec![head.trim_end_matches(is_space).to_owned()];
            out.extend(self.wrap(value, 4, tone));
            return out;
        }
        self.hang(&format!("{head} "), column, &self.safe(value), tone)
    }

    /// Columns under their titles, the first `texts` of them aligned to the left. Nothing when they do not fit.
    pub fn table(&self, titles: &[&str], texts: usize, rows: &[Vec<String>]) -> Option<Vec<String>> {
        let widths: Vec<usize> = titles
            .iter()
            .enumerate()
            .map(|(n, title)| rows.iter().map(|row| visible_len(&row[n])).fold(visible_len(title), usize::max))
            .collect();
        if 2 + widths.iter().sum::<usize>() + 2 * (widths.len() - 1) > self.width {
            return None;
        }
        let cell = |text: &str, n: usize| {
            let text = self.truncate(text, widths[n]);
            let pad = spaces(widths[n].saturating_sub(visible_len(&text)));
            if n < texts { text + &pad } else { pad + &text }
        };
        let line = |cells: Vec<String>| self.truncate(&format!("  {}", cells.join("  ")), self.width);
        let mut out = vec![
            line(titles.iter().enumerate().map(|(n, title)| self.bold(&cell(title, n), Tone::Brass)).collect()),
            line(widths.iter().map(|&width| self.style(&"─".repeat(width), Tone::Faint)).collect()),
        ];
        out.extend(rows.iter().map(|row| line(row.iter().enumerate().map(|(n, text)| cell(text, n)).collect())));
        Some(out)
    }

    /// Some lines that changed, with their numbers before and after.
    pub fn diff_hunk(&self, id: i64, header: &str, starts: (usize, usize), lines: impl Iterator<Item = (u8, String)>) -> Vec<String> {
        let header = header.trim_matches(is_space);
        let (range, place) = header.split_at(header[2..].find("@@").map_or(header.len(), |at| at + 4));
        let mut head = format!("  {} {}", self.bold(&format!("[#{id}]"), Tone::BrassBright), self.style(range, Tone::Cyan));
        let place = place.trim_matches(is_space);
        if !place.is_empty() {
            head += &format!(" {}", self.style(place, Tone::Muted));
        }
        let mut out = vec![self.truncate(&head, self.width)];
        let (mut old, mut new) = starts;
        let mut last = old.max(new).max(1);
        let mut rows = Vec::new();
        for (sign, text) in lines {
            let numbers = (matches!(sign, b'-' | b' ').then_some(old), matches!(sign, b'+' | b' ').then_some(new));
            last = last.max(numbers.0.unwrap_or(0)).max(numbers.1.unwrap_or(0));
            old += usize::from(numbers.0.is_some());
            new += usize::from(numbers.1.is_some());
            rows.push((sign, numbers, text));
        }
        let wide = last.to_string().len().max(2);
        let gutter = |one: Option<usize>, other: Option<usize>| {
            let number = |number: Option<usize>| format!("{:>wide$}", number.map(|n| n.to_string()).unwrap_or_default());
            self.style(&format!("{} {} │", number(one), number(other)), Tone::Faint)
        };
        for (sign, (before, after), text) in rows {
            let (mark, tone) = match sign {
                b'+' => ("+", Tone::Ok),
                b'-' => ("-", Tone::Error),
                b'\\' => (" ", Tone::Muted),
                _ => (" ", Tone::Cream),
            };
            let text = self.safe(&text);
            if !self.has_color() {
                out.push(format!("  {} {mark}{text}", gutter(before, after)));
                continue;
            }
            let chars: Vec<char> = text.chars().collect();
            for (n, (from, to)) in cut_at_spaces(&chars, self.width.saturating_sub(2 * wide + 7).max(1)).into_iter().enumerate() {
                let (gutter, mark) = if n == 0 { (gutter(before, after), mark) } else { (gutter(None, None), " ") };
                let row: String = chars[from..to].iter().collect();
                out.push(format!("  {gutter} {}{}", self.style(mark, tone), self.style(&row, tone)));
            }
        }
        out
    }

    /// Text after a head, with its next lines aligned to the first.
    fn hang(&self, head: &str, column: usize, text: &str, tone: Tone) -> Vec<String> {
        let mut parts = wrap(text, self.width.saturating_sub(column).max(16), "", "", false).into_iter();
        let mut out = vec![format!("{head}{}", self.style(&parts.next().unwrap_or_default(), tone))];
        out.extend(parts.map(|part| format!("{}{}", spaces(column), self.style(&part, tone))));
        out
    }

    /// One line for an empty list.
    pub fn nothing(&self, text: &str) -> String {
        let line = format!("  {} {}", self.icon(Icon::Off), self.style(text, Tone::Muted));
        self.truncate(&line, self.width)
    }
}

#[cfg(windows)]
mod console {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct ScreenBuffer {
        size: [i16; 2],
        cursor: [i16; 2],
        attributes: u16,
        window: [i16; 4],
        largest: [i16; 2],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(handle: *mut c_void, info: *mut ScreenBuffer) -> i32;
    }

    const OUTPUT: u32 = -11i32 as u32;
    const ERRORS: u32 = -12i32 as u32;
    const VIRTUAL_TERMINAL: u32 = 4;

    pub fn enable_colors(stream: super::Stream) -> bool {
        let mut mode = 0;
        // SAFETY: these calls accept any handle and report failure for one that is not a console.
        unsafe {
            let handle = GetStdHandle(if stream == super::Stream::Out { OUTPUT } else { ERRORS });
            GetConsoleMode(handle, &mut mode) != 0 && (mode & VIRTUAL_TERMINAL != 0 || SetConsoleMode(handle, mode | VIRTUAL_TERMINAL) != 0)
        }
    }

    pub fn columns() -> Option<usize> {
        let mut info = ScreenBuffer::default();
        // SAFETY: `info` has the layout of CONSOLE_SCREEN_BUFFER_INFO and lives during the call.
        let found = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(OUTPUT), &mut info) } != 0;
        found.then(|| usize::try_from(info.window[2] - info.window[0] + 1).unwrap_or(0))
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
    pub fn rows() -> Option<usize> {
        let mut info = ScreenBuffer::default();
        // SAFETY: `info` has the layout of CONSOLE_SCREEN_BUFFER_INFO and lives during the call.
        let found = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(OUTPUT), &mut info) } != 0;
        found.then(|| usize::try_from(info.window[3] - info.window[1] + 1).unwrap_or(0))
    }
}

#[cfg(not(windows))]
mod console {
    use std::ffi::{c_int, c_ulong};

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    const WINDOW_SIZE: c_ulong = 0x4008_7468;
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    const WINDOW_SIZE: c_ulong = 0x5413;

    unsafe extern "C" {
        fn ioctl(file: c_int, request: c_ulong, ...) -> c_int;
    }

    pub fn enable_colors(_stream: super::Stream) -> bool {
        true
    }

    pub fn columns() -> Option<usize> {
        let mut size = [0u16; 4];
        // SAFETY: `size` has the layout of `winsize` and lives during the call.
        (unsafe { ioctl(1, WINDOW_SIZE, size.as_mut_ptr()) } == 0).then_some(size[1] as usize)
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
    pub fn rows() -> Option<usize> {
        let mut size = [0u16; 4];
        // SAFETY: `size` has the layout of `winsize` and lives during the call.
        (unsafe { ioctl(1, WINDOW_SIZE, size.as_mut_ptr()) } == 0).then_some(size[0] as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOR: Theme = Theme { color: Color::Full, unicode: true, width: 40 };

    #[test]
    fn colors_and_accents_do_not_count_as_width() {
        assert_eq!(visible_len(&COLOR.style("año e\u{301}", Tone::Cyan)), 5);
        assert_eq!(visible_len("星"), 2);
        assert_eq!(visible_len("\x1b[2J"), 4);
    }

    #[test]
    fn cutting_closes_the_color() {
        let cut = COLOR.truncate(&COLOR.style("abcdefgh", Tone::Cyan), 4);
        assert_eq!(visible_len(&cut), 4);
        assert!(cut.contains("abc\x1b[0m"));
    }

    #[test]
    fn plain_symbols_replace_the_ones_a_terminal_cannot_show() {
        let theme = Theme { color: Color::None, unicode: false, width: 40 };
        assert_eq!(theme.safe("◉ a · b…"), "* a | b...");
    }

    #[test]
    fn prop_bar_scales_for_unicode_and_ascii() {
        let uni = Theme { color: Color::None, unicode: true, width: 80 };
        assert_eq!(uni.prop_bar(0, 100, 8, Tone::Cyan), "░░░░░░░░");
        assert_eq!(uni.prop_bar(1, 100, 8, Tone::Cyan), "▌░░░░░░░");
        assert_eq!(uni.prop_bar(25, 100, 8, Tone::Cyan), "▐▌░░░░░░");
        assert_eq!(uni.prop_bar(100, 100, 8, Tone::Cyan), "▐██████▌");
        let asc = Theme { color: Color::None, unicode: false, width: 80 };
        assert_eq!(asc.prop_bar(0, 1, 8, Tone::Cyan), "[--------]");
        assert_eq!(asc.prop_bar(50, 100, 8, Tone::Cyan), "[####----]");
    }

    #[test]
    fn cursor_helpers_rule_with_and_box_match_layout() {
        assert_eq!(
            (cursor_up(0), cursor_up(3), cursor_right(0), cursor_right(5)),
            ("".into(), "\x1b[3A".into(), "".into(), "\x1b[5C".into())
        );
        assert_eq!(COLOR.clear_screen(), "\x1b[2J\x1b[H");
        assert_eq!(Theme::new(Color::None, false, 40).clear_screen(), "");
        assert_eq!(strip_ansi(&COLOR.style("hola", Tone::Cyan)), "hola");
        let labeled = Theme::new(Color::None, true, 40).rule_with("Section", 2, None, Tone::Faint);
        assert!(labeled.starts_with("  ── Section ─"));
        let framed = Theme::new(Color::None, true, 40).boxed(&["hello".into()], &BoxStyle { title: "T", right: "R", ..Default::default() });
        assert_eq!(framed.len(), 3);
        assert!(framed[0].starts_with("  ╭─ T ") && framed[0].ends_with(" R ─╮"));
        assert!(framed[1].starts_with("  │ hello") && framed[1].ends_with(" │"));
        assert!(framed[2].starts_with("  ╰") && framed[2].ends_with("╯"));
    }
}
