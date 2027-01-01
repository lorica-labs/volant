// SPDX-License-Identifier: GPL-3.0-or-later
//! The fixed offset from UTC an aware `datetime` carries: Python's `timezone`.

use std::fmt;
use std::sync::Arc;

use minijinja::Error;
use minijinja::value::{Object, ObjectRepr};

use super::{DateTime, python_raise};

/// Seconds east of UTC, below a day either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::template) struct Zone(pub(super) i32);

impl Zone {
    /// The offset `+01:00` or `-07:30:15` writes. `None` for anything else.
    pub(super) fn from_iso(text: &str) -> Option<Self> {
        let sign = match text.as_bytes().first()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let mut seconds = 0;
        let mut fields = text[1..].split(':');
        for (unit, below, required) in [(3600, 24, true), (60, 60, true), (1, 60, false)] {
            match fields.next() {
                Some(field) if field.len() == 2 && field.bytes().all(|b| b.is_ascii_digit()) => {
                    let n: i32 = field.parse().ok().filter(|n| *n < below)?;
                    seconds += n * unit;
                }
                None if !required => {}
                _ => return None,
            }
        }
        fields.next().is_none().then_some(Self(sign * seconds))
    }

    /// The offset with `colon` between its fields, its seconds only when it has some.
    pub(super) fn offset(self, colon: &str) -> String {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let of = self.0.unsigned_abs();
        let text = format!("{sign}{:02}{colon}{:02}", of / 3600, of % 3600 / 60);
        match of % 60 {
            0 => text,
            seconds => format!("{text}{colon}{seconds:02}"),
        }
    }

    /// Python's `repr`.
    pub(super) fn python_repr(self) -> String {
        if self.0 == 0 {
            return "datetime.timezone.utc".into();
        }
        let span = super::TimeDelta::from_seconds(self.0.into());
        format!("datetime.timezone({})", span.python_repr())
    }
}

/// Python's `str`, which is also its `tzname`.
impl fmt::Display for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UTC")?;
        if self.0 != 0 {
            f.write_str(&self.offset(":"))?;
        }
        Ok(())
    }
}

impl Object for Zone {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

/// Python's refusal to `compare` or `subtract` two `datetime` values of which one has a zone.
pub(in crate::template) fn same_awareness(
    a: &DateTime,
    b: &DateTime,
    what: &str,
) -> Result<(), Error> {
    if a.zone.is_some() == b.zone.is_some() {
        return Ok(());
    }
    Err(python_raise(format!(
        "can't {what} offset-naive and offset-aware datetimes"
    )))
}
