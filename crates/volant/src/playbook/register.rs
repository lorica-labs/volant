// SPDX-License-Identifier: GPL-3.0-or-later
//! `register`: one name, or the mapping of ansible-core 2.21 that gives each name an expression.

use anyhow::bail;
use saphyr::Yaml;

use crate::value::{Map, Value};
use crate::yaml::{field, to_json};

use super::fields::invalid_variable_name;
use super::origin::{Origin, chained_refusal, key_origin, value_origin};

pub(crate) const NAMES_HELP: &str = "Variable names must be strings starting with a letter or underscore character, and contain only letters, numbers and underscores.";

/// What a task registers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Register {
    #[default]
    Nothing,
    /// The whole result, under this name.
    Name(String),
    /// The value of an expression under each name.
    Each(Vec<Projection>),
}

/// One name of a `register` mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Projection {
    pub name: String,
    /// The expression. A value that is no string is registered as it is.
    pub expression: Value,
    /// Where the name was written.
    pub key: Option<Origin>,
    /// Where the expression was written.
    pub origin: Option<Origin>,
}

impl Register {
    /// Whether anything is registered. An empty mapping registers nothing.
    pub fn is_some(&self) -> bool {
        self.names().next().is_some()
    }

    /// The name the whole result goes to.
    pub fn name(&self) -> Option<&str> {
        match self {
            Register::Name(name) => Some(name),
            _ => None,
        }
    }

    pub fn projections(&self) -> &[Projection] {
        match self {
            Register::Each(list) => list,
            _ => &[],
        }
    }

    /// Every name written to.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.name()
            .into_iter()
            .chain(self.projections().iter().map(|p| p.name.as_str()))
    }

    /// The keyword as a callback and `ansible_failed_task` read it. Measured on ansible-core
    /// 2.22.1: a name alone reads `{name: "_task.polymorphic_result"}`.
    pub fn to_value(&self) -> Value {
        let map: Map<String, Value> = match self {
            Register::Nothing => return Value::Null,
            Register::Name(name) => [(name.clone(), "_task.polymorphic_result".into())].into(),
            Register::Each(list) => list
                .iter()
                .map(|p| (p.name.clone(), p.expression.clone()))
                .collect(),
        };
        Value::from(map)
    }
}

impl From<&str> for Register {
    fn from(name: &str) -> Self {
        Register::Name(name.to_string())
    }
}

/// Reads `register`. Measured on ansible-core 2.22.1, exit 4 before the first play: what cannot
/// name a variable is refused at the keyword's value, with the rule for variable names under its
/// cause, at the name itself in a mapping.
pub(super) fn register(yaml: &Yaml<'_>, label: &str) -> anyhow::Result<Register> {
    let Some(node) = field(yaml, "register") else {
        return Ok(Register::Nothing);
    };
    let refuse = |cause: &str, at: Option<Origin>| {
        let message = format!("Invalid 'register' specified: {cause}");
        match value_origin(node) {
            Some(origin) => {
                let at = at.unwrap_or_else(|| origin.clone());
                let lead = "Invalid 'register' specified.";
                chained_refusal(&message, lead, cause, Some(NAMES_HELP), origin, at)
            }
            None => anyhow::anyhow!("task '{label}': {message}"),
        }
    };
    if let Yaml::Mapping(map) = node {
        let mut list = Vec::with_capacity(map.len());
        for (key, value) in map {
            let name = to_json(key).unwrap_or_default();
            if let Some(cause) = invalid_variable_name(&name) {
                return Err(refuse(&cause, key_origin(value)));
            }
            list.push(Projection {
                name: name.as_str().unwrap_or_default().to_string(),
                expression: to_json(value)?,
                key: key_origin(value),
                origin: value_origin(value),
            });
        }
        return Ok(Register::Each(list));
    }
    let value = to_json(node).unwrap_or_default();
    if let Some(cause) = invalid_variable_name(&value) {
        return Err(refuse(&cause, None));
    }
    match value.as_str() {
        Some(name) => Ok(Register::from(name)),
        None => bail!("task '{label}': Invalid 'register' specified."),
    }
}
