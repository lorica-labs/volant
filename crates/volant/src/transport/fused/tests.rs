// SPDX-License-Identifier: GPL-3.0-or-later
//! The link opened in one `ssh`, through a fake `ssh` that runs the remote command here and counts
//! its calls, with the agent this workspace built.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::agent::AgentSource;
use crate::inventory::Host;
use crate::testing::{defaults, scratch};
use crate::transport::bootstrap::bootstrap;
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
        let root = scratch();
        for dir in ["bin", "agents", "tmp"] {
            std::fs::create_dir(root.path().join(dir)).unwrap();
        }
        let ssh = root.path().join("ssh");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\necho call >> '{calls}'\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nPATH='{bin}':$PATH exec sh -c \"$2\"\n",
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
        // SAFETY: nextest runs each test in a process of its own, and nothing else in this one
        // reads the variable while `discover` does.
        unsafe { std::env::set_var("VOLANT_AGENT_DIR", root.path().join("agents")) };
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
