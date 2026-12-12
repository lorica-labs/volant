// SPDX-License-Identifier: GPL-3.0-or-later
//! `connection: local` on a Windows controller. The modules and their semantics (modes, owners,
//! `sh`, `/proc`) are Linux's, so a local host is the WSL distribution: the Linux agent runs in
//! it through `wsl.exe -e`, uploaded into the distribution's own file system and started as its
//! default user, the way an exec connection runs one in a container.

use std::time::Duration;

use crate::agent::AgentSource;

use super::exec::{ExecTarget, Lines};

/// Where the agent's directory goes, in the distribution's own file system: `/mnt/<drive>` keeps
/// neither the execute bit nor the speed.
const AGENT_HOME: &str = "~/.cache/volant/agents";

/// A distribution that is not running takes about 6 seconds to start on its first use, so a
/// local link waits longer than a remote one for its first answer.
const START_TIMEOUT: Duration = Duration::from_secs(60);

/// The command line that runs a program in the WSL distribution: `VOLANT_WSL_DISTRO` when set,
/// else the one WSL marks as default.
fn prefix(distro: Option<&str>) -> Vec<String> {
    let mut argv = vec!["wsl.exe".to_string()];
    if let Some(distro) = distro {
        argv.extend(["-d".to_string(), distro.to_string()]);
    }
    argv.push("-e".to_string());
    argv
}

/// The exec target a local link of `host` runs through.
pub(super) fn local_target(host: &str) -> ExecTarget {
    let distro = std::env::var("VOLANT_WSL_DISTRO")
        .ok()
        .filter(|d| !d.is_empty());
    target(host, distro.as_deref())
}

fn target(host: &str, distro: Option<&str>) -> ExecTarget {
    let prefix = prefix(distro);
    let mut user_probe = prefix.clone();
    user_probe.extend(["id".to_string(), "-un".to_string()]);
    let which = distro.map_or_else(
        || "the default WSL distribution".to_string(),
        |d| format!("WSL distribution {d}"),
    );
    ExecTarget {
        name: host.to_string(),
        kind: "LOCAL".into(),
        lines: Lines::Exec,
        shell: "/bin/sh".into(),
        prefix,
        user: None,
        user_probe: Some(user_probe),
        unavailable: None,
        copy: None,
        quiet_stderr: false,
        failures: vec![(
            "has no installed distributions".to_string(),
            "a local host runs in WSL, which has no Linux distribution here: install one with `wsl --install`".to_string(),
        )],
        info: Some(format!("starting {which} if it is not running yet")),
        // `wsl.exe` writes its own messages in UTF-16 unless told otherwise.
        env: vec![("WSL_UTF8".to_string(), "1".to_string())],
        secrets: Vec::new(),
        kept: None,
        remote_tmp: AGENT_HOME.to_string(),
        connect_timeout: START_TIMEOUT,
    }
}

/// Whether the agent a local host runs is here, asked once before the first play that has a local
/// host: the controller's own on Unix, the Linux one for the WSL distribution on Windows.
pub fn check_local_agent(agents: &AgentSource) -> anyhow::Result<()> {
    if !cfg!(windows) {
        return agents.local().map(drop);
    }
    let triple = format!("{}-unknown-linux-musl", std::env::consts::ARCH);
    agents.for_target(&triple).map(drop).map_err(|looked| {
        anyhow::anyhow!(
            "no agent binary 'volant-agent-{triple}' for the WSL distribution a local host runs in, in {looked}. Set VOLANT_AGENT_DIR to the directory that holds it"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distribution_is_named_only_when_one_is_chosen() {
        assert_eq!(prefix(None), ["wsl.exe", "-e"]);
        assert_eq!(prefix(Some("Debian")), ["wsl.exe", "-d", "Debian", "-e"]);
    }

    #[test]
    fn a_local_link_runs_the_agent_in_the_distribution() {
        let target = target("localhost", Some("Ubuntu"));
        assert_eq!(target.kind, "LOCAL");
        assert_eq!(target.remote_tmp, "~/.cache/volant/agents");
        assert_eq!(
            target.user_probe.unwrap(),
            ["wsl.exe", "-d", "Ubuntu", "-e", "id", "-un"]
        );
        assert!(target.connect_timeout >= Duration::from_secs(30));
    }
}
