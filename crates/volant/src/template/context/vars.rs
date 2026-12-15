// SPDX-License-Identifier: GPL-3.0-or-later
//! `vars`: every variable of the render, read by name as the template would read it.

use std::sync::Arc;

use minijinja::value::{Enumerator, Object, ObjectExt};
use minijinja::{Error, ErrorKind, State, Value};

use super::Context;

/// The magic `vars` of ansible-core 2.19.12: `vars['a']`, `vars[key]`, `'a' in vars`,
/// `vars | length` and `vars.get('a')` each read the variable as `{{ a }}` would, a template in it
/// rendered. `omit` is no variable, so `'omit' in vars` is false.
///
/// Measured on ansible-core 2.22.1: `vars` lists itself, and the `vars` it holds does not, which
/// the flag tells apart.
#[derive(Debug)]
pub(super) struct Vars(pub(super) Arc<Context>, pub(super) bool);

/// Names the render binds for its own use, which a template never reads through `vars`, and
/// `omit`, which the reference holds apart from the variables.
fn internal(key: &str) -> bool {
    key == "omit" || key.contains("::") || key.starts_with("__volant")
}

impl Vars {
    /// The names this render's task holds apart from `vars`: see [`crate::template::NOT_IN_VARS`].
    fn apart(&self) -> Vec<String> {
        self.0
            .get_value(&Value::from(crate::template::NOT_IN_VARS))
            .and_then(|list| list.try_iter().ok())
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect()
    }
}

impl Object for Vars {
    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let name = key.as_str()?;
        // Only the names the engine sets can be held apart, all of them `ansible_` names: the
        // others skip the lookup.
        let apart = name.starts_with("ansible_") && self.apart().iter().any(|apart| apart == name);
        if internal(name) || apart {
            return None;
        }
        match self.0.get_value(key) {
            Some(value) if name == "vars" && value.downcast_object_ref::<Vars>().is_some() => self
                .1
                .then(|| Value::from_object(Vars(Arc::clone(&self.0), false))),
            value => value,
        }
    }

    /// Measured on ansible-core 2.19.12: `vars` lists `ansible_playbook_python` beside the
    /// variables, which this engine answers only when a template reads it. `volant_version` is
    /// read and not listed, so that a listing matches the reference's.
    fn enumerate(self: &Arc<Self>) -> Enumerator {
        match self.0.enumerate() {
            Enumerator::Values(keys) => {
                let apart = self.apart();
                let mut keys: Vec<Value> = keys
                    .into_iter()
                    .filter(|k| {
                        k.as_str().is_some_and(|k| {
                            !internal(k) && k != "volant_version" && !apart.iter().any(|a| a == k)
                        })
                    })
                    .collect();
                let python = Value::from(super::read::PLAYBOOK_PYTHON);
                if !keys.contains(&python) && self.0.get_value(&python).is_some() {
                    keys.push(python);
                }
                let own = Value::from("vars");
                if self.1 && !keys.contains(&own) {
                    keys.push(own);
                }
                Enumerator::Values(keys)
            }
            other => other,
        }
    }

    fn call_method(
        self: &Arc<Self>,
        _state: &mut State<'_, '_>,
        method: &str,
        args: &[Value],
    ) -> Result<Value, Error> {
        let keys = || {
            self.try_iter()
                .into_iter()
                .flatten()
                .collect::<Vec<Value>>()
        };
        match (method, args) {
            ("get", [key]) => Ok(self.get_value(key).unwrap_or(Value::from(()))),
            ("get", [key, default]) => Ok(self.get_value(key).unwrap_or_else(|| default.clone())),
            ("keys", []) => Ok(Value::from(keys())),
            ("values", []) => Ok(Value::from(
                keys()
                    .iter()
                    .map(|k| self.get_value(k).unwrap_or_default())
                    .collect::<Vec<_>>(),
            )),
            ("items", []) => Ok(Value::from(
                keys()
                    .into_iter()
                    .map(|k| {
                        let v = self.get_value(&k).unwrap_or_default();
                        Value::from(vec![k, v])
                    })
                    .collect::<Vec<_>>(),
            )),
            _ => Err(Error::from(ErrorKind::UnknownMethod)),
        }
    }
}

/// `dict(vars)`: a copy of every variable, each rendered, as the reference's copy reads them all.
/// A variable that renders to nothing fails the copy, as it fails the reference's. `None` for any
/// other value.
pub(in crate::template) fn copied(source: &Value) -> Option<Result<Value, Error>> {
    let vars = source.downcast_object::<Vars>()?;
    let mut pairs = Vec::new();
    for key in vars.try_iter().into_iter().flatten() {
        match vars.get_value(&key) {
            Some(value) if !value.is_undefined() => pairs.push((key, value)),
            _ => return Some(Err(Error::from(ErrorKind::UndefinedError))),
        }
    }
    Some(Ok(pairs.into_iter().collect()))
}
