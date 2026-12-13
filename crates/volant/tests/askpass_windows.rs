// SPDX-License-Identifier: GPL-3.0-or-later
//! The connection password's directory on Windows, removed when a Ctrl-Break stops the run.
#![cfg(windows)]

use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};

const CHILD: &str = "VOLANT_TEST_BREAK_CHILD";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// A run holding the connection password in its private directory, stopped by a Ctrl-Break,
/// ends as a Ctrl-C ends it and leaves no directory. The run gets a console of its own, hidden,
/// so the event reaches it alone.
#[test]
fn a_ctrl_break_removes_the_password_directory() {
    if std::env::var_os(CHILD).is_some() {
        in_own_console();
        return;
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "askpass_windows::a_ctrl_break_removes_the_password_directory",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

fn in_own_console() {
    let root = tempfile::tempdir().unwrap();
    let path = |name: &str| root.path().join(name);
    for dir in ["tmp", "agent"] {
        std::fs::create_dir(path(dir)).unwrap();
    }
    std::fs::write(path("password"), "sek ret\n").unwrap();
    std::fs::write(
        path("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - pause:\n        seconds: 60\n",
    )
    .unwrap();
    // `pause` runs in the controller: the agent a local host needs, the Linux one it would run
    // in WSL, is found and never started.
    let linux = format!("volant-agent-{}-unknown-linux-musl", std::env::consts::ARCH);
    for agent in ["volant-agent.exe", linux.as_str()] {
        std::fs::copy(std::env::current_exe().unwrap(), path("agent").join(agent)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_volant"))
        .args(["playbook", "--connection-password-file"])
        .arg(path("password"))
        .arg(path("play.yml"))
        .env("TMP", path("tmp"))
        .env("TEMP", path("tmp"))
        .env("VOLANT_AGENT_DIR", path("agent"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .unwrap();
    let prefix = format!("volant-askpass-{}-", child.id());
    let started = Instant::now();
    while left(&path("tmp"), &prefix).is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "no password directory"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // SAFETY: the event goes to the run's own process group, on the console it shares.
    assert_ne!(
        unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) },
        0
    );
    let stopped = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if stopped.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("the run did not stop");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(status.code(), Some(99));
    assert_eq!(left(&path("tmp"), "volant-askpass-"), Vec::<String>::new());
}

fn left(dir: &Path, prefix: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(prefix))
        .collect()
}
