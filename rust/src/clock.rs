//! Dates and the local time of this computer.

use std::ffi::c_int;

const DAY: i64 = 86_400;

/// Days since 1970 of a civil date. Years start in March here, so that leap days come last.
pub fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, year_of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

/// The civil date of a day count since 1970.
pub fn date(days: i64) -> (i64, i64, i64) {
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

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64())
}

/// A moment on the local calendar and clock.
pub struct Local {
    /// Days since 1970.
    pub count: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
}

pub fn on_calendar(at: f64) -> Option<Local> {
    let reading = local(at.floor() as i64)?;
    let (count, time) = (reading.div_euclid(DAY), reading.rem_euclid(DAY));
    let (_, month, day) = date(count);
    Some(Local { count, month, day, hour: time / 3600, minute: time / 60 % 60, second: time % 60 })
}

/// The local day of a moment, counted since 1970.
pub fn day_of(at: f64) -> Option<i64> {
    on_calendar(at).map(|at| at.count)
}

/// A local moment as `20261223-101500`.
pub fn compact(at: f64) -> Option<String> {
    let at = on_calendar(at)?;
    Some(format!("{}-{:02}{:02}{:02}", iso_day(at.count).replace('-', ""), at.hour, at.minute, at.second))
}

/// A local moment as `2026-12-23T10:15-03:00`.
pub fn local_minute(at: f64) -> Option<String> {
    let (whole, moment) = (at.floor() as i64, on_calendar(at)?);
    let ahead = (local(whole)? - whole) / 60;
    let (sign, minutes) = (if ahead < 0 { '-' } else { '+' }, ahead.abs());
    Some(format!("{}T{:02}:{:02}{sign}{:02}:{:02}", iso_day(moment.count), moment.hour, moment.minute, minutes / 60, minutes % 60))
}

/// A local moment as `2026-12-23 10:15`.
pub fn plain_minute(at: f64) -> Option<String> {
    let at = on_calendar(at)?;
    Some(format!("{} {:02}:{:02}", iso_day(at.count), at.hour, at.minute))
}

/// When a local day starts.
pub fn midnight(count: i64) -> Option<f64> {
    from_local(count * DAY, local).map(|at| at as f64)
}

/// A day count as `2026-12-23`.
pub fn iso_day(count: i64) -> String {
    let (year, month, day) = date(count);
    format!("{year:04}-{month:02}-{day:02}")
}

fn number(text: &str, range: std::ops::Range<usize>) -> Option<i64> {
    text.get(range).filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
}

fn day_count(text: &str) -> Option<i64> {
    let (year, month, day) = (number(text, 0..4)?, number(text, 5..7)?, number(text, 8..10)?);
    let count = days(year, month, day);
    let exists = (1..=9999).contains(&year) && date(count) == (year, month, day);
    (exists && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-').then_some(count)
}

/// The moment written as `2026-12-23T10:00:00.5Z`, with any offset or in local time. Nothing for other forms.
pub fn moment(text: &str) -> Option<f64> {
    let (day, clock) = (day_count(text)?, text.get(11..)?);
    let (hour, minute) = (number(clock, 0..2)?, number(clock, 3..5)?);
    if !matches!(text.as_bytes()[10], b'T' | b' ') || clock.as_bytes()[2] != b':' || hour > 23 || minute > 59 {
        return None;
    }
    let (mut rest, mut second, mut micros) = (&clock[5..], 0, 0);
    if let Some(after) = rest.strip_prefix(':') {
        second = number(after, 0..2).filter(|&second| second < 60)?;
        rest = &after[2..];
        if let Some(after) = rest.strip_prefix('.') {
            let digits = after.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(after.len());
            micros = number(after, 0..digits).filter(|_| (1..=6).contains(&digits))? * 10i64.pow(6 - digits as u32);
            rest = &after[digits..];
        }
    }
    let reading = day * DAY + hour * 3600 + minute * 60 + second;
    let whole = match rest {
        "" => from_local(reading, local)?,
        "Z" => reading,
        _ => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (hours, minutes) = (number(rest, 1..3)?, number(rest, 4..6)?);
            if rest.len() != 6 || rest.as_bytes()[3] != b':' || hours > 23 || minutes > 59 {
                return None;
            }
            reading - sign * (hours * 3600 + minutes * 60)
        }
    };
    Some((whole * 1_000_000 + micros) as f64 / 1e6)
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
    if filled {
        return Some(
            days(field(parts.year) + 1900, field(parts.month) + 1, field(parts.day)) * DAY
                + field(parts.hour) * 3600
                + field(parts.minute) * 60
                + field(parts.second),
        );
    }
    #[cfg(windows)]
    {
        win_local(at)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Fallback local-time conversion on Windows for dates before 1970 (`1601-01-01`..`9999-12-31`), matching CPython's
/// `FILETIME`-backed `datetime.timestamp()` range.
#[cfg(windows)]
fn win_local(at: i64) -> Option<i64> {
    const EPOCH_OFFSET: i64 = 11_644_473_600;
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(ft: *const FileTime, st: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(tz: *const std::ffi::c_void, utc: *const SystemTime, local: *mut SystemTime) -> i32;
    }
    let ticks = u64::try_from(at.checked_add(EPOCH_OFFSET)?).ok()?.checked_mul(10_000_000)?;
    let ft = FileTime { low: ticks as u32, high: (ticks >> 32) as u32 };
    let (mut utc_st, mut local_st) = (SystemTime::default(), SystemTime::default());
    // SAFETY: valid POD structs with null timezone pointer meaning the system's current timezone.
    let ok = unsafe {
        FileTimeToSystemTime(&ft, &mut utc_st) != 0 && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_st, &mut local_st) != 0
    };
    ok.then(|| {
        days(i64::from(local_st.year), i64::from(local_st.month), i64::from(local_st.day)) * DAY
            + i64::from(local_st.hour) * 3600
            + i64::from(local_st.minute) * 60
            + i64::from(local_st.second)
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
            assert_eq!(day_count(text), None, "{text}");
        }
    }

    #[test]
    fn moments_with_offsets_and_fractions() {
        for text in ["2026-12-23T10:00:00Z", "2026-12-23 07:00:00-03:00", "2026-12-23T15:30+05:30"] {
            assert_eq!(moment(text), Some(1_798_020_000.0), "{text}");
        }
        assert_eq!(moment("2026-12-23T10:00:00.25Z"), Some(1_798_020_000.25));
        for text in ["", "soon", "2026-12-23", "2026-12-23T10:00:00 Z", "2026-12-23T25:00Z", "2026-12-23T10:00+0", "2026-12-23T10:00:00.Z"]
        {
            assert_eq!(moment(text), None, "{text}");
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
