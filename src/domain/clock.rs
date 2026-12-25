//! Dates and times without a date crate: UTC in files, local where the user
//! reads them.

use std::time::{SystemTime, UNIX_EPOCH};

/// Now, as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now() -> String {
    stamp(seconds())
}

/// Now, as harnesses write it in their transcripts: `...SS.mmmZ`.
pub fn now_ms() -> String {
    stamp_ms(millis())
}

pub fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Milliseconds since 1970-01-01, written as [`now_ms`] does.
pub fn stamp_ms(ms: u64) -> String {
    format!("{}.{:03}Z", stamp(ms / 1000).trim_end_matches('Z'), ms % 1000)
}

/// `YYYY-MM-DDTHH:MM:SS...` (UTC) as seconds since 1970-01-01. Fractions and
/// the zone mark are ignored.
pub fn parse(t: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + s).ok()
}

/// `45s`, `14m`, `3h`, `2d`.
pub fn span(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// `45s`, `1m 05s`, `2h 03m`.
pub fn lasted(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

fn zoned(t: u64) -> libc::tm {
    let t = t as libc::time_t;
    // SAFETY: both pointers are to live values; `tm` is plain data.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

/// When the local hour of `t` began. Not a multiple of 3600 in every zone.
pub fn hour(t: u64) -> u64 {
    let tm = zoned(t);
    t.saturating_sub((tm.tm_min * 60 + tm.tm_sec) as u64)
}

/// The local hour of the day, 0 to 23.
pub fn hour_of_day(t: u64) -> u32 {
    zoned(t).tm_hour as u32
}

/// When the local day `back` days before that of `t` began: a day of 23 or
/// 25 hours counts as one.
pub fn day(t: u64, back: u32) -> u64 {
    let mut tm = zoned(t);
    (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (0, 0, 0, -1);
    tm.tm_mday -= back as i32;
    // SAFETY: `tm` is a live value; mktime only reads and normalizes it.
    u64::try_from(unsafe { libc::mktime(&mut tm) }).unwrap_or(0)
}

/// `23 Dec`, by the user's clock.
pub fn date(t: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let t = zoned(t);
    format!("{} {}", t.tm_mday, MONTHS[t.tm_mon.clamp(0, 11) as usize])
}

/// `14:52`, by the user's clock.
pub fn time(t: u64) -> String {
    let t = zoned(t);
    format!("{:02}:{:02}", t.tm_hour, t.tm_min)
}

/// When something ended, as the user's clock says it: `14:52`, or `23 Dec`
/// when that was not today. Both in seconds since the epoch.
pub fn local(secs: u64, now: u64) -> String {
    let (t, today) = (zoned(secs), zoned(now));
    if (t.tm_year, t.tm_yday) == (today.tm_year, today.tm_yday) {
        time(secs)
    } else {
        date(secs)
    }
}

pub fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A count of seconds since 1970-01-01, as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn stamp(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (h, m, s) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!("{}T{h:02}:{m:02}:{s:02}Z", civil(days as i64))
}

/// The date of a day count since 1970-01-01 (Hinnant's algorithm).
fn civil(days: i64) -> String {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_is_the_inverse_of_stamp() {
        for t in [0, 951_782_400, 1_798_000_000, 1_798_000_123] {
            assert_eq!(parse(&stamp(t)), Some(t));
        }
        assert_eq!(parse("2026-12-22T17:34:17.123Z"), parse("2026-12-22T17:34:17Z"));
        assert_eq!(parse("nope"), None);
        assert_eq!(
            (span(59), span(61), span(7200), span(200_000)),
            ("59s".into(), "1m".into(), "2h".into(), "2d".into())
        );
    }

    #[test]
    fn a_time_of_today_or_a_date() {
        // Whatever the zone: the same moment is today, two days ago is not.
        let t = 1_798_000_000;
        assert_eq!(local(t, t).as_bytes()[2], b':');
        assert!(
            local(t - 2 * 86_400, t).ends_with(" Dec"),
            "{}",
            local(t - 2 * 86_400, t)
        );
    }

    /// The tests' zone is that of `tests/common/environment.rs`.
    #[test]
    fn local_hours_and_days() {
        let at = |t: &str| parse(t).unwrap();
        let t = at("2026-12-22T23:40:10Z");
        assert_eq!(hour(t), at("2026-12-22T23:00:00Z"));
        assert_eq!((hour_of_day(t), time(t), date(t)), (0, "00:40".into(), "23 Dec".into()));
        assert_eq!(day(t, 0), at("2026-12-22T23:00:00Z"));
        assert_eq!(day(t, 23), at("2026-11-29T23:00:00Z"), "over the month's start");
        // Summer time ended on 25 October: that day had 25 hours.
        let t = at("2026-10-26T12:00:00Z");
        assert_eq!(day(t, 0), at("2026-10-25T23:00:00Z"));
        assert_eq!(day(t, 1), at("2026-10-24T22:00:00Z"));
    }

    #[test]
    fn dates() {
        assert_eq!(civil(0), "1970-01-01");
        assert_eq!(civil(19_723), "2024-01-01");
        assert_eq!(civil(19_782), "2024-02-29");
    }

    #[test]
    fn stamps() {
        assert_eq!(stamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(stamp(19_782 * 86_400 + 3661), "2024-02-29T01:01:01Z");
    }
}
