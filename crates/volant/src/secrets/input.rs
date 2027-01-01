// SPDX-License-Identifier: GPL-3.0-or-later
//! `_ANSIBLE_SECRETS_INPUT_FILES`: the files that name secrets before the run prints anything, as
//! ansible-core 2.22.1's `_internal/_secret_input.py` reads them. No error repeats a value.

use std::path::Path;

use crate::stats::Refusal;
use crate::value::Value;
use crate::{vault, wsl, yaml};

const VARIABLE: &str = "_ANSIBLE_SECRETS_INPUT_FILES";

/// Registers the secrets of every file the variable lists, separated by commas. A file with an
/// execute bit is run, and what it prints is read in its place.
pub(crate) fn load() -> anyhow::Result<()> {
    let Some(list) = std::env::var_os(VARIABLE) else {
        return Ok(());
    };
    for entry in list.to_string_lossy().split(',') {
        let cwd = std::env::current_dir().unwrap_or_default();
        let entry = entry.trim().replace("{{CWD}}", &cwd.to_string_lossy());
        let home = crate::dirs::home();
        let entry =
            crate::union_cache::expanded(&entry, home.as_deref(), |name| std::env::var(name).ok());
        let path = vault::absolute(Path::new(&entry));
        let bytes = read(&path)?;
        super::register_all(named_in(&bytes, &path)?.iter().map(String::as_str));
    }
    Ok(())
}

fn refused(message: String) -> anyhow::Error {
    Refusal::plain(1, message)
}

fn unexpected(message: &str) -> anyhow::Error {
    let message = format!("Unexpected Exception, this is probably a bug: {message}");
    Refusal::plain(250, message)
}

/// What the file holds, or what it prints when it is a program.
fn read(path: &Path) -> anyhow::Result<Vec<u8>> {
    let shown = path.display();
    if !vault::is_executable(path) {
        return std::fs::read(path)
            .map_err(|err| unexpected(&crate::cli::os_error(&shown.to_string(), &err)));
    }
    let mut command = wsl::program(path, &[]);
    // It may ask the user something.
    command
        .stdin(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());
    let out = wsl::output(&mut command, "a secrets input file").map_err(|err| {
        let why = crate::cli::os_error(&shown.to_string(), &err);
        refused(format!(
            "Could not run secrets input file '{shown}': {why}. If this is not an executable, \
             remove the executable bit from the file: {why}"
        ))
    })?;
    if !out.status.success() {
        let code = vault::exit_number(out.status);
        return Err(refused(format!(
            "Secrets input file '{shown}' returned non-zero exit status {code}."
        )));
    }
    Ok(out.stdout)
}

/// The secrets a file's text names: `{version: 1, secrets: [text, ...]}`, in YAML or JSON.
fn named_in(bytes: &[u8], path: &Path) -> anyhow::Result<Vec<String>> {
    let shown = path.display();
    let text = std::str::from_utf8(bytes).map_err(|err| {
        let at = err.valid_up_to();
        unexpected(&format!(
            "'utf-8' codec can't decode byte 0x{:02x} in position {at}: invalid start byte",
            bytes[at]
        ))
    })?;
    let source = shown.to_string();
    crate::render::redact_source(&source);
    let docs = yaml::load(text, &source).map_err(|err| unreadable(&err, text, &source))?;
    let mut data = match docs.first() {
        Some(doc) => yaml::to_tagged_json(doc).map_err(|err| unreadable(&err, text, &source))?,
        None => Value::Null,
    };
    yaml::written_strings(&mut data);
    let Value::Object(data) = data else {
        return Err(refused(format!(
            "Secrets input file '{shown}' must contain a mapping, not a {}.",
            type_name(&data)
        )));
    };
    let version = data.get("version").unwrap_or(&Value::Null);
    if version.as_f64() != Some(1.0) {
        return Err(refused(format!(
            "Secrets input file '{shown}' has an unsupported version {}; supported versions are: 1.",
            crate::playbook::python_repr(version)
        )));
    }
    let Some(Value::Array(secrets)) = data.get("secrets") else {
        return Err(refused(format!(
            "Secrets input file '{shown}' must contain a 'secrets' list."
        )));
    };
    let text = |(at, secret): (usize, &Value)| match secret {
        Value::String(text) if type_name(secret) == "str" => Ok(text.to_string()),
        _ => Err(refused(format!(
            "Secrets input file '{shown}' entry secrets[{at}] must be a string, not a {}.",
            type_name(secret)
        ))),
    };
    secrets.iter().enumerate().map(text).collect()
}

/// The refusal of a text that is no YAML: the sentence and the place, never the text.
fn unreadable(err: &anyhow::Error, text: &str, source: &str) -> anyhow::Error {
    let message = match yaml::syntax_error(err, text) {
        Some((message, line, col)) => {
            let path = source.into();
            let origin = crate::playbook::Origin { path, line, col };
            format!("{message}\n{}\n", crate::render::source_context(&origin))
        }
        None => format!("YAML parsing failed.\nOrigin: {source}\n"),
    };
    Refusal::plain(4, message)
}

/// Python's name for the type ansible-core loads `value` as.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::String(text) if yaml::vault_text(text).is_some() => "EncryptedString",
        Value::String(text) if yaml::date_text(text).is_some_and(|iso| iso.contains('T')) => {
            "datetime"
        }
        Value::String(text) if yaml::date_text(text).is_some() => "date",
        Value::String(text) if yaml::binary_text(text).is_some() => "bytes",
        _ => crate::template::type_name(value),
    }
}

#[cfg(test)]
mod tests;
