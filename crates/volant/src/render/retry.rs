// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.retry` file of a playbook that left hosts failed or unreachable.

use std::path::Path;

use super::Renderer;
use crate::stats::Stats;

impl Renderer {
    /// Writes `<playbook>.retry` with the hosts that failed and prints how to run on them again,
    /// when `retry_files_enabled` asks for it. Measured on ansible-core 2.19.12: the file sits in
    /// `retry_files_save_path`, or beside the playbook, lists the hosts one per line in name
    /// order, and the `to retry` line comes before the recap. A file that cannot be written is a
    /// warning.
    pub(super) fn retry_file(&mut self, stats: &Stats) {
        let run = crate::config::run();
        let hosts = stats.retry_hosts();
        let Some(playbook) = self.playbook_file.clone() else {
            return;
        };
        if !run.retry_files || hosts.is_empty() {
            return;
        }
        let absolute = std::path::absolute(&playbook).unwrap_or_else(|_| playbook.clone());
        let dir = run
            .retry_path
            .or_else(|| absolute.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let name = playbook.file_stem().unwrap_or_default().to_string_lossy();
        let file = dir.join(format!("{name}.retry"));
        let text = hosts.join("\n") + "\n";
        let written = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, text));
        match written {
            Ok(()) => self.display(&format!("\tto retry, use: --limit @{}", file.display())),
            Err(err) => self.warning(
                &format!("Could not create retry file '{}'.\n\t{err}", file.display()),
                false,
            ),
        }
    }
}
