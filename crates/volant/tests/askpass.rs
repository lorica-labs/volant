// SPDX-License-Identifier: GPL-3.0-or-later
//! The program as `ssh` runs it for `SSH_ASKPASS`: the password on stdout for a password
//! prompt, nothing and a failure for any other question.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

#[test]
fn the_binary_answers_as_an_askpass() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pw");
    std::fs::write(&file, "sek ret ").unwrap();
    let ask = |prompt: &str| {
        Command::new(env!("CARGO_BIN_EXE_volant"))
            .arg(prompt)
            .env("VOLANT_ASKPASS_FILE", &file)
            .output()
            .unwrap()
    };
    let answered = ask("user@host's password: ");
    assert!(answered.status.success());
    assert_eq!(answered.stdout, b"sek ret \n");
    let refused = ask("Are you sure you want to continue connecting (yes/no)? ");
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
}

/// What `ssh` does with an askpass, as a script: it runs the program `SSH_ASKPASS` names with the
/// password prompt, takes the answer from its standard output, and then either waits (a host
/// that connects and keeps the run busy) or gives up (a host that cannot be reached). The wait
/// lasts ten seconds, or until the test writes `release`.
const FAKE_SSH: &str = r#"#!/bin/sh
answer=$("$SSH_ASKPASS" "box@host's password: ") || exit 255
printf '%s' "$answer" > "$HERE/answer.tmp" && mv "$HERE/answer.tmp" "$HERE/answer"
if [ "$ENDING" = unreachable ]; then exit 255; fi
echo $$ > "$HERE/pid.tmp" && mv "$HERE/pid.tmp" "$HERE/pid"
i=0
while [ $i -lt 100 ] && [ ! -e "$HERE/release" ]; do sleep 0.1; i=$((i + 1)); done
exit 255
"#;

const PASSWORD: &str = "sek ret";

/// The data directory every sandbox shares, so the managed runtime is installed once.
fn data_dir() -> PathBuf {
    std::env::temp_dir().join("volant-askpass-data")
}

/// A directory per test with the fake `ssh`, a runtime directory and a temporary directory of
/// the test's own, so that what a run leaves is only what this test's run left.
struct Sandbox {
    root: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        for name in ["bin", "run", "tmp", "home"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::set_permissions(
            root.path().join("run"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        // macOS keeps the managed runtime under `~/Library/Application Support` whatever
        // XDG_DATA_HOME says: each home links it to the data directory the sandboxes share, or
        // every test there installs a runtime of its own, a minute each.
        let shared = data_dir().join("volant");
        std::fs::create_dir_all(&shared).unwrap();
        let support = root.path().join("home/Library/Application Support");
        std::fs::create_dir_all(&support).unwrap();
        std::os::unix::fs::symlink(&shared, support.join("volant")).unwrap();
        let ssh = root.path().join("bin/ssh");
        std::fs::write(&ssh, FAKE_SSH).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.path().join("password"), PASSWORD).unwrap();
        std::fs::write(
            root.path().join("inventory.ini"),
            "box ansible_host=192.0.2.1\n",
        )
        .unwrap();
        std::fs::write(
            root.path().join("play.yml"),
            "- hosts: box\n  gather_facts: false\n  tasks:\n    - ping:\n",
        )
        .unwrap();
        std::fs::write(
            root.path().join("local.yml"),
            "- hosts: localhost\n  connection: local\n  gather_facts: false\n  tasks:\n    - debug: msg=done\n",
        )
        .unwrap();
        Self { root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// A run of the controller against the host the fake `ssh` stands for.
    fn start(&self, play: &str, ending: &str) -> std::process::Child {
        self.start_with(play, ending, false)
    }

    /// [`Sandbox::start`], with SIGHUP ignored in the controller from its first instruction when
    /// `ignore_hup` is set: the state `nohup` leaves it in.
    fn start_with(&self, play: &str, ending: &str, ignore_hup: bool) -> std::process::Child {
        use std::os::unix::process::CommandExt as _;
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(env!("CARGO_BIN_EXE_volant"));
        if ignore_hup {
            // SAFETY: only `signal`, which is async-signal-safe, runs between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    libc::signal(libc::SIGHUP, libc::SIG_IGN);
                    Ok(())
                });
            }
        }
        command
            .args(["playbook", "-i"])
            .arg(self.path("inventory.ini"))
            .arg("--connection-password-file")
            .arg(self.path("password"))
            .arg(self.path(play))
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.path("home"))
            // The run needs ansible-core, which only the managed runtime brings here. One data
            // directory for every sandbox installs it once rather than once per run.
            .env("XDG_DATA_HOME", data_dir())
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("TMPDIR", self.path("tmp"))
            .env("HERE", self.root.path())
            .env("ENDING", ending)
            .env("NO_COLOR", "1")
            .env("ANSIBLE_HOST_KEY_CHECKING", "False")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    /// Waits until `ssh` has been answered, so the password file has been read.
    fn wait_for(&self, name: &str) {
        let file = self.path(name);
        for _ in 0..1200 {
            if file.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("{name} never appeared");
    }

    /// The names under the runtime directory and the temporary directory, which are the two
    /// places the run may keep its password.
    fn left(&self) -> Vec<String> {
        let mut names = Vec::new();
        for dir in ["run", "tmp"] {
            for entry in std::fs::read_dir(self.path(dir)).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("volant-askpass-") {
                    names.push(format!("{dir}/{name}"));
                }
            }
        }
        names.sort();
        names
    }
}

fn finish(mut child: std::process::Child) -> std::process::ExitStatus {
    for _ in 0..1200 {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = child.kill();
    panic!("the run did not end");
}

fn send(signal: &str, pid: u32) {
    let sent = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(sent.success());
}

/// A run stopped while `ssh` has the password leaves nothing behind, and the file was in a private
/// directory under the runtime directory. SIGHUP kills it, as it kills ansible-playbook. A signal
/// sent to the run alone stops it while its `ssh` still hangs.
#[rstest::rstest]
#[case::interrupt("INT", Some(99), None)]
#[case::terminate("TERM", Some(99), None)]
#[case::hang_up("HUP", None, Some(libc::SIGHUP))]
fn a_stopped_run_removes_its_password_file(
    #[case] signal: &str,
    #[case] code: Option<i32>,
    #[case] by_signal: Option<i32>,
) {
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::process::ExitStatusExt as _;
    let sandbox = Sandbox::new();
    let child = sandbox.start("play.yml", "hang");
    sandbox.wait_for("pid");
    assert_eq!(
        std::fs::read_to_string(sandbox.path("answer")).unwrap(),
        PASSWORD,
        "the askpass gives ssh the password"
    );
    let kept = sandbox.left();
    assert_eq!(
        kept.len(),
        1,
        "one private directory while the run holds the password: {kept:?}"
    );
    assert!(
        kept[0].starts_with(&format!("run/volant-askpass-{}-", child.id())),
        "{kept:?}"
    );
    let dir = sandbox.path(&kept[0]);
    assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o7777, 0o700);
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(
        files.len(),
        1,
        "the password file alone is in the directory"
    );
    assert_eq!(files[0].metadata().unwrap().mode() & 0o7777, 0o600);
    let sent = std::time::Instant::now();
    send(signal, child.id());
    let status = finish(child);
    // The fake `ssh` holds on for ten seconds: the run stops without waiting for it.
    assert!(
        sent.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        sent.elapsed()
    );
    assert_eq!((status.code(), status.signal()), (code, by_signal));
    assert_eq!(sandbox.left(), Vec::<String>::new());
    let survivor = std::fs::read_to_string(sandbox.path("pid")).unwrap();
    let _ = Command::new("kill").arg(survivor.trim()).status();
}

/// A host that cannot be reached ends the run with code 4 and no file.
#[test]
fn an_unreachable_host_leaves_no_password_file() {
    let sandbox = Sandbox::new();
    let child = sandbox.start("play.yml", "unreachable");
    assert_eq!(finish(child).code(), Some(4));
    assert!(sandbox.path("answer").exists(), "ssh was answered once");
    assert_eq!(sandbox.left(), Vec::<String>::new());
}

/// A run that goes to its end leaves no file either.
#[test]
fn a_finished_run_leaves_no_password_file() {
    let sandbox = Sandbox::new();
    let child = sandbox.start("local.yml", "hang");
    assert_eq!(finish(child).code(), Some(0));
    assert_eq!(sandbox.left(), Vec::<String>::new());
}

/// SIGKILL runs no code, so its directory stays, private and named after the dead process. The
/// next run of the same user removes it.
#[test]
fn a_killed_run_leaves_a_private_directory_the_next_run_removes() {
    use std::os::unix::fs::MetadataExt as _;
    let sandbox = Sandbox::new();
    let mut child = sandbox.start("play.yml", "hang");
    sandbox.wait_for("pid");
    let dead = child.id();
    child.kill().unwrap();
    child.wait().unwrap();
    let survivor = std::fs::read_to_string(sandbox.path("pid")).unwrap();
    let _ = Command::new("kill").arg(survivor.trim()).status();
    let kept = sandbox.left();
    assert_eq!(kept.len(), 1, "{kept:?}");
    let name = kept[0]
        .strip_prefix("run/")
        .expect("under the runtime directory");
    assert!(
        name.starts_with(&format!("volant-askpass-{dead}-")),
        "{name}"
    );
    assert_eq!(
        std::fs::metadata(sandbox.path(&kept[0])).unwrap().mode() & 0o7777,
        0o700
    );
    let next = sandbox.start("local.yml", "hang");
    assert_eq!(finish(next).code(), Some(0));
    assert_eq!(sandbox.left(), Vec::<String>::new());
}

/// A hang-up that the run was started to ignore (`nohup`) does not stop it: only the end of the
/// ssh call does, and the code is not the one of an interrupted run.
#[test]
fn an_ignored_hang_up_does_not_stop_the_run() {
    let sandbox = Sandbox::new();
    let mut child = sandbox.start_with("play.yml", "hang", true);
    sandbox.wait_for("pid");
    send("HUP", child.id());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the run ended on a signal it was told to ignore"
    );
    std::fs::write(sandbox.path("release"), "").unwrap();
    let code = finish(child).code();
    assert!(code.is_some() && code != Some(99), "{code:?}");
}
