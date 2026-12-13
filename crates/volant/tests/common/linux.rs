// SPDX-License-Identifier: GPL-3.0-or-later
//! The one place a test asks whether a Linux userland is there to run the Linux agent, a shell
//! script or the Python helper in. Unix has its own. On Windows it is a WSL distribution: the one
//! `VOLANT_WSL_DISTRO` names, else WSL's default.

/// Whether the test can go on. When it cannot, it says why on stderr, and the test returns
/// without asserting anything: a skip with its reason, not a silent pass.
pub fn needs_linux() -> bool {
    #[cfg(windows)]
    {
        static THERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let there = *THERE.get_or_init(|| {
            let mut wsl = std::process::Command::new("wsl.exe");
            if let Some(distro) = std::env::var_os("VOLANT_WSL_DISTRO") {
                wsl.arg("-d").arg(distro);
            }
            wsl.args(["-e", "true"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        });
        if !there {
            eprintln!("skipped: needs a Linux userland (WSL with a distribution)");
        }
        there
    }
    #[cfg(not(windows))]
    true
}
