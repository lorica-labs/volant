// SPDX-License-Identifier: GPL-3.0-or-later
//! Keywords written as templates, which the reference renders for each host when the task runs.

use anyhow::bail;
use saphyr::{Scalar, Yaml};

use crate::template::Templar;
use crate::yaml::{as_bool, field};

use super::keywords::boolean;
use super::origin::value_origin;

/// The keywords of a play, a block, a role entry or a task whose value is a template.
///
/// A keyword written as a literal is read once, at load, into the typed field that carries it. A
/// keyword written as a template cannot be read then: its value depends on the host and on what
/// ran before it. Its text waits here and the typed field stays unset, until the executor renders
/// it for the host that reaches the task and puts the result back into a copy of the task. The
/// layer closest to the task wins over the layers outside it, whichever form it is written in.
///
/// Measured on ansible-core 2.19.12, all of them are rendered when the task runs, and a value
/// that is not what the keyword needs fails the task with `Error processing keyword`, where a
/// literal of the same kind is refused at load.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deferred {
    pub r#become: Option<String>,
    pub no_log: Option<String>,
    pub run_once: Option<String>,
    pub any_errors_fatal: Option<String>,
    pub ignore_unreachable: Option<String>,
    pub delegate_facts: Option<String>,
    pub timeout: Option<String>,
    /// `async`, which the reference names `async_val` in its own messages.
    pub async_val: Option<String>,
    pub poll: Option<String>,
    /// The two play-only keywords the engine renders when the play starts, with the play's own
    /// variables, like `serial`.
    pub gather_facts: Option<String>,
    pub force_handlers: Option<String>,
    /// A module an `action:` statement named by a template that needs variables, rendered for
    /// each host when the task runs, with the arguments the statement gave it as written: a
    /// `key=value` string or a mapping.
    pub module: Option<DeferredModule>,
    /// Where each boolean keyword waiting here was written, for the error that fails the task at
    /// whichever layer wrote it: the task, a block around it or the play.
    pub origins: std::collections::BTreeMap<&'static str, super::Origin>,
}

/// The boolean keywords a task waits with in [`Deferred`].
pub const BOOLEAN_KEYWORDS: [&str; 6] = [
    "become",
    "no_log",
    "run_once",
    "any_errors_fatal",
    "ignore_unreachable",
    "delegate_facts",
];

/// A module template and the arguments its `action:` statement gave it, as written.
pub type DeferredModule = (String, crate::value::Value);

impl Deferred {
    /// The layer of a task whose `action:` may have named its module by a template.
    pub fn with_module(module: Option<DeferredModule>) -> Self {
        Self {
            module,
            ..Self::default()
        }
    }

    /// The text a boolean keyword waits with, by the keyword's name.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.flag(key)?.as_deref()
    }

    fn flag(&self, key: &str) -> Option<&Option<String>> {
        Some(match key {
            "become" => &self.r#become,
            "no_log" => &self.no_log,
            "run_once" => &self.run_once,
            "any_errors_fatal" => &self.any_errors_fatal,
            "ignore_unreachable" => &self.ignore_unreachable,
            "delegate_facts" => &self.delegate_facts,
            "gather_facts" => &self.gather_facts,
            "force_handlers" => &self.force_handlers,
            _ => return None,
        })
    }

    fn flag_mut(&mut self, key: &str) -> Option<&mut Option<String>> {
        Some(match key {
            "become" => &mut self.r#become,
            "no_log" => &mut self.no_log,
            "run_once" => &mut self.run_once,
            "any_errors_fatal" => &mut self.any_errors_fatal,
            "ignore_unreachable" => &mut self.ignore_unreachable,
            "delegate_facts" => &mut self.delegate_facts,
            "gather_facts" => &mut self.gather_facts,
            "force_handlers" => &mut self.force_handlers,
            _ => return None,
        })
    }

    /// Whether any keyword of this layer waits to be rendered. A place kept for a keyword that
    /// no longer waits says nothing.
    pub fn any(&self) -> bool {
        let texts = Self {
            origins: std::collections::BTreeMap::new(),
            ..self.clone()
        };
        texts != Self::default()
    }
}

/// A boolean keyword that may be a template. A template waits in `deferred` with where it was
/// written, and the keyword reads as unset; anything else is read, and refused when it is not a
/// boolean, as [`boolean`] does.
///
/// A word or a number that is no boolean waits as a template does: measured on ansible-core
/// 2.19.12, `no_log: maybe`, `run_once: 2` and the other task keywords fail the task when it runs,
/// which `ignore_errors` and `rescue` take. The two play keywords the engine reads when the play
/// starts, `gather_facts` and `force_handlers`, refuse the playbook at load instead, measured.
pub(super) fn boolean_or_template(
    yaml: &Yaml,
    key: &'static str,
    deferred: &mut Deferred,
) -> anyhow::Result<Option<bool>> {
    let Some(node) = field(yaml, key) else {
        return Ok(None);
    };
    let waits = as_bool(node).is_none() && !matches!(key, "gather_facts" | "force_handlers");
    let text = match node {
        Yaml::Value(Scalar::String(text)) if Templar::is_template(text) || waits => {
            text.to_string()
        }
        // A number that is no boolean waits as a template that renders to it, measured:
        // `run_once: 2` fails with `The value 2`, unquoted.
        Yaml::Value(Scalar::Integer(n)) if waits => format!("{{{{ {n} }}}}"),
        Yaml::Value(Scalar::FloatingPoint(n)) if waits => format!("{{{{ {n} }}}}"),
        _ => return boolean(yaml, key),
    };
    if let Some(slot) = deferred.flag_mut(key) {
        *slot = Some(text);
    }
    if let Some(origin) = value_origin(node) {
        deferred.origins.insert(key, origin);
    }
    Ok(None)
}

/// A keyword counting seconds that may be a template: `timeout`, `async` and `poll`.
///
/// A negative `timeout` goes to `slot` as well: measured on ansible-core 2.19.12, `timeout:
/// -1` fails its task when it runs, with `Timeout -1 is invalid, it must be between 0 and
/// 100000000.`, which `ignore_errors` and `rescue` take, and so does a value of any of the three
/// that is no number.
pub(super) fn seconds_or_template(
    yaml: &Yaml,
    key: &str,
    context: &str,
    slot: &mut Option<String>,
) -> anyhow::Result<Option<u64>> {
    match field(yaml, key) {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(None),
        Some(Yaml::Value(Scalar::Integer(i))) if *i >= 0 => Ok(Some(*i as u64)),
        Some(Yaml::Value(Scalar::Integer(i))) if key == "timeout" => {
            *slot = Some(i.to_string());
            Ok(None)
        }
        Some(Yaml::Value(Scalar::Integer(i))) => {
            bail!("{context}'{key}': the value {i} is negative, which is not supported yet")
        }
        Some(Yaml::Value(Scalar::String(s))) => {
            *slot = Some(s.to_string());
            Ok(None)
        }
        // Converted when the task runs, as a template that renders to it would be: measured on
        // ansible-core 2.19.12, `async: 1.5` fails its task with `The value 1.5 could not be
        // converted to 'int'.`, which a `rescue` takes, and `async: '5'` runs with 5.
        Some(other) => {
            let value = crate::playbook::python_repr(&crate::yaml::to_json(other)?);
            *slot = Some(format!("{{{{ {value} }}}}"));
            Ok(None)
        }
    }
}
