// SPDX-License-Identifier: GPL-3.0-or-later
//! End-to-end runs over a real `ssh` to an sshd on localhost. Ignored by default: they need
//! `VOLANT_SSH_TEST_KEY` (a private key accepted by localhost) and `VOLANT_AGENT_DIR` holding
//! `volant-agent-<triple>`; `just ssh-test` and the `ssh` CI job provide both.
//!
//! The native module tests at the end run on the host `VOLANT_TARGET_HOST` names instead, or on
//! localhost only on a GitHub Actions runner that opts in (see [`Machine`]): they create an
//! account, a group and a unit.
//!
//! Every test gets its own `ansible_remote_tmp`, so the cache the host is asked about is the
//! one this test put there. Sharing `~/.ansible/tmp` would let one test's upload decide
//! another's outcome, and a test of the "no agent is cached" path would pass or fail on the
//! order the suite happened to run in. The one exception is
//! `ssh_become_to_an_unprivileged_user_reaches_the_agent`, which is about the default
//! `~/.ansible/tmp` itself and says why.
#![cfg(unix)]

use rstest::rstest;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

#[path = "common/collections.rs"]
mod collections;

#[cfg(target_os = "linux")]
#[path = "common/compare.rs"]
#[expect(dead_code, reason = "the reference tests use the rest")]
mod compare;

#[path = "common/process.rs"]
mod process;

/// The reasons the native `setup` hands back for a host outside its subset, the agent's own list.
#[cfg(target_os = "linux")]
#[path = "../../volant-agent/tests/setup_exits/mod.rs"]
mod setup_exits;

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
        .display()
        .to_string()
}

fn key() -> String {
    std::env::var("VOLANT_SSH_TEST_KEY")
        .expect("VOLANT_SSH_TEST_KEY names a key accepted by localhost")
}

/// The account these tests log in as. Asked of the system rather than read from `USER`, which
/// a container or a service manager can leave unset while the account itself is perfectly
/// real; an inventory built from an empty user name reaches nobody.
fn user() -> String {
    let out = Command::new("id").arg("-un").output().unwrap();
    assert!(out.status.success(), "'id -un' failed");
    let name = String::from_utf8(out.stdout).unwrap().trim().to_string();
    assert!(!name.is_empty(), "'id -un' printed nothing");
    name
}

/// A directory of this test's own, emptied first so a leftover from an earlier run cannot
/// decide the outcome.
fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("volant-ssh-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Where the host caches the agent for this test. The host is localhost, so this path is
/// readable from here, which is what lets the assertions look at what actually landed.
fn remote_tmp(dir: &Path) -> PathBuf {
    dir.join("remote")
}

fn cache_dir(dir: &Path) -> PathBuf {
    remote_tmp(dir).join(format!(
        "volant-agent-{}-{}",
        env!("CARGO_PKG_VERSION"),
        uid()
    ))
}

/// The numeric id of the account these tests log in as, which names its agent directory.
fn uid() -> u32 {
    let out = Command::new("id").arg("-u").output().unwrap();
    assert!(out.status.success(), "'id -u' failed");
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

/// Every host gets `-F /dev/null`, so a developer's own `~/.ssh/config` cannot reroute a local
/// `just ssh-test` elsewhere through a `Host *` block carrying `ProxyJump`, `ProxyCommand` or a
/// rewritten `Hostname`. `extra_ssh_args` adds options on top of it, never in place of it.
fn inventory_with_ssh_args(dir: &Path, hosts: &[(&str, &str)], extra_ssh_args: &str) -> String {
    let common_args = if extra_ssh_args.is_empty() {
        "-F /dev/null".to_string()
    } else {
        format!("-F /dev/null {extra_ssh_args}")
    };
    let mut text = String::new();
    for (name, extra) in hosts {
        let _ = writeln!(
            text,
            "{name} ansible_host=127.0.0.1 ansible_user={} ansible_ssh_private_key_file={} ansible_remote_tmp={} ansible_ssh_common_args='{common_args}' {extra}",
            user(),
            key(),
            remote_tmp(dir).display(),
        );
    }
    let path = dir.join("inventory.ini");
    std::fs::write(&path, text).unwrap();
    path.display().to_string()
}

fn inventory(dir: &Path, hosts: &[(&str, &str)]) -> String {
    inventory_with_ssh_args(dir, hosts, "")
}

fn write_executable(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn volant(args: &[&str]) -> Output {
    volant_command()
        .args(args)
        .env("NO_COLOR", "1")
        .env("ANSIBLE_HOST_KEY_CHECKING", "False")
        .output()
        .unwrap()
}

/// stdout and stderr together: an `UNREACHABLE` line goes to stdout, but a diagnostic that
/// explains an unexpected exit code is often on stderr, and a failure message that shows only
/// half of it costs another run to understand.
fn both(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_playbook_runs_and_the_agent_is_cached() {
    let dir = tmp("cache");
    let inv = inventory(&dir, &[("box", "")]);
    let first = volant(&["playbook", "-i", &inv, &fixture("ssh/e2e.yml")]);
    let text = both(&first);
    assert_eq!(first.status.code(), Some(0), "{text}");
    assert!(text.contains("\"msg\": \"ran on "), "{text}");
    let agent = cache_dir(&dir).join("volant-agent");
    let before = std::fs::metadata(&agent).unwrap().modified().unwrap();
    let second = volant(&["playbook", "-i", &inv, &fixture("ssh/e2e.yml")]);
    assert_eq!(second.status.code(), Some(0), "{}", both(&second));
    let after = std::fs::metadata(&agent).unwrap().modified().unwrap();
    assert_eq!(before, after, "the second run must reuse the cached agent");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_vvvv_shows_the_commands_it_runs_and_the_transfer_arguments_stay_inert() {
    let dir = tmp("vvvv");
    let inv = inventory(&dir, &[("box", "")]);
    let out = volant(&[
        "playbook",
        "-vvvv",
        "--ssh-extra-args=-o ServerAliveInterval=7",
        "--sftp-extra-args=-o A=8",
        "--scp-extra-args=-o A=7",
        "-i",
        &inv,
        &fixture("ssh/e2e.yml"),
    ]);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let lines: Vec<&str> = text.lines().collect();
    let has = |part: &str| lines.iter().any(|l| l.contains(part));
    assert!(has("ESTABLISH SSH CONNECTION FOR USER:"), "{text}");
    assert!(has("sftp_extra_args: -o A=8"), "{text}");
    assert!(has("scp_extra_args: -o A=7"), "{text}");
    // The probe, the upload (with compression, the payload on stdin) and the link.
    assert!(
        lines
            .iter()
            .any(|l| l.contains("SSH: EXEC ssh") && l.contains("uname -m")),
        "{text}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("SSH: EXEC ssh -C") && l.contains("head -c")),
        "{text}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("SSH: EXEC ssh") && l.contains("exec ")),
        "{text}"
    );
    assert!(lines.iter().any(|l| l.contains("> (0, b'")), "{text}");
    for exec in lines.iter().filter(|l| l.contains("SSH: EXEC")) {
        assert!(exec.contains("ServerAliveInterval=7"), "{exec}");
        assert!(!exec.contains("A=8") && !exec.contains("A=7"), "{exec}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A password variable logs in to the account `VOLANT_SSH_TEST_PASSWORD_USER` names, with
/// `VOLANT_SSH_TEST_PASSWORD`; the test passes with a message when they are unset.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_a_password_variable_logs_in_to_a_password_account() {
    let (Ok(account), Ok(password)) = (
        std::env::var("VOLANT_SSH_TEST_PASSWORD_USER"),
        std::env::var("VOLANT_SSH_TEST_PASSWORD"),
    ) else {
        eprintln!(
            "skipped: VOLANT_SSH_TEST_PASSWORD_USER and VOLANT_SSH_TEST_PASSWORD name no account"
        );
        return;
    };
    let wrong = format!("not-{password}");
    let dir = tmp("password");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: box\n  gather_facts: false\n  tasks:\n    - command: id -un\n      register: who\n    - debug:\n        msg: \"ran as {{ who.stdout }}\"\n",
    )
    .unwrap();
    for (vars, code, says) in [
        (
            format!("ansible_password={password}"),
            0,
            format!("ran as {account}"),
        ),
        (
            format!("ansible_ssh_pass={password}"),
            0,
            format!("ran as {account}"),
        ),
        (
            format!("ansible_ssh_password={password}"),
            0,
            format!("ran as {account}"),
        ),
        (
            format!("ansible_password={wrong} ansible_ssh_pass={password}"),
            0,
            format!("ran as {account}"),
        ),
        (
            format!("ansible_password={wrong}"),
            4,
            "Permission denied".to_string(),
        ),
        (String::new(), 4, "Permission denied".to_string()),
    ] {
        let inv = dir.join("inventory.ini");
        std::fs::write(
            &inv,
            format!(
                "box ansible_host=127.0.0.1 ansible_user={account} ansible_ssh_common_args='-F /dev/null -o PubkeyAuthentication=no' {vars}\n"
            ),
        )
        .unwrap();
        let out = volant(&[
            "playbook",
            "-vvvv",
            "-i",
            &inv.display().to_string(),
            &dir.join("play.yml").display().to_string(),
        ]);
        let text = both(&out);
        assert_eq!(out.status.code(), Some(code), "{vars}: {text}");
        assert!(text.contains(&says), "{vars}: {text}");
        for secret in [&password, &wrong] {
            assert!(
                !text.contains(secret.as_str()),
                "a password is in the output: {text}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `paramiko_ssh` runs on `ssh` with `-F /dev/null`, after ansible-core's deprecation warning,
/// printed once and silenced by `deprecation_warnings`. `-vvvv` names the plugin.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_paramiko_ssh_runs_on_the_ssh_program() {
    let dir = tmp("paramiko");
    let inv = dir.join("inventory.ini");
    std::fs::write(
        &inv,
        format!(
            "box ansible_connection=paramiko_ssh ansible_paramiko_host=127.0.0.1 ansible_paramiko_user={} ansible_paramiko_private_key_file={} ansible_remote_tmp={}
",
            user(),
            key(),
            remote_tmp(&dir).display(),
        ),
    )
    .unwrap();
    let inv = inv.display().to_string();
    let warning = "[DEPRECATION WARNING]: The paramiko connection plugin is deprecated. This feature will be removed from ansible-core version 2.21.";
    let out = volant(&["playbook", "-vvvv", "-i", &inv, &fixture("ssh/e2e.yml")]);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("\"msg\": \"ran on "), "{text}");
    assert_eq!(text.matches(warning).count(), 1, "{text}");
    let established = format!(
        "<127.0.0.1> ESTABLISH PARAMIKO SSH CONNECTION FOR USER: {} on PORT 22 TO 127.0.0.1",
        user()
    );
    assert!(text.contains(&established), "{text}");
    let execs: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("SSH: EXEC ssh"))
        .collect();
    assert!(!execs.is_empty(), "{text}");
    for exec in execs {
        assert!(exec.contains("-F /dev/null"), "{exec}");
    }
    let quiet = volant_command()
        .args(["playbook", "-i", &inv, &fixture("ssh/e2e.yml")])
        .env("NO_COLOR", "1")
        .env("ANSIBLE_HOST_KEY_CHECKING", "False")
        .env("ANSIBLE_DEPRECATION_WARNINGS", "False")
        .output()
        .unwrap();
    let text = both(&quiet);
    assert_eq!(quiet.status.code(), Some(0), "{text}");
    assert!(!text.contains("DEPRECATION"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_an_outdated_cached_agent_is_replaced() {
    // The second script prints exactly this controller's version: a cached file is reused only
    // when it is the binary the controller would upload, so a build reporting the same version
    // is replaced like any other. A reuse check on the version alone runs that script as the
    // agent, and the play fails on an agent that never answers.
    for (name, version) in [
        ("outdated", "0.0.0-stale"),
        ("same-version", env!("CARGO_PKG_VERSION")),
    ] {
        let dir = tmp(name);
        let inv = inventory(&dir, &[("box", "")]);
        let agent = cache_dir(&dir).join("volant-agent");
        write_executable(&agent, &format!("#!/bin/sh\necho volant-agent {version}\n"));
        let out = volant(&["playbook", "-i", &inv, &fixture("ssh/e2e.yml")]);
        assert_eq!(out.status.code(), Some(0), "{name}: {}", both(&out));
        let replaced = std::fs::read(&agent).unwrap();
        assert!(
            !replaced.starts_with(b"#!/bin/sh"),
            "{name}: the script must have been replaced by the real agent"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What `ssh` notices while it connects stays off a run that connects, as ansible-core keeps it:
/// the second run finds the agent in place and no master to share, so the call that starts the
/// agent opens the connection and is the one that adds the unknown host key.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_a_host_key_added_while_connecting_is_not_printed() {
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = tmp("known-hosts");
    let inv = inventory_with_ssh_args(
        &dir,
        &[("box", "")],
        "-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null",
    );
    for run in ["first", "second"] {
        // A control directory of its own for each run, so the second shares no master.
        let runtime = PathBuf::from(format!("/tmp/vkh-{}-{run}", std::process::id()));
        let _ = std::fs::remove_dir_all(&runtime);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&runtime)
            .unwrap();
        let out = volant_env_within(
            &["playbook", "-i", &inv, &fixture("ssh/e2e.yml")],
            &[("XDG_RUNTIME_DIR", runtime.to_str().unwrap())],
            Duration::from_secs(120),
        );
        let text = both(&out);
        for socket in std::fs::read_dir(runtime.join("volant-cm"))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
        {
            let _ = Command::new("ssh")
                .arg("-o")
                .arg(format!("ControlPath={}", socket.path().display()))
                .args(["-O", "exit", "unused"])
                .output();
        }
        let _ = std::fs::remove_dir_all(&runtime);
        assert_eq!(out.status.code(), Some(0), "{run}: {text}");
        assert!(!text.contains("Permanently added"), "{run}: {text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An agent directory another account made first, holding a program that answers the probe, is
/// never run and is named; once it is gone, the run works and makes a private directory.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_an_agent_directory_made_by_another_account_is_not_run() {
    assert_passwordless_sudo("the test hands a directory to another account");
    let dir = tmp("planted");
    let inv = inventory(&dir, &[("box", "")]);
    std::fs::create_dir_all(remote_tmp(&dir)).unwrap();
    std::fs::set_permissions(remote_tmp(&dir), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(remote_tmp(&dir), std::fs::Permissions::from_mode(0o1777)).unwrap();
    let triple = volant::transport::triple_for(std::env::consts::ARCH)
        .expect("this architecture has an agent triple");
    let shipped = Path::new(&std::env::var("VOLANT_AGENT_DIR").expect("VOLANT_AGENT_DIR is set"))
        .join(format!("volant-agent-{triple}"));
    let expected = Command::new(shipped)
        .args(["--version", "--build-id"])
        .output()
        .unwrap();
    let expected = String::from_utf8(expected.stdout).unwrap();
    let marker = dir.join("marker");
    let planted = cache_dir(&dir);
    write_executable(
        &planted.join("volant-agent"),
        &format!(
            "#!/bin/sh\necho '{}'\necho ran >> '{}'\n",
            expected.trim(),
            marker.display()
        ),
    );
    let _guard = AsRoot(planted.clone());
    as_root(&["chown", "-R", "4242", &planted.display().to_string()]);

    let out = volant(&["playbook", "-i", &inv, &fixture("ssh/e2e.yml")]);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(text.contains("UNREACHABLE!"), "{text}");
    assert!(text.contains(&planted.display().to_string()), "{text}");
    assert!(text.contains("owner uid 4242"), "{text}");
    assert!(!marker.exists(), "the planted program ran: {text}");

    as_root(&["rm", "-rf", &planted.display().to_string()]);
    let out = volant(&["playbook", "-i", &inv, &fixture("ssh/e2e.yml")]);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    assert_eq!(
        std::fs::metadata(&planted).unwrap().permissions().mode() & 0o077,
        0,
        "the directory this run made is private"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Removes a path another account owns, however the test ends.
struct AsRoot(PathBuf);

impl Drop for AsRoot {
    fn drop(&mut self) {
        let _ = Command::new("sudo")
            .args(["-n", "rm", "-rf"])
            .arg(&self.0)
            .output();
    }
}

/// What makes a host unreachable over a real `ssh`, each with its reason on the line and exit 4:
/// a refused port, an unknown host key, no agent for the architecture, an agent that cannot run.
#[rstest]
#[case::a_refused_connection(
    Unreachable::RefusedPort,
    &["fatal: [dead]: UNREACHABLE!", "\"msg\": \"Task failed: Failed to connect to the host via ssh:", "ok: [box]", "PLAY RECAP"]
)]
#[case::an_unknown_host_key(Unreachable::UnknownHostKey, &["UNREACHABLE!", "Host key verification failed"])]
#[case::no_agent_for_the_architecture(Unreachable::NoAgent, &["UNREACHABLE!", "no agent binary for"])]
#[case::a_cached_agent_that_cannot_run(Unreachable::AgentCannotRun, &["UNREACHABLE!", "cannot be run"])]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_a_host_that_cannot_be_reached_says_why(#[case] why: Unreachable, #[case] says: &[&str]) {
    let dir = tmp(&format!("unreachable-{why:?}"));
    let mut command = volant_command();
    command
        .env("NO_COLOR", "1")
        .env("ANSIBLE_HOST_KEY_CHECKING", "False");
    let inv = match why {
        Unreachable::RefusedPort => inventory(&dir, &[("dead", "ansible_port=1"), ("box", "")]),
        Unreachable::UnknownHostKey => {
            command.env("ANSIBLE_HOST_KEY_CHECKING", "True");
            inventory_with_ssh_args(
                &dir,
                &[("box", "")],
                &format!("-o UserKnownHostsFile={}/empty_known_hosts", dir.display()),
            )
        }
        Unreachable::NoAgent => {
            let empty = dir.join("agents");
            std::fs::create_dir_all(&empty).unwrap();
            command.env("VOLANT_AGENT_DIR", empty.display().to_string());
            inventory(&dir, &[("box", "")])
        }
        Unreachable::AgentCannotRun => {
            let triple = volant::transport::triple_for(std::env::consts::ARCH)
                .expect("this architecture has an agent triple");
            let agents = dir.join("agents");
            write_executable(
                &agents.join(format!("volant-agent-{triple}")),
                "#!/bin/sh\nexit 3\n",
            );
            command.env("VOLANT_AGENT_DIR", agents.display().to_string());
            inventory(&dir, &[("box", "")])
        }
    };
    let out = command
        .args(["playbook", "-i", &inv, &fixture("ssh/e2e.yml")])
        .output()
        .unwrap();
    let text = both(&out);
    for words in says {
        assert!(text.contains(words), "{words}: {text}");
    }
    assert_eq!(out.status.code(), Some(4), "{text}");
    if why == Unreachable::AgentCannotRun {
        // The upload landed, so the fault is the host's: the message names the cached file and
        // is not a version mismatch.
        let cached = cache_dir(&dir).join("volant-agent");
        assert!(text.contains(&cached.display().to_string()), "{text}");
        assert!(!text.contains("version mismatch"), "{text}");
        assert!(cached.exists(), "the upload did not land");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `remote_user`, `port` and `connection` reach a real `ssh` when the host names none of its own,
/// and lose to the host's `ansible_user` when it does.
#[rstest]
#[case::a_user_the_host_refuses(
    "remote_user: nosuchuser-volant",
    false,
    4,
    "nosuchuser-volant@127.0.0.1"
)]
#[case::a_port_nobody_answers("port: 1", false, 4, "Connection refused")]
#[case::the_connection_runs_locally("connection: local", false, 0, "changed: [box]")]
#[case::the_host_variable_wins("remote_user: nosuchuser-volant", true, 0, "changed: [box]")]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_the_connection_keywords_decide_when_the_host_is_silent(
    #[case] keyword: &str,
    #[case] host_names_its_user: bool,
    #[case] code: i32,
    #[case] says: &str,
) {
    let dir = tmp("connection-keywords");
    let inv = inventory(&dir, &[("box", "")]);
    if !host_names_its_user {
        let text = std::fs::read_to_string(&inv).unwrap();
        std::fs::write(&inv, text.replace(&format!(" ansible_user={}", user()), "")).unwrap();
    }
    let play = dir.join("keywords.yml");
    std::fs::write(
        &play,
        format!(
            "- hosts: box\n  gather_facts: false\n  {keyword}\n  tasks:\n    - command: id -un\n"
        ),
    )
    .unwrap();
    let out = volant(&["playbook", "-i", &inv, &play.display().to_string()]);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(code), "{text}");
    assert!(text.contains(says), "{says}: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The ways `ssh_a_host_that_cannot_be_reached_says_why` makes a host unreachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unreachable {
    RefusedPort,
    UnknownHostKey,
    NoAgent,
    AgentCannotRun,
}

/// Escalation to an account that cannot read the connecting user's home directory. This is the case
/// every other `become` test misses: they all escalate to `root`, which traverses anything.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_become_to_an_unprivileged_user_reaches_the_agent() {
    let target = format!("volant-t{}", std::process::id());
    // Read before the account exists, so nothing that can panic sits between the `useradd` and
    // the guard that undoes it.
    let home = home_of(&user());
    let mode = std::fs::metadata(&home).unwrap().permissions().mode() & 0o777;
    let added = Command::new("sudo")
        .args(["-n", "useradd", "-m", "-s", "/bin/sh", &target])
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "creating the unprivileged account this test escalates to: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let mut restore = Restore {
        home: home.clone(),
        mode,
        target: target.clone(),
        done: false,
    };
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let dir = tmp("becomeunprivileged");
    // No `ansible_remote_tmp` here, unlike every other test in this file: the default
    // `~/.ansible/tmp` is the whole point, because it is the path that lands inside the home
    // directory the escalated user may not enter.
    let inv = dir.join("inventory.ini");
    std::fs::write(
        &inv,
        format!(
            "localhost ansible_host=127.0.0.1 ansible_user={} ansible_ssh_private_key_file={} \
             ansible_ssh_common_args='-F /dev/null'\n",
            user(),
            key(),
        ),
    )
    .unwrap();
    let play = dir.join("become-unprivileged.yml");
    std::fs::write(
        &play,
        format!(
            "- hosts: localhost\n  gather_facts: false\n  become: true\n  become_user: {target}\n  \
             tasks:\n    - shell: id -un\n      register: who\n    - debug:\n        msg: \
             \"{{{{ who.stdout }}}}\"\n"
        ),
    )
    .unwrap();
    let out = volant(&[
        "playbook",
        "-i",
        &inv.display().to_string(),
        &play.display().to_string(),
    ]);
    let text = both(&out);
    // The machine goes back to what it was before anything is asserted: a failure here must
    // leave neither the account behind nor the invoking user's own home at 0700.
    let removed = restore
        .now()
        .expect("the restore runs here rather than in Drop")
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!(r#""msg": "{target}""#)),
        "the task must run as {target}: {text}"
    );
    assert!(
        removed.status.success(),
        "removing {target} again: {}",
        String::from_utf8_lossy(&removed.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Puts the machine back whichever way the test above leaves it. The account and the 0700 home
/// have to survive a panic between the `chmod` and the assertions - four `unwrap`s and a whole
/// playbook run sit in there - and a leaked account with somebody else's home locked at 0700 is
/// not something a later test can recover from. `Drop` is the only thing a panic still runs.
struct Restore {
    home: PathBuf,
    mode: u32,
    target: String,
    done: bool,
}

impl Restore {
    /// Undoes both changes and hands back what `userdel` said, once. Calling it explicitly
    /// before the assertions is what lets the test assert on that; the `Drop` after a panic
    /// then finds the work already done and returns `None`.
    fn now(&mut self) -> Option<std::io::Result<Output>> {
        if std::mem::replace(&mut self.done, true) {
            return None;
        }
        // Nothing panics here: on the panicking path a second panic inside `Drop` aborts the
        // process and buries the message that says what actually failed. The caller decides
        // what to make of the outcome instead.
        let _ = std::fs::set_permissions(&self.home, std::fs::Permissions::from_mode(self.mode));
        Some(
            Command::new("sudo")
                .args(["-n", "userdel", "-r", &self.target])
                .output(),
        )
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        self.now();
    }
}

/// One account's home directory, asked of the system rather than read from `HOME`, which the
/// account running the tests may have pointed somewhere else entirely.
fn home_of(name: &str) -> PathBuf {
    let out = Command::new("getent")
        .args(["passwd", name])
        .output()
        .unwrap();
    assert!(out.status.success(), "'getent passwd {name}' failed");
    let line = String::from_utf8(out.stdout).unwrap();
    let home = line
        .trim_end()
        .split(':')
        .nth(5)
        .expect("a passwd entry has a home field");
    assert!(!home.is_empty(), "'{name}' has no home directory");
    PathBuf::from(home)
}

/// Escalation over a real `ssh`, which is the only place the second link is actually a second `ssh`
/// process running the same cached agent under `sudo`.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_become_over_ssh() {
    let dir = tmp("become");
    // The fixture targets `localhost`, and an inventory that defines that name wins over the
    // implicit local one: the run goes over `ssh` to 127.0.0.1 like every other test here.
    let inv = inventory(&dir, &[("localhost", "")]);
    // Both accounts keep an agent directory of their own in `remote_tmp`, which does not exist
    // yet: the login user makes it, mode 0700, as ansible-core 2.19.12 does, though root needs
    // it first.
    let out = volant(&["playbook", "-i", &inv, &fixture("become.yml")]);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!(r#""msg": "root then {}""#, user())),
        "{text}"
    );
    let made = std::fs::metadata(remote_tmp(&dir)).unwrap();
    assert_eq!(
        (made.uid(), made.mode() & 0o7777),
        (std::fs::metadata(&dir).unwrap().uid(), 0o700),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A throwaway account `su` logs into, with a password, and the guard that removes it.
fn su_account(code: i32) -> (String, String, Account) {
    assert_passwordless_sudo("the test creates the account su logs into");
    let target = format!("volant-s{}-{code}", std::process::id());
    let password = format!("su-pw-{}-{code}", std::process::id());
    // Above `UID_MAX`, with no group of its own: `useradd` numbers the next ordinary account
    // after the highest in its range, and a test that compares numbers with the reference must
    // not see them move because this one ran in between.
    let uid = (61000 + code).to_string();
    let added = Command::new("sudo")
        .args([
            "-n", "useradd", "-m", "-s", "/bin/sh", "-N", "-g", "users", "-u", &uid, &target,
        ])
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "creating the account su logs into: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let account = Account(target.clone());
    let mut chpasswd = Command::new("sudo")
        .args(["-n", "chpasswd"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        let mut stdin = chpasswd.stdin.take().unwrap();
        writeln!(stdin, "{target}:{password}").unwrap();
    }
    assert!(
        chpasswd.wait().unwrap().success(),
        "setting {target}'s password"
    );
    (target, password, account)
}

/// Real `su` to a throwaway account: the right password runs the task as it, a wrong one is
/// `Incorrect su password`, none is the timeout; the agent is cached in the account's home.
#[rstest]
#[case::the_password(Some(true), 0)]
#[case::a_wrong_password(Some(false), 2)]
#[case::no_password(None, 4)]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_su_reaches_an_account_through_its_password(#[case] right: Option<bool>, #[case] code: i32) {
    let (target, password, account) = su_account(code);
    let dir = tmp(&format!("su{code}"));
    let offered = match right {
        Some(true) => format!(" ansible_become_password={password}"),
        Some(false) => " ansible_become_password=not-the-password".to_string(),
        None => String::new(),
    };
    let inv = dir.join("inventory.ini");
    std::fs::write(
        &inv,
        format!(
            "box ansible_host=127.0.0.1 ansible_user={} ansible_ssh_private_key_file={} \
             ansible_ssh_common_args='-F /dev/null'{offered}\n",
            user(),
            key(),
        ),
    )
    .unwrap();
    let play = dir.join("su.yml");
    std::fs::write(
        &play,
        format!(
            "- hosts: box\n  gather_facts: false\n  tasks:\n    - shell: id -un\n      \
             become: true\n      become_method: su\n      become_user: {target}\n      \
             register: who\n    - debug:\n        msg: \"{{{{ who.stdout }}}}\"\n"
        ),
    )
    .unwrap();
    // `-T 1` only where nothing answers: PAM holds a refused password about three seconds
    // before `su` says so, and the default timeout leaves room for that.
    let timeout = if right.is_none() { "1" } else { "10" };
    let out = volant_within(
        &[
            "playbook",
            "-T",
            timeout,
            "-i",
            &inv.display().to_string(),
            &play.display().to_string(),
        ],
        Duration::from_secs(120),
    );
    let text = both(&out);
    drop(account);
    assert_eq!(out.status.code(), Some(code), "{text}");
    let says = match right {
        Some(true) => format!(r#""msg": "{target}""#),
        Some(false) => "Task failed: Incorrect su password".to_string(),
        None => "Task failed: Timeout (3s) waiting for privilege escalation prompt:".to_string(),
    };
    assert!(text.contains(&says), "{text}");
    assert!(
        !text.contains(&password),
        "the password never reaches the output"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An agent killed behind `su` fails its task with `rc` 137, as ansible-core 2.19.12 fails a
/// module killed the same way, and the next task opens a new link.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_su_an_agent_killed_behind_su_fails_its_task() {
    let (target, password, account) = su_account(9);
    let dir = tmp("sukilled");
    let inv = dir.join("inventory.ini");
    std::fs::write(
        &inv,
        format!(
            "box ansible_host=127.0.0.1 ansible_user={} ansible_ssh_private_key_file={} \
             ansible_ssh_common_args='-F /dev/null' ansible_become_password={password}\n",
            user(),
            key(),
        ),
    )
    .unwrap();
    let play = dir.join("su.yml");
    std::fs::write(
        &play,
        format!(
            "- hosts: box\n  gather_facts: false\n  become: true\n  become_method: su\n  \
             become_user: {target}\n  tasks:\n    - shell: kill -9 $PPID\n      \
             ignore_errors: true\n    - command: id -un\n"
        ),
    )
    .unwrap();
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &inv.display().to_string(),
            &play.display().to_string(),
        ],
        Duration::from_secs(120),
    );
    let text = both(&out);
    drop(account);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains(r#""rc": 137}"#), "{text}");
    assert!(text.contains("unreachable=0    failed=0"), "{text}");
    assert!(text.contains("ignored=1"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Removes the account [`ssh_su_reaches_an_account_through_its_password`] made, its home with
/// it, however the test ends: `Drop` is the only thing a panic still runs.
struct Account(String);

impl Drop for Account {
    fn drop(&mut self) {
        // An agent still on its way out would make `userdel` refuse the account.
        let _ = Command::new("sudo")
            .args(["-n", "pkill", "-KILL", "-u", &self.0])
            .output();
        let _ = Command::new("sudo")
            .args(["-n", "userdel", "-r", &self.0])
            .output();
    }
}

/// Real `su` over a local connection to a throwaway account: the right password runs the task as
/// it, and the agent's stderr stays out of the stream the frames travel on.
#[test]
#[ignore = "needs passwordless sudo to make the account, run through just ssh-test"]
fn ssh_local_su_runs_the_task_as_the_account() {
    let (target, password, account) = su_account(60);
    let dir = tmp("local-su");
    let inv = dir.join("inventory.ini");
    std::fs::write(
        &inv,
        format!("l ansible_connection=local ansible_become_password={password}\n"),
    )
    .unwrap();
    let play = dir.join("su.yml");
    std::fs::write(
        &play,
        format!(
            "- hosts: l\n  gather_facts: false\n  tasks:\n    - command: whoami\n      \
             become: true\n      become_method: su\n      become_user: {target}\n      \
             register: who\n    - debug:\n        msg: \"{{{{ who.stdout }}}}\"\n"
        ),
    )
    .unwrap();
    // The account has to reach the agent: the build directory sits in a home it may not enter.
    let agents = dir.join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::set_permissions(&agents, std::fs::Permissions::from_mode(0o755)).unwrap();
    let shipped = std::env::var("VOLANT_AGENT_DIR").expect("VOLANT_AGENT_DIR is set");
    for entry in std::fs::read_dir(shipped).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let name = entry.file_name();
        // The musl build of this machine is the one `local` looks for under its plain name; any
        // other file would send it to the build directory, which the account cannot enter.
        let musl = format!("volant-agent-{}-unknown-linux-musl", std::env::consts::ARCH);
        let to = agents.join(if name.to_str() == Some(musl.as_str()) {
            "volant-agent".into()
        } else {
            name
        });
        std::fs::copy(entry.path(), &to).unwrap();
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = volant_env_within(
        &[
            "playbook",
            "-i",
            &inv.display().to_string(),
            &play.display().to_string(),
        ],
        &[("VOLANT_AGENT_DIR", &agents.display().to_string())],
        Duration::from_secs(120),
    );
    let text = both(&out);
    drop(account);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains(&format!(r#""msg": "{target}""#)), "{text}");
    assert!(
        !text.contains(&password),
        "the password never reaches the output"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A delegated task travels over the **delegate's** connection, never the delegating host's.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_delegate_to_another_inventory_name() {
    let dir = tmp("delegate");
    let a_tmp = dir.join("remote-a");
    let b_tmp = dir.join("remote-b");
    let inv_path = dir.join("inventory.ini");
    let mut text = String::new();
    for (host, remote) in [("a", &a_tmp), ("b", &b_tmp)] {
        let _ = writeln!(
            text,
            "{host} ansible_host=127.0.0.1 ansible_user={} ansible_ssh_private_key_file={} ansible_remote_tmp={} ansible_ssh_common_args='-F /dev/null'",
            user(),
            key(),
            remote.display(),
        );
    }
    std::fs::write(&inv_path, text).unwrap();
    let play = dir.join("delegated.yml");
    std::fs::write(
        &play,
        "- hosts: a\n  gather_facts: false\n  tasks:\n    - name: delegated\n      command: echo delegated\n      delegate_to: b\n",
    )
    .unwrap();
    let out = volant(&[
        "playbook",
        "-i",
        &inv_path.display().to_string(),
        &play.display().to_string(),
    ]);
    let shown = both(&out);
    assert_eq!(out.status.code(), Some(0), "{shown}");
    assert!(shown.contains("changed: [a -> b]"), "{shown}");
    let cached = |root: &Path| {
        root.join(format!(
            "volant-agent-{}-{}",
            env!("CARGO_PKG_VERSION"),
            uid()
        ))
    };
    assert!(
        cached(&b_tmp).join("volant-agent").exists(),
        "the delegate's own directory holds the agent: {shown}"
    );
    assert!(
        !cached(&a_tmp).join("volant-agent").exists(),
        "the delegating host's connection is never opened, so nothing lands in its directory: {shown}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The controller's python and the managed host's must be two distinct interpreters, or a
/// python task passing here would prove nothing about the claim the whole milestone rests on:
/// the module_utils travel in the blob, so the host never needs ansible-core. `just ssh-test`
/// already refuses to run at all when `VOLANT_PYTHON` lacks ansible-core; this guards the other
/// half, probed the way the agent actually resolves an interpreter rather than by hoping it
/// picks `/usr/bin/python3`: over the ssh session's own `PATH`, not the controller's, and every
/// name the reference's fallback list tries before it, not that one path alone. The agent tries
/// `python3.13` down to `python3.8` first and leaves the host's `site-packages` on `sys.path`
/// behind the blob, so an ansible-core reachable under any earlier name - a venv's `bin` on the
/// ssh session's `PATH`, the ordinary place to put `VOLANT_PYTHON` - would let a blob missing a
/// `module_utils` entry still import it, and this guard would have missed exactly that.
fn assert_host_and_controller_pythons_are_distinct() {
    let controller = std::env::var("VOLANT_PYTHON").expect(
        "VOLANT_PYTHON names a python with ansible-core; ssh-test checks this before any ssh_* test runs",
    );
    assert_ne!(
        controller, "/usr/bin/python3",
        "VOLANT_PYTHON must not be the bare host interpreter this test relies on being ansible-core-free"
    );
    // Every name the agent tries on the managed host, read from the list the agent itself reads.
    for candidate in volant_protocol::interpreter::CANDIDATES {
        // Resolved and checked in one remote shell: a name absent from the ssh session's PATH
        // exits 0 without checking anything, and a name present is asked whether it can import
        // ansible, failure meaning "good, it cannot".
        let probe = format!(
            "p=$(command -v '{candidate}' 2>/dev/null) || exit 0; \"$p\" -c 'import ansible' 2>/dev/null && exit 1; exit 0"
        );
        let out = Command::new("ssh")
            .args([
                "-F",
                "/dev/null",
                "-i",
                &key(),
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=accept-new",
                &format!("{}@127.0.0.1", user()),
                &probe,
            ])
            .output()
            .unwrap_or_else(|e| {
                panic!("probing '{candidate}' over the ssh session's own PATH: {e}")
            });
        assert!(
            out.status.success(),
            "the host's '{candidate}', resolved on the ssh session's own PATH, has ansible-core; \
             this test cannot prove the module_utils came from the blob: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A python module runs over a real ssh and changes the disk.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_runs_a_python_module_and_changes_the_disk() {
    assert_host_and_controller_pythons_are_distinct();
    let dir = tmp("pythonmodule");
    let inv = inventory(&dir, &[("box", "")]);
    let target = dir.join("touched");
    let out = volant_command()
        .args([
            "playbook",
            "-i",
            &inv,
            "-e",
            &format!("target={}", target.display()),
            &fixture("ssh/python-module.yml"),
        ])
        .env("NO_COLOR", "1")
        .env("ANSIBLE_HOST_KEY_CHECKING", "False")
        .output()
        .unwrap();
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("\"msg\": \"pong\""),
        "ping did not prove the path: {text}"
    );
    assert!(
        target.exists(),
        "file did not prove the effect, {} was never created: {text}",
        target.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--check` changes nothing on the host through natives, agent commands, action plugins and
/// handlers, while a task with `check_mode: false` still runs.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_check_mode_leaves_the_host_as_it_was() {
    assert_host_and_controller_pythons_are_distinct();
    let dir = tmp("checkmode");
    let inv = inventory(&dir, &[("box", "")]);
    let play = dir.join("check.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  handlers:\n    - name: H\n      command: touch {{ d }}/handled\n  tasks:\n    - file: path={{ d }}/file state=touch\n    - lineinfile: path={{ d }}/line line=x create=true\n    - command: touch {{ d }}/command\n    - shell: touch {{ d }}/shell\n    - raw: touch {{ d }}/raw\n    - copy: content=x dest={{ d }}/copy\n      ignore_errors: true\n    - command: touch {{ d }}/real\n      check_mode: false\n      notify: H\n",
    )
    .expect("the play is written");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &inv,
            "--check",
            "-e",
            &format!("d={}", dir.display()),
            play.to_str().expect("a path"),
        ],
        Duration::from_secs(120),
    );
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    for name in ["file", "line", "command", "shell", "raw", "copy", "handled"] {
        assert!(!dir.join(name).exists(), "{name} changed the host: {text}");
    }
    assert!(
        dir.join("real").exists(),
        "check_mode: false did not run: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A python module's own result is untrusted like any other module's, all the way to the CLI a user
/// actually runs.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_a_python_module_s_result_is_never_evaluated() {
    assert_host_and_controller_pythons_are_distinct();
    let dir = tmp("pytrust");
    let inv = inventory(&dir, &[("box", "")]);
    let marker = dir.join("marker");
    let payload = dir.join("payload.txt");
    std::fs::write(
        &payload,
        format!("{{{{ lookup('pipe', 'touch {}') }}}}", marker.display()),
    )
    .unwrap();
    let out = volant_command()
        .args([
            "playbook",
            "-i",
            &inv,
            "-e",
            &format!("payload={}", payload.display()),
            &fixture("ssh/untrusted-python.yml"),
        ])
        .env("NO_COLOR", "1")
        .env("ANSIBLE_HOST_KEY_CHECKING", "False")
        .output()
        .unwrap();
    let text = both(&out);
    assert!(
        !marker.exists(),
        "the lookup embedded in a python module's own result ran on the controller:\n{text}"
    );
    assert!(
        text.contains("lookup('pipe'"),
        "the raw text should be shown as data:\n{text}"
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ctrl-C during a real ssh run exits 99 and leaves the host with no surviving task, which nothing
/// else proves at the CLI level.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_ctrl_c_stops_the_task_on_the_real_host() {
    let dir = tmp("ctrlc");
    let inv = inventory(&dir, &[("box", "")]);
    let marker = format!("40.{}", std::process::id());
    let play = dir.join("sleep.yml");
    std::fs::write(
        &play,
        format!(
            "- hosts: all\n  gather_facts: false\n  tasks:\n    - name: Sleep\n      shell: \"sleep {marker} & wait\"\n"
        ),
    )
    .unwrap();
    let child = volant_command()
        .args(["playbook", "-i", &inv, &play.display().to_string()])
        .env("NO_COLOR", "1")
        .env("ANSIBLE_HOST_KEY_CHECKING", "False")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success(), "sending SIGINT to the volant process");
    let out = child.wait_with_output().unwrap();
    let text = both(&out);
    assert_eq!(out.status.code(), Some(99), "{text}");
    let survivors = Command::new("pgrep")
        .args(["-f", &marker])
        .output()
        .unwrap();
    assert!(
        survivors.stdout.is_empty(),
        "the task kept running on the host after Ctrl-C:\n{}\n{text}",
        String::from_utf8_lossy(&survivors.stdout)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A job started with `poll: 0` keeps running once the run that started it has closed its ssh
/// session, and the next run reads its result with `async_status`.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_an_async_job_outlives_the_run_that_started_it() {
    let dir = tmp("async");
    let inv = inventory(&dir, &[("box", "")]);
    let jobs = format!("    ansible_async_dir: {}\n", dir.join("jobs").display());
    let fire = dir.join("fire.yml");
    std::fs::write(
        &fire,
        format!(
            "- hosts: all\n  gather_facts: false\n  vars:\n{jobs}  tasks:\n    - shell: sleep 2; echo done\n      async: 60\n      poll: 0\n      register: r\n    - debug: msg=\"jid={{{{ r.ansible_job_id }}}}\"\n"
        ),
    )
    .unwrap();
    let first = volant_within(
        &["playbook", "-i", &inv, &fire.display().to_string()],
        Duration::from_secs(60),
    );
    let text = both(&first);
    assert_eq!(first.status.code(), Some(0), "{text}");
    let jid = text
        .split("\"msg\": \"jid=")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no job id in:\n{text}"))
        .to_string();
    let read = dir.join("read.yml");
    std::fs::write(
        &read,
        format!(
            "- hosts: all\n  gather_facts: false\n  vars:\n{jobs}  tasks:\n    - async_status: jid={jid}\n      register: s\n      until: s.finished\n      retries: 30\n      delay: 1\n    - debug: var=s.stdout\n"
        ),
    )
    .unwrap();
    let second = volant_within(
        &["playbook", "-i", &inv, &read.display().to_string()],
        Duration::from_secs(90),
    );
    let text = both(&second);
    assert_eq!(second.status.code(), Some(0), "{text}");
    assert!(text.contains("\"s.stdout\": \"done\""), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// ansible-core's own `script` plugin, run in the controller's helper: the script is put on the
/// host through the agent, run there, and its temporary directory removed.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_a_bridged_plugin_puts_its_file_and_runs_it() {
    let dir = tmp("bridgedscript");
    let inv = inventory(&dir, &[("box", "")]);
    let tmps = home_of(&user()).join(".ansible/tmp");
    // The controller's own `ansible-local-*` directories are left out: the host is this machine,
    // and the tests running beside this one keep theirs here while they run.
    let made = || -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&tmps)
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|name| !name.starts_with("ansible-local-"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };
    let before = made();
    let out = volant_within(
        &["playbook", "-i", &inv, &fixture("ssh/script.yml")],
        Duration::from_secs(120),
    );
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("changed: [box]"), "{text}");
    assert!(text.contains("\"hi arg1\""), "{text}");
    assert!(text.contains("\"hi arg2\""), "{text}");
    assert_eq!(
        made(),
        before,
        "the temporary directory stayed on the host: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A command a plugin sends with `sudoable=False` runs as the connection user under `become`, and
/// a `sudoable` one as the escalated user, as ansible-core 2.19.12 runs them.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_a_command_that_must_not_escalate_runs_as_the_connection_user() {
    assert_passwordless_sudo("the play escalates to root");
    let dir = tmp("sudoable");
    let inv = inventory(&dir, &[("box", "")]);
    let local = private_local_tmp(&dir);
    let out = volant_env_within(
        &["playbook", "-i", &inv, &fixture("ssh/sudoable/whoami.yml")],
        &[("ANSIBLE_LOCAL_TEMP", &local)],
        Duration::from_secs(120),
    );
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(&format!("\"msg\": \"root {}\"", user())),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Parallel `gather_facts` runs both `setup` jobs at once; with a limit of 0 (`setup` keeps
/// `gather_timeout`), `async_wrapper` stops a job at five seconds.
#[rstest]
#[case::parallel(2, Some(0), "ok: [box]")]
#[case::hung(60, Some(2), "\"msg\": \"Timeout exceeded\"")]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_gather_facts_runs_its_modules_as_jobs(
    #[case] sleep: u32,
    #[case] code: Option<i32>,
    #[case] says: &str,
) {
    let dir = tmp(&format!("parallelfacts{sleep}"));
    let inv = inventory(&dir, &[("box", "")]);
    let facts = dir.join("facts");
    write_executable(
        &facts.join("slow.fact"),
        &format!(
            "#!/bin/sh
date +%s.%N >> {d}/starts
sleep {sleep}
date +%s.%N >> {d}/ends
echo '{{}}'
",
            d = dir.display()
        ),
    );
    // Well short of the hung script's sleep: a job nobody stops fails the run here.
    let local = private_local_tmp(&dir);
    let out = volant_env_within(
        &[
            "playbook",
            "-i",
            &inv,
            "-e",
            &format!("fact_dir={}", facts.display()),
            &fixture("ssh/parallel-facts.yml"),
        ],
        &[("ANSIBLE_LOCAL_TEMP", &local)],
        Duration::from_secs(40),
    );
    let text = both(&out);
    assert_eq!(out.status.code(), code, "{text}");
    assert!(text.contains(says), "{text}");
    let stamps = |name: &str| -> Vec<f64> {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| line.parse().unwrap())
            .collect()
    };
    let (starts, ends) = (stamps("starts"), stamps("ends"));
    assert_eq!(starts.len(), 2, "{text}");
    if code == Some(0) {
        // Each started before the other ended.
        let last_start = starts.iter().copied().fold(f64::MIN, f64::max);
        let first_end = ends.iter().copied().fold(f64::MAX, f64::min);
        assert_eq!(ends.len(), 2, "{text}");
        assert!(
            last_start < first_end,
            "the jobs ran one after the other: started {starts:?}, ended {ends:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Over ssh, `raw` and the command `script` runs go through a terminal: stderr merged into
/// stdout with CR LF, and the session's closing line on stderr. Only its form is asserted.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_raw_and_script_run_on_a_terminal() {
    let dir = tmp("terminal");
    let inv = inventory(&dir, &[("box", "")]);
    let out = volant_within(
        &["playbook", "-i", &inv, &fixture("ssh/terminal.yml")],
        Duration::from_secs(120),
    );
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    // `debug` prints each result as JSON, so a carriage return reads `\r` here.
    let shown: Vec<&str> = text.split("ok: [box] => {").skip(1).collect();
    assert_eq!(shown.len(), 3, "{text}");
    let closes = |part: &str, what: &str| -> bool {
        let rest = part.split(r#""stderr": ""#).nth(1).unwrap_or_default();
        let line = rest.split('"').next().unwrap_or_default();
        line.starts_with(what) && line.ends_with(r" closed.\r\n")
    };
    let (raw, script, plain) = (shown[0], shown[1], shown[2]);
    assert!(raw.contains(r#""stdout": "out\r\nerr\r\n""#), "{raw}");
    assert!(raw.contains(r#""rc": 3"#), "{raw}");
    assert!(closes(raw, "Shared connection to "), "{raw}");
    assert!(
        script.contains(r#""stdout": "hi arg1\r\noops\r\n""#),
        "{script}"
    );
    assert!(closes(script, "Shared connection to "), "{script}");
    assert!(plain.contains(r#""stdout": "out\n""#), "{plain}");
    assert!(plain.contains(r#""stderr": "err\n""#), "{plain}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What `ssh/usetty.yml` printed for the raw command's stdout: a terminal gives it CR LF line ends.
fn usetty_stdout(dir: &Path, hostvars: &str, envs: &[(&str, &str)]) -> String {
    let inv = inventory(dir, &[("box", hostvars)]);
    let out = volant_env_within(
        &["playbook", "-i", &inv, &fixture("ssh/usetty.yml")],
        envs,
        Duration::from_secs(120),
    );
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    text
}

/// The host variable, then `ANSIBLE_SSH_USETTY`, then `usetty` in the file choose the terminal,
/// as measured on ansible-core 2.19.12 with `-vvvv`.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_usetty_settings_choose_the_terminal() {
    let dir = tmp("usetty");
    let cfg = dir.join("ansible.cfg");
    std::fs::write(&cfg, "[ssh_connection]\nusetty = False\n").unwrap();
    let cfg = cfg.display().to_string();
    let on = r"out\r\nerr\r\n";
    let off = r"out\nerr\n";
    let cases = [
        ("default", "", vec![], on),
        ("file", "", vec![("ANSIBLE_CONFIG", cfg.as_str())], off),
        (
            "environment",
            "",
            vec![("ANSIBLE_SSH_USETTY", "false")],
            off,
        ),
        (
            "host variable over both",
            "ansible_ssh_use_tty=true",
            vec![
                ("ANSIBLE_CONFIG", cfg.as_str()),
                ("ANSIBLE_SSH_USETTY", "false"),
            ],
            on,
        ),
        (
            "environment over the file",
            "",
            vec![
                ("ANSIBLE_CONFIG", cfg.as_str()),
                ("ANSIBLE_SSH_USETTY", "true"),
            ],
            on,
        ),
    ];
    for (name, hostvars, envs, want) in cases {
        let text = usetty_stdout(&dir, hostvars, &envs);
        assert!(text.contains(want), "{name}: {text}");
        assert_eq!(text.contains(r"\r\n"), want == on, "{name}: {text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The terminal's closing line reads `Connection to` with nothing shared, and with `ssh -G`
/// unable to run it names the address written for the host.
#[test]
#[ignore = "needs sshd on localhost, run through just ssh-test"]
fn ssh_terminal_closing_line_without_a_shared_connection_and_without_ssh_g() {
    let dir = tmp("tty-close");
    let inv = |hostvars: &str| {
        let path = inventory_with_ssh_args(&dir, &[("box", hostvars)], "-o HostName=127.0.0.1");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("ansible_host=127.0.0.1", "ansible_host=localhost");
        std::fs::write(&path, text).unwrap();
        path
    };
    let play = fixture("ssh/terminal.yml");
    let run = |envs: &[(&str, &str)]| {
        let out = volant_env_within(
            &["playbook", "-i", &inv(""), &play],
            envs,
            Duration::from_secs(120),
        );
        assert_eq!(out.status.code(), Some(0), "{}", both(&out));
        both(&out)
    };
    let alone = run(&[("VOLANT_SSH_CONTROL_MASTER", "0")]);
    assert!(
        alone.contains(r"Connection to 127.0.0.1 closed."),
        "{alone}"
    );
    assert!(!alone.contains("Shared connection"), "{alone}");
    // An `ssh` that fails on `-G` and is the real one otherwise.
    let real = Command::new("sh")
        .args(["-c", "command -v ssh"])
        .output()
        .unwrap();
    let real = String::from_utf8_lossy(&real.stdout).trim().to_string();
    let shim = dir.join("bin");
    write_executable(
        &shim.join("ssh"),
        &format!("#!/bin/sh\ncase \" $* \" in *\" -G \"*) exit 1;; esac\nexec {real} \"$@\"\n"),
    );
    let path = format!(
        "{}:{}",
        shim.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let fallback = run(&[("PATH", &path)]);
    assert!(
        fallback.contains(r"Connection to localhost closed."),
        "{fallback}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The unit `ssh/actions.yml` asks to be started. Present and running wherever systemd is the
/// init system, which the CI runner and the development machine both are, so the task changes
/// nothing on either.
const RUNNING_UNIT: &str = "systemd-journald.service";

/// What `ssh/actions.yml` needs of the host beyond the ssh link, checked before anything runs so
/// a missing piece fails here, saying which, rather than as a task failure or a `changed` count
/// that happens to match. The host is localhost, so it is asked directly.
fn assert_host_can_run_the_action_play() {
    assert_passwordless_sudo("the play's package and service tasks escalate");
    let show = Command::new("systemctl")
        .args(["show", "-p", "LoadState", "--value", RUNNING_UNIT])
        .output()
        .unwrap_or_else(|e| panic!("the play's service task needs systemctl: {e}"));
    assert_eq!(
        String::from_utf8_lossy(&show.stdout).trim(),
        "loaded",
        "the play starts {RUNNING_UNIT}, which this host does not have"
    );
    let active = Command::new("systemctl")
        .args(["is-active", RUNNING_UNIT])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&active.stdout).trim(),
        "active",
        "{RUNNING_UNIT} must already run, or the first pass would count one change more"
    );
}

/// `sudo -n true`, failing with `why` the test needs it rather than as a task that happens to fail.
fn assert_passwordless_sudo(why: &str) {
    let sudo = Command::new("sudo")
        .args(["-n", "true"])
        .output()
        .unwrap_or_else(|e| panic!("running 'sudo -n true': {e}"));
    assert!(
        sudo.status.success(),
        "{why}, and 'sudo -n true' failed: {}",
        String::from_utf8_lossy(&sudo.stderr)
    );
}

/// A controller-side temporary directory of the test's own for ansible-core in the helper, so its
/// `ansible-local-*` directory never shows in the `~/.ansible/tmp` another test counts.
fn private_local_tmp(dir: &Path) -> String {
    let local = dir.join("local");
    std::fs::create_dir_all(&local).unwrap();
    local.display().to_string()
}

/// [`volant`], ended at a deadline. A plugin is several sub-tasks over one link, and a sub-task
/// whose result never comes back is a run that waits for ever rather than one that fails.
fn volant_within(args: &[&str], deadline: Duration) -> Output {
    volant_env_within(args, &[], deadline)
}

/// [`volant_within`] with `envs` set on top of this process's environment. `volant` leads a
/// process group of its own, and the deadline kills the whole group: its `ssh` children too, so
/// the host's side of the session ends with it rather than running on.
fn volant_env_within(args: &[&str], envs: &[(&str, &str)], deadline: Duration) -> Output {
    process::run_within(
        volant_command()
            .args(args)
            .envs(envs.iter().copied())
            .env("NO_COLOR", "1")
            .env("ANSIBLE_HOST_KEY_CHECKING", "False"),
        deadline,
        None,
    )
}

/// One `ssh/actions.yml` run, `secret` being what its template renders.
fn run_actions(inv: &str, secret: &str) -> Output {
    volant_within(
        &[
            "playbook",
            "-i",
            inv,
            "-e",
            &format!("secret={secret}"),
            &fixture("ssh/actions.yml"),
        ],
        Duration::from_secs(180),
    )
}

/// A destination of its own for each inventory name, with the `unpacked` directory `unarchive`
/// needs already there, handed to the play as the host variable `dest`.
fn dest_for(dir: &Path, host: &str) -> (PathBuf, String) {
    let dest = dir.join(format!("dest-{host}"));
    std::fs::create_dir_all(dest.join("unpacked")).unwrap();
    let var = format!("dest={}", dest.display());
    (dest, var)
}

/// The `PLAY RECAP` counters of one host, `ok=6 changed=4 ...` read into a map. Empty when the
/// recap has no line for the host, which every caller asserts against.
fn recap(text: &str, host: &str) -> BTreeMap<String, u32> {
    let Some(line) = text.lines().find(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some(host) && words.next() == Some(":")
    }) else {
        return BTreeMap::new();
    };
    line.split_whitespace()
        .filter_map(|word| word.split_once('='))
        .filter_map(|(key, value)| Some((key.to_string(), value.parse().ok()?)))
        .collect()
}

fn assert_recap(text: &str, host: &str, changed: u32) {
    let counts = recap(text, host);
    assert_eq!(counts.get("changed"), Some(&changed), "{host}: {text}");
    assert_eq!(counts.get("failed"), Some(&0), "{host}: {text}");
    assert_eq!(counts.get("unreachable"), Some(&0), "{host}: {text}");
}

/// A command run as root that has to succeed, for what the escalated tasks' own agent left under
/// `remote_tmp`: its cache is root's, mode 0700, and this account cannot read it.
fn as_root(args: &[&str]) -> String {
    let out = Command::new("sudo").arg("-n").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "'sudo -n {}': {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Every `volant-blobs-*` cache the run left under `remote_tmp`, one per account an agent ran as.
fn blob_caches(dir: &Path) -> Vec<PathBuf> {
    let mut caches: Vec<PathBuf> = std::fs::read_dir(remote_tmp(dir))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("volant-blobs-"))
        })
        .collect();
    caches.sort();
    caches
}

/// The name of the one entry a cache holds, asserted to be the union: a payload name, whose bytes
/// are a zip. A staged file is neither a zip nor, once its connection has ended, anywhere at all.
/// The code the Python server compiled from the union sits beside it and is not counted.
fn the_union_in(cache: &Path) -> String {
    let entries = as_root(&["ls", "-A", &cache.display().to_string()]);
    let entries: Vec<&str> = entries
        .lines()
        .filter(|name| !name.ends_with(".code"))
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "{} holds more than the union: {entries:?}",
        cache.display()
    );
    let name = entries[0];
    assert!(
        name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()),
        "{} holds '{name}', which is no payload name",
        cache.display()
    );
    let magic = as_root(&[
        "od",
        "-An",
        "-c",
        "-N",
        "4",
        &cache.join(name).display().to_string(),
    ]);
    assert_eq!(
        magic.split_whitespace().collect::<Vec<_>>(),
        ["P", "K", "003", "004"],
        "{}/{name} is not the union's zip",
        cache.display()
    );
    name.to_string()
}

/// The escalated tasks leave root's cache behind, which this account cannot remove.
fn remove_as_root(dir: &Path) {
    let _ = Command::new("sudo")
        .args(["-n", "rm", "-rf", &dir.display().to_string()])
        .status();
}

/// Every action plugin over a real ssh link, twice. The first pass writes five files and finds the
/// package and the unit already as asked; the second finds everything in place.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_copy_and_template_converge_on_a_real_host() {
    assert_host_can_run_the_action_play();
    assert_host_and_controller_pythons_are_distinct();
    let dir = tmp("actions");
    let (dest, var) = dest_for(&dir, "box");
    let inv = inventory(&dir, &[("box", var.as_str())]);
    let secret = "converge-secret";
    let expected: [(&str, Vec<u8>, u32); 5] = [
        (
            "copied.txt",
            std::fs::read(fixture("ssh/files/greeting.txt")).unwrap(),
            0o644,
        ),
        ("content.txt", b"inline content\n".to_vec(), 0o644),
        (
            "rendered.txt",
            format!("secret={secret}\nline 1\nline 2\n").into_bytes(),
            0o600,
        ),
        (
            "unpacked/unpacked.txt",
            b"from the archive\n".to_vec(),
            0o644,
        ),
        // Produced by running ansible-core 2.19.12's own `ansible-playbook` against `-c local`
        // with the same `notes.j2` template and `note`/`nested` vars: `comment` gave a blank
        // `#` line, the note, and a closing blank `#` line, and `to_nice_yaml` followed with no
        // blank line between them, the whole file ending in exactly one newline.
        (
            "notes.txt",
            b"#\n# rendered over a real ssh link\n#\nkey: value\nlist:\n- one\n- two\n".to_vec(),
            0o644,
        ),
    ];
    for (pass, changed) in [("first", 5), ("second", 0)] {
        let out = run_actions(&inv, secret);
        let text = both(&out);
        assert_eq!(out.status.code(), Some(0), "{pass} pass: {text}");
        assert_recap(&text, "box", changed);
        let found = fixture("ssh/files/greeting.txt");
        assert!(
            text.contains(&format!("\"msg\": \"found={found}\"")),
            "{pass} pass, first_found did not answer the resolved fixture path:\n{text}"
        );
        for (name, bytes, mode) in &expected {
            let path = dest.join(name);
            let written = std::fs::read(&path)
                .unwrap_or_else(|e| panic!("{pass} pass, {}: {e}\n{text}", path.display()));
            assert!(
                written == *bytes,
                "{pass} pass, {} holds {:?} where {:?} was expected",
                path.display(),
                String::from_utf8_lossy(&written),
                String::from_utf8_lossy(bytes)
            );
            let actual = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(actual, *mode, "{pass} pass, mode of {}", path.display());
        }
    }
    remove_as_root(&dir);
}

/// After the play, the agents' caches on the host hold the union and nothing else: no file a task
/// staged, taken or not, and no connection's staging directory.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_a_rendered_file_leaves_nothing_in_the_agent_cache() {
    assert_host_can_run_the_action_play();
    assert_host_and_controller_pythons_are_distinct();
    let dir = tmp("nothingstaged");
    let (dest, var) = dest_for(&dir, "box");
    let inv = inventory(&dir, &[("box", var.as_str())]);
    let secret = format!("staged-secret-{}", std::process::id());
    let out = run_actions(&inv, &secret);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_recap(&text, "box", 5);
    assert!(
        std::fs::read_to_string(dest.join("rendered.txt"))
            .unwrap()
            .contains(&secret),
        "the template did not render the secret, so looking for it proves nothing"
    );
    let caches = blob_caches(&dir);
    assert_eq!(
        caches.len(),
        2,
        "one cache for the connecting account and one for root: {caches:?}"
    );
    let unions: Vec<String> = caches.iter().map(|cache| the_union_in(cache)).collect();
    assert_eq!(unions[0], unions[1], "both agents hold the run's one union");
    let found = Command::new("sudo")
        .args(["-n", "grep", "-rlF", &secret])
        .arg(remote_tmp(&dir))
        .output()
        .unwrap();
    assert_eq!(
        found.status.code(),
        Some(1),
        "the rendered secret is still under remote_tmp: {}{}",
        String::from_utf8_lossy(&found.stdout),
        String::from_utf8_lossy(&found.stderr)
    );
    remove_as_root(&dir);
}

/// Two inventory names for the one sshd, so two links, and two more for the escalated tasks, all on
/// one account's caches.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_two_links_reuse_the_union_the_host_holds() {
    assert_host_can_run_the_action_play();
    assert_host_and_controller_pythons_are_distinct();
    let dir = tmp("twolinks");
    let (a_dest, a_var) = dest_for(&dir, "a");
    let (b_dest, b_var) = dest_for(&dir, "b");
    let inv = inventory(&dir, &[("a", a_var.as_str()), ("b", b_var.as_str())]);
    let greeting = std::fs::read(fixture("ssh/files/greeting.txt")).unwrap();
    let mut held = Vec::new();
    for (pass, changed) in [("first", 5), ("second", 0)] {
        let out = run_actions(&inv, "two-links-secret");
        let text = both(&out);
        assert_eq!(out.status.code(), Some(0), "{pass} pass: {text}");
        for host in ["a", "b"] {
            assert_recap(&text, host, changed);
        }
        for dest in [&a_dest, &b_dest] {
            assert_eq!(
                std::fs::read(dest.join("copied.txt")).unwrap(),
                greeting,
                "{pass} pass, {}",
                dest.display()
            );
        }
        let caches = blob_caches(&dir);
        assert_eq!(caches.len(), 2, "{pass} pass: {caches:?}");
        let stamps: Vec<String> = caches
            .iter()
            .map(|cache| {
                let union = cache.join(the_union_in(cache));
                as_root(&["stat", "-c", "%n %i %y", &union.display().to_string()])
            })
            .collect();
        held.push(stamps);
    }
    assert_eq!(
        held[0], held[1],
        "the second run wrote the union again instead of reusing it"
    );
    remove_as_root(&dir);
}

/// Fails unless `VOLANT_PYTHON` sees every version `golden/COLLECTIONS` pins, on ansible-core's
/// own `C.COLLECTIONS_PATHS` (which reads `ANSIBLE_COLLECTIONS_PATH`), the rule `reference_modules.rs`
/// applies to the collection golden. A collection read at another version, or not at all, would
/// make the play below prove something about a module nobody recorded. `ssh-test` always sets
/// `VOLANT_PYTHON`, so there is no skip.
fn assert_the_pinned_collections_are_installed() {
    let python = std::env::var("VOLANT_PYTHON").expect(
        "VOLANT_PYTHON names a python with ansible-core; ssh-test checks this before any ssh_* test runs",
    );
    let mismatched = collections::collection_mismatches(Path::new(&python));
    assert!(
        mismatched.is_empty(),
        "VOLANT_PYTHON's collections do not match COLLECTIONS: {}",
        mismatched.join("; ")
    );
}

/// Two collection modules over a real ssh link, twice: `ansible.posix.sysctl` writing its file only
/// (`sysctl_set` and `reload` both false) and `community.general.ini_file`.
#[test]
#[ignore = "needs sshd on localhost and the pinned collections, run through just ssh-test"]
fn ssh_a_collection_module_runs_from_the_union() {
    assert_host_and_controller_pythons_are_distinct();
    assert_the_pinned_collections_are_installed();
    let dir = tmp("collections");
    let inv = inventory(&dir, &[("box", "")]);
    let forward = "/proc/sys/net/ipv4/ip_forward";
    let kernel = std::fs::read_to_string(forward).unwrap();
    let value = if kernel.trim() == "1" { "0" } else { "1" };
    for (pass, changed) in [("first", 2), ("second", 0)] {
        let out = volant_within(
            &[
                "playbook",
                "-i",
                &inv,
                "-e",
                &format!("dest={}", dir.display()),
                "-e",
                &format!("sysctl_value={value}"),
                &fixture("ssh/collections.yml"),
            ],
            Duration::from_secs(180),
        );
        let text = both(&out);
        assert_eq!(out.status.code(), Some(0), "{pass} pass: {text}");
        assert_recap(&text, "box", changed);
        let sysctl = std::fs::read_to_string(dir.join("sysctl.conf"))
            .unwrap_or_else(|e| panic!("{pass} pass, sysctl.conf: {e}\n{text}"));
        assert!(
            sysctl
                .lines()
                .any(|l| l == format!("net.ipv4.ip_forward={value}")),
            "{pass} pass, sysctl.conf holds {sysctl:?}"
        );
        assert_eq!(
            std::fs::read_to_string(forward).unwrap(),
            kernel,
            "{pass} pass: the kernel's own value moved"
        );
        let ini = dir.join("test.ini");
        let written = std::fs::read_to_string(&ini)
            .unwrap_or_else(|e| panic!("{pass} pass, test.ini: {e}\n{text}"));
        assert!(
            written.lines().any(|l| l == "[golden]")
                && written.lines().any(|l| l == "color = blue")
                && written.len() == 23,
            "{pass} pass, test.ini holds {written:?}"
        );
        let mode = std::fs::metadata(&ini).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "{pass} pass, mode of test.ini");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ansible.posix.synchronize` over a real ssh link, rsync run from the controller: push with
/// `delete` and `rsync_opts`, pull, a second run that changes nothing, a check run that writes none.
#[test]
#[ignore = "needs sshd on localhost, rsync and the pinned collections, run through just ssh-test"]
fn ssh_synchronize_runs_rsync_from_the_controller() {
    assert_host_and_controller_pythons_are_distinct();
    assert_the_pinned_collections_are_installed();
    let dir = tmp("synchronize");
    let inv = inventory(&dir, &[("box", "")]);
    // The plugin reads `hostvars['localhost']`. A run whose inventory lists no localhost gets
    // the implicit one, which has its own test.
    std::fs::write(
        &inv,
        format!(
            "{}localhost ansible_connection=local\n",
            std::fs::read_to_string(&inv).unwrap()
        ),
    )
    .unwrap();
    let work = dir.join("work");
    let write = |rel: &str, text: &str| {
        let path = work.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("src/a.txt", "one");
    write("src/sub/b.txt", "two");
    write("src/skipped", "left alone");
    write("dest/stale.txt", "removed by delete");
    // The check run reports the change it would make, to a directory that is never made.
    for (pass, changed) in [("first", 3), ("second", 1)] {
        let out = volant_within(
            &[
                "playbook",
                "-i",
                &inv,
                "-e",
                &format!("work={}", work.display()),
                &fixture("ssh/synchronize.yml"),
            ],
            Duration::from_secs(120),
        );
        let text = both(&out);
        assert_eq!(out.status.code(), Some(0), "{pass} pass: {text}");
        assert_recap(&text, "box", changed);
        assert_eq!(
            files_under(&work.join("dest")),
            ["a.txt", "sub/b.txt"],
            "{pass} pass: dest, with `stale.txt` deleted and `skipped` excluded\n{text}"
        );
        assert_eq!(
            files_under(&work.join("back")),
            ["a.txt", "sub/b.txt"],
            "{pass} pass: back\n{text}"
        );
        assert_eq!(
            std::fs::read_to_string(work.join("back/sub/b.txt")).unwrap(),
            "two"
        );
        assert!(
            !work.join("never").exists(),
            "{pass} pass: a check run wrote"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Removes a directory as root however the test holding it ends: the escalated tasks, and the
/// files a test plants as root, leave entries this account cannot remove.
struct RemovedAsRoot(PathBuf);

impl Drop for RemovedAsRoot {
    fn drop(&mut self) {
        remove_as_root(&self.0);
    }
}

/// Every regular file under `root`, relative to it, sorted.
fn files_under(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(at) = todo.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

/// `fetch` over a real ssh link, with and without `flat`, with and without `become`, twice, then
/// the relative `src` that climbs out of `dest`, with and without `become`, refused both times.
#[test]
#[ignore = "needs sshd on localhost and passwordless sudo, run through just ssh-test"]
fn ssh_fetch_writes_under_dest_and_nowhere_else() {
    assert_passwordless_sudo("the play fetches a root-only file under become, and one is planted");
    // `/tmp` by name rather than `temp_dir()`: the climbing `src` names `/tmp` itself.
    let dir = Path::new("/tmp").join(format!("volant-ssh-fetch-{}", std::process::id()));
    remove_as_root(&dir);
    let _cleanup = RemovedAsRoot(dir.clone());
    let (host, escape, dest) = (dir.join("host"), dir.join("escape"), dir.join("dest"));
    std::fs::create_dir_all(&host).unwrap();
    std::fs::create_dir_all(&escape).unwrap();
    let plain = b"fetched without become\n";
    std::fs::write(host.join("plain.txt"), plain).unwrap();
    let plant = |bytes: &[u8], at: &Path| {
        let staged = dir.join("staged");
        std::fs::write(&staged, bytes).unwrap();
        let (from, to) = (staged.display().to_string(), at.display().to_string());
        as_root(&["install", "-o", "0", "-g", "0", "-m", "0600", &from, &to]);
        std::fs::remove_file(&staged).unwrap();
    };
    let secret = b"fetched under become\n";
    plant(secret, &host.join("secret.txt"));
    let marker = escape.join("esc.txt");
    plant(b"the marker\n", &marker);
    let before = std::fs::symlink_metadata(&marker).unwrap();
    let climb = format!(
        "{}{}",
        "../".repeat(8),
        marker.strip_prefix("/").unwrap().display()
    );
    let refusal = format!(
        "the fetched path {} is outside '{}'",
        marker.display(),
        dest.display()
    );
    let inv = inventory(&dir, &[("box", "")]);
    let under_host = format!("box{}", host.display());
    let expected: [(String, &[u8]); 4] = [
        (format!("{under_host}/plain.txt"), plain),
        (format!("{under_host}/secret.txt"), secret),
        ("flat-become/secret.txt".into(), secret),
        ("flat/plain.txt".into(), plain),
    ];
    for (pass, changed) in [("first", 4), ("second", 0)] {
        let out = volant_within(
            &[
                "playbook",
                "-i",
                &inv,
                "-e",
                &format!("host_dir={}", host.display()),
                "-e",
                &format!("dest={}", dest.display()),
                "-e",
                &format!("climb={climb}"),
                &fixture("ssh/fetch.yml"),
            ],
            Duration::from_secs(180),
        );
        let text = both(&out);
        let after = std::fs::symlink_metadata(&marker)
            .unwrap_or_else(|e| panic!("{pass} pass, the marker is gone: {e}\n{text}"));
        assert!(
            (after.ino(), after.uid(), after.len()) == (before.ino(), 0, before.len()),
            "{pass} pass, something was written over the marker outside dest:\n{text}"
        );
        assert_eq!(
            files_under(&escape),
            ["esc.txt"],
            "{pass} pass, something was written beside the marker:\n{text}"
        );
        // Each failure shows the refusal twice: in its result and in its `[ERROR]` line.
        assert_eq!(
            text.lines()
                .filter(|l| l.starts_with("[ERROR]: ") && l.contains(&refusal))
                .count(),
            2,
            "{pass} pass, both climbing fetches are refused by name:\n{text}"
        );
        assert_eq!(out.status.code(), Some(0), "{pass} pass: {text}");
        assert_recap(&text, "box", changed);
        assert_eq!(
            recap(&text, "box").get("ignored"),
            Some(&2),
            "{pass} pass: {text}"
        );
        let mut want: Vec<&str> = expected.iter().map(|(p, _)| p.as_str()).collect();
        want.sort_unstable();
        assert_eq!(files_under(&dest), want, "{pass} pass: {text}");
        for (path, bytes) in &expected {
            assert!(
                std::fs::read(dest.join(path)).unwrap() == *bytes,
                "{pass} pass, {path} does not hold the host's bytes"
            );
        }
    }
}

/// The machine the native tests run on, and change: the host `VOLANT_TARGET_HOST` names, reached
/// through the caller's own ssh configuration (`just remote ssh-test` exports it on the
/// development machine), or localhost over the test key, but only on a GitHub Actions runner
/// whose workflow opts in with `VOLANT_NATIVE_TESTS_ON_LOCALHOST=1` (the `ssh` job does; the runner
/// is thrown away with the job). Nowhere else: the play creates an account, a group and a unit,
/// and a developer's own machine is no place for them, whatever `CI` says.
#[cfg(target_os = "linux")]
enum Machine {
    Named(String),
    /// The test key and the account, read once here, so nothing that runs later, a cleanup
    /// during a panic's unwind included, has a lookup left that could panic.
    Localhost {
        key: String,
        user: String,
    },
}

#[cfg(target_os = "linux")]
impl Machine {
    fn from_env() -> Self {
        if let Ok(host) = std::env::var("VOLANT_TARGET_HOST")
            && !host.is_empty()
        {
            return Self::Named(host);
        }
        let opted_in = std::env::var("VOLANT_NATIVE_TESTS_ON_LOCALHOST").as_deref() == Ok("1");
        let runner = std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true");
        assert!(
            opted_in && runner,
            "the native tests change the machine they run on: set VOLANT_TARGET_HOST to a \
             throwaway host; localhost is used only on a GitHub Actions runner whose workflow \
             sets VOLANT_NATIVE_TESTS_ON_LOCALHOST=1 (opt-in {opted_in}, GITHUB_ACTIONS {runner})"
        );
        Self::Localhost {
            key: key(),
            user: user(),
        }
    }

    /// One inventory line: `name` reaching this machine, with its agent under `remote_tmp`.
    fn line(&self, name: &str, remote_tmp: &str) -> String {
        match self {
            Self::Named(host) => {
                format!("{name} ansible_host={host} ansible_remote_tmp={remote_tmp}")
            }
            Self::Localhost { key, user } => format!(
                "{name} ansible_host=127.0.0.1 ansible_user={user} ansible_ssh_private_key_file={key} ansible_remote_tmp={remote_tmp} ansible_ssh_common_args='-F /dev/null'"
            ),
        }
    }

    /// `ssh` to the machine, ready for its remote command.
    fn ssh(&self) -> Command {
        let mut ssh = Command::new("ssh");
        ssh.args(["-o", "BatchMode=yes"]);
        match self {
            Self::Named(host) => ssh.arg(host),
            Self::Localhost { key, user } => ssh
                .args(["-F", "/dev/null", "-o", "StrictHostKeyChecking=no"])
                .args(["-o", "UserKnownHostsFile=/dev/null", "-i", key])
                .arg(format!("{user}@127.0.0.1")),
        };
        ssh
    }

    /// `script` run on the machine by the login shell, over an `ssh` of its own.
    fn run(&self, script: &str) -> Output {
        self.ssh().arg(script).output().unwrap()
    }

    /// `script` run by `sh` as root on the machine, fed on its standard input. Every failure is
    /// returned, none panics: [`Cleanup`] calls this while a panic may be unwinding.
    fn run_as_root(&self, script: &str) -> std::io::Result<Output> {
        use std::io::Write as _;
        let mut child = self
            .ssh()
            .arg("sudo -n sh -s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // Dropped once written, so the remote `sh` reads the end of its script.
        let written = child
            .stdin
            .take()
            .map_or(Ok(()), |mut stdin| stdin.write_all(script.as_bytes()));
        let out = child.wait_with_output()?;
        written.map(|()| out)
    }

    /// `script`, run as root on the machine when the returned guard drops: on every way out of
    /// the test, a panic at a deadline included, which kills the controller before the play's
    /// own `always` can run.
    fn cleanup(&self, script: String) -> Cleanup<'_> {
        Cleanup {
            machine: self,
            script,
        }
    }

    /// [`Machine::cleanup`] of `rm -rf` of the directories a test leaves on the machine; as root,
    /// since an escalated agent's cache is root's.
    fn cleanup_dirs(&self, paths: &[&str]) -> Cleanup<'_> {
        let quoted: Vec<String> = paths.iter().map(|p| format!("'{p}'")).collect();
        self.cleanup(format!("rm -rf {}\n", quoted.join(" ")))
    }
}

/// A cleanup on the machine, run when dropped. It never panics: a drop during a panic's unwind
/// that panicked again would abort before the first message is shown.
#[cfg(target_os = "linux")]
struct Cleanup<'a> {
    machine: &'a Machine,
    script: String,
}

#[cfg(target_os = "linux")]
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        match self.machine.run_as_root(&self.script) {
            Ok(out) if out.status.success() => {}
            Ok(out) => eprintln!(
                "the cleanup on the machine failed, exit {:?}: {}",
                out.status.code(),
                both(&out)
            ),
            Err(e) => eprintln!("the cleanup on the machine could not run: {e}"),
        }
    }
}

/// A cleanup whose `ssh` cannot even start returns from its drop, saying so, rather than panicking,
/// which during a panic's unwind would abort the test before its message is shown.
#[cfg(target_os = "linux")]
#[test]
fn a_cleanup_that_cannot_run_returns_from_its_drop() {
    // Safety: nextest runs each test in a process of its own, and nothing else here reads the
    // environment concurrently.
    unsafe { std::env::set_var("PATH", "/volant-no-such-directory") };
    let machine = Machine::Named("volant-no-such-host".into());
    assert!(
        machine.run_as_root("true").is_err(),
        "ssh cannot start without a PATH that holds it"
    );
    let returned = std::panic::catch_unwind(|| drop(machine.cleanup("true".into())));
    assert!(returned.is_ok(), "the cleanup's drop panicked");
}

/// What the native play needs, checked before anything runs so a missing piece fails here, by
/// name, rather than as a case that happens to differ: the recorded ansible-core as the
/// controller's Python, and on the machine `sudo -n`, systemd, apt, a Python for the modules, and
/// none of the throwaway names the play creates and removes.
#[cfg(target_os = "linux")]
fn assert_machine_can_run_the_native_play(machine: &Machine) {
    let recorded = include_str!("golden/ANSIBLE_VERSION").trim();
    let python = std::env::var("VOLANT_PYTHON").unwrap_or_else(|_| {
        panic!("VOLANT_PYTHON must name a python with ansible-core {recorded}")
    });
    let version = Command::new(&python)
        .args([
            "-c",
            "import ansible.release; print(ansible.release.__version__)",
        ])
        .output()
        .unwrap_or_else(|e| panic!("VOLANT_PYTHON does not run: {e}"));
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        recorded,
        "VOLANT_PYTHON must be ansible-core {recorded}, the version the native cases were recorded with"
    );
    let out = machine.run(
        r"sudo -n true 2>/dev/null || echo 'passwordless sudo -n'
test -d /run/systemd/system || echo 'a running systemd'
command -v apt-get >/dev/null || echo 'apt'
command -v python3 >/dev/null || echo 'python3'
getent passwd volantshape >/dev/null && echo 'no volantshape account'
getent passwd 64999 >/dev/null && echo 'no uid 64999'
getent group volantgrp >/dev/null && echo 'no volantgrp group'
getent group volantshape >/dev/null && echo 'no volantshape group'
getent group 64999 >/dev/null && echo 'no gid 64999'
test -e /run/systemd/system/volant-e2e.service && echo 'no volant-e2e unit'
dpkg-query -W volant-nonexistent >/dev/null 2>&1 && echo 'no volant-nonexistent package'
true",
    );
    let missing = String::from_utf8_lossy(&out.stdout)
        .trim()
        .replace('\n', ", ");
    assert!(
        out.status.success() && missing.is_empty(),
        "the native play needs, on the machine under test: {missing} (ssh exit {:?}: {})",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Every native an agent of this release declares, aliases included: the protocol's own list.
#[cfg(target_os = "linux")]
const EXPECTED_NATIVES: &[&str] = volant_protocol::modules::NATIVE_ENABLED;

/// The cases of `ssh/natives.yml` that have no recording, each with the recorded case of the same
/// module whose index entry it is read under (what may move between two runs, what matches a
/// pattern), and the path its own module must take.
#[cfg(target_os = "linux")]
const EXTRA_CASES: &[(&str, &str, &str)] = &[
    (
        "systemd-unit-started-same",
        "systemd-unit-restarted",
        "native",
    ),
    ("setup-virtual", "setup-pkg-mgr", "fallback"),
    ("stat-sha256", "stat-file", "fallback"),
    (
        "systemd-unit-masked-false",
        "systemd-unit-started",
        "fallback",
    ),
    ("package-facts-all", "package-facts", "fallback"),
    ("group-non-unique", "group-created", "fallback"),
];

/// Task keys that are not the module.
#[cfg(target_os = "linux")]
const TASK_KEYWORDS: &[&str] = &["name", "register", "ignore_errors", "when", "tags"];

/// `tasks` with a `registered-<case>` task after each case, which shows the registered value (it
/// keeps `failed`, which a `fatal:` line drops), and the cases tagged `tag` pushed onto `cases`,
/// each with the index entry it is compared under.
#[cfg(target_os = "linux")]
fn registered_cases(
    tasks: &mut Vec<serde_json::Value>,
    tags: &serde_json::Value,
    tag: &str,
    index: &serde_json::Map<String, serde_json::Value>,
    cases: &mut Vec<(String, serde_json::Value)>,
) {
    use serde_json::{Value, json};
    for mut task in std::mem::take(tasks) {
        let inner = task.get("tags").unwrap_or(tags).clone();
        for part in ["block", "always"] {
            if let Some(Value::Array(nested)) = task.get_mut(part) {
                registered_cases(nested, &inner, tag, index, cases);
            }
        }
        let name = task["name"].as_str().unwrap_or_default().to_string();
        let registered = (task["register"] == "last")
            .then(|| json!({"name": format!("registered-{name}"), "debug": {"var": "last"}}));
        if registered.is_some() && inner.as_array().is_some_and(|t| t.contains(&json!(tag))) {
            let (mut spec, expect) = match EXTRA_CASES.iter().find(|(case, ..)| *case == name) {
                Some((_, like, expect)) => (index[*like].clone(), *expect),
                None => (index[&name].clone(), tag),
            };
            assert!(
                spec.is_object(),
                "{name}: no index entry to compare it under"
            );
            assert_eq!(
                expect, tag,
                "{name}: the `{tag}` block holds a case that expects {expect}"
            );
            let module = task
                .as_object()
                .and_then(|t| t.keys().find(|k| !TASK_KEYWORDS.contains(&k.as_str())))
                .expect("a case names its module")
                .clone();
            spec["module"] = module.into();
            spec["expect"] = expect.into();
            cases.push((name, spec));
        }
        tasks.push(task);
        tasks.extend(registered);
    }
}

/// `ssh/natives.yml` as JSON, as written.
#[cfg(target_os = "linux")]
fn native_play_source() -> serde_json::Value {
    let text = std::fs::read_to_string(fixture("ssh/natives.yml")).unwrap();
    let docs = volant::yaml::load(&text, "natives.yml").unwrap();
    volant::yaml::to_json(&docs[0]).unwrap().into()
}

/// `ssh/natives.yml` ready to run, and its cases tagged `tag`.
#[cfg(target_os = "linux")]
fn native_play(tag: &str) -> (serde_json::Value, Vec<(String, serde_json::Value)>) {
    let mut play = native_play_source();
    let index: serde_json::Value =
        serde_json::from_str(include_str!("golden/module/index.json")).unwrap();
    let mut cases = Vec::new();
    registered_cases(
        play[0]["tasks"].as_array_mut().unwrap(),
        &serde_json::json!([]),
        tag,
        index.as_object().unwrap(),
        &mut cases,
    );
    assert!(
        !cases.is_empty(),
        "ssh/natives.yml has no case tagged {tag}"
    );
    (play, cases)
}

/// How one run of the native play goes: natives on (`--facts native`, so `setup` goes to its
/// native too), natives off (`VOLANT_NATIVE_MODULES=0`), or natives on with no Python on the host
/// (`ansible_python_interpreter=/bin/false`), where a task a native hands back fails instead of
/// running its module, so the host holds what the native alone did.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Natives,
    Python,
    NoPython,
}

#[cfg(target_os = "linux")]
impl Side {
    const fn name(self) -> &'static str {
        match self {
            Self::Natives => "natives on",
            Self::Python => "natives off",
            Self::NoPython => "natives on, no Python",
        }
    }
}

/// Where one test's runs of the native play live: the local directory with the inventory, the
/// play and the profiles, and on the machine the play's directory and the agent's `remote_tmp`.
#[cfg(target_os = "linux")]
struct NativeRun<'a> {
    machine: &'a Machine,
    local: PathBuf,
    dir: String,
    remote_tmp: String,
}

#[cfg(target_os = "linux")]
impl NativeRun<'_> {
    /// One run of `play`'s `tag` cases: its output, and its profile for `box`.
    fn run(
        &self,
        play: &serde_json::Value,
        tag: &str,
        side: Side,
    ) -> (Output, compare::NativeProfile) {
        let mut line = self.machine.line("box", &self.remote_tmp);
        if side == Side::NoPython {
            line.push_str(" ansible_python_interpreter=/bin/false");
        }
        let inv = self.local.join("inventory.ini");
        std::fs::write(&inv, format!("{line}\n")).unwrap();
        // Read instead of the account's own `~/.ansible.cfg`, whose `[volant] native_modules` or
        // `become_user` would change one side's answer.
        let cfg = self.local.join("ansible.cfg");
        std::fs::write(&cfg, "").unwrap();
        let playbook = self.local.join("natives.yml");
        std::fs::write(&playbook, play.to_string()).unwrap();
        let profile = self.local.join("profile.jsonl");
        let _ = std::fs::remove_file(&profile);
        let dir_var = format!("dir={}", self.dir);
        let mut args = vec!["playbook", "-vvv", "-i", inv.to_str().unwrap()];
        args.extend(["--tags", tag, "-e", &dir_var]);
        if side != Side::Python {
            args.extend(["--facts", "native"]);
        }
        args.push(playbook.to_str().unwrap());
        let natives = if side == Side::Python { "0" } else { "1" };
        let out = volant_env_within(
            &args,
            &[
                ("VOLANT_PROFILE_JSON", profile.to_str().unwrap()),
                ("ANSIBLE_CONFIG", cfg.to_str().unwrap()),
                ("VOLANT_NATIVE_MODULES", natives),
            ],
            Duration::from_secs(280),
        );
        (out, compare::native_profile(&profile, "box"))
    }
}

/// What the native play's `always` removes, as root, run again by a [`Cleanup`] guard on every way
/// out of the test, with the play's directory and the agent's cache.
#[cfg(target_os = "linux")]
fn native_cleanup(dir: &str, remote_tmp: &str) -> String {
    format!(
        "systemctl stop volant-e2e.service 2>/dev/null
rm -f /run/systemd/system/volant-e2e.service
systemctl daemon-reload
userdel volantshape 2>/dev/null
groupdel volantshape 2>/dev/null
groupdel volantgrp 2>/dev/null
rm -rf '{dir}' '{remote_tmp}'
! getent passwd volantshape && ! getent group volantgrp && ! getent group volantshape && test ! -e /run/systemd/system/volant-e2e.service
"
    )
}

/// What the host holds that a native could change, read by `state-before-<case>` and
/// `state-after-<case>` around each case of the no-Python run: every entry under the play's
/// directory with its type, mode, owner, size, modification and change times and link target (a
/// `chmod` to the same mode still moves the change time), each file's content, the accounts, the
/// unit, the package, and the times of the account and package databases and unit directories.
#[cfg(target_os = "linux")]
const HOST_STATE: &str = r"cd '{{ dir }}' && find . -printf '%p %y %m %u %g %s %T@ %C@ %l\n' | LC_ALL=C sort
find '{{ dir }}' -type f -exec sha256sum {} + | LC_ALL=C sort
getent passwd volantshape; getent group volantgrp volantshape
systemctl show volant-e2e -p LoadState -p ActiveState -p SubState -p UnitFileState -p NRestarts -p ExecMainStartTimestampMonotonic
stat -c '%n %s %Y %Z' /etc/passwd /etc/group /etc/shadow /etc/gshadow /var/lib/dpkg/status /etc/systemd/system /run/systemd/system
dpkg-query -W -f='${db:Status-Status}\n' volant-nonexistent 2>&1
true";

/// The play for the no-Python run: each `tag` case alone, its failure ignored, between two reads
/// of [`HOST_STATE`]; the read-backs dropped, since they need a Python module too.
#[cfg(target_os = "linux")]
fn no_python_play(play: &serde_json::Value, tag: &str) -> serde_json::Value {
    use serde_json::{Value, json};
    fn walk(tasks: &mut [Value], tag: &str) {
        for task in tasks.iter_mut() {
            let tagged = task["tags"]
                .as_array()
                .is_some_and(|t| t.contains(&json!(tag)));
            if tagged && let Some(Value::Array(block)) = task.get_mut("block") {
                *block = std::mem::take(block)
                    .into_iter()
                    .filter(|case| case["register"] == "last")
                    .flat_map(|mut case| {
                        let name = case["name"].as_str().unwrap_or_default().to_string();
                        case["ignore_errors"] = true.into();
                        [
                            json!({"name": format!("state-before-{name}"), "shell": HOST_STATE}),
                            case,
                            json!({"name": format!("state-after-{name}"), "shell": HOST_STATE}),
                        ]
                    })
                    .collect();
                continue;
            }
            for part in ["block", "always"] {
                if let Some(Value::Array(nested)) = task.get_mut(part) {
                    walk(nested, tag);
                }
            }
        }
    }
    let mut play = play.clone();
    walk(play[0]["tasks"].as_array_mut().unwrap(), tag);
    play
}

/// The no-Python run of the `tag` cases: each case hands back, its Python module cannot run, and
/// the host must read the same before and after it. This is the host read between the native and
/// the Python module that a comparison of whole runs cannot make: a native that changed something
/// before handing back, even something the module then does again the same way, is seen here.
#[cfg(target_os = "linux")]
fn check_no_python_run(
    run: &NativeRun,
    raw: &serde_json::Value,
    tag: &str,
    cases: &[(String, serde_json::Value)],
    failures: &mut Vec<String>,
) {
    use compare::{NativeProfile, check_native_path, failed_tasks, results_by_task};
    let (out, profile) = run.run(&no_python_play(raw, tag), tag, Side::NoPython);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let side = Side::NoPython.name();
    if !out.status.success() {
        failures.push(format!(
            "{side}: volant exited {:?}, where every failure is ignored:\n{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let results = results_by_task(&stdout);
    let failed = failed_tasks(&stdout);
    if !results.contains_key("cleanup") || failed.contains("cleanup") {
        failures.push(format!(
            "{side}: the cleanup did not run, or left something behind"
        ));
    }
    let profile = NativeProfile {
        natives: Some(EXPECTED_NATIVES.iter().map(|n| (*n).to_string()).collect()),
        tasks: profile.tasks,
    };
    for (case, spec) in cases {
        let mut found = Vec::new();
        check_native_path(case, spec, &profile, &mut found);
        failures.extend(found.into_iter().map(|f| format!("{side}: {f}")));
        // Handed back, the task goes to a Python that cannot run, and fails.
        if !failed.contains(case) {
            failures.push(format!(
                "{side}: case {case} did not fail, so something answered it"
            ));
        }
        let read = |when: &str| {
            results
                .get(&format!("state-{when}-{case}"))
                .and_then(|r| r["stdout"].as_str())
                .map(str::to_string)
        };
        match (read("before"), read("after")) {
            (Some(before), Some(after)) if before == after => {}
            (Some(before), Some(after)) => failures.push(format!(
                "{side}: case {case} changed the host before handing back:\n--- before\n{before}\n--- after\n{after}"
            )),
            _ => failures.push(format!("{side}: case {case}: no host read around it")),
        }
    }
}

/// Both runs of the play's `tag` cases, natives on then off, compared case by case: the
/// registered value with the `invocation` its `-vvv` line shows and what the case left behind
/// (`_after`), key by key under the case's index entry, once the run's own directory and staged
/// paths are masked on both sides; each other read-back's `stdout`; and the path each case took,
/// from the profile. Natives on, the agent must declare every native of this release and each case
/// takes its index's path; natives off, every case takes `python`. Both runs must exit 0 and run
/// their cleanup.
#[cfg(target_os = "linux")]
#[expect(clippy::too_many_lines)]
fn compare_native_runs(tag: &str) -> Vec<String> {
    use compare::{
        NativeProfile, check_native_path, compare_native, failed_tasks, keep_live, native_result,
        redact_staged, replace_in_strings, results_by_task, same_names,
    };
    let machine = Machine::from_env();
    // Before the machine checks: another run holding the lock is between creating the accounts
    // and removing them.
    let _lock = compare::native_lock();
    assert_machine_can_run_the_native_play(&machine);
    let pid = std::process::id();
    let run = NativeRun {
        machine: &machine,
        local: tmp(&format!("natives-{tag}")),
        dir: format!("/var/tmp/volant-e2e-{tag}-{pid}"),
        remote_tmp: format!("/var/tmp/volant-e2e-{tag}-remote-{pid}"),
    };
    // After the machine checks, which make sure none of the names it removes was there before.
    let cleanup = machine.cleanup(native_cleanup(&run.dir, &run.remote_tmp));
    let (play, cases) = native_play(tag);
    let mut failures = Vec::new();
    if tag == "fallback" {
        check_no_python_run(&run, &native_play_source(), tag, &cases, &mut failures);
    }
    let mut runs = Vec::new();
    for side in [Side::Natives, Side::Python] {
        let (out, profile) = run.run(&play, tag, side);
        let side = side.name();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        // Every failing case carries `ignore_errors`, so a sound run exits 0 and runs its
        // cleanup, which fails if anything the play created is left.
        if !out.status.success() {
            failures.push(format!(
                "{side}: volant exited {:?}, where every failure is ignored:\n{}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        let results = results_by_task(&stdout);
        if !results.contains_key("cleanup") || failed_tasks(&stdout).contains("cleanup") {
            failures.push(format!(
                "{side}: the cleanup did not run, or left something behind"
            ));
        }
        runs.push((results, profile));
    }
    drop(cleanup);
    let _ = std::fs::remove_dir_all(&run.local);
    let [
        (native_results, native_profile),
        (python_results, python_profile),
    ] = <[_; 2]>::try_from(runs).ok().expect("two runs");
    let declared = native_profile.natives.clone().unwrap_or_default();
    for name in EXPECTED_NATIVES {
        if !declared.iter().any(|d| d == name) {
            failures.push(format!("the agent declares no {name} native"));
        }
    }
    // Every case is held to its index's path whatever the agent declared: a native the agent
    // leaves out answers through Python, which `check_native_path` would otherwise accept.
    let native_profile = NativeProfile {
        natives: Some(EXPECTED_NATIVES.iter().map(|n| (*n).to_string()).collect()),
        tasks: native_profile.tasks,
    };
    let python_profile = NativeProfile {
        natives: Some(Vec::new()),
        tasks: python_profile.tasks,
    };
    let masked = |mut value: serde_json::Value| {
        redact_staged(&mut value, &format!("{}/", run.remote_tmp));
        replace_in_strings(&mut value, &run.dir, "<golden-tmp>");
        value
    };
    for (case, spec) in &cases {
        let (mut python, mut native) = match (
            native_result(case, spec, &python_results),
            native_result(case, spec, &native_results),
        ) {
            (Ok(python), Ok(native)) => (masked(python), masked(native)),
            (python, native) => {
                failures.push(format!(
                    "case {case}: natives off {:?}, natives on {:?}",
                    python.err(),
                    native.err()
                ));
                continue;
            }
        };
        if spec["compare"] == "live" {
            same_names(case, &python, &native, &mut failures);
            keep_live(&mut python);
            keep_live(&mut native);
        }
        match (python.as_object(), native.as_object()) {
            (Some(want), Some(got)) => compare_native(case, spec, "", want, got, &mut failures),
            _ => failures.push(format!(
                "case {case}: natives off {python}, natives on {native}"
            )),
        }
        check_native_path(case, spec, &native_profile, &mut failures);
        let mut forced = Vec::new();
        check_native_path(case, spec, &python_profile, &mut forced);
        failures.extend(
            forced
                .into_iter()
                .map(|f| format!("natives off, every task forced to python: {f}")),
        );
    }
    // The read-backs that are no case's `_after`: a package's or an account's state.
    for (task, python) in &python_results {
        if task.starts_with("after-") && python.get("stdout").is_some() {
            let native = native_results.get(task).and_then(|r| r.get("stdout"));
            if native != python.get("stdout") {
                failures.push(format!(
                    "{task}: natives off read {}, natives on {native:?}",
                    python["stdout"]
                ));
            }
        }
    }
    failures
}

/// Every native answers inside its subset what its Python module answers, on a real host, under
/// `become`: `ssh/natives.yml`'s `native` cases, run once natives on and once off.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs VOLANT_TARGET_HOST or a CI runner, run through just ssh-test"]
fn ssh_natives_match_python_on_a_real_host() {
    let failures = compare_native_runs("native");
    assert!(
        failures.is_empty(),
        "{} difference(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Just outside its subset each native hands the task back, and the Python module leaves the host
/// as Python alone would.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs VOLANT_TARGET_HOST or a CI runner, run through just ssh-test"]
fn ssh_a_native_falls_back_before_touching_the_host() {
    let failures = compare_native_runs("fallback");
    assert!(
        failures.is_empty(),
        "{} difference(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The play `copy`'s native was measured on: a directory, twenty changed `copy` tasks, the
/// directory removed.
#[cfg(target_os = "linux")]
const TWENTY_COPIES: &str = r#"- hosts: all
  gather_facts: false
  tasks:
    - block:
        - name: directory
          file: {path: "{{ dir }}", state: directory, mode: "0755"}
        - name: copy
          copy: {content: "{{ item }}\n", dest: "{{ dir }}/copy-{{ item }}.txt", mode: "0644"}
          loop: "{{ range(20) | list }}"
      always:
        - name: cleanup
          file: {path: "{{ dir }}", state: absent}
"#;

/// Twenty `copy` tasks that each change a file are twenty native `copy` sub-tasks on a real host.
/// The time the profile gives them is printed, not asserted.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs VOLANT_TARGET_HOST or a CI runner, run through just ssh-test"]
fn ssh_twenty_copies_take_the_native_path() {
    let machine = Machine::from_env();
    let local = tmp("copies");
    let pid = std::process::id();
    let dir = format!("/var/tmp/volant-e2e-copies-{pid}");
    let remote_tmp = format!("/var/tmp/volant-e2e-copies-remote-{pid}");
    let inv = local.join("inventory.ini");
    std::fs::write(&inv, format!("{}\n", machine.line("box", &remote_tmp))).unwrap();
    let playbook = local.join("copies.yml");
    std::fs::write(&playbook, TWENTY_COPIES).unwrap();
    let profile = local.join("profile.jsonl");
    let dir_var = format!("dir={dir}");
    let cleanup = machine.cleanup_dirs(&[&dir, &remote_tmp]);
    let out = volant_env_within(
        &[
            "playbook",
            "-i",
            inv.to_str().unwrap(),
            "-e",
            &dir_var,
            playbook.to_str().unwrap(),
        ],
        &[("VOLANT_PROFILE_JSON", profile.to_str().unwrap())],
        Duration::from_secs(300),
    );
    drop(cleanup);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    // The directory, the loop over the twenty files, and the removal.
    assert_recap(&text, "box", 3);
    let profile = compare::native_profile(&profile, "box");
    let _ = std::fs::remove_dir_all(&local);
    let copies: Vec<&serde_json::Value> = profile
        .tasks
        .iter()
        .filter(|line| {
            line["task"] == "copy" && line["module"].as_str().is_some_and(|m| m.ends_with("copy"))
        })
        .collect();
    let paths: Vec<&str> = copies
        .iter()
        .map(|line| line["path"].as_str().unwrap_or("unreported"))
        .collect();
    assert_eq!(
        paths, ["native"; 20],
        "the paths of the twenty copy sub-tasks: {copies:?}"
    );
    let mut micros: Vec<u64> = copies
        .iter()
        .filter_map(|line| line["micros"].as_u64())
        .collect();
    micros.sort_unstable();
    eprintln!(
        "native copy: median {} us over {} sub-tasks",
        micros.get(micros.len() / 2).copied().unwrap_or_default(),
        micros.len()
    );
}

/// Two inventory names for one machine are two hosts, each with a shared connection of its own: one
/// control master per name, left in the control directory for `ControlPersist` after the run.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs VOLANT_TARGET_HOST or a CI runner, run through just ssh-test"]
fn ssh_one_connection_per_inventory_host() {
    use std::os::unix::fs::{DirBuilderExt as _, FileTypeExt as _};
    let machine = Machine::from_env();
    let local = tmp("control");
    let pid = std::process::id();
    let runtime = PathBuf::from(format!("/tmp/vcm-{pid}"));
    let _ = std::fs::remove_dir_all(&runtime);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&runtime)
        .unwrap();
    let remote_tmp = format!("/var/tmp/volant-e2e-control-remote-{pid}");
    let inv = local.join("inventory.ini");
    std::fs::write(
        &inv,
        format!(
            "{}\n{}\n",
            machine.line("one", &remote_tmp),
            machine.line("two", &remote_tmp)
        ),
    )
    .unwrap();
    let playbook = local.join("stat.yml");
    std::fs::write(
        &playbook,
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - stat: {path: /}\n",
    )
    .unwrap();
    let cleanup = machine.cleanup_dirs(&[&remote_tmp]);
    let out = volant_env_within(
        &[
            "playbook",
            "-i",
            inv.to_str().unwrap(),
            playbook.to_str().unwrap(),
        ],
        &[("XDG_RUNTIME_DIR", runtime.to_str().unwrap())],
        Duration::from_secs(120),
    );
    let sockets: Vec<PathBuf> = std::fs::read_dir(runtime.join("volant-cm"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|t| t.is_socket()))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    for socket in &sockets {
        let _ = Command::new("ssh")
            .arg("-o")
            .arg(format!("ControlPath={}", socket.display()))
            .args(["-O", "exit", "unused"])
            .output();
    }
    drop(cleanup);
    let _ = std::fs::remove_dir_all(&runtime);
    let _ = std::fs::remove_dir_all(&local);
    let text = both(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(
        sockets.len(),
        2,
        "one control master per inventory name, found {sockets:?}; with VOLANT_TARGET_HOST, an \
         ssh configuration that already multiplexes that host keeps Volant's own out:\n{text}"
    );
}

/// `meta: reset_connection` makes the host's shared connection exit; a run without it leaves the
/// master to `ControlPersist`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs VOLANT_TARGET_HOST or a CI runner, run through just ssh-test"]
fn ssh_reset_connection_stops_the_shared_master() {
    use std::os::unix::fs::{DirBuilderExt as _, FileTypeExt as _};
    let machine = Machine::from_env();
    let local = tmp("reset");
    let pid = std::process::id();
    let remote_tmp = format!("/var/tmp/volant-e2e-reset-remote-{pid}");
    let inv = local.join("inventory.ini");
    std::fs::write(&inv, format!("{}\n", machine.line("one", &remote_tmp))).unwrap();
    let cleanup = machine.cleanup_dirs(&[&remote_tmp]);
    // The run and the control sockets it left, which are then asked to exit.
    let run = |name: &str, tasks: &str| -> (Output, Vec<PathBuf>) {
        let runtime = PathBuf::from(format!("/tmp/vcm-{pid}-{name}"));
        let _ = std::fs::remove_dir_all(&runtime);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&runtime)
            .unwrap();
        let playbook = local.join(format!("{name}.yml"));
        std::fs::write(
            &playbook,
            format!("- hosts: all\n  gather_facts: false\n  tasks:\n{tasks}"),
        )
        .unwrap();
        let out = volant_env_within(
            &[
                "playbook",
                "-i",
                inv.to_str().unwrap(),
                playbook.to_str().unwrap(),
            ],
            &[("XDG_RUNTIME_DIR", runtime.to_str().unwrap())],
            Duration::from_secs(120),
        );
        let sockets: Vec<PathBuf> = std::fs::read_dir(runtime.join("volant-cm"))
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_ok_and(|t| t.is_socket()))
                    .map(|entry| entry.path())
                    .collect()
            })
            .unwrap_or_default();
        for socket in &sockets {
            let _ = Command::new("ssh")
                .arg("-o")
                .arg(format!("ControlPath={}", socket.display()))
                .args(["-O", "exit", "unused"])
                .output();
        }
        let _ = std::fs::remove_dir_all(&runtime);
        (out, sockets)
    };
    let (kept, left) = run("kept", "    - stat: {path: /}\n");
    let (reset, gone) = run(
        "reset",
        "    - stat: {path: /}\n    - meta: reset_connection\n",
    );
    drop(cleanup);
    let _ = std::fs::remove_dir_all(&local);
    assert_eq!(kept.status.code(), Some(0), "{}", both(&kept));
    assert_eq!(reset.status.code(), Some(0), "{}", both(&reset));
    assert_eq!(
        left.len(),
        1,
        "without a reset the master stays for ControlPersist, found {left:?}; with \
         VOLANT_TARGET_HOST, an ssh configuration that already multiplexes that host keeps \
         Volant's own out:\n{}",
        both(&kept)
    );
    assert!(
        gone.is_empty(),
        "reset_connection must stop the master, found {gone:?}:\n{}",
        both(&reset)
    );
}

/// The binary, on the controller's own Python: the suite never installs Volant's runtime.
fn volant_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_volant"));
    command.env("VOLANT_RUNTIME", "system");
    command
}
