//! Text helpers that give exactly the same result as the Python engine.

use crate::unicode_tables::{BASES, DIGITS, MARKS, PARTS, UNPRINTABLE, contains};

pub fn is_space(ch: char) -> bool {
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

/// Collapse every run of white space into one space.
pub fn squeeze(text: &str) -> String {
    text.split(is_space).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn is_blank(text: &str) -> bool {
    text.chars().all(is_space)
}

pub fn is_printable(ch: char) -> bool {
    ch == ' ' || !contains(&UNPRINTABLE, ch)
}

pub fn is_digit(ch: char) -> bool {
    ch.is_ascii_digit() || !ch.is_ascii() && contains(&DIGITS, ch)
}

/// Lowercase text without accents, to compare what people write.
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.to_lowercase().chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else if let Ok(at) = BASES.binary_search_by_key(&ch, |pair| pair.0) {
            out.push(BASES[at].1);
        } else if let Ok(at) = PARTS.binary_search_by_key(&ch, |pair| pair.0) {
            out.push_str(PARTS[at].1);
        } else if let '\u{ac00}'..='\u{d7a3}' = ch {
            // A Korean syllable is made of two or three letters.
            let at = ch as u32 - 0xac00;
            let letters = [0x1100 + at / 588, 0x1161 + at % 588 / 28, 0x11a7 + at % 28];
            out.extend(letters.iter().take(if at.is_multiple_of(28) { 2 } else { 3 }).filter_map(|&code| char::from_u32(code)));
        } else if !contains(&MARKS, ch) {
            out.push(ch);
        }
    }
    out
}

pub fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut chars) = (0, text.char_indices().peekable());
    while let Some((at, ch)) = chars.next() {
        if !matches!(ch, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            continue;
        }
        out.push(&text[start..at]);
        start = at + ch.len_utf8();
        if ch == '\r' && chars.next_if(|&(_, next)| next == '\n').is_some() {
            start += 1;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

fn is_break(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ')
}

pub fn expand_tabs(text: &str, size: usize) -> String {
    let (mut out, mut column) = (String::with_capacity(text.len()), 0);
    for ch in text.chars() {
        match ch {
            '\t' => {
                let cells = size - column % size;
                out.extend(std::iter::repeat_n(' ', cells));
                column += cells;
            }
            '\n' | '\r' => {
                out.push(ch);
                column = 0;
            }
            _ => {
                out.push(ch);
                column += 1;
            }
        }
    }
    out
}

/// Words and the spaces between them, as separate pieces.
fn pieces(text: &str) -> Vec<Vec<char>> {
    let mut out: Vec<Vec<char>> = Vec::new();
    for ch in text.chars() {
        match out.last_mut() {
            Some(piece) if is_break(piece[0]) == is_break(ch) => piece.push(ch),
            _ => out.push(vec![ch]),
        }
    }
    out
}

/// Wrap one paragraph by characters: long words are cut, hyphens are not break points.
/// `keep_breaks` leaves line breaks inside the paragraph as they are instead of turning them into spaces.
pub fn wrap(text: &str, width: usize, first: &str, rest: &str, keep_breaks: bool) -> Vec<String> {
    let mut text = expand_tabs(text, 8);
    if !keep_breaks {
        text = text.chars().map(|ch| if is_break(ch) { ' ' } else { ch }).collect();
    }
    let blank = |piece: &Vec<char>| piece.iter().all(|&ch| is_space(ch));
    let mut pending = pieces(&text);
    pending.reverse();
    let mut out: Vec<String> = Vec::new();
    while !pending.is_empty() {
        let indent = if out.is_empty() { first } else { rest };
        let room = width as isize - indent.chars().count() as isize;
        if !out.is_empty() && pending.last().is_some_and(blank) {
            pending.pop();
        }
        let (mut line, mut used): (Vec<Vec<char>>, isize) = (Vec::new(), 0);
        while let Some(piece) = pending.pop_if(|piece| used + piece.len() as isize <= room) {
            used += piece.len() as isize;
            line.push(piece);
        }
        if let Some(long) = pending.last_mut().filter(|piece| piece.len() as isize > room) {
            let cut = if room < 1 { 1 } else { (room - used) as usize };
            let tail = long.split_off(cut);
            line.push(std::mem::replace(long, tail));
        }
        if line.last().is_some_and(blank) {
            line.pop();
        }
        if !line.is_empty() {
            out.push(indent.chars().chain(line.into_iter().flatten()).collect());
        }
    }
    out
}

/// Round half to even at one decimal, as printed.
pub fn one_decimal(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

pub fn length(text: &str) -> usize {
    text.chars().count()
}

/// The first characters of a text.
pub fn first(text: &str, count: usize) -> &str {
    text.char_indices().nth(count).map_or(text, |(at, _)| &text[..at])
}

/// A whole number with a comma between thousands.
pub fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::from(if value < 0 { "-" } else { "" });
    for (n, digit) in digits.chars().enumerate() {
        if n > 0 && (digits.len() - n).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_count_characters() {
        assert_eq!((length("añ🎵"), first("añ🎵", 2), first("añ", 9)), (3, "añ", "añ"));
    }

    #[test]
    fn thousands_are_separated() {
        assert_eq!([0, 999, 1000, -1234567].map(thousands), ["0", "999", "1,000", "-1,234,567"]);
    }

    #[test]
    fn wrapping_cuts_long_words_and_drops_spaces_at_the_edges() {
        assert_eq!(wrap("one two  three", 8, "", "", false), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4, "", "", false), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a well-known word", 8, "> ", "  ", false), ["> a well", "  -known", "  word"]);
        assert!(wrap("", 8, "", "", false).is_empty());
    }

    #[test]
    fn folding_removes_case_and_accents() {
        assert_eq!(fold("ÁRBOL Ñandú e\u{301} ΣΑΣ 각"), "arbol nandu e σας \u{1100}\u{1161}\u{11a8}");
    }

    #[test]
    fn lines_follow_every_kind_of_break() {
        assert_eq!(lines("a\r\nb\rc\u{2028}d\n"), ["a", "b", "c", "d"]);
        assert_eq!(lines("\n\n"), ["", ""]);
        assert!(lines("").is_empty());
    }
}
