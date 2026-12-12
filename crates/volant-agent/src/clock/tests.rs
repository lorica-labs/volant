// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn formats_a_known_instant() {
    // 2026-09-06 12:34:56.000007 UTC
    let t = Duration::new(1_788_698_096, 7_000);
    assert_eq!(format_timestamp(t, 0), "2026-09-06 12:34:56.000007");
    assert_eq!(format_timestamp(t, 7_200), "2026-09-06 14:34:56.000007");
}

#[test]
fn formats_a_delta() {
    assert_eq!(delta(Duration::new(3_725, 500)), "1:02:05.000000");
    assert_eq!(delta(Duration::from_micros(12_345)), "0:00:00.012345");
}

#[cfg(unix)]
#[test]
fn the_offset_follows_tz_and_its_summer_time() {
    // A POSIX rule, which needs no zone database on the host: CET, and CEST from the last Sunday
    // of March to the last Sunday of October.
    // SAFETY: nothing else in this test binary reads or writes the environment meanwhile.
    unsafe { std::env::set_var("TZ", "CET-1CEST,M3.5.0,M10.5.0/3") };
    assert_eq!(utc_offset(1_765_494_509), 3_600);
    assert_eq!(utc_offset(1_788_698_096), 7_200);
}

#[cfg(unix)]
#[test]
fn reads_the_offset_date_writes() {
    assert_eq!(parse_offset("+0530"), Some(19_800));
    assert_eq!(parse_offset("-0330"), Some(-12_600));
    assert_eq!(parse_offset("+0000"), Some(0));
    assert_eq!(parse_offset(""), None);
}
