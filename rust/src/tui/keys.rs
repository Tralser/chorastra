//! Keyboard decoding and raw terminal input shared by the editor, pickers, and live answer watcher.
//!
//! Because release builds use `panic = "abort"`, `Drop` alone does not run on panic; a one-time panic hook and
//! Ctrl+C/signal handler invoke `restore_terminal()` so the terminal mode and cursor are always restored.

use std::io;
use std::sync::Once;
use std::time::{Duration, Instant};

use super::keys_os;

pub(super) const PASTE_START: &str = "\x1b[200~";
pub(super) const PASTE_END: &str = "\x1b[201~";

/// Normalized keyboard event shared by the editor, pickers, and live-answer watcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Esc,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    WordLeft,
    WordRight,
    Backspace,
    Delete,
    Newline,
    Resize,
    CtrlC,
    CtrlD,
    CtrlL,
    CtrlU,
    CtrlW,
    Char(char),
}

impl Key {
    /// Convert a Python-compatible key name (e.g. `"<enter>"`, `"a"`, `"\t"`) into a `Key`.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by tests and the debug TUI harness"))]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "<enter>" => Self::Enter,
            "<esc>" => Self::Esc,
            "<tab>" => Self::Tab,
            "<backtab>" => Self::BackTab,
            "<up>" => Self::Up,
            "<down>" => Self::Down,
            "<left>" => Self::Left,
            "<right>" => Self::Right,
            "<home>" => Self::Home,
            "<end>" => Self::End,
            "<word-left>" => Self::WordLeft,
            "<word-right>" => Self::WordRight,
            "<backspace>" => Self::Backspace,
            "<delete>" => Self::Delete,
            "<newline>" => Self::Newline,
            "<resize>" => Self::Resize,
            "<ctrl-c>" => Self::CtrlC,
            "<ctrl-d>" => Self::CtrlD,
            "<ctrl-l>" => Self::CtrlL,
            "<ctrl-u>" => Self::CtrlU,
            "<ctrl-w>" => Self::CtrlW,
            other => {
                let mut chars = other.chars();
                let ch = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Self::Char(ch)
            }
        })
    }

    /// Format as the Python-compatible key name used in `chorastra.tui`.
    #[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by tests and the debug TUI harness"))]
    pub fn to_name(&self) -> String {
        match self {
            Self::Enter => "<enter>".into(),
            Self::Esc => "<esc>".into(),
            Self::Tab => "<tab>".into(),
            Self::BackTab => "<backtab>".into(),
            Self::Up => "<up>".into(),
            Self::Down => "<down>".into(),
            Self::Left => "<left>".into(),
            Self::Right => "<right>".into(),
            Self::Home => "<home>".into(),
            Self::End => "<end>".into(),
            Self::WordLeft => "<word-left>".into(),
            Self::WordRight => "<word-right>".into(),
            Self::Backspace => "<backspace>".into(),
            Self::Delete => "<delete>".into(),
            Self::Newline => "<newline>".into(),
            Self::Resize => "<resize>".into(),
            Self::CtrlC => "<ctrl-c>".into(),
            Self::CtrlD => "<ctrl-d>".into(),
            Self::CtrlL => "<ctrl-l>".into(),
            Self::CtrlU => "<ctrl-u>".into(),
            Self::CtrlW => "<ctrl-w>".into(),
            Self::Char(ch) => ch.to_string(),
        }
    }
}

fn control_key(ch: char) -> Option<Key> {
    Some(match ch {
        '\r' => Key::Enter,
        '\n' => Key::Newline,
        '\t' => Key::Tab,
        '\x7f' | '\x08' => Key::Backspace,
        '\x1b' => Key::Esc,
        '\x03' => Key::CtrlC,
        '\x04' => Key::CtrlD,
        '\x0c' => Key::CtrlL,
        '\x15' => Key::CtrlU,
        '\x17' => Key::CtrlW,
        '\x01' => Key::Home,
        '\x05' => Key::End,
        _ => return None,
    })
}

fn escape_key(seq: &str) -> Option<Key> {
    Some(match seq {
        "[A" | "OA" => Key::Up,
        "[B" | "OB" => Key::Down,
        "[C" | "OC" => Key::Right,
        "[D" | "OD" => Key::Left,
        "[H" | "OH" | "[1~" => Key::Home,
        "[F" | "OF" | "[4~" => Key::End,
        "[3~" => Key::Delete,
        "[Z" => Key::BackTab,
        "[1;5C" | "f" => Key::WordRight,
        "[1;5D" | "b" => Key::WordLeft,
        "\r" | "\n" => Key::Newline,
        _ => return None,
    })
}

/// Match `\[[0-9;]*[A-Za-z~]|O[A-Z]|[\r\nbf]` at the start of `rest` (right after `\x1b`).
fn match_escape_body(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    let &first = bytes.first()?;
    if first == b'[' {
        let mut at = 1;
        while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b';') {
            at += 1;
        }
        let &end = bytes.get(at)?;
        if end.is_ascii_alphabetic() || end == b'~' {
            return Some(&rest[..=at]);
        }
        return None;
    }
    if first == b'O' {
        let &second = bytes.get(1)?;
        if second.is_ascii_uppercase() {
            return Some(&rest[..2]);
        }
        return None;
    }
    matches!(first, b'\r' | b'\n' | b'b' | b'f').then(|| &rest[..1])
}

/// Translate raw POSIX terminal input into normalized keys, keeping pasted line breaks as `Key::Newline`.
/// Matches `chorastra.tui.decode_posix` character-for-character.
#[cfg_attr(all(windows, not(any(test, debug_assertions))), expect(dead_code, reason = "used by POSIX terminal input and tests"))]
pub fn decode_posix(data: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < data.len() {
        if data[i..].starts_with(PASTE_START) {
            let content_start = i + PASTE_START.len();
            let end = data[i..].find(PASTE_END).map_or(data.len(), |off| i + off);
            let pasted = data[content_start..end].replace("\r\n", "\n");
            for ch in pasted.chars() {
                if ch == '\r' || ch == '\n' {
                    keys.push(Key::Newline);
                } else if ch == '\t' || ch >= ' ' {
                    keys.push(Key::Char(ch));
                }
            }
            i = (end + PASTE_END.len()).min(data.len());
            continue;
        }
        if data.as_bytes()[i] == b'\x1b'
            && i + 1 < data.len()
            && let Some(seq) = match_escape_body(&data[i + 1..])
        {
            if let Some(key) = escape_key(seq) {
                keys.push(key);
            }
            i += 1 + seq.len();
            continue;
        }
        let Some(ch) = data[i..].chars().next() else { break };
        if let Some(key) = control_key(ch) {
            keys.push(key);
        } else if ch >= ' ' {
            keys.push(Key::Char(ch));
        }
        i += ch.len_utf8();
    }
    keys
}

/// Pure representation of one Windows `INPUT_RECORD` for unit-testable decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(all(not(windows), not(any(test, debug_assertions))), expect(dead_code, reason = "used by Windows input decoding and tests"))]
pub enum WinRecord {
    Resize,
    Key { down: bool, repeat: u16, vk: u16, ch: u16, state: u32 },
    Other,
}

/// Decode a batch of Windows console input records, preserving UTF-16 surrogate pairs and pasted line breaks.
/// Matches `chorastra.tui._WindowsKeys.fill` and `_WindowsKeys._key`.
#[cfg_attr(all(not(windows), not(any(test, debug_assertions))), expect(dead_code, reason = "used by Windows input decoding and tests"))]
pub fn decode_windows_batch(records: &[WinRecord], high_surrogate: &mut Option<u16>) -> Vec<Key> {
    const CTRL: u32 = 0x000C;
    const SHIFT: u32 = 0x0010;
    const ALT: u32 = 0x0003;

    let mut keys = Vec::new();
    for &rec in records {
        match rec {
            WinRecord::Resize => keys.push(Key::Resize),
            WinRecord::Other => {}
            WinRecord::Key { down: false, .. } => {}
            WinRecord::Key { down: true, repeat, vk, ch, state } => {
                let count = repeat.max(1) as usize;
                let ctrl = state & CTRL != 0;
                let shift = state & SHIFT != 0;
                let alt = state & ALT != 0;
                for _ in 0..count {
                    if vk == 0x09 {
                        keys.push(if shift { Key::BackTab } else { Key::Tab });
                        continue;
                    }
                    if vk == 0x0D {
                        keys.push(if ctrl || shift || alt { Key::Newline } else { Key::Enter });
                        continue;
                    }
                    if ch == 0 {
                        let nav = match vk {
                            0x25 => Some(if ctrl { Key::WordLeft } else { Key::Left }),
                            0x26 => Some(Key::Up),
                            0x27 => Some(if ctrl { Key::WordRight } else { Key::Right }),
                            0x28 => Some(Key::Down),
                            0x24 => Some(Key::Home),
                            0x23 => Some(Key::End),
                            0x2E => Some(Key::Delete),
                            _ => None,
                        };
                        if let Some(key) = nav {
                            keys.push(key);
                        }
                        continue;
                    }
                    if (0xD800..=0xDBFF).contains(&ch) {
                        *high_surrogate = Some(ch);
                        continue;
                    }
                    if (0xDC00..=0xDFFF).contains(&ch) {
                        if let Some(hi) = high_surrogate.take() {
                            let scalar = 0x10000 + (((hi as u32) - 0xD800) << 10) + ((ch as u32) - 0xDC00);
                            if let Some(decoded) = char::from_u32(scalar) {
                                keys.push(Key::Char(decoded));
                            }
                        }
                        continue;
                    }
                    if let Some(decoded) = char::from_u32(ch as u32) {
                        if let Some(key) = control_key(decoded) {
                            keys.push(key);
                        } else if decoded >= ' ' {
                            keys.push(Key::Char(decoded));
                        }
                    }
                }
            }
        }
    }
    // Text arriving together with Enter in a single read batch was pasted: keep internal line breaks as text.
    let pasted = keys.iter().filter(|k| matches!(k, Key::Char(_))).count() > 1;
    let last = keys.len().saturating_sub(1);
    for (n, key) in keys.iter_mut().enumerate() {
        if *key == Key::Enter && pasted && n < last {
            *key = Key::Newline;
        }
    }
    keys
}

/// Abstract keyboard input source so `LineEditor` and `pick` can be tested deterministically without a console.
#[cfg_attr(not(any(test, debug_assertions)), expect(dead_code, reason = "used by the interactive console in the next port step"))]
pub trait KeySource {
    fn start(&mut self, signals: bool) -> io::Result<()>;
    fn stop(&mut self);
    fn get(&mut self, timeout: Option<Duration>) -> Option<Key>;

    /// Non-blocking poll for Esc or Ctrl+C while streaming; keeps other typed keys queued for the next prompt.
    fn poll_cancel(&mut self) -> bool {
        false
    }
}

/// Keyboard reader shared by the editor, pickers, and live answer watcher.
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub struct Keys {
    inner: keys_os::Reader,
}

impl Default for Keys {
    fn default() -> Self {
        Self::new()
    }
}

#[expect(dead_code, reason = "used by the interactive console in the next port step")]
impl Keys {
    pub fn new() -> Self {
        Self { inner: keys_os::Reader::new() }
    }

    /// Enter raw mode with Ctrl+C delivered as `Key::CtrlC`; restored automatically on drop or panic.
    pub fn enter(&mut self) -> io::Result<RawGuard<'_>> {
        self.start(false)?;
        Ok(RawGuard { keys: self })
    }

    /// Listen for Esc while output is streaming; Ctrl+C remains a normal interrupt that still restores the terminal.
    pub fn watch(&mut self) -> io::Result<Watch<'_>> {
        self.start(true)?;
        Ok(Watch { keys: self })
    }
}

impl KeySource for Keys {
    fn start(&mut self, signals: bool) -> io::Result<()> {
        install_panic_hook();
        self.inner.start(signals)
    }

    fn stop(&mut self) {
        self.inner.stop();
    }

    fn get(&mut self, timeout: Option<Duration>) -> Option<Key> {
        let end = timeout.map(|span| Instant::now() + span);
        while self.inner.queue.is_empty() {
            if let Some(deadline) = end
                && Instant::now() >= deadline
            {
                return None;
            }
            let wait = end.map_or(Duration::from_millis(250), |deadline| {
                deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(250))
            });
            self.inner.fill(wait);
        }
        self.inner.queue.pop_front()
    }

    fn poll_cancel(&mut self) -> bool {
        self.inner.fill(Duration::ZERO);
        if !self.inner.queue.iter().any(|k| matches!(k, Key::Esc | Key::CtrlC)) {
            return false;
        }
        self.inner.queue.clear();
        true
    }
}

/// RAII guard for raw keyboard mode; complements the panic hook on normal returns and errors.
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub struct RawGuard<'a> {
    keys: &'a mut Keys,
}

#[expect(dead_code, reason = "used by the interactive console in the next port step")]
impl RawGuard<'_> {
    pub fn keys(&mut self) -> &mut Keys {
        self.keys
    }
}

impl Drop for RawGuard<'_> {
    fn drop(&mut self) {
        self.keys.stop();
    }
}

/// Non-blocking watcher for Esc while streaming answers; preserves non-Esc typed keys for the next prompt.
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
pub struct Watch<'a> {
    keys: &'a mut Keys,
}

#[expect(dead_code, reason = "used by the interactive console in the next port step")]
impl Watch<'_> {
    pub fn escaped(&mut self) -> bool {
        self.keys.inner.fill(Duration::ZERO);
        if !self.keys.inner.queue.contains(&Key::Esc) {
            return false;
        }
        self.keys.inner.queue.clear();
        true
    }
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        self.keys.stop();
    }
}

/// Restore the terminal input mode, bracketed paste state, and cursor visibility unconditionally.
/// Safe to call from a panic hook (under `panic = "abort"`) or signal / console control handler.
#[expect(dead_code, reason = "used by panic hook and interactive console")]
pub fn restore_terminal() {
    keys_os::restore_terminal();
}

static PANIC_HOOK: Once = Once::new();

#[expect(dead_code, reason = "used when entering raw terminal mode")]
fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_input_decodes_sequences_pasted_lines_and_utf8() {
        assert_eq!(decode_posix("a\x1b[A\x1b[Z\x1b[1;5C\r"), [Key::Char('a'), Key::Up, Key::BackTab, Key::WordRight, Key::Enter]);
        assert_eq!(decode_posix("\x1b"), [Key::Esc]);
        assert_eq!(decode_posix("\x1b\r"), [Key::Newline]);
        assert_eq!(decode_posix("ñ😀\x7f\x03"), [Key::Char('ñ'), Key::Char('😀'), Key::Backspace, Key::CtrlC]);
        assert_eq!(decode_posix("\x1bñ\x1b😀"), [Key::Esc, Key::Char('ñ'), Key::Esc, Key::Char('😀')]);
        assert_eq!(decode_posix("\x1b[15~x"), [Key::Char('x')]);
        assert_eq!(
            decode_posix("\x1b[200~one\r\ntwo\t3\x1b[201~\r"),
            [
                Key::Char('o'),
                Key::Char('n'),
                Key::Char('e'),
                Key::Newline,
                Key::Char('t'),
                Key::Char('w'),
                Key::Char('o'),
                Key::Char('\t'),
                Key::Char('3'),
                Key::Enter,
            ]
        );
    }

    #[test]
    fn windows_records_decode_surrogate_pairs_dead_keys_modifiers_and_paste() {
        let mut hi = None;
        let key = |vk, ch, state| WinRecord::Key { down: true, repeat: 1, vk, ch, state };
        // UTF-16 surrogate pair for 😀 (U+1F600 = 0xD83D 0xDE00), dead key (ch=0, vk=0xDE), Shift+Tab, Ctrl+Enter, Ctrl+Left.
        let batch = [
            key(0xDE, 0, 0),
            key(0, 0xD83D, 0),
            key(0, 0xDE00, 0),
            key(0x09, 0, 0x0010),
            key(0x0D, 0x0D, 0x0008),
            key(0x25, 0, 0x0008),
            WinRecord::Resize,
        ];
        assert_eq!(decode_windows_batch(&batch, &mut hi), [Key::Char('😀'), Key::BackTab, Key::Newline, Key::WordLeft, Key::Resize]);
        assert_eq!(hi, None);

        // Multi-line pasted batch turns internal Enter into Newline while keeping a trailing Enter as Enter.
        let pasted = [key(0, b'a' as u16, 0), key(0x0D, 0x0D, 0), key(0, b'b' as u16, 0), key(0x0D, 0x0D, 0)];
        assert_eq!(decode_windows_batch(&pasted, &mut hi), [Key::Char('a'), Key::Newline, Key::Char('b'), Key::Enter]);
    }

    #[test]
    fn key_name_roundtrips_special_and_unicode_keys() {
        for name in ["<enter>", "<esc>", "<tab>", "<backtab>", "<word-left>", "<newline>", "<resize>", "ñ", "😀", "\t"] {
            let key = Key::from_name(name).expect("valid key name");
            assert_eq!(key.to_name(), name);
        }
        assert_eq!(Key::from_name("ab"), None);
    }
}
