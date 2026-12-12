// SPDX-License-Identifier: GPL-3.0-or-later
//! The `verify_file` checks the inventory plugins that read a file share.

use super::Source;

/// `verify_file` of a plugin that reads files: the base check plus the extensions it takes,
/// `None` standing for a name without one.
pub(super) fn file_with_extension(source: &Source, extensions: &[Option<&str>]) -> bool {
    let ext = source.path().extension().map(|e| e.to_string_lossy());
    source.readable_file() && extensions.contains(&ext.as_deref())
}

/// A readable file with no extension, one of `more`, or one of `yaml_valid_extensions`, each
/// written with its dot.
pub(super) fn yaml_file(source: &Source, more: &[&str]) -> bool {
    let ext = source.path().extension();
    source.readable_file()
        && ext.is_none_or(|ext| {
            let dotted = format!(".{}", ext.to_string_lossy());
            more.contains(&dotted.as_str()) || crate::vars::yaml_extensions().contains(&dotted)
        })
}

#[cfg(unix)]
pub(super) fn executable(source: &Source) -> bool {
    use std::os::unix::fs::PermissionsExt;
    source.readable_file()
        && std::fs::metadata(source.path()).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// On Windows, a source that starts with an interpreter line, run in WSL.
#[cfg(not(unix))]
pub(super) fn executable(source: &Source) -> bool {
    source.readable_file() && crate::wsl::starts_with_interpreter(source.path())
}
