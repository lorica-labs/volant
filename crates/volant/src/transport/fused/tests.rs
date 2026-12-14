// SPDX-License-Identifier: GPL-3.0-or-later
//! The link opened in one `ssh`, through a fake `ssh` that runs the remote command here and counts
//! its calls, with the agent this workspace built.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::value::json;

use crate::agent::AgentSource;
use crate::inventory::Host;
use crate::testing::{defaults, scratch};
use crate::transport::bootstrap::bootstrap;
use crate::transport::defaults::{BecomeMethod, Escalation, INCORRECT_SUDO_PASSWORD};
use crate::transport::escalation::RunAs;
use crate::transport::{SshTarget, Transport};

/// A host on this machine: a fake `ssh` that logs each call and runs its command with `sh`, under
/// a `PATH` whose `bin` may hold fakes of the host's own programs, and the built agent under the
/// name the controller uploads to a host of this machine's type.
struct Host1 {
    root: tempfile::TempDir,
    agents: AgentSource,
}

impl Host1 {
    fn new() -> Host1 {
        let mut env = crate::testing::Env::hold();
        let root = scratch();
        for dir in ["bin", "agents", "tmp"] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        let ssh = root.path().join("ssh");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\necho call >> '{calls}'\nprintf '%s\\n' \"$@\" >> '{calls}.argv'\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nPATH='{bin}':$PATH exec sh -c \"$2\"\n",
                calls = root.path().join("calls").display(),
                bin = root.path().join("bin").display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The lib test binary lives in target/<profile>/deps/, the agent one level up.
        let built = std::env::current_exe()
            .unwrap()
            .parent()
            .and_then(Path::parent)
            .expect("deps/ has a parent")
            .join("volant-agent");
        let triple = crate::transport::triple_for(std::env::consts::ARCH).expect("a triple");
        std::os::unix::fs::symlink(
            built,
            root.path()
                .join("agents")
                .join(format!("volant-agent-{triple}")),
        )
        .unwrap();
        env.set("VOLANT_AGENT_DIR", root.path().join("agents"));
        let agents = AgentSource::discover();
        Host1 { root, agents }
    }

    fn target(&self) -> SshTarget {
        let host = Host {
            name: "web1".into(),
            vars: [
                ("ansible_ssh_executable", self.root.path().join("ssh")),
                ("ansible_remote_tmp", self.root.path().join("tmp")),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), json!(v.display().to_string())))
            .collect(),
        };
        let Transport::Ssh(target) = Transport::for_host(&host, &defaults()).unwrap() else {
            panic!("an ssh transport")
        };
        target
    }

    fn calls(&self) -> usize {
        std::fs::read_to_string(self.root.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// A program of the host replaced by a script.
    fn fake(&self, name: &str, body: &str) {
        let path = self.root.path().join("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn tmp(&self) -> PathBuf {
        self.root.path().join("tmp")
    }
}

/// A first contact and a host that ran before each take one `ssh`, and the link answers.
#[tokio::test]
async fn a_link_takes_one_ssh_with_or_without_the_agent_cached() {
    let host = Host1::new();
    let target = host.target();
    for (round, why) in [(1, "the agent uploaded"), (2, "the agent cached")] {
        let link = target
            .open_in_one(&host.agents, None)
            .await
            .unwrap_or_else(|err| panic!("{why}: {err}"))
            .unwrap_or_else(|| panic!("{why}: sent the long way"));
        assert!(link.ready(), "{why}");
        assert_eq!(host.calls(), round, "{why}");
        drop(link);
    }
}

/// What the bootstrap refuses, the one `ssh` refuses in the same words, after one call.
#[tokio::test]
async fn a_refused_bootstrap_says_what_the_long_way_says() {
    for (fault, expected) in [
        (
            "arch",
            "no agent binary for sparc64: unsupported architecture",
        ),
        ("space", "not enough space in"),
        ("open", "the agent directory on"),
    ] {
        let host = Host1::new();
        match fault {
            "arch" => host.fake("uname", "echo sparc64"),
            "space" => host.fake(
                "df",
                "echo 'Filesystem 1024-blocks Used Available Capacity Mounted on'; echo 'x 1 1 7 99% /'",
            ),
            _ => std::fs::set_permissions(host.tmp(), std::fs::Permissions::from_mode(0o777))
                .unwrap(),
        }
        let target = host.target();
        let one = target
            .open_in_one(&host.agents, None)
            .await
            .err()
            .unwrap_or_else(|| panic!("{fault}: refused"))
            .to_string();
        assert_eq!(host.calls(), 1, "{fault}");
        let long = bootstrap(&target, &host.agents, RunAs::Direct(None), None)
            .await
            .expect_err(fault)
            .to_string();
        assert_eq!(one, long, "{fault}");
        assert!(one.contains(expected), "{fault}: {one}");
    }
}

/// A `sudo` on the host that takes one password, `pw-ok-1809`, read from stdin after its `-p`
/// prompt, three tries, as `sudo` does; `-n` it refuses for want of one.
const SUDO_ASKING: &str = r#"p=
while [ "$1" != -- ]; do
  case $1 in -p) shift; p=$1;; -n) echo 'sudo: a password is required' >&2; exit 1;; esac
  shift
done
shift
for try in 1 2 3; do
  printf %s "$p" >&2; IFS= read -r l; [ "$l" = pw-ok-1809 ] && exec "$@"
  echo 'Sorry, try again.' >&2
done
echo 'sudo: 3 incorrect password attempts' >&2; exit 1"#;

fn sudo_with(password: &str) -> Escalation {
    Escalation {
        method: BecomeMethod::Sudo,
        user: "root".into(),
        password: Some(password.into()),
        exe: Vec::new(),
        flags: None,
        prompt_l10n: Vec::new(),
        chdir: None,
        keep_preamble: false,
        success_timeout: None,
    }
}

/// A `sudo` that asks for a password gets it in the same one `ssh`, first contact or not, and a
/// wrong one is said to be wrong after that one call. The password is on no command line.
#[tokio::test]
async fn a_sudo_password_goes_in_the_one_ssh() {
    let host = Host1::new();
    host.fake("sudo", SUDO_ASKING);
    let target = host.target();
    for (round, why) in [(1, "the agent uploaded"), (2, "the agent cached")] {
        let link = target
            .open_in_one(&host.agents, Some(&sudo_with("pw-ok-1809")))
            .await
            .unwrap_or_else(|err| panic!("{why}: {err}"))
            .unwrap_or_else(|| panic!("{why}: sent the long way"));
        assert!(link.ready(), "{why}");
        assert_eq!(host.calls(), round, "{why}");
    }
    let wrong = target
        .open_in_one(&host.agents, Some(&sudo_with("pw-bad-1809")))
        .await
        .err()
        .expect("a wrong password refused");
    assert_eq!(wrong.to_string(), INCORRECT_SUDO_PASSWORD);
    assert_eq!(host.calls(), 3);
    let argv = std::fs::read_to_string(host.root.path().join("calls.argv")).unwrap();
    assert!(!argv.contains("pw-"), "{argv}");
}

/// A `sudo` that does not ask is never handed the password: the agent would read it as its
/// first frame and never answer.
#[tokio::test]
async fn a_sudo_that_does_not_ask_gets_no_password() {
    let host = Host1::new();
    host.fake(
        "sudo",
        r#"while [ "$1" != -- ]; do shift; done; shift; exec "$@""#,
    );
    let link = host
        .target()
        .open_in_one(&host.agents, Some(&sudo_with("pw-ok-1809")))
        .await
        .unwrap()
        .expect("one ssh");
    assert!(link.ready());
    assert_eq!(host.calls(), 1);
}
