// SPDX-License-Identifier: GPL-3.0-or-later
//! A play or task name whose template does not render, marked as ansible-core marks it.

use crate::value::Value;

use crate::template::TemplateError;

/// The name to show for `name`, and the errors rendering it met.
///
/// Measured on ansible-core 2.19.12: each expression with an undefined variable shows as
/// `<< error N - why >>` where it stood; another failure ends the name there, followed by
/// `template potentially truncated`; a syntax error leaves the marker alone. A name that renders to
/// something other than text is left as written.
pub(crate) fn marked(
    name: &str,
    render: &dyn Fn(&str) -> Result<Value, TemplateError>,
) -> (String, Vec<String>) {
    let whole = match render(name) {
        Ok(value) => {
            let text = value.as_str().unwrap_or(name);
            return (text.to_string(), Vec::new());
        }
        Err(err) => err.0,
    };
    let marker = |n: usize, why: &str| format!("<< error {n} - {why} >>");
    if whole.starts_with("Syntax error") || name.contains("{%") || name.contains("{#") {
        return (marker(1, &whole), vec![whole]);
    }
    let (mut shown, mut errors, mut rest) = (String::new(), Vec::new(), name);
    // Expressions are found by their braces: one holding `}}` in a string is not told apart.
    while let Some(open) = rest.find("{{") {
        let Some(close) = rest[open..].find("}}").map(|at| open + at + 2) else {
            break;
        };
        shown.push_str(&rest[..open]);
        match render(&rest[open..close]) {
            Ok(value) => match value.as_str() {
                Some(text) => shown.push_str(text),
                None => shown.push_str(&value.to_string()),
            },
            Err(err) => {
                errors.push(err.0);
                shown.push_str(&marker(errors.len(), &errors[errors.len() - 1]));
                if !errors[errors.len() - 1].contains("is undefined") {
                    errors.push("template potentially truncated".to_string());
                    shown.push_str(&marker(errors.len(), &errors[errors.len() - 1]));
                    return (shown, errors);
                }
            }
        }
        rest = &rest[close..];
    }
    shown.push_str(rest);
    (shown, errors)
}

/// A warning shown with the source at `origin` and kept as `text` alone.
pub(crate) fn placed(text: &str, origin: Option<&crate::playbook::Origin>) -> String {
    let place = origin
        .map(|origin| format!("{}\n\n", super::source_context(origin)))
        .unwrap_or_default();
    let raw = super::RAW_WARNING;
    format!("{raw}[WARNING]: {text}\n{place}\u{0}{text}")
}

/// The warning ansible-core prints for the errors of [`marked`] in `name`, `None` when it met
/// none.
pub(crate) fn warning(name: &str, errors: &[String]) -> Option<String> {
    let count = errors.len();
    let plural = if count > 1 { "s" } else { "" };
    let listed: String = errors
        .iter()
        .enumerate()
        .map(|(i, why)| format!("\nerror {} - {why}", i + 1))
        .collect::<Vec<_>>()
        .concat();
    let text = format!("Encountered {count} template error{plural}.{listed}");
    let origin = crate::template::written_at("name", name);
    (count > 0).then(|| placed(&text, origin.as_ref()))
}
