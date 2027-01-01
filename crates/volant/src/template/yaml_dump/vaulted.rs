// SPDX-License-Identifier: GPL-3.0-or-later
//! `vault_behavior`: what `to_yaml` and `to_nice_yaml` write for a vaulted value.

use std::sync::Arc;

use minijinja::value::{Kwargs, Object, ObjectRepr, ValueKind};
use minijinja::{Error, ErrorKind, State, Value};

use crate::template::context::{any_vault_held, materialized, take_vault};

/// `VaultBehaviors` of ansible-core 2.22.1.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Behavior {
    Decrypt,
    KeepEncrypted,
    Redact,
    Fail,
}

impl Behavior {
    /// The `vault_behavior` of `kwargs`: a false value is the default.
    pub(super) fn read(kwargs: &Kwargs) -> Result<Self, Error> {
        let asked = kwargs.get::<Option<Value>>("vault_behavior")?;
        let Some(asked) = asked.filter(Value::is_true) else {
            return Ok(Self::Decrypt);
        };
        match asked.as_str() {
            Some("decrypt") => Ok(Self::Decrypt),
            Some("keep_encrypted") => Ok(Self::KeepEncrypted),
            Some("redact") => Ok(Self::Redact),
            Some("fail") => Ok(Self::Fail),
            _ => Err(Error::new(
                ErrorKind::InvalidOperation,
                "The vault parameter must be one of decrypt, keep_encrypted, redact, fail",
            )),
        }
    }
}

/// What `fail` says of a vaulted value.
const REFUSED: &str = "Attempted to dump a vaulted value";

/// A value the dump writes as its ciphertext under `!vault`.
#[derive(Debug)]
struct Ciphertext(String);

impl Object for Ciphertext {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }
}

/// The ciphertext of a value [`written`] left as one.
pub(super) fn ciphertext(value: &Value) -> Option<&str> {
    value
        .downcast_object_ref::<Ciphertext>()
        .map(|c| c.0.as_str())
}

/// `value` with each vaulted value in it replaced by what `behavior` has the dump write. Measured
/// on ansible-core 2.22.1, one no secret opens is its ciphertext whatever `behavior` says.
pub(super) fn written(
    state: &State,
    filter: &str,
    value: Value,
    behavior: Behavior,
) -> Result<Value, Error> {
    // Every member is read once: a second read of an undecryptable one would be a use of it.
    let value = materialized(&value).unwrap_or(value);
    if behavior == Behavior::Decrypt && !any_vault_held() {
        return Ok(value);
    }
    if behavior == Behavior::Fail {
        // Two links in the task's chain: the filter, then the value at its own place.
        let failed = format!("The filter plugin 'ansible.builtin.{filter}' failed");
        crate::bridge::remember_chain(
            &format!("{failed}: {REFUSED}"),
            vec![format!("{failed}."), REFUSED.into()],
        );
    }
    Ok(replaced(state, &value, behavior)?.unwrap_or(value))
}

/// [`written`], `None` when `value` holds nothing to replace.
fn replaced(state: &State, value: &Value, behavior: Behavior) -> Result<Option<Value>, Error> {
    match value.kind() {
        ValueKind::Seq => {
            let mut items: Vec<Value> = value.try_iter()?.collect();
            let mut changed = false;
            for item in &mut items {
                if let Some(new) = replaced(state, item, behavior)? {
                    *item = new;
                    changed = true;
                }
            }
            Ok(changed.then(|| Value::from_object(items)))
        }
        ValueKind::Map => {
            let mut out = indexmap::IndexMap::new();
            let mut changed = false;
            for key in value.try_iter()? {
                let item = value.get_item(&key)?;
                let new = replaced(state, &item, behavior)?;
                changed |= new.is_some();
                out.insert(key, new.unwrap_or(item));
            }
            Ok(changed.then(|| Value::from_object(out)))
        }
        ValueKind::String if behavior != Behavior::Decrypt => {
            let tags = crate::tags::get(crate::template::tagged::tags_of(state, value));
            let Some(cipher) = tags.vaulted else {
                return Ok(None);
            };
            match behavior {
                Behavior::Decrypt => Ok(None),
                Behavior::KeepEncrypted => {
                    Ok(Some(Value::from_object(Ciphertext(cipher.to_string()))))
                }
                Behavior::Redact => Ok(Some(Value::from("<redacted>"))),
                Behavior::Fail => {
                    // The `!vault` the value was loaded from, else where its text came from.
                    crate::vault::fail_at(REFUSED, None, Some(&cipher));
                    crate::template::filters::place_failure(state, value, REFUSED, None);
                    Err(Error::new(ErrorKind::InvalidOperation, REFUSED))
                }
            }
        }
        _ => Ok(take_vault(value).map(|cipher| Value::from_object(Ciphertext(cipher)))),
    }
}
