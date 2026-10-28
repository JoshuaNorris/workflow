//! What the time is here: seconds since the epoch, and where this machine's
//! days begin and end.
//!
//! Forty lines rather than a crate, for the same reason as [`crate::dirs`]:
//! the whole of what is wanted is "when did today start" and "what does that
//! read as on a clock", and the platform already knows the one fact that is
//! hard — this machine's offset from UTC at a given moment, daylight saving
//! included. Everything else is the arithmetic of a calendar, which is the
//! same everywhere and is written out here once.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds in a day, for the arithmetic below and its callers.
pub const DAY: u64 = 86_400;

/// Now, in seconds since the epoch.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Now, in milliseconds since the epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A moment as this machine's wall clock reads it: seconds since the epoch,
/// moved by the local offset at that moment. Only good for reading off a
/// date or a time of day — it is not a moment of its own.
pub fn local(unix: u64) -> u64 {
    (unix as i64 + offset(unix)).max(0) as u64
}

/// When the local day holding `unix` began, as a real moment.
///
/// Worked out from the offset at `unix` itself, which is wrong by an hour on
/// the two days a year the clocks change, for the hours between midnight and
/// the change. A record kept for a person to read survives that.
pub fn midnight(unix: u64) -> u64 {
    let wall = local(unix);
    let start = wall - wall % DAY;
    (start as i64 - offset(unix)).max(0) as u64
}

/// When the week holding `unix` began, as a real moment: the Monday midnight
/// before it, the way a working week is counted.
pub fn monday(unix: u64) -> u64 {
    let start = midnight(unix);
    let back = (weekday(unix) as u64 + 6) % 7;
    midnight(start.saturating_sub(back * DAY) + DAY / 2)
}

/// The day of the week, with Sunday as 0, as this machine's calendar says.
pub fn weekday(unix: u64) -> u32 {
    // The epoch was a Thursday.
    ((local(unix) / DAY + 4) % 7) as u32
}

/// The local date, as year, month (1–12) and day (1–31).
pub fn date(unix: u64) -> (i64, u32, u32) {
    civil((local(unix) / DAY) as i64)
}

/// The local time of day, as hours and minutes.
pub fn time_of_day(unix: u64) -> (u32, u32) {
    let secs = local(unix) % DAY;
    ((secs / 3600) as u32, (secs % 3600 / 60) as u32)
}

/// The calendar date `days` after the epoch. Howard Hinnant's
/// `civil_from_days`, which is exact for every date anyone will ask about.
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Days since the epoch for a calendar date: the inverse of [`civil`].
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// This machine's offset from UTC at `unix`, in seconds east.
#[cfg(unix)]
pub fn offset(unix: u64) -> i64 {
    let t = unix as libc::time_t;
    // SAFETY: `localtime_r` writes only into the `tm` it is handed, which
    // lives for the whole call.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff as i64
    }
}

/// The same on Windows: the moment turned into a UTC calendar time, that
/// turned into a local one by the zone's own rules for that date, and the
/// difference read back.
#[cfg(windows)]
pub fn offset(unix: u64) -> i64 {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    // FILETIME counts hundreds of nanoseconds from 1601.
    let ticks = (unix + 11_644_473_600) * 10_000_000;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: each call reads and writes only the structs it is handed, all
    // of which live on this stack frame for the whole call. A null zone means
    // the one this machine is set to.
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut here: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) == 0
        {
            return 0;
        }
        let days = days_from_civil(
            i64::from(here.wYear),
            u32::from(here.wMonth),
            u32::from(here.wDay),
        );
        let wall = days * DAY as i64
            + i64::from(here.wHour) * 3600
            + i64::from(here.wMinute) * 60
            + i64::from(here.wSecond);
        wall - unix as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_goes_both_ways() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_754), (2026, 10, 28));
        for days in [-1000, 0, 59, 60, 10_957, 20_754, 40_000] {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn a_day_starts_at_a_local_midnight_and_a_week_on_a_monday() {
        let now = now();
        let start = midnight(now);
        assert!(start <= now && now - start < DAY + 3600);
        assert_eq!(time_of_day(start), (0, 0));
        let week = monday(now);
        assert!(week <= start);
        assert_eq!(weekday(week), 1, "a Monday");
        assert_eq!(time_of_day(week), (0, 0));
    }

    #[test]
    fn the_offset_is_whole_quarter_hours_and_less_than_a_day() {
        let off = offset(now());
        assert_eq!(off % 900, 0, "{off}");
        assert!(off.abs() < DAY as i64);
    }
}
