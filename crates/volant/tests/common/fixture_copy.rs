// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;

/// Copies `from` under `to`, links kept as links.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("the copy is writable");
    for entry in std::fs::read_dir(from).expect("the fixture lists") {
        let entry = entry.expect("the fixture lists");
        let target = to.join(entry.file_name());
        let kind = entry.file_type().expect("an entry has a type");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_symlink() {
            let link = std::fs::read_link(entry.path()).expect("the link reads");
            #[cfg(unix)]
            std::os::unix::fs::symlink(link, &target).expect("the link copies");
            #[cfg(not(unix))]
            panic!("{}: a link in a fixture needs unix", link.display());
        } else {
            copy_file(&entry.path(), &target);
        }
    }
}

/// Copies one fixture file. A checkout on a file system without modes (a Windows drive seen from
/// WSL) marks every file executable, and an executable inventory is run as a script: only a file
/// with a `#!` line stays executable.
fn copy_file(from: &Path, to: &Path) {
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
