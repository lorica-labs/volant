// SPDX-License-Identifier: GPL-3.0-or-later
//! Dates that come from outside `now()`: a YAML timestamp, a date a Python filter returns, and
//! `template_run_date`. Each travels as the ISO text Python's `isoformat` writes, inside the
//! loader's wrapper (`crate::yaml::date_data`), and a read turns it back into a `date`, a
//! `datetime` or a `time`.

use minijinja::Value;

use super::{DateTime, Kind, Timespec, Zone, days_from_civil};

impl DateTime {
    /// `2020-01-02` as a `date`, `2020-01-02T03:04:05` and `2020-01-02T03:04:05.000006` as a
    /// `datetime`, aware when an offset such as `+01:00` follows, and `03:04:05` as a `time`.
    /// `None` for anything else.
    pub(super) fn from_iso(text: &str) -> Option<Self> {
        if !text
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+-T:.".contains(&b))
        {
            return None;
        }
        let (day, time, kind) = match text.split_once('T') {
            Some((day, time)) => (day, Some(time), Kind::DateTime),
            None if text.contains(':') => ("1900-01-01", Some(text), Kind::Time),
            None => (text, None, Kind::Date),
        };
        let mut parts = day.splitn(3, '-');
        let year: i64 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        let next = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let in_month = days_from_civil(next.0, next.1, 1) - days_from_civil(year, month, 1);
        if !(1..=9999).contains(&year)
            || !(1..=12).contains(&month)
            || !(1..=in_month).contains(&i64::from(day))
        {
            return None;
        }
        let mut at = Self {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
            kind,
            zone: None,
        };
        if let Some(time) = time {
            let (time, zone) = time.split_at(time.find(['+', '-']).unwrap_or(time.len()));
            if !zone.is_empty() {
                at.zone = Some(Zone::from_iso(zone)?);
            }
            let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
            let mut fields = clock.splitn(3, ':').map(str::parse::<u32>);
            at.hour = fields.next()?.ok().filter(|h| *h < 24)?;
            at.minute = fields.next()?.ok().filter(|m| *m < 60)?;
            at.second = fields.next()?.ok().filter(|s| *s < 60)?;
            if fraction.len() > 6 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            at.microsecond = format!("{fraction:0<6}").parse().ok()?;
        }
        Some(at)
    }
}

/// The value ISO text stands for, as [`DateTime::from_iso`] reads it.
pub(in crate::template) fn from_iso(text: &str) -> Option<Value> {
    DateTime::from_iso(text).map(Value::from_object)
}

/// The value a loader wrapper holding a date stands for.
pub(in crate::template) fn from_wrapper(text: &str) -> Option<Value> {
    from_iso(&crate::yaml::date_text(text)?)
}

/// What a `date` or a `datetime` becomes in a loop's items: the wrapper, so the item reads back
/// as the same value. `None` outside a loop's list, where a result shows its ISO text.
pub(in crate::template) fn kept(value: &Value) -> Option<String> {
    let at = value.downcast_object_ref::<DateTime>()?;
    crate::template::pymethods::bytes::is_keeping()
        .then(|| crate::yaml::date_data(&at.isoformat('T', Timespec::Auto)))
}

/// `template_run_date`: the controller's local time now, as the wrapper holds a `datetime`.
pub(in crate::template) fn now_data() -> String {
    crate::yaml::date_data(&DateTime::now(false).isoformat('T', Timespec::Auto))
}
