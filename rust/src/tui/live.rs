//! Streaming Markdown answer renderer that hides internal `MEMORIA(...)` proposal lines outside code fences.

use std::io::{self, Write};
use std::sync::LazyLock;

use regex::Regex;

use super::region::Region;
use crate::markdown::MarkdownView;
use crate::term::{self, Theme, strip_ansi};
use crate::text::{first, is_blank};

/// Whether `line` is a standalone uppercase `MEMORIA(...)` proposal line, matching `chorastra.memory.is_memory_line`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn is_memory_line(line: &str) -> bool {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*(?:[-*•]\s+)?(?:\*{1,2}|_{1,2})?MEMORIA\s*\([^\r\n]*$").expect("fixed memory line pattern"));
    RE.is_match(line)
}

/// Whether an unfinished line still arriving could turn into a `MEMORIA(...)` proposal line.
/// Matches `chorastra.tui._may_be_memory`.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub fn may_be_memory(partial: &str) -> bool {
    let probe = partial.trim_start_matches([' ', '\t', '-', '*', '•', '_', '`', '>']);
    let head = first(probe, 8);
    is_memory_line(partial) || probe.is_empty() || "MEMORIA(".starts_with(head) || probe.starts_with("MEMORIA (")
}

/// Write a streaming answer as formatted Markdown while hiding internal memory lines.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct LiveAnswer<'a, W: Write> {
    live: bool,
    view: MarkdownView<'a>,
    region: Region<W>,
    pub wrote: bool,
    partial: String,
    blank: usize,
    lines_fn: Box<dyn Fn() -> usize + 'a>,
}

impl<'a, W: Write> LiveAnswer<'a, W> {
    #[expect(dead_code, reason = "used by the interactive console in the next port step")]
    pub fn new(stream: W, theme: &'a Theme, live: bool, indent: usize) -> Self {
        Self::with_lines(stream, theme, live, indent, term::terminal_lines)
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn with_lines(stream: W, theme: &'a Theme, live: bool, indent: usize, lines_fn: impl Fn() -> usize + 'a) -> Self {
        Self {
            live,
            view: MarkdownView::new(theme, indent),
            region: Region::new(stream),
            wrote: false,
            partial: String::new(),
            blank: 0,
            lines_fn: Box::new(lines_fn),
        }
    }

    /// Add received text; `status` is shown under the live preview while streaming.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn write(&mut self, chunk: &str, status: &str) -> io::Result<()> {
        let combined = format!("{}{}", self.partial, chunk.replace('\r', ""));
        let mut parts: Vec<&str> = combined.split('\n').collect();
        self.partial = parts.pop().unwrap_or_default().to_owned();
        let mut done = Vec::new();
        for line in parts {
            if self.view.in_fence() || !is_memory_line(line) {
                done.extend(self.view.feed(line));
            }
        }
        self.emit(&done, status)
    }

    /// Flush any remaining partial line, close pending blocks/tables, and clear the live region.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    pub fn finish(&mut self) -> io::Result<()> {
        let rest = std::mem::take(&mut self.partial);
        let mut rows =
            if !rest.is_empty() && (self.view.in_fence() || !is_memory_line(&rest)) { self.view.feed(&rest) } else { Vec::new() };
        rows.extend(self.view.close());
        self.emit(&rows, "")?;
        self.region.close(&[])
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by tests and the interactive console in the next port step"))]
    pub fn into_inner(self) -> W {
        self.region.into_inner()
    }

    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
    fn emit(&mut self, rows: &[String], status: &str) -> io::Result<()> {
        // Hold blank rows until more visible text arrives so hidden memory lines never leave a gap.
        let mut ready = Vec::new();
        for row in rows {
            if is_blank(&strip_ansi(row)) {
                if self.wrote || !ready.is_empty() {
                    self.blank += 1;
                }
                continue;
            }
            if self.blank > 0 {
                ready.push(String::new());
                self.blank = 0;
            }
            ready.push(row.clone());
        }
        self.wrote = self.wrote || !ready.is_empty();
        if !self.live {
            if !ready.is_empty() {
                let text = format!("{}\n", ready.join("\n"));
                self.region.stream_mut().write_all(text.as_bytes())?;
                self.region.stream_mut().flush()?;
            }
            return Ok(());
        }
        let hide = !self.view.in_fence() && may_be_memory(&self.partial);
        let mut ahead = if !is_blank(&self.partial) && !hide { self.view.preview(&self.partial) } else { Vec::new() };
        let room = (self.lines_fn)().saturating_sub(4).max(3);
        if ahead.len() > room {
            ahead.drain(..ahead.len() - room);
        }
        if self.blank > 0 && !ahead.is_empty() {
            ahead.insert(0, String::new());
        }
        let mut shown = ahead;
        shown.push(String::new());
        if !status.is_empty() {
            shown.push(status.to_owned());
        }
        self.region.draw(&shown, None, &ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Color;

    #[test]
    fn memory_detection_hides_prefixes_but_not_ordinary_prose() {
        assert!(is_memory_line("MEMORIA(next): keep"));
        assert!(is_memory_line("  - **MEMORIA(decision)**: keep"));
        assert!(!is_memory_line("Memoria RAM: 16 GB"));
        assert!(may_be_memory(""));
        assert!(may_be_memory("  - MEM"));
        assert!(may_be_memory("MEMORIA("));
        assert!(may_be_memory("MEMORIA (next"));
        assert!(!may_be_memory("Memoria RAM"));
        assert!(!may_be_memory("Hello"));
    }

    #[test]
    fn live_answer_non_live_hides_memory_outside_code_fences() {
        let theme = Theme::new(Color::Full, true, 80);
        let mut ans = LiveAnswer::with_lines(Vec::<u8>::new(), &theme, false, 2, || 24);
        ans.write("Hello\nMEMORIA(next): secret\n```py\nMEMORIA(next): shown\n```\nDone", "").unwrap();
        ans.finish().unwrap();
        let text = strip_ansi(&String::from_utf8(ans.into_inner()).unwrap());
        assert!(text.contains("Hello") && text.contains("shown") && text.contains("Done"));
        assert!(!text.contains("secret"));
    }
}
