// SPDX-License-Identifier: GPL-3.0-or-later
//! The source excerpt under an `Origin:` line: the lines before the place, numbered, and a marker
//! under its column.

/// `Origin: ...`, a blank line, then the task's line and the two before it, numbered, with a
/// marker under the column: `SourceContext.from_origin` and its `__str__`.
pub(crate) fn source_context(origin: &crate::playbook::Origin) -> String {
    let mut out = origin_line(origin);
    // A file with no position: the reference names a vaulted file that could not be opened by its
    // path alone. A value no file holds is shown the same way (`Origin::described`).
    if origin.line == 0 {
        return out;
    }
    let annotated = annotated_lines(origin);
    if !annotated.is_empty() {
        out.push_str("\n\n");
        out.push_str(&annotated.join("\n"));
    }
    out
}

/// [`source_context`] of an error that must not show its source: `SourceContext.error('content
/// redacted', origin)`.
pub(super) fn redacted_context(origin: &crate::playbook::Origin) -> String {
    format!(
        "{}\n\n(source not shown: content redacted)",
        origin_line(origin)
    )
}

/// `Origin: <file>:<line>:<col>`. A line with no column, as an INI file places a variable, is
/// named without one.
fn origin_line(origin: &crate::playbook::Origin) -> String {
    match (origin.line, origin.col) {
        (0, _) => format!("Origin: {}", origin.path),
        (line, 0) => format!("Origin: {}:{line}", origin.path),
        (line, col) => format!("Origin: {}:{line}:{col}", origin.path),
    }
}

/// The files whose text no message may show: ansible-core loads them with `show_content=False`.
static REDACTED: std::sync::RwLock<std::collections::BTreeSet<String>> =
    std::sync::RwLock::new(std::collections::BTreeSet::new());

/// Keeps the text of the file `path` out of every excerpt.
pub(crate) fn redact_source(path: &str) {
    let mut paths = REDACTED
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    paths.insert(path.to_string());
}

fn is_redacted(path: &str) -> bool {
    let paths = REDACTED
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    paths.contains(path)
}

pub(super) fn annotated_lines(origin: &crate::playbook::Origin) -> Vec<String> {
    const CONTEXT: usize = 2;
    const WIDTH: usize = 120;
    const MARK: &str = "...";
    let target = origin.line;
    if target < 1 {
        return Vec::new();
    }
    if is_redacted(&origin.path) {
        return vec!["(source not shown: content redacted)".to_string()];
    }
    let start = (target - 1).saturating_sub(CONTEXT);
    // The name of what Python's `open()` and read raise, which the reference prints.
    let text = match std::fs::read_to_string(&*origin.path) {
        Ok(text) => text,
        Err(e) => {
            let name = match e.kind() {
                std::io::ErrorKind::NotFound => "FileNotFoundError",
                std::io::ErrorKind::PermissionDenied => "PermissionError",
                std::io::ErrorKind::InvalidData => "UnicodeDecodeError",
                std::io::ErrorKind::IsADirectory => "IsADirectoryError",
                _ => "OSError",
            };
            return vec![format!("(source not shown: {name})")];
        }
    };
    // Read in text mode there: `\r\n` and a lone `\r` both end a line.
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text
        .split_inclusive('\n')
        .skip(start)
        .take(target - start)
        .collect();
    if lines.len() != target - start {
        return vec!["(source not shown: file truncated)".to_string()];
    }
    let label = target.to_string().len();
    let max_src = WIDTH - label - 1;
    let mut usable = max_src;
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let mut line = line.trim_end_matches('\n').replace('\t', " ");
        if line.chars().count() > max_src {
            line = line.chars().take(max_src - MARK.len()).collect::<String>() + MARK;
            usable = max_src - MARK.len();
        }
        let gap = if line.is_empty() { "" } else { " " };
        out.push(format!("{:>label$}{gap}{line}", start + i + 1));
    }
    let col = origin.col;
    if col == 0 {
        let marked = lines.last().map_or(0, |line| {
            line.trim_end_matches('\n').chars().count().min(usable)
        });
        // An empty line has nothing to mark.
        if marked > 0 {
            out.push(format!("{} {}", " ".repeat(label), "^".repeat(marked)));
        }
    } else if col <= usable {
        let marker = format!("column {col}");
        let idx = col - 1;
        let marker = if idx + 2 + marker.len() > max_src {
            format!(
                "{}{marker} ^",
                " ".repeat(idx.saturating_sub(marker.len() + 1))
            )
        } else {
            format!("{}^ {marker}", " ".repeat(idx))
        };
        out.push(format!("{} {marker}", " ".repeat(label)));
    }
    out
}
