// SPDX-License-Identifier: GPL-3.0-or-later
//! The play of `golden/windows` run by `volant.exe` against a Windows host over each connection
//! `golden/windows/expected.json` holds, its exit code and normalised stdout compared with the
//! reference's. Ignored by default: it needs the host `golden/reference/windows.py` describes, with
//! the passwords in `VOLANT_WIN_PASSWORD` and `VOLANT_WIN_RUNAS_PASSWORD`, and a runtime with the
//! `windows` extras and the collections of `golden/windows/COLLECTIONS`. The `windows-hosts` job
//! of CI runs it against the runner itself.
#![cfg(windows)]

#[path = "common/process.rs"]
mod process;

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Three plays, each with two unreachable hosts and a background job.
const DEADLINE: Duration = Duration::from_secs(600);
/// Where `win_get_url` fetches `golden/windows/files` from, on the host's own `localhost`.
const PORT: u16 = 18989;

fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

/// Serves the files of `dir` over HTTP for as long as the test runs.
fn serve(dir: PathBuf) {
    let listener = TcpListener::bind(("0.0.0.0", PORT)).expect("the payload port is free");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() {
                continue;
            }
            let name = line
                .split(' ')
                .nth(1)
                .unwrap_or("/")
                .trim_start_matches('/');
            let response = match std::fs::read(dir.join(name)) {
                Ok(body) if !name.is_empty() && !name.contains("..") => [
                    format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
                        .into_bytes(),
                    body,
                ]
                .concat(),
                _ => b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
            };
            let _ = (&stream).write_all(&response);
        }
    });
}

/// `text` under the rules of `normalise.json`, as the recorder applies them.
fn normalise(text: &str) -> String {
    let rules: Vec<(String, String)> = serde_json::from_str(
        &std::fs::read_to_string(golden().join("windows/normalise.json")).unwrap(),
    )
    .unwrap();
    rules.iter().fold(text.to_string(), |text, (pattern, to)| {
        regex::Regex::new(pattern)
            .unwrap()
            .replace_all(&text, regex::NoExpand(to))
            .into_owned()
    })
}

#[test]
#[ignore = "needs a Windows host with WinRM, see the module documentation"]
fn the_windows_play_matches_the_reference_over_each_connection() {
    let secrets: Vec<String> = ["VOLANT_WIN_PASSWORD", "VOLANT_WIN_RUNAS_PASSWORD"]
        .iter()
        .map(|name| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set")))
        .collect();
    let dir = golden().join("windows");
    let expected: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("expected.json")).unwrap()).unwrap();
    serve(dir.join("files"));
    let mut failures = Vec::new();
    for (name, want) in &expected {
        let out = process::run_within(
            Command::new(env!("CARGO_BIN_EXE_volant"))
                .current_dir(&dir)
                .env("ANSIBLE_NOCOLOR", "1")
                .env("ANSIBLE_CONFIG", golden().join("reference/ansible.cfg"))
                .args(["playbook", "-i", &format!("inventories/{name}.yml")])
                .args(["site.yml", "--forks", "1"]),
            DEADLINE,
            None,
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !secrets
                .iter()
                .any(|s| stdout.contains(s.as_str()) || stderr.contains(s.as_str())),
            "{name}: a password is in the output"
        );
        let got = normalise(&stdout.replace(&format!("{}\\", dir.display()), "<golden-windows>/"));
        let code = out.status.code().map(i64::from);
        if code != want["code"].as_i64() || got != want["stdout"].as_str().unwrap() {
            failures.push(format!(
                "{name}: exit {code:?}, expected {}\n--- expected\n{}\n--- got\n{got}\n--- stderr\n{stderr}",
                want["code"],
                want["stdout"].as_str().unwrap(),
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
