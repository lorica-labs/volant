// SPDX-License-Identifier: GPL-3.0-or-later
//! The `galaxy` golden kind: ansible-galaxy 2.19.12 run against the fake Galaxy server, recorded
//! under `golden/galaxy/<case>/expected.json`.

#[path = "common/galaxy.rs"]
mod galaxy;
#[path = "common/golden_tmp.rs"]
mod golden_tmp;
#[path = "common/process.rs"]
mod process;

use std::path::PathBuf;
use std::time::Duration;

use rstest::rstest;

use galaxy::GalaxyServer;

/// The server still answers every request a recording made, and logs them as the recording did.
#[rstest]
fn the_fake_server_answers_every_recorded_request(
    #[files("tests/golden/galaxy/*/expected.json")] expected: PathBuf,
) {
    let (name, case) = galaxy::case(expected.parent().expect("a case directory"));
    let Some(server) = GalaxyServer::start() else {
        return;
    };
    for request in &case.requests {
        let path = request.strip_prefix("GET ").expect("a GET");
        let (status, _) = server.get(path);
        // `/` is not an API root, which ansible-galaxy tries first; a collection the server
        // does not have is a 404 too.
        assert!(
            status == 200 || status == 404,
            "{name}: {request}: {status}"
        );
    }
    assert_eq!(server.log(), case.requests, "{name}");
}

/// `text` without what a listing says about `/etc/ansible/roles`, which is the host's: a heading
/// where the directory exists, a warning where it does not.
fn without_system_roles(text: &str) -> String {
    text.split_inclusive('\n')
        .filter(|line| {
            let line = line.trim_end();
            line != "# /etc/ansible/roles" && !line.ends_with("/etc/ansible/roles does not exist.")
        })
        .collect()
}

/// `volant galaxy` against one case: the same exit code, output, requests and installed files.
#[rstest]
fn a_galaxy_case_matches_the_reference(
    #[files("tests/golden/galaxy/*/expected.json")] expected: PathBuf,
) {
    let (name, case) = galaxy::case(expected.parent().expect("a case directory"));
    if cfg!(windows) && !case.repos.is_empty() {
        eprintln!("skipped: {name} runs git through a shell script that silences it");
        return;
    }
    // Windows has one system directory for roles where Linux has two.
    if cfg!(windows) && case.stderr.contains("/etc/ansible/roles") {
        eprintln!("skipped: {name} lists the default roles path of Linux");
        return;
    }
    let mut differences = Vec::new();
    let Some(server) = GalaxyServer::start() else {
        return;
    };
    let held = tempfile::tempdir().expect("a scratch directory");
    // Canonical: the macOS temporary directory is a link, and the paths Volant prints are
    // resolved ones.
    let tmp = held.path().canonicalize().expect("a real path");
    // Without the `\\?\` of a canonical Windows path, behind which the `/` of a case's
    // `<golden-tmp>/x` is no separator.
    let tmp = match tmp.to_str().and_then(|t| t.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => tmp,
    };
    let home = tmp.as_path().join("home");
    std::fs::create_dir(&home).expect("a home");
    let mut inputs = galaxy::copy_inputs(&name, tmp.as_path());
    inputs.extend(galaxy::make_repos(&case.repos, tmp.as_path()));
    let path = galaxy::quiet_git(tmp.as_path());
    inputs.push(".quiet-git".to_string());
    let volant = |args: &[String]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_volant"));
        command
            .arg("galaxy")
            .args(galaxy::argv(args, &server, tmp.as_path()))
            .current_dir(tmp.as_path())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("PATH", &path);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("ANSIBLE_") {
                command.env_remove(key);
            }
        }
        // The empty configuration the reference reads, which `-v` names.
        command.env("ANSIBLE_CONFIG", galaxy::REFERENCE_CONFIG);
        process::run_within(&mut command, Duration::from_secs(120), None)
    };
    for args in &case.setup {
        let out = volant(args);
        assert!(out.status.success(), "{name}: setup {args:?}: {out:?}");
    }
    let seen = server.log().len();
    let out = volant(&case.args);
    let text =
        |b: &[u8]| galaxy::normalise(&String::from_utf8_lossy(b), tmp.as_path(), server.port);
    let mut differ = |what: &str, ours: String, theirs: String| {
        if ours != theirs {
            differences.push(format!(
                "{name}: {what}
  volant: {ours}
  ansible-galaxy: {theirs}"
            ));
        }
    };
    differ(
        "exit code",
        format!("{:?}", out.status.code()),
        format!("{:?}", Some(case.rc)),
    );
    differ(
        "stdout",
        without_system_roles(&text(&out.stdout)),
        without_system_roles(&case.stdout),
    );
    differ(
        "stderr",
        without_system_roles(&text(&out.stderr)),
        without_system_roles(&case.stderr),
    );
    differ(
        "requests",
        format!("{:?}", &server.log()[seen..]),
        format!("{:?}", case.requests),
    );
    differ(
        "files",
        format!("{:?}", galaxy::tree(tmp.as_path(), server.port, &inputs)),
        format!("{:?}", case.tree),
    );
    assert!(
        differences.is_empty(),
        "{}",
        differences.join(
            "
"
        )
    );
}
