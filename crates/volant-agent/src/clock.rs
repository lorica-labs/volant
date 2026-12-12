// SPDX-License-Identifier: GPL-3.0-or-later
//! Timestamps in the shape Ansible's command module reports (`start`, `end`, `delta`).
//! In the host's local time, as `datetime.datetime.now()` gives it in Ansible's own module: the
//! zone comes from `TZ` or `/etc/localtime`, read by the C library, which a static musl binary
//! carries too. A `TZ` in the task's `environment` wins, as it reaches that module's process.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// `tz` is the `TZ` the task's `environment` sets, when it sets one.
pub fn now(tz: Option<&str>) -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let offset = tz
        .and_then(offset_in)
        .unwrap_or_else(|| utc_offset(since.as_secs() as i64));
    format_timestamp(since, offset)
}

/// The offset in force in the zone `tz` names, asked of the host's `date` in a process of its own:
/// setting `TZ` in this one would race the threads that read the environment.
#[cfg(unix)]
fn offset_in(tz: &str) -> Option<i64> {
    let out = std::process::Command::new("date")
        .arg("+%z")
        .env("TZ", tz)
        .output()
        .ok()?;
    parse_offset(std::str::from_utf8(&out.stdout).ok()?.trim())
}

#[cfg(not(unix))]
fn offset_in(_tz: &str) -> Option<i64> {
    None
}

/// `+0530`, as `date +%z` writes it, in seconds.
#[cfg(unix)]
fn parse_offset(text: &str) -> Option<i64> {
    let number: i64 = text.parse().ok()?;
    Some(number / 100 * 3600 + number % 100 * 60)
}

/// Seconds the host's local time is ahead of UTC at the instant `secs` since the epoch.
// `time_t` and `tm_gmtoff` are 64 bits on most hosts and 32 on some, so the casts are no-ops
// on one and narrowing on the other; a timestamp past 2038 is not a concern for a start time.
// `libc` marks `time_t` deprecated on musl to announce its move to 64 bits, which the cast follows.
#[cfg(unix)]
#[allow(deprecated, clippy::unnecessary_cast, clippy::cast_possible_truncation)]
fn utc_offset(secs: i64) -> i64 {
    let time = secs as libc::time_t;
    let mut local = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: `localtime_r` only writes the `tm` it is given, which lives through the call.
    let filled = unsafe { !libc::localtime_r(&raw const time, local.as_mut_ptr()).is_null() };
    // SAFETY: `local` was zeroed, and `localtime_r` filled it when it did not fail.
    if filled {
        (unsafe { local.assume_init() }.tm_gmtoff) as i64
    } else {
        0
    }
}

#[cfg(not(unix))]
fn utc_offset(_secs: i64) -> i64 {
    0
}

pub fn delta(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    format!(
        "{}:{:02}:{:02}.{:06}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60,
        elapsed.subsec_micros()
    )
}

fn format_timestamp(since_epoch: Duration, offset: i64) -> String {
    let secs = since_epoch.as_secs() as i64 + offset;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let day_secs = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{:06}",
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60,
        since_epoch.subsec_micros()
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests;
