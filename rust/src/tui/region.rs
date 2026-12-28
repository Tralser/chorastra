//! A small redrawable region at the bottom of the terminal that leaves permanent output in normal scrollback.

use std::io::{self, Write};

use crate::term;

#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub struct Region<W: Write> {
    stream: W,
    row: usize,
    open: bool,
}

#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
impl<W: Write> Region<W> {
    pub fn new(stream: W) -> Self {
        Self { stream, row: 0, open: false }
    }

    /// Replace the region with `rows`, optionally leaving `above` as permanent scrollback lines before it.
    pub fn draw(&mut self, rows: &[String], cursor: Option<(usize, usize)>, above: &[String]) -> io::Result<()> {
        let mut out = String::new();
        out.push_str(term::HIDE_CURSOR);
        out.push('\r');
        out.push_str(&term::cursor_up(self.row));
        out.push_str(term::CLEAR_DOWN);
        for row in above {
            out.push_str(row);
            out.push('\n');
        }
        out.push_str(&rows.join("\n"));
        self.row = rows.len().saturating_sub(1);
        if let Some((row, col)) = cursor {
            out.push('\r');
            out.push_str(&term::cursor_up(self.row.saturating_sub(row)));
            out.push_str(&term::cursor_right(col));
            out.push_str(term::SHOW_CURSOR);
            self.row = row;
        }
        self.open = true;
        self.stream.write_all(out.as_bytes())?;
        self.stream.flush()
    }

    /// Erase the region, optionally leaving `above` as permanent text, and restore the visible cursor.
    pub fn close(&mut self, above: &[String]) -> io::Result<()> {
        if self.open || !above.is_empty() {
            self.draw(&[String::new()], None, above)?;
            self.stream.write_all(term::SHOW_CURSOR.as_bytes())?;
            self.stream.flush()?;
        }
        self.row = 0;
        self.open = false;
        Ok(())
    }

    pub fn stream_mut(&mut self) -> &mut W {
        &mut self.stream
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by tests and the interactive console in the next port step"))]
    pub fn into_inner(self) -> W {
        self.stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_positions_cursor_and_close_restores_visibility() {
        let mut region = Region::new(Vec::<u8>::new());
        region.draw(&["top".into(), "mid".into(), "bot".into()], Some((1, 6)), &[]).unwrap();
        let first = String::from_utf8(region.stream_mut().clone()).unwrap();
        assert!(first.contains("\x1b[?25l\r\x1b[Jtop\nmid\nbot\r\x1b[1A\x1b[6C\x1b[?25h"));
        region.close(&["kept".into()]).unwrap();
        let all = String::from_utf8(region.into_inner()).unwrap();
        assert!(all.ends_with("\x1b[?25l\r\x1b[1A\x1b[Jkept\n\x1b[?25h"));
    }
}
