// SPDX-License-Identifier: GPL-3.0-or-later
//! `connection: local` on a Windows controller: the task runs in the WSL distribution, through
//! the Linux agent. Needs WSL with a distribution, and the musl agent in `VOLANT_AGENT_DIR`, else
//! in `target/agents-debug` (`just agent-musl-debug`).
#![cfg(windows)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[path = "common/linux.rs"]
mod linux;
#[path = "common/process.rs"]
mod process;

const DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);

fn agent_dir() -> PathBuf {
    std::env::var_os("VOLANT_AGENT_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/agents-debug"),
        PathBuf::from,
    )
}

/// `C:\Users\me\play` as WSL mounts it: `/mnt/c/Users/me/play`.
fn mounted(path: &Path) -> String {
    let path = path.to_str().expect("the scratch path is UTF-8");
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let (drive, rest) = path.split_once(':').expect("a drive path");
    format!(
        "/mnt/{}{}",
        drive.to_ascii_lowercase(),
        rest.replace('\\', "/")
    )
}

fn playbook(dir: &Path, play: &str, args: &[&str]) -> Output {
    std::fs::write(dir.join("site.yml"), play).expect("the play is written");
    let mut command = Command::new(env!("CARGO_BIN_EXE_volant"));
    command
        .args(["playbook", "-i", "localhost,", "site.yml"])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("NO_COLOR", "1")
        .env("VOLANT_AGENT_DIR", agent_dir())
        .env("ANSIBLE_CONFIG", dir.join("none.cfg"));
    process::run_within(&mut command, DEADLINE, None)
}

#[test]
fn a_local_task_runs_in_the_wsl_distribution() {
    if !linux::needs_linux() {
        return;
    }
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let dir = std::fs::canonicalize(scratch.path()).expect("the scratch directory resolves");
    let play = r"- hosts: localhost
  connection: local
  gather_facts: false
  tasks:
    - command: pwd
      register: here
    - command: uname -s
      register: system
    - assert:
        that:
          - here.stdout == wanted
          - system.stdout == 'Linux'
";
    let wanted = format!("wanted={}", mounted(&dir));
    let out = playbook(&dir, play, &["-e", &wanted]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("ok=3"), "{stdout}");
}

#[test]
fn the_drive_path_is_mounted_under_mnt() {
    assert_eq!(
        mounted(Path::new(r"\\?\C:\Users\me\play")),
        "/mnt/c/Users/me/play"
    );
}
