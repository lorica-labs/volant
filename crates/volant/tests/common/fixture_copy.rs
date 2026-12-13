// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;

/// Copies one fixture file. A checkout on a file system without modes (a Windows drive seen from
/// WSL) marks every file executable, and an executable inventory is run as a script: only a file
/// with a `#!` line stays executable.
pub fn copy_file(from: &Path, to: &Path) {
    std::fs::copy(from, to).expect("the file copies");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let script = std::fs::read(to)
            .expect("the copy reads")
            .starts_with(b"#!");
        let mut mode = std::fs::metadata(to).expect("a mode").permissions();
        if !script && mode.mode() & 0o111 != 0 {
            mode.set_mode(mode.mode() & !0o111);
            std::fs::set_permissions(to, mode).expect("the mode is set");
        }
    }
}
