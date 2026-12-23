//! Dates and the local time of this computer.

use std::ffi::c_int;

const DAY: i64 = 86_400;

/// Days since 1970 of a civil date. Years start in March here, so that leap days come last.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, year_of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

/// The civil date of a day count since 1970.
fn date(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let (era, day_of_era) = (shifted.div_euclid(146_097), shifted.rem_euclid(146_097));
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day_of_year - (153 * month_index + 2) / 5 + 1)
}

/// Seconds since 1970 as `2026-12-23T10:00:00Z`.
pub fn utc(seconds: i64) -> String {
    let (year, month, day) = date(seconds.div_euclid(DAY));
    let time = seconds.rem_euclid(DAY);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", time / 3600, time / 60 % 60, time % 60)
}

/// When a local day written as `YYYY-MM-DD` starts, or nothing when it is not a day.
pub fn start_of_day(text: &str) -> Option<f64> {
    let shape = text.len() == 10 && text.bytes().enumerate().all(|(at, b)| if at == 4 || at == 7 { b == b'-' } else { b.is_ascii_digit() });
    if !shape {
        return None;
    }
    let (year, month, day) = (text[..4].parse().ok()?, text[5..7].parse().ok()?, text[8..].parse().ok()?);
    let count = days(year, month, day);
    // The C library of Windows knows no local time before 1970.
    ((1971..3000).contains(&year) && date(count) == (year, month, day)).then(|| from_local(count * DAY, local))?.map(|at| at as f64)
}

/// The moment of a local reading, as Python resolves it: when the clock skips it, the later of both answers;
/// when the clock repeats it, the first time.
fn from_local(reading: i64, local: impl Fn(i64) -> Option<i64>) -> Option<i64> {
    let offset = local(reading)? - reading;
    let first = reading - offset;
    let shown = local(first)?;
    let other = if shown == reading {
        let before = first - DAY;
        let earlier = local(before)? - before;
        if earlier == offset {
            return Some(first);
        }
        earlier
    } else {
        shown - first
    };
    let second = reading - other;
    Some(if local(second)? == reading {
        second
    } else if shown == reading {
        first
    } else {
        first.max(second)
    })
}

/// What a local clock shows at a moment, counted as if it were UTC.
fn local(at: i64) -> Option<i64> {
    #[repr(C)]
    #[derive(Default)]
    struct Parts {
        second: c_int,
        minute: c_int,
        hour: c_int,
        day: c_int,
        month: c_int,
        year: c_int,
        _rest: [c_int; 3],
        _system: [i64; 4], // the zone fields that some systems add
    }
    let mut parts = Parts::default();
    // SAFETY: both calls write one `tm`, which `Parts` covers with room to spare, and read one 64-bit time.
    let filled = unsafe {
        #[cfg(windows)]
        {
            unsafe extern "C" {
                fn _localtime64_s(out: *mut Parts, at: *const i64) -> c_int;
            }
            _localtime64_s(&mut parts, &at) == 0
        }
        #[cfg(not(windows))]
        {
            unsafe extern "C" {
                fn localtime_r(at: *const i64, out: *mut Parts) -> *mut Parts;
            }
            !localtime_r(&at, &mut parts).is_null()
        }
    };
    let field = i64::from;
    filled.then(|| {
        days(field(parts.year) + 1900, field(parts.month) + 1, field(parts.day)) * DAY
            + field(parts.hour) * 3600
            + field(parts.minute) * 60
            + field(parts.second)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_day_counts_agree() {
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(-1), "1969-12-31T23:59:59Z");
        assert!((-800_000..1_500_000).step_by(37).all(|count| {
            let (year, month, day) = date(count);
            days(year, month, day) == count
        }));
        for text in ["2025-02-30", "2025-13-01", "2025-1-01", "today", "2025-00-10"] {
            assert_eq!(start_of_day(text), None, "{text}");
        }
    }

    #[test]
    fn midnights_that_are_skipped_or_repeated() {
        // A clock three hours behind that moves one hour at 10 days.
        let zone = |before: i64, after: i64| move |at: i64| Some(at + if at < 10 * DAY + 3 * 3600 { before } else { after } * 3600);
        assert_eq!(from_local(10 * DAY, zone(-3, -2)), Some(10 * DAY + 3 * 3600));
        assert_eq!(from_local(10 * DAY - 1800, zone(-3, -4)), Some(10 * DAY + 3 * 3600 - 1800));
        assert_eq!(from_local(20 * DAY, zone(-3, -4)), Some(20 * DAY + 4 * 3600));
    }
}
