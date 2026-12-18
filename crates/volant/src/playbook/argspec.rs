// SPDX-License-Identifier: GPL-3.0-or-later
//! The play keyword `validate_argspec` of ansible-core 2.20, a tech preview: the argument spec a
//! play is checked against, read from `<playbook>.meta.yml`. Its sentences are measured on 2.22.1.

use std::path::PathBuf;

use crate::value::{Map, Value, json};
use crate::yaml::field;

use super::origin::{Origin, OriginScope, task_origin, value_origin};

/// `validate_argspec` as the play wrote it, when it asks for something.
#[derive(Debug, Clone)]
pub struct AskedSpec {
    pub value: Value,
    /// Where the value was written. A boolean has no place in the reference.
    at: Option<Origin>,
    /// The play's own `name`, which `true` stands for.
    play: Option<String>,
    /// Where the play starts, whose path names the metadata file.
    origin: Origin,
}

/// The spec a play is checked against.
pub(crate) struct PlaySpec {
    pub(crate) name: String,
    /// The metadata file.
    pub(crate) path: String,
    pub(crate) options: Map<String, Value>,
}

impl AskedSpec {
    /// The keyword of the play `yaml`, `None` when it is absent, off, or in no file.
    pub(super) fn read(
        yaml: &saphyr::Yaml<'_>,
        origin: Option<&Origin>,
    ) -> anyhow::Result<Option<Self>> {
        let (Some(node), Some(origin)) = (field(yaml, "validate_argspec"), origin) else {
            return Ok(None);
        };
        let value = crate::yaml::to_json(node)?;
        if matches!(&value, Value::Null | Value::Bool(false))
            || value.as_str().is_some_and(str::is_empty)
        {
            return Ok(None);
        }
        Ok(Some(Self {
            at: value_origin(node).filter(|_| !value.is_boolean()),
            value,
            play: field(yaml, "name")
                .and_then(|name| name.as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_string),
            origin: origin.clone(),
        }))
    }

    /// The keyword with the play's name as `render` gives it: the reference renders the name before
    /// `true` reads it. A name that does not render stays as written.
    pub(crate) fn with_play_name(&self, render: impl Fn(&str) -> Option<String>) -> Self {
        let mut asked = self.clone();
        if let Some(name) = asked.play.as_deref().and_then(render) {
            asked.play = Some(name);
        }
        asked
    }

    /// A refusal of the keyword's value, at the value.
    pub(crate) fn refused(&self, why: &str) -> anyhow::Error {
        self.refusal(
            format!("Error processing keyword 'validate_argspec': {why}"),
            None,
        )
    }

    /// The exit 4 block: `message` at the keyword's value, then, with a cause, the cause at its own
    /// place.
    fn refusal(&self, message: String, cause: Option<(&str, Option<Origin>)>) -> anyhow::Error {
        let value = crate::playbook::python_repr(&self.value);
        let at = self.at.clone();
        let block = crate::render::ErrorBlock {
            message,
            origin: Some(at.unwrap_or_else(|| Origin::described("<unknown>", &value))),
            unknown: None,
            lead: cause
                .is_some()
                .then(|| "Error processing keyword 'validate_argspec'.".to_string()),
            causes: cause
                .into_iter()
                .map(|(msg, origin)| crate::render::Cause {
                    msg: msg.to_string(),
                    origin,
                    help: None,
                })
                .collect(),
            help: None,
            on_stderr: true,
        };
        let text = crate::render::block_text(&block);
        crate::stats::Refusal::plain(4, format!("{}\n", text.trim_start_matches("[ERROR]: ")))
    }

    fn unmet(&self, why: &str, at: Option<Origin>) -> anyhow::Error {
        let message = format!("Error processing keyword 'validate_argspec': {why}");
        self.refusal(message, Some((why, at)))
    }

    /// The spec `value` names, the keyword once rendered. `None` when it rendered to nothing.
    pub(crate) fn resolve(&self, value: &Value) -> anyhow::Result<Option<PlaySpec>> {
        let name = match value {
            Value::Bool(false) => return Ok(None),
            Value::Bool(true) => self.play.clone(),
            Value::String(name) if name.is_empty() => return Ok(None),
            Value::String(name) => Some(name.to_string()),
            other => {
                let kind = match other {
                    Value::Null => "NoneType".to_string(),
                    other => {
                        let (first, rest) = crate::template::type_name(other).split_at(1);
                        format!(
                            "ansible.module_utils._internal._datatag._AnsibleTagged{}{rest}",
                            first.to_uppercase()
                        )
                    }
                };
                return Err(if other.is_array() || other.is_object() {
                    self.refusal(
                        format!(
                            "The field 'validate_argspec' is supposed to be a string type, however \
                             the incoming data structure is a <class '{kind}'>"
                        ),
                        None,
                    )
                } else {
                    self.refused(&format!(
                        "validate_argspec must be a boolean or string, not <class '{kind}'>"
                    ))
                });
            }
        };
        let candidates = self.candidates();
        let file = candidates.iter().find(|path| path.is_file());
        let (Some(name), Some(file)) = (&name, file) else {
            let mut why = Vec::new();
            if name.is_none() {
                why.push(
                    "A play name is required when validate_argspec is True. Alternatively, set \
                     validate_argspec to the name of an argument spec."
                        .to_string(),
                );
            }
            if file.is_none() {
                let paths: Vec<String> =
                    candidates.iter().map(|p| p.display().to_string()).collect();
                why.push(format!(
                    "A playbook meta file is required. Considered:\n  - {}",
                    paths.join("\n  - ")
                ));
            }
            return Err(self.unmet(&why.join(" "), Some(self.origin.clone())));
        };
        let path = file.display().to_string();
        let document = crate::vars::load_vars_file(file)?;
        let options = document
            .get("argument_specs")
            .and_then(|specs| specs.get(name)?.get("options")?.as_object());
        if let Some(options) = options {
            return Ok(Some(PlaySpec {
                name: name.clone(),
                path,
                options: options.clone(),
            }));
        }
        let expected = crate::template::inventory_yaml(&crate::template::yaml_node(
            &json!({"argument_specs": {name.as_str(): {"options": {}}}}),
        ));
        Err(self.unmet(
            &format!(
                "No argument spec named '{name}' in {path}. Minimally expected:\n{}",
                expected.trim_end()
            ),
            deepest(&path, name),
        ))
    }

    /// `Play._metadata_candidate_paths`.
    fn candidates(&self) -> Vec<PathBuf> {
        let extensions = crate::vars::yaml_extensions();
        let path: &str = &self.origin.path;
        let stem = if extensions.iter().any(|ext| path.ends_with(ext.as_str())) {
            path.rsplit_once('.').map_or(path, |(stem, _)| stem)
        } else {
            path
        };
        extensions
            .iter()
            .map(String::as_str)
            .chain([""])
            .map(|ext| PathBuf::from(format!("{stem}.meta{ext}")))
            .collect()
    }
}

/// Where the last part of `argument_specs`, `name` the file does hold was written, the whole file
/// when it holds neither.
fn deepest(path: &str, name: &str) -> Option<Origin> {
    let text = std::fs::read_to_string(path).ok()?;
    let (documents, origins) = crate::yaml::load_with_origins(&text, path).ok()?;
    let _scope = OriginScope::enter(path, origins);
    let document = documents.first()?;
    let Some(specs) = field(document, "argument_specs") else {
        return document.as_mapping().and_then(task_origin);
    };
    value_origin(field(specs, name).unwrap_or(specs))
}
