// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar dates as day counts, and the controller's local clock.

use super::DateTime;

/// The year, month and day of a day count from 1970-01-01 (the proleptic Gregorian calendar).
pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// The day count from 1970-01-01 of a calendar date.
pub(super) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let month = i64::from(month);
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The local calendar fields of an instant, microseconds left at 0.
#[cfg(unix)]
pub(super) fn local_fields(secs: i64) -> Option<DateTime> {
    // `time_t` is not named: `libc` deprecates the alias on musl.
    let seconds = secs as _;
    // SAFETY: `tm` is plain data that `localtime_r` fills, and `seconds` is only read.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&seconds, &mut tm).is_null() {
            return None;
        }
        tm
    };
    let field = |value: libc::c_int| u32::try_from(value).ok();
    Some(DateTime {
        year: i64::from(tm.tm_year) + 1900,
        month: field(tm.tm_mon + 1)?,
        day: field(tm.tm_mday)?,
        hour: field(tm.tm_hour)?,
        minute: field(tm.tm_min)?,
        second: field(tm.tm_sec)?,
        microsecond: 0,
        kind: super::Kind::DateTime,
        zone: None,
    })
}

#[cfg(not(unix))]
pub(super) fn local_fields(_secs: i64) -> Option<DateTime> {
    None
}

/// `mktime` of the fields: the instant they name on the controller's local clock.
#[cfg(unix)]
pub(super) fn local_epoch(at: &DateTime) -> Option<i64> {
    let field = |value: u32| libc::c_int::try_from(value).ok();
    // SAFETY: `tm` is plain data, and `mktime` only reads and normalises it.
    let seconds = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = libc::c_int::try_from(at.year - 1900).ok()?;
        tm.tm_mon = field(at.month)? - 1;
        tm.tm_mday = field(at.day)?;
        tm.tm_hour = field(at.hour)?;
        tm.tm_min = field(at.minute)?;
        tm.tm_sec = field(at.second)?;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm)
    };
    Some(seconds as i64)
}

#[cfg(not(unix))]
pub(super) fn local_epoch(_at: &DateTime) -> Option<i64> {
    None
}
