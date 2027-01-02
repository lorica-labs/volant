// SPDX-License-Identifier: GPL-3.0-or-later
//! A number: inline when it is an `i64` written the one usual way, else its JSON text, so that
//! `1.50`, `-0` or an integer wider than 64 bits keeps every character.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

/// Two numbers are equal when their texts are, as `serde_json` compares them with
/// `arbitrary_precision`: an `i64`'s usual text is never held as `Text`, so the derived
/// comparison is that one.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Number(Repr);

#[derive(Clone, PartialEq, Eq, Hash)]
enum Repr {
    Int(i64),
    Text(Arc<String>),
}

impl Number {
    pub(super) fn from_json_text(text: &str) -> Self {
        match text.parse::<i64>() {
            Ok(int) if itoa(int) == text => Self(Repr::Int(int)),
            _ => Self(Repr::Text(Arc::new(text.to_string()))),
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match &self.0 {
            Repr::Int(int) => Some(*int),
            Repr::Text(text) => text.parse().ok(),
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match &self.0 {
            Repr::Int(int) => u64::try_from(*int).ok(),
            Repr::Text(text) => text.parse().ok(),
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "as the parse of the text rounds"
    )]
    pub fn as_f64(&self) -> Option<f64> {
        match &self.0 {
            Repr::Int(int) => Some(*int as f64),
            Repr::Text(text) => text.parse::<f64>().ok().filter(|f| f.is_finite()),
        }
    }

    pub fn is_i64(&self) -> bool {
        self.as_i64().is_some()
    }

    pub fn is_u64(&self) -> bool {
        self.as_u64().is_some()
    }

    /// Whether the text is a float's: a point or an exponent, and a finite value.
    pub fn is_f64(&self) -> bool {
        matches!(&self.0, Repr::Text(text) if text.contains(['.', 'e', 'E']))
            && self.as_f64().is_some()
    }

    /// `None` for a float JSON cannot write.
    pub fn from_f64(f: f64) -> Option<Self> {
        serde_json::Number::from_f64(f).map(Self::from)
    }

    /// As `serde_json` holds it.
    pub(super) fn to_wire(&self) -> serde_json::Number {
        match &self.0 {
            Repr::Int(int) => (*int).into(),
            Repr::Text(text) => {
                serde_json::Number::from_str(text).expect("the text of a number parses")
            }
        }
    }

    /// The JSON text.
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        match &self.0 {
            Repr::Int(int) => itoa(*int).into(),
            Repr::Text(text) => text.as_str().into(),
        }
    }
}

fn itoa(int: i64) -> String {
    int.to_string()
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::Int(int) => fmt::Display::fmt(int, f),
            Repr::Text(text) => f.write_str(text),
        }
    }
}

impl fmt::Debug for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Number({self})")
    }
}

impl FromStr for Number {
    type Err = serde_json::Error;

    fn from_str(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::Number::from_str(text).map(Self::from)
    }
}

impl From<serde_json::Number> for Number {
    fn from(n: serde_json::Number) -> Self {
        Self::from_json_text(n.as_str())
    }
}

macro_rules! from_int {
    ($($int:ty)*) => {$(
        impl From<$int> for Number {
            fn from(n: $int) -> Self {
                i64::try_from(n).map_or_else(
                    |_| Self(Repr::Text(Arc::new(n.to_string()))),
                    |n| Self(Repr::Int(n)),
                )
            }
        }
    )*};
}

from_int!(i8 i16 i32 i64 isize u8 u16 u32 u64 usize);
