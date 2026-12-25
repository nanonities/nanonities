//! Dates and times without a date crate: UTC in files, local where the user
//! reads them.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

/// A moment, in milliseconds since 1970-01-01. As text it is UTC,
/// `YYYY-MM-DDTHH:MM:SSZ`, with `.mmm` before the `Z` when it is not a whole
/// second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Timestamp(u64);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a time like 2026-12-25T09:30:00Z")]
pub struct BadTimestamp(String);

impl Timestamp {
    pub fn now() -> Self {
        Timestamp(millis())
    }

    pub const fn from_millis(ms: u64) -> Self {
        Timestamp(ms)
    }

    pub const fn millis(self) -> u64 {
        self.0
    }

    /// Whole seconds since 1970-01-01.
    pub const fn seconds(self) -> u64 {
        self.0 / 1000
    }

    /// The start of its second.
    pub const fn whole_second(self) -> Self {
        Timestamp(self.0 - self.0 % 1000)
    }

    fn read(t: &str) -> Option<Self> {
        let (whole, fraction) = match t.strip_suffix('Z')?.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (t.strip_suffix('Z')?, None),
        };
        let shape = |(i, b): (usize, u8)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        };
        if whole.len() != 19 || !whole.bytes().enumerate().all(shape) {
            return None;
        }
        let n = |r: std::ops::Range<usize>| whole[r].parse::<u64>().ok();
        let days = days(n(0..4)? as i64, n(5..7)? as i64, n(8..10)? as i64);
        // A day that is not in the calendar would be written as another one.
        let days = u64::try_from(days).ok().filter(|d| civil(*d as i64) == whole[..10])?;
        let (h, m, s) = (n(11..13)?, n(14..16)?, n(17..19)?);
        if h > 23 || m > 59 || s > 59 {
            return None;
        }
        let ms = match fraction {
            None => 0,
            Some(f) if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) => return None,
            Some(f) => format!("{f:0<3}")[..3].parse().ok()?,
        };
        Some(Timestamp((days * 86_400 + h * 3600 + m * 60 + s) * 1000 + ms))
    }
}

impl FromStr for Timestamp {
    type Err = BadTimestamp;

    fn from_str(t: &str) -> Result<Self, BadTimestamp> {
        Self::read(t).ok_or_else(|| BadTimestamp(t.to_string()))
    }
}

impl TryFrom<String> for Timestamp {
    type Error = BadTimestamp;

    fn try_from(t: String) -> Result<Self, BadTimestamp> {
        t.parse()
    }
}

impl From<Timestamp> for String {
    fn from(t: Timestamp) -> String {
        t.to_string()
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (days, rest) = (self.seconds() / 86_400, self.seconds() % 86_400);
        let (h, m, s) = (rest / 3600, rest % 3600 / 60, rest % 60);
        write!(f, "{}T{h:02}:{m:02}:{s:02}", civil(days as i64))?;
        match self.0 % 1000 {
            0 => f.write_str("Z"),
            ms => write!(f, ".{ms:03}Z"),
        }
    }
}

#[cfg(test)]
impl Timestamp {
    /// The moment a test writes out.
    pub(crate) fn at(t: &str) -> Self {
        t.parse().unwrap()
    }

    /// `n` minutes after 1970-01-01: before any real time.
    pub(crate) const fn minute(n: u64) -> Self {
        Timestamp(n * 60_000)
    }
}

pub fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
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

/// The day count since 1970-01-01 of a date (Hinnant's algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day count since 1970-01-01: the inverse of [`days`].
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
    fn a_time_is_read_as_it_is_written() {
        for ms in [0, 951_782_400_000, 1_798_000_000_000, 1_798_000_123_007] {
            let t = Timestamp(ms);
            assert_eq!(t.to_string().parse(), Ok(t));
        }
        for (text, written) in [
            ("2026-12-22T17:34:17Z", "2026-12-22T17:34:17Z"),
            ("2026-12-22T17:34:17.000Z", "2026-12-22T17:34:17Z"),
            ("2026-12-22T17:34:17.5Z", "2026-12-22T17:34:17.500Z"),
            ("2026-12-22T17:34:17.123987Z", "2026-12-22T17:34:17.123Z"),
            ("2024-02-29T01:01:01Z", "2024-02-29T01:01:01Z"),
        ] {
            assert_eq!(Timestamp::at(text).to_string(), written);
        }
        assert_eq!(
            Timestamp::at("2026-12-22T17:34:17.9Z").whole_second(),
            Timestamp::at("2026-12-22T17:34:17Z")
        );
    }

    #[test]
    fn what_is_no_moment_is_refused() {
        for t in [
            "",
            "nope",
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-00-10T00:00:00Z",
            "2026-12-00T00:00:00Z",
            "2026-12-22T24:00:00Z",
            "2026-12-22T17:60:00Z",
            "2026-12-22T17:34:60Z",
            "2026-12-22T17:34:17",
            "2026-12-22T17:34:17.Z",
            "2026-12-22T17:34:17.1x3Z",
            "2026-12-22T17:34:17+01:00",
            "2026-12-22T17:34:17.123+01:00Z",
            "2026-12-22 17:34:17Z",
            "+026-12-22T17:34:17Z",
            "1969-12-31T23:59:59Z",
            "é26-12-22T17:34:17Z",
        ] {
            assert_eq!(t.parse::<Timestamp>(), Err(BadTimestamp(t.into())));
        }
    }

    #[test]
    fn spans() {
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
        let at = |t: &str| Timestamp::at(t).seconds();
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
}
