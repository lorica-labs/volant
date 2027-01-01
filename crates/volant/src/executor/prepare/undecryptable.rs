// SPDX-License-Identifier: GPL-3.0-or-later
//! How a condition that read a `!vault` value no secret opens is reported.

use super::undefined::EXPRESSION;
use crate::value::Value;

/// The cause of a condition that read a `!vault` value no secret opens, the last of `links`, in the
/// two ansible-core raises: the expression, then the value, where it was written.
pub(in crate::executor) fn behind(links: &mut Vec<Value>) {
    let Some(Value::Object(last)) = links.last_mut() else {
        return;
    };
    let msg = last.get("msg").and_then(Value::as_str).unwrap_or_default();
    let Some((head, why)) = msg
        .split_once(EXPRESSION)
        .filter(|(_, why)| why.starts_with(crate::vault::UNDECRYPTABLE))
    else {
        return;
    };
    let at = crate::vault::failure_origin(why);
    let behind = crate::render::cause(why, at.as_ref(), None);
    let head = format!("{head}{}.", EXPRESSION.trim_end_matches(": "));
    std::sync::Arc::make_mut(last).insert("msg".into(), head.into());
    links.push(behind);
}
