//! Moments as text, in every form that Python's `datetime.fromisoformat` reads.

use super::{DAY, date, days, from_local, local};

/// The first digits of a text as a number, and what is left.
fn digits(text: &[u8], count: usize) -> Option<(i64, &[u8])> {
    let (digits, rest) = text.split_at_checked(count)?;
    digits.iter().all(u8::is_ascii_digit).then(|| (digits.iter().fold(0, |sum, digit| sum * 10 + i64::from(digit - b'0')), rest))
}

/// Where the day ends in a moment. What follows a week tells whether it names its day.
fn day_end(text: &[u8]) -> usize {
    match (text.get(4), text.get(5)) {
        _ if text.len() <= 7 => 7,
        (Some(b'-'), Some(b'W')) => {
            let names_its_day = text.get(8) == Some(&b'-') && !text.get(10).is_some_and(u8::is_ascii_digit);
            if names_its_day { 10 } else { 8 }
        }
        (Some(b'-'), _) => 10,
        (Some(b'W'), _) => {
            let end = 7 + text[7..].iter().take_while(|b| b.is_ascii_digit()).count();
            if end < 9 { end } else { 7 + end % 2 }
        }
        _ => 8,
    }
}

/// The Monday of the week with the first Thursday of a year. 1970 began on a Thursday.
fn first_monday(year: i64) -> i64 {
    let start = days(year, 1, 1);
    let since_monday = (start + 3).rem_euclid(7);
    start - since_monday + if since_monday > 3 { 7 } else { 0 }
}

/// Days since 1970 of `2026-12-23`, `20261223`, `2026-W52-3`, `2026W523`, `2026-W52` or `2026W52`.
fn day(text: &[u8]) -> Option<i64> {
    let (year, rest) = digits(text, 4)?;
    let has_dashes = rest.first() == Some(&b'-');
    let rest = if has_dashes { &rest[1..] } else { rest };
    let count = if let [b'W', rest @ ..] = rest {
        let (week, rest) = digits(rest, 2)?;
        let day = match rest {
            [] => 1,
            _ => single(if has_dashes { rest.strip_prefix(b"-")? } else { rest }, 1)?,
        };
        let monday = first_monday(year) + (week - 1) * 7;
        (week > 0 && (1..=7).contains(&day) && monday < first_monday(year + 1)).then_some(monday + day - 1)?
    } else {
        let (month, rest) = digits(rest, 2)?;
        let day = single(if has_dashes { rest.strip_prefix(b"-")? } else { rest }, 2)?;
        let count = days(year, month, day);
        (date(count) == (year, month, day)).then_some(count)?
    };
    (year > 0 && (1..=9999).contains(&date(count).0)).then_some(count)
}

/// A number that takes all of the text.
fn single(text: &[u8], count: usize) -> Option<i64> {
    digits(text, count).filter(|(_, rest)| rest.is_empty()).map(|(number, _)| number)
}

/// Millionths of a second of `10`, `10:15`, `1015`, `10:15:30` or `10:15:30.5`. The decimals after the sixth do not count.
fn time(text: &[u8]) -> Option<(i64, i64, i64, i64)> {
    let (hour, mut rest) = digits(text, 2)?;
    let has_colons = rest.first() == Some(&b':');
    let mut parts = [0; 2];
    for part in &mut parts {
        if !rest.is_empty() {
            (*part, rest) = digits(if has_colons { rest.strip_prefix(b":")? } else { rest }, 2)?;
        }
    }
    let mut micros = 0;
    if let [mark, decimals @ ..] = rest {
        let has_seconds = text.len() - rest.len() == if has_colons { 8 } else { 6 };
        if !has_seconds || !matches!(mark, b'.' | b',') || decimals.is_empty() || !decimals.iter().all(u8::is_ascii_digit) {
            return None;
        }
        micros = decimals.iter().chain(b"000000").take(6).fold(0, |sum, digit| sum * 10 + i64::from(digit - b'0'));
    }
    Some((hour, parts[0], parts[1], micros))
}

/// The moment written as `2026-12-23T10:00:00.5Z`, with any offset or in local time. Nothing for other forms.
pub fn moment(text: &str) -> Option<f64> {
    let text = text.replace('Z', "+00:00");
    let end = day_end(text.as_bytes());
    let count = day(text.as_bytes().get(..end)?)?;
    // Any character goes between the day and the time.
    let clock = text.get(end..)?.chars().next().map(|between| &text.as_bytes()[end + between.len_utf8()..]);
    let (own, offset) = clock
        .map_or((&b"00"[..], &[][..]), |clock| clock.split_at(clock.iter().position(|b| matches!(b, b'+' | b'-')).unwrap_or(clock.len())));
    let (hour, minute, second, micros) = time(own)?;
    let ends_the_day = (hour, minute, second, micros) == (24, 0, 0, 0);
    if minute > 59 || second > 59 || hour > 23 && !ends_the_day {
        return None;
    }
    let reading = count * DAY + hour * 3600 + minute * 60 + second;
    let whole = match offset {
        [] => from_local(reading, local)?,
        [sign, offset @ ..] => {
            let (hours, minutes, seconds, parts) = time(offset)?;
            let ahead = (hours * 3600 + minutes * 60 + seconds) * 1_000_000 + parts;
            if minutes > 59 || seconds > 59 || ahead >= DAY * 1_000_000 {
                return None;
            }
            return Some((reading * 1_000_000 + micros - if *sign == b'-' { -ahead } else { ahead }) as f64 / 1e6);
        }
    };
    Some((whole * 1_000_000 + micros) as f64 / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_with_offsets_and_fractions() {
        for text in [
            "2026-12-23T10:00:00Z",
            "2026-12-23 07:00:00-03:00",
            "2026-12-23T15:30+05:30",
            "20261223T100000Z",
            "2026-W52-3T10Z",
            "2026W523ñ1000+0000",
            "2026-12-23T10:00:00,0000009Z",
        ] {
            assert_eq!(moment(text), Some(1_798_020_000.0), "{text}");
        }
        assert_eq!(moment("2026-12-23T10:00:00.25Z"), Some(1_798_020_000.25));
        assert_eq!(moment("2026-W01T24:00Z"), moment("2025-12-30T00:00Z"));
        assert_eq!(moment("2026-12-23"), moment("2026-12-23T00:00:00"));
        for text in [
            "",
            "soon",
            "2026-12-23T10:00:00 Z",
            "2026-12-23T25:00Z",
            "2026-12-23T10:00+0",
            "2026-12-23T10:00:00.Z",
            "2026-13-01",
            "2026-02-29",
            "2026-W54",
            "2026-W01-8",
            "2026-1223",
            "2026-12-23T",
            "2026-12-23T24:01",
            "0000-01-01",
        ] {
            assert_eq!(moment(text), None, "{text}");
        }
    }
}
