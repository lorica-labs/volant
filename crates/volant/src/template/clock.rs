// SPDX-License-Identifier: GPL-3.0-or-later
//! `now()`, and the Python `datetime` it returns.
//!
//! The reference's `now(utc=False, fmt=None)` is `datetime.datetime.now()`, or the same moment in
//! UTC with the zone dropped, and `strftime(fmt)` of it when `fmt` is given. The value of `now()`
//! is naive too; one an inventory or a variable file writes may carry an offset from UTC, and may be
//! a `date` or a `time` alone. It prints as ISO 8601 with a `T`, which is how it leaves a
//! template (a task result, `to_json`). Spliced into text, `string` or `~` it prints as Python's
//! `str` does, with a space.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use minijinja::value::{DynObject, Object, ObjectRepr, Rest, ValueKind, ValueOrKwargs};
use minijinja::{Error, ErrorKind, State, Value};

use super::globals::{Callee, bind, python_type};

mod civil;
mod date;
mod delta;
mod strftime;
mod zone;

use civil::{civil_from_days, days_from_civil, local_epoch, local_fields};
pub(super) use date::{from_iso, from_wrapper, kept, now_data};
pub(super) use delta::{TimeDelta, container_repr, holds_date};
pub(crate) use delta::{date_repr, time_in};
pub(super) use zone::{Zone, same_awareness};
#[cfg(test)]
mod tests;

fn raise(message: String) -> Error {
    Error::new(ErrorKind::InvalidOperation, message)
}

/// An exception Python raises while it renders, worded as the reference prints it.
fn python_raise(message: String) -> Error {
    super::bridged::raise(format!("Error rendering template: {message}"))
}

/// How much of the time `isoformat` writes.
#[derive(Clone, Copy)]
enum Timespec {
    Auto,
    Hours,
    Minutes,
    Seconds,
    Milliseconds,
    Microseconds,
}

/// Which of Python's `datetime` types a value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    DateTime,
    /// The day alone, which prints, compares and subtracts as Python's `date` does.
    Date,
    /// The time of day alone, its day 1900-01-01 as `strftime` reads it.
    Time,
}

/// A moment as a calendar reads it, with microsecond precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DateTime {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    microsecond: u32,
    kind: Kind,
    /// The offset from UTC of an aware value; `None` when naive.
    zone: Option<Zone>,
}

impl DateTime {
    /// The calendar fields of the instant `secs` seconds after the Unix epoch, read in UTC.
    fn from_utc(secs: i64, microsecond: u32) -> Self {
        let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
        let of_day = secs.rem_euclid(86_400);
        Self {
            year,
            month,
            day,
            hour: u32::try_from(of_day / 3600).unwrap_or(0),
            minute: u32::try_from(of_day % 3600 / 60).unwrap_or(0),
            second: u32::try_from(of_day % 60).unwrap_or(0),
            microsecond,
            kind: Kind::DateTime,
            zone: None,
        }
    }

    /// The same instant as the controller's local clock reads it.
    fn from_local(secs: i64, microsecond: u32) -> Self {
        local_fields(secs).map_or_else(
            || Self::from_utc(secs, microsecond),
            |utc| Self { microsecond, ..utc },
        )
    }

    /// The current time, in UTC or in the controller's zone.
    pub(super) fn now(utc: bool) -> Self {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let secs = i64::try_from(since.as_secs()).unwrap_or(0);
        let micros = since.subsec_micros();
        if utc {
            Self::from_utc(secs, micros)
        } else {
            Self::from_local(secs, micros)
        }
    }

    fn days(&self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    /// Days since Monday, 0 to 6.
    fn weekday(&self) -> u32 {
        u32::try_from((self.days() + 3).rem_euclid(7)).unwrap_or(0)
    }

    /// Seconds since the epoch if the fields are read as UTC.
    fn utc_seconds(&self) -> i64 {
        self.days() * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    /// Microseconds since the epoch: the instant of an aware value, else the fields read as UTC.
    fn instant(&self) -> i64 {
        let east = self.zone.map_or(0, |zone| i64::from(zone.0));
        (self.utc_seconds() - east) * 1_000_000 + i64::from(self.microsecond)
    }

    /// Seconds since the epoch if the fields are the controller's local time, as `timestamp()`
    /// and `%s` read a naive `datetime`.
    fn local_seconds(&self) -> i64 {
        local_epoch(self).unwrap_or_else(|| self.utc_seconds())
    }

    /// `isoformat(sep, timespec)`.
    fn isoformat(&self, sep: char, timespec: Timespec) -> String {
        if self.kind == Kind::Date {
            return format!("{:04}-{:02}-{:02}", self.year, self.month, self.day);
        }
        let timespec = match timespec {
            Timespec::Auto if self.microsecond == 0 => Timespec::Seconds,
            Timespec::Auto => Timespec::Microseconds,
            other => other,
        };
        let clock = match timespec {
            Timespec::Hours => format!("{:02}", self.hour),
            Timespec::Minutes => format!("{:02}:{:02}", self.hour, self.minute),
            Timespec::Seconds | Timespec::Auto => {
                format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
            }
            Timespec::Milliseconds => format!(
                "{:02}:{:02}:{:02}.{:03}",
                self.hour,
                self.minute,
                self.second,
                self.microsecond / 1000
            ),
            Timespec::Microseconds => format!(
                "{:02}:{:02}:{:02}.{:06}",
                self.hour, self.minute, self.second, self.microsecond
            ),
        };
        let zone = self.zone.map(|zone| zone.offset(":")).unwrap_or_default();
        if self.kind == Kind::Time {
            return format!("{clock}{zone}");
        }
        format!(
            "{:04}-{:02}-{:02}{sep}{clock}{zone}",
            self.year, self.month, self.day
        )
    }

    pub(super) fn kind(&self) -> Kind {
        self.kind
    }

    /// Python's name for the type.
    pub(super) fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::DateTime => "datetime",
            Kind::Date => "date",
            Kind::Time => "time",
        }
    }

    /// Python's `str()`: ISO 8601 with a space.
    pub(super) fn python_str(&self) -> String {
        self.isoformat(' ', Timespec::Auto)
    }
}

/// The controller's local time, `datetime.now().strftime(format)`.
pub(crate) fn local_now(format: &str) -> String {
    strftime::format(&DateTime::now(false), format)
}

/// Python's `str` of the local `datetime` of an instant.
pub(super) fn local_python_str(secs: i64, microsecond: u32) -> String {
    DateTime::from_local(secs, microsecond).python_str()
}

/// The controller's local time as an aware value prints it, `datetime.now().astimezone()`:
/// `%z` is the zone's offset from UTC, such as `+0100`.
pub(crate) fn local_now_zoned(format: &str) -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(since.as_secs()).unwrap_or(0);
    let local = DateTime::from_local(secs, since.subsec_micros());
    let offset = local.utc_seconds() - secs;
    let zone = format!(
        "{}{:02}{:02}",
        if offset < 0 { '-' } else { '+' },
        offset.abs() / 3600,
        offset.abs() % 3600 / 60
    );
    let mut zoned = String::with_capacity(format.len());
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            zoned.push(c);
            continue;
        }
        match chars.next() {
            Some('z') => zoned.push_str(&zone),
            Some(next) => {
                zoned.push('%');
                zoned.push(next);
            }
            None => zoned.push('%'),
        }
    }
    strftime::format(&local, &zoned)
}

/// The current UTC time, `datetime.now(timezone.utc).strftime(format)`.
pub(crate) fn utc_now(format: &str) -> String {
    strftime::format(&DateTime::now(true), format)
}

impl Object for DateTime {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.isoformat('T', Timespec::Auto))
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let key = key.as_str()?;
        let of_day = matches!(key, "year" | "month" | "day");
        if (self.kind == Kind::Date && !of_day) || (self.kind == Kind::Time && of_day) {
            return None;
        }
        Some(match key {
            "year" => Value::from(self.year),
            "month" => Value::from(self.month),
            "day" => Value::from(self.day),
            "hour" => Value::from(self.hour),
            "minute" => Value::from(self.minute),
            "second" => Value::from(self.second),
            "microsecond" => Value::from(self.microsecond),
            "tzinfo" => self
                .zone
                .map_or_else(|| Value::from(()), Value::from_object),
            _ => return None,
        })
    }

    /// Two aware values compare by the instant they name. Any others compare by their text, which is
    /// time order between two of one type and never equal between two of different types.
    fn custom_cmp(self: &Arc<Self>, other: &DynObject) -> Option<Ordering> {
        let other = other.downcast_ref::<Self>()?;
        (self.zone.is_some() && other.zone.is_some()).then(|| self.instant().cmp(&other.instant()))
    }

    fn call_method(
        self: &Arc<Self>,
        _state: &mut State<'_, '_>,
        method: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        match method {
            "timestamp" if self.kind != Kind::DateTime => {
                Err(Error::from(ErrorKind::UnknownMethod))
            }
            "utcoffset" if self.kind == Kind::Date => Err(Error::from(ErrorKind::UnknownMethod)),
            "weekday" | "isoweekday" if self.kind == Kind::Time => {
                Err(Error::from(ErrorKind::UnknownMethod))
            }
            "strftime" => self.strftime_method(args),
            "isoformat" => self.isoformat_method(args),
            "timestamp" => {
                no_arguments(method, args)?;
                let seconds = match self.zone {
                    Some(zone) => self.utc_seconds() - i64::from(zone.0),
                    None => self.local_seconds(),
                };
                Ok(Value::from(
                    seconds as f64 + f64::from(self.microsecond) / 1e6,
                ))
            }
            "weekday" => {
                no_arguments(method, args)?;
                Ok(Value::from(self.weekday()))
            }
            "isoweekday" => {
                no_arguments(method, args)?;
                Ok(Value::from(self.weekday() + 1))
            }
            "utcoffset" => {
                no_arguments(method, args)?;
                Ok(self.zone.map_or_else(
                    || Value::from(()),
                    |zone| Value::from_object(TimeDelta::from_seconds(zone.0.into())),
                ))
            }
            "replace" => self.replace_method(args),
            _ => Err(Error::from(ErrorKind::UnknownMethod)),
        }
    }
}

fn no_arguments(method: &str, args: &[Value]) -> Result<(), Error> {
    if args.is_empty() {
        return Ok(());
    }
    Err(raise(format!(
        "{method}() takes no arguments ({} given)",
        args.len()
    )))
}

/// The text of a `str` argument, or Python's refusal of another type.
fn text_argument(method: &str, position: usize, value: &Value) -> Result<String, Error> {
    if value.kind() == ValueKind::String {
        return Ok(value.to_string());
    }
    Err(raise(format!(
        "{method}() argument {position} must be str, not {}",
        python_type(value)
    )))
}

impl DateTime {
    /// `strftime(format)`.
    fn strftime_method(&self, args: &[Value]) -> Result<Value, Error> {
        let [format] = bind(Callee::Native, "strftime", &["format"], args)?;
        let Some(format) = format else {
            return Err(raise(
                "strftime() missing required argument 'format' (pos 1)".into(),
            ));
        };
        let format = text_argument("strftime", 1, &format)?;
        Ok(Value::from(strftime::format(self, &format)))
    }

    /// `isoformat(sep='T', timespec='auto')`, without `sep` for a `time`.
    fn isoformat_method(&self, args: &[Value]) -> Result<Value, Error> {
        let [sep, timespec] = if self.kind == Kind::Time {
            let [timespec] = bind(Callee::Native, "isoformat", &["timespec"], args)?;
            [None, timespec]
        } else {
            bind(Callee::Native, "isoformat", &["sep", "timespec"], args)?
        };
        let sep = match sep {
            None => 'T',
            Some(sep) => {
                let text = text_argument("isoformat", 1, &sep)?;
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(only), None) => only,
                    _ => {
                        return Err(raise(
                            "isoformat() argument 1 must be a unicode character, not str".into(),
                        ));
                    }
                }
            }
        };
        let timespec = match timespec {
            None => Timespec::Auto,
            Some(spec) => match text_argument("isoformat", 2, &spec)?.as_str() {
                "auto" => Timespec::Auto,
                "hours" => Timespec::Hours,
                "minutes" => Timespec::Minutes,
                "seconds" => Timespec::Seconds,
                "milliseconds" => Timespec::Milliseconds,
                "microseconds" => Timespec::Microseconds,
                _ => return Err(raise("Unknown timespec value".into())),
            },
        };
        Ok(Value::from(self.isoformat(sep, timespec)))
    }
}

/// `now()`, the routed `+` and `-` a template that calls it or subtracts uses, and the `+` and slice of a
/// template that makes bytes.
pub(super) fn register(env: &mut minijinja::Environment<'static>) {
    env.add_function("now", now);
    env.add_function(super::ADD_KEY, delta::add);
    env.add_function(super::SUB_KEY, delta::sub);
    // A template that makes bytes routes `+` here, a `datetime` operand included.
    env.add_function(super::BYTES_ADD_KEY, |state: &State, l: Value, r: Value| {
        super::pymethods::bytes::add(&l, &r).unwrap_or_else(|| delta::add(state, l, r))
    });
    env.add_function(super::SLICE_KEY, super::pymethods::bytes::slice);
}

/// `now(utc=False, fmt=None)`. Measured on ansible-core 2.19.12: any true `utc` takes UTC, any
/// false or empty `fmt` leaves the `datetime` as it is, and a true `fmt` that is not text fails
/// in `strftime`.
pub(super) fn now(args: Rest<ValueOrKwargs>) -> Result<Value, Error> {
    if super::unknown::active() {
        return Ok(super::unknown::value("now()"));
    }
    let args = args.into_values();
    let [utc, format] = bind(Callee::Python, "_now", &["utc", "fmt"], &args)?;
    let now = DateTime::now(utc.is_some_and(|utc| utc.is_true()));
    match format.filter(Value::is_true) {
        None => Ok(Value::from_object(now)),
        Some(format) => {
            let format = text_argument("strftime", 1, &format)?;
            Ok(Value::from(strftime::format(&now, &format)))
        }
    }
}
