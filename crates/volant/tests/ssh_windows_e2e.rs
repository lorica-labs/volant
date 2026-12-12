// SPDX-License-Identifier: GPL-3.0-or-later
//! A play over the OpenSSH client of Windows to a Linux host with a password login, `sudo` that
//! asks for a password and `su`. Ignored by default: it needs the host and its passwords in
//! `VOLANT_WIN_SSH_HOST` (the inventory line of a host named `box`, without passwords),
//! `VOLANT_WIN_SSH_PASSWORD`, `VOLANT_WIN_SSH_BECOME_PASSWORD` and `VOLANT_WIN_SSH_ROOT_PASSWORD`,
//! and `VOLANT_AGENT_DIR` holding the Linux agent. The output is the one the same play gives
//! from Linux.
#![cfg(windows)]

use std::process::Command;

const PLAY: &str = "- hosts: box\n  gather_facts: false\n  tasks:\n    - command: id -un\n      register: who\n    - debug:\n        msg: \"ran as {{ who.stdout }}\"\n";

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

#[test]
#[ignore = "needs a Linux host with a password login, see the module documentation"]
fn ssh_from_windows_logs_in_with_a_password_and_escalates() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).display().to_string();
    let (login, become_pw, root) = (
        var("VOLANT_WIN_SSH_PASSWORD"),
        var("VOLANT_WIN_SSH_BECOME_PASSWORD"),
        var("VOLANT_WIN_SSH_ROOT_PASSWORD"),
    );
    std::fs::write(path("inventory.ini"), var("VOLANT_WIN_SSH_HOST") + "\n").unwrap();
    std::fs::write(path("site.yml"), PLAY).unwrap();
    std::fs::write(
        path("su.yml"),
        PLAY.replace("  tasks:", "  become: true\n  become_method: su\n  tasks:"),
    )
    .unwrap();
    for (name, text) in [("conn", &login), ("become", &become_pw), ("root", &root)] {
        std::fs::write(path(name), text).unwrap();
    }
    let user = |text: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix("\"msg\": \"ran as "))
            .map(|rest| rest.trim_end_matches('"').to_string())
    };
    let mut login_user = None;
    for (play, extra, who) in [
        ("site.yml", vec![], None),
        (
            "site.yml",
            vec!["-b", "--become-password-file", "become"],
            Some("root"),
        ),
        (
            "su.yml",
            vec!["--become-password-file", "root"],
            Some("root"),
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_volant"))
            .current_dir(dir.path())
            .args([
                "playbook",
                "-i",
                "inventory.ini",
                "--connection-password-file",
                "conn",
            ])
            .args(&extra)
            .arg(play)
            .env("ANSIBLE_HOST_KEY_CHECKING", "False")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{play} {extra:?}: {text}");
        let ran = user(&text);
        match who {
            Some(who) => assert_eq!(ran.as_deref(), Some(who), "{text}"),
            None => login_user = ran,
        }
        assert!(!text.contains("Warning: Permanently added"), "{text}");
        for secret in [&login, &become_pw, &root] {
            assert!(
                !text.contains(secret.as_str()),
                "a password is in the output"
            );
        }
    }
    assert!(login_user.is_some_and(|u| u != "root"));
}
