// SPDX-License-Identifier: GPL-3.0-or-later
//! Where values that a later failure points at were written: `!vault` values, and plain values
//! that hold a template.

use saphyr::{Scalar, Yaml};

use super::{Origins, is_vault};

/// Records, for every `!vault` value of a mapping or a list of `docs`, where it is written in
/// `text`, the file `source`: a failure to read the value points to its tag, as PyYAML marks it.
///
/// A plain value that holds a template is recorded too, under its key, for a failure inside that
/// template to be placed at it, and so is a `when`, which a task of a block inherits.
pub(crate) fn note_value_origins(docs: &[Yaml<'_>], origins: &Origins, source: &str, text: &str) {
    let path: std::sync::Arc<str> = shown_path(source).into();
    let rows = std::cell::LazyCell::new(|| text.lines().collect::<Vec<_>>());
    // The parser marks a block scalar where its content starts; the tag is the first `!vault` on
    // the key's line after the key.
    let tag_at = |(line, col): (usize, usize)| {
        let row = rows.get(line - 1)?;
        let from = row.char_indices().nth(col - 1)?.0;
        let at = from + row[from..].find("!vault")?;
        Some((line, row[..at].chars().count() + 1))
    };
    // An item of a list has no key: its tag is the last `!vault` before its content, which a block
    // scalar starts on a line below.
    let tag_before = |(line, col): (usize, usize)| {
        let until = rows.get(line - 1)?.char_indices().nth(col - 1);
        let last = &rows[line - 1][..until.map_or(rows[line - 1].len(), |c| c.0)];
        std::iter::once(last)
            .chain(rows[..line - 1].iter().rev().copied())
            .zip((1..=line).rev())
            .find_map(|(row, line)| Some((line, row[..row.rfind("!vault")?].chars().count() + 1)))
    };
    let note_vault = |value: &Yaml<'_>, item: bool| {
        if let Yaml::Tagged(tag, inner) = value
            && tag.handle == "!"
            && is_vault(&tag.suffix)
            && let Yaml::Value(Scalar::String(text)) = &**inner
            && let Some((line, col)) = if item {
                origins.of_value(value).and_then(tag_before)
            } else {
                origins.of_key(value).and_then(tag_at)
            }
            .or_else(|| origins.of_value(value))
        {
            crate::vault::note_origin(
                text,
                crate::playbook::Origin {
                    path: path.clone(),
                    line,
                    col,
                },
            );
        }
    };
    let mut open: Vec<&Yaml<'_>> = docs.iter().collect();
    while let Some(node) = open.pop() {
        match node {
            Yaml::Sequence(items) => {
                items.iter().for_each(|item| note_vault(item, true));
                open.extend(items);
            }
            Yaml::Mapping(map) => {
                for (key, value) in map {
                    if let (Some(key), Yaml::Value(Scalar::String(text))) = (key.as_str(), value)
                        && (key == "when" || text.contains("{{") || text.contains("{%"))
                        && let Some((line, col)) = origins.of_value(value)
                    {
                        let origin = crate::playbook::Origin {
                            path: path.clone(),
                            line,
                            col,
                        };
                        crate::template::note_written(key, text, origin);
                    }
                    note_vault(value, false);
                    open.push(value);
                }
            }
            Yaml::Tagged(_, inner) => open.push(inner),
            _ => {}
        }
    }
}

/// The path an `Origin:` line names for the file `source`: made absolute with its links kept, as
/// ansible-core 2.19.12 names a file it read through a linked directory. A source that is no file
/// is named as it is.
pub(super) fn shown_path(source: &str) -> String {
    let path = std::path::Path::new(source);
    if path.exists() {
        crate::vault::normalize(path).display().to_string()
    } else {
        source.to_string()
    }
}
