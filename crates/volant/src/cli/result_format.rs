// SPDX-License-Identifier: GPL-3.0-or-later
//! The options ansible-core's `result_format_callback` gives `default` and `minimal`, checked when
//! the callback loads.

use super::announce::config_path;
use crate::config::Config;
use crate::render::{Renderer, ResultFormat, StdoutCallback, YamlWidth};

/// Sets the options on `out`. `Err` is the exit code of a value the callback refuses, already
/// said; an empty value is refused too.
pub(super) fn set(config: &Config, stdout: StdoutCallback, out: &mut Renderer) -> Result<(), i32> {
    let refuse = |option: &str, env: &str, why: &str| {
        let origin = if std::env::var_os(env).is_some() {
            format!("env: {env}")
        } else {
            config_path().unwrap_or_default().display().to_string()
        };
        eprintln!(
            "[ERROR]: Config '{option}' for '{}' callback plugin from '{origin}' has an invalid value{why}",
            stdout.name()
        );
        5
    };
    let callbacks = &config.callbacks;
    let mut format = ResultFormat {
        pretty: callbacks.pretty_results,
        ..ResultFormat::default()
    };
    format.yaml = match config.callback_result_format.as_deref() {
        None | Some("json") => false,
        Some("yaml") => true,
        Some(other) => {
            return Err(refuse(
                "result_format",
                "ANSIBLE_CALLBACK_RESULT_FORMAT",
                &format!(" '{other}'. Valid values are: json, yaml."),
            ));
        }
    };
    if let Some(word) = &callbacks.result_indentation {
        let Ok(spaces) = word.trim().parse::<i64>() else {
            return Err(refuse(
                "result_indentation",
                "ANSIBLE_CALLBACK_RESULT_INDENTATION",
                &format!(
                    ": Invalid value provided for 'int': '{word}'. Value must be of type 'int'."
                ),
            ));
        };
        format.indentation = usize::try_from(spaces).unwrap_or(0);
    }
    format.width = match callbacks.yaml_line_width.as_deref() {
        None | Some("default") => YamlWidth::Default,
        Some("no-break") => YamlWidth::NoBreak,
        Some("terminal-width") => YamlWidth::Terminal,
        Some(other) => {
            return Err(refuse(
                "result_yaml_line_width",
                "ANSIBLE_CALLBACK_YAML_LINE_WIDTH",
                &format!(" '{other}'. Valid values are: default, no-break, terminal-width."),
            ));
        }
    };
    out.set_result_format(format);
    Ok(())
}
