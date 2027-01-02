// SPDX-License-Identifier: GPL-3.0-or-later
//! Which `git clone` of `volant galaxy` takes any certificate, as measured on ansible-core 2.22.1:
//! the one of a role or a collection under `--ignore-certs` or `GALAXY_IGNORE_CERTS`, and no
//! other.
#![cfg(unix)]

#[path = "common/process.rs"]
mod process;

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use rstest::rstest;

const ROLE: &[&str] = &[
    "role",
    "install",
    "git+https://example.invalid/r.git",
    "-p",
    "out",
];
const ROLE_IGNORING: &[&str] = &[
    "role",
    "install",
    "--ignore-certs",
    "git+https://example.invalid/r.git",
    "-p",
    "out",
];
const COLLECTION: &[&str] = &[
    "collection",
    "install",
    "git+https://example.invalid/c.git",
    "-p",
    "out",
];
const SERVER_UNCHECKED: &str = "[galaxy]\nserver_list = a\n\
    [galaxy_server.a]\nurl = https://example.invalid/\nvalidate_certs = false\n";

#[rstest]
#[case::by_default(ROLE, "", None, false)]
#[case::the_option(ROLE_IGNORING, "", None, true)]
#[case::the_environment(ROLE, "", Some("true"), true)]
#[case::the_setting(ROLE, "[galaxy]\nignore_certs = true\n", None, true)]
#[case::a_server_setting(ROLE, SERVER_UNCHECKED, None, false)]
#[case::a_collection_by_default(COLLECTION, "", None, false)]
#[case::a_collection_and_the_environment(COLLECTION, "", Some("true"), true)]
fn a_clone_checks_certificates_unless_told_not_to(
    #[case] args: &[&str],
    #[case] config: &str,
    #[case] environment: Option<&str>,
    #[case] unchecked: bool,
) {
    let held = tempfile::tempdir().expect("a scratch directory");
    let tmp = held.path();
    // A `git` that records what it is asked and clones nothing.
    let git = tmp.join("git");
    std::fs::write(&git, "#!/bin/sh\necho \"$*\" >> \"$HOME/asked\"\nexit 1\n").expect("a script");
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("executable");
    std::fs::write(tmp.join("ansible.cfg"), config).expect("a configuration");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_volant"));
    command
        .arg("galaxy")
        .args(args)
        .current_dir(tmp)
        .env("HOME", tmp)
        .env("PATH", tmp);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ANSIBLE_") {
            command.env_remove(key);
        }
    }
    command.env("ANSIBLE_CONFIG", tmp.join("ansible.cfg"));
    if let Some(value) = environment {
        command.env("ANSIBLE_GALAXY_IGNORE", value);
    }
    let out = process::run_within(&mut command, Duration::from_secs(60), None);
    let asked = std::fs::read_to_string(tmp.join("asked"))
        .unwrap_or_else(|e| panic!("git was not run: {e}: {out:?}"));
    assert!(asked.starts_with("clone "), "{asked}");
    assert_eq!(
        asked.contains("-c http.sslVerify=false"),
        unchecked,
        "{asked}"
    );
}
