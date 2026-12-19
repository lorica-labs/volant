// SPDX-License-Identifier: GPL-3.0-or-later
//! Choosing the transport a host or a task uses, and opening its link.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::value::Value;
use anyhow::bail;
use tokio::process::Command;

use crate::agent::{AgentLink, AgentSource};
use crate::inventory::Host;
use crate::spawn::SpawnAlone as _;
use crate::vars::host_setting;

use super::control::{control_path_for, ssh_program, user_sets_control, warn_unshared};
use super::defaults::{
    BecomeMethod, ConnectError, ConnectionDefaults, ConnectionFailsTask, ConnectionKeywords,
    Escalation, HostOwn, KNOWN_CONNECTIONS, PythonTarget, Secret, SshTarget, Transport, port_of,
    setting_args, timeout_of,
};
use super::escalation::{local_su, local_sudo};
use super::names::{self, first_set, secret_text};
use super::resolve::{ConnectionNames, Resolution};
use super::shell::validate_remote_tmp;

/// The destination `ssh` gets for a host: `ansible_ssh_host` or `ansible_host`, given with the
/// name that set it, or the inventory name when neither is set. Both can come from data the
/// playbook reads, and the address sits in the argument list where `ssh` reads options, so a
/// value that starts with `-` would be taken as one and the remote command as the host. A value with whitespace or a control character is no address
/// either. ansible-core 2.19.12 passes the value on unchecked, so this is stricter than the
/// reference on purpose. `user@host` and IPv6 literals pass.
pub(super) fn ssh_address(
    host_name: &str,
    ansible_host: Option<(&str, String)>,
) -> anyhow::Result<String> {
    let (variable, address) = match ansible_host {
        Some(set) => set,
        None => ("inventory_hostname", host_name.to_string()),
    };
    if address.starts_with('-') || address.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!(
            "host '{host_name}': {variable} must be a host name or address, found '{}'",
            address.escape_debug()
        );
    }
    Ok(address)
}

/// The host's `ansible_remote_tmp`, or the configured one. Blank reads as unset, which is what
/// the configuration arms do with the same value: an empty `remote_tmp` puts the agent cache at
/// `/volant-agent-<version>`, the upload fails on permissions, and the host is reported
/// unreachable over a directory nobody wrote. Trimmed for the same reason they trim. The default
/// already went through the same check when the configuration that produced it was loaded; a
/// host variable is the one source that reaches here unchecked.
pub(super) fn remote_tmp_of(
    host_name: &str,
    vars: &(dyn crate::vars::HostSettings + Sync),
    defaults: &ConnectionDefaults,
) -> anyhow::Result<String> {
    match host_setting(vars, "ansible_remote_tmp")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tmp| !tmp.is_empty())
    {
        Some(tmp) => {
            validate_remote_tmp(tmp).map_err(|e| anyhow::anyhow!("host '{host_name}': {e}"))?;
            Ok(tmp.to_string())
        }
        None => Ok(defaults.remote_tmp.clone()),
    }
}

/// The plugin a connection name stands for: its full name when the controller's ansible-core
/// was asked, else the name as written. `local` and `ssh` are ansible-core's own and never asked.
/// A name the controller cannot be asked about, because the run has no ansible-core to ask, is
/// answered as before resolution existed: ansible-core's own plugins this release does not drive,
/// and any dotted name, are kept so they are refused by name, and any other name is no plugin at
/// all, which the reference fails the task for.
///
/// The flag says whether the controller found the plugin, which it can then run in the helper.
fn plugin_of(
    host_name: &str,
    name: &str,
    names: &ConnectionNames,
) -> anyhow::Result<(String, bool)> {
    if matches!(name, "local" | "ssh") {
        return Ok((name.to_string(), false));
    }
    match names.resolve(host_name, name).unwrap_or(None) {
        Some(Resolution::Found { fqcn, .. }) => Ok((fqcn, true)),
        Some(Resolution::Unusable(why)) => {
            bail!("host '{host_name}': connection '{name}' cannot be used: {why}")
        }
        None if KNOWN_CONNECTIONS.contains(&name) || name.contains('.') => {
            Ok((name.to_string(), false))
        }
        Some(Resolution::Missing { warning }) => {
            Err(ConnectionFailsTask::not_found(name, warning).into())
        }
        None => Err(ConnectionFailsTask::not_found(name, None).into()),
    }
}

impl Transport {
    /// The connection one host uses, read from its effective variables: the merged view under
    /// the full precedence rather than the inventory object. `ansible_connection` and its
    /// neighbours are ordinary variables, so an extra var, a `group_vars` file loaded beside the
    /// playbook, a task's own `vars:` and a `set_fact` all reach here, and they are read again
    /// for every task - measured on ansible-core 2.19.12, a `set_fact` of `ansible_host` in the
    /// middle of a play is the address the next task connects to.
    pub fn for_vars(
        host_name: &str,
        vars: &(dyn crate::vars::HostSettings + Sync),
        defaults: &ConnectionDefaults,
    ) -> anyhow::Result<Transport> {
        Self::for_task(host_name, vars, defaults, &ConnectionKeywords::default())
    }

    /// The full name of the plugin [`Transport::for_task`] connects `host_name` with, as
    /// ansible-core's loader names it: `ansible.builtin.local` for `local` or
    /// `ansible.legacy.local`. `None` when the name stands for no plugin.
    pub fn plugin_name(
        host_name: &str,
        vars: &(dyn crate::vars::HostSettings + Sync),
        defaults: &ConnectionDefaults,
        keywords: &ConnectionKeywords,
    ) -> Option<String> {
        let connection = host_setting(vars, "ansible_connection")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| keywords.connection.clone())
            .or_else(|| defaults.connection.clone());
        let name = connection.as_deref().unwrap_or("ssh");
        let (plugin, _) = plugin_of(host_name, name, &defaults.names).ok()?;
        Some(match plugin.strip_prefix("ansible.legacy.") {
            Some(short) => format!("ansible.builtin.{short}"),
            None if plugin.contains('.') => plugin,
            None => format!("ansible.builtin.{plugin}"),
        })
    }

    /// [`Transport::for_vars`] for a task that carries connection keywords: a host variable
    /// beats the task's keyword, which beats the command line and `ansible.cfg`.
    pub fn for_task(
        host_name: &str,
        vars: &(dyn crate::vars::HostSettings + Sync),
        defaults: &ConnectionDefaults,
        keywords: &ConnectionKeywords,
    ) -> anyhow::Result<Transport> {
        let setting_text = |key: &str| {
            host_setting(vars, key)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        // The first of a setting's names the host sets, see `names`.
        let first_text = |names: &[&str]| {
            first_set(vars, names)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        // The same, with the name that set it, for a message that has to name it.
        let first_named = |names: &[&'static str]| {
            names
                .iter()
                .find(|name| first_set(vars, &[name]).is_some())
                .and_then(|name| setting_text(name).map(|text| (*name, text)))
        };
        let connection = setting_text("ansible_connection")
            .or_else(|| keywords.connection.clone())
            .or_else(|| defaults.connection.clone());
        let name = connection.as_deref().unwrap_or("ssh");
        let (plugin, loadable) = plugin_of(host_name, name, &defaults.names)?;
        match plugin.as_str() {
            "local" | "ansible.builtin.local" => Ok(Transport::Local),
            "ssh" | "ansible.builtin.ssh" => Ok(Transport::Ssh(SshTarget {
                address: ssh_address(host_name, first_named(&names::HOST))?,
                port: port_of(vars, &names::PORT).or(keywords.port),
                user: first_text(&names::USER)
                    .or_else(|| keywords.user.clone())
                    .or_else(|| defaults.remote_user.clone()),
                own: Box::new(HostOwn {
                    private_key: first_text(&names::PRIVATE_KEY)
                        .map(PathBuf::from)
                        .or_else(|| defaults.private_key.clone()),
                    password: first_set(vars, &names::PASSWORD)
                        .map(|value| {
                            secret_text(value).map(Secret::new).ok_or_else(|| {
                                anyhow::anyhow!(
                                    "host '{host_name}': the connection password must be text or a number"
                                )
                            })
                        })
                        .transpose()?,
                    executable: first_text(&names::EXECUTABLE)
                        .unwrap_or_else(ssh_program),
                    paramiko: false,
                }),
                common_args: setting_args(
                    host_name,
                    vars,
                    "ansible_ssh_common_args",
                    &defaults.ssh_common_args,
                )?,
                extra_args: setting_args(
                    host_name,
                    vars,
                    "ansible_ssh_extra_args",
                    &defaults.ssh_extra_args,
                )?,
                host_key_checking: defaults.host_key_checking,
                connect_timeout: timeout_of(host_name, vars, &names::TIMEOUT)?.unwrap_or(defaults.connect_timeout),
                remote_tmp: remote_tmp_of(host_name, vars, defaults)?,
                control_path: None,
                dumped: None,
                use_tty: host_setting(vars, "ansible_ssh_use_tty")
                    .map_or(defaults.ssh_use_tty, super::docker::flag),
            })),
            super::docker::PLUGIN => Ok(Transport::Exec(super::docker::target(
                host_name, vars, defaults, keywords,
            )?)),
            super::podman::PLUGIN => Ok(Transport::Exec(super::podman::target(
                host_name, vars, defaults, keywords,
            )?)),
            super::buildah::PLUGIN => Ok(Transport::Exec(super::buildah::target(
                host_name, vars, defaults, keywords,
            )?)),
            super::chroot::PLUGIN => Ok(Transport::Exec(super::chroot::target(
                host_name, vars, defaults,
            )?)),
            super::kubectl::PLUGIN => Ok(Transport::Exec(super::kubectl::target(
                host_name, vars, defaults,
            )?)),
            plugin if super::paramiko::PLUGINS.contains(&plugin) => Ok(Transport::Ssh(
                super::paramiko::target(host_name, vars, defaults, keywords)?,
            )),
            super::ssm::PLUGIN => Ok(Transport::Ssm(Box::new(super::ssm::target(
                host_name, vars, defaults,
            )?))),
            other => match super::lxd::Flavor::of(other) {
                Some(flavor) => Ok(Transport::Exec(super::lxd::target(
                    flavor, host_name, vars, defaults, keywords,
                )?)),
                // A plugin the controller's ansible-core loads runs there, in the helper.
                None if loadable => Ok(Transport::Python(PythonTarget {
                    plugin: other.to_string(),
                })),
                None => bail!("host '{host_name}': connection '{other}' is not supported"),
            },
        }
    }

    /// Whether a host's connection is `local`, read before the run. Nothing is asked of the
    /// controller's ansible-core: a name only it can resolve is no `local`, and asking would print
    /// its redirect lines before the play that uses it.
    pub fn is_local_before_run(
        host_name: &str,
        vars: &(dyn crate::vars::HostSettings + Sync),
        defaults: &ConnectionDefaults,
    ) -> bool {
        let unasked = ConnectionDefaults {
            names: ConnectionNames::default(),
            ..defaults.clone()
        };
        matches!(
            Self::for_vars(host_name, vars, &unasked),
            Ok(Transport::Local)
        )
    }

    /// The same, from the inventory object's own variables alone. Nothing on the run's own path
    /// calls it: the executor passes the host's effective map and the pre-flight in `cli.rs`
    /// builds its own, both through `for_vars`. What is left is the shorthand the transport's
    /// own tests are written against, and that is the point of keeping it - those tests read an
    /// inventory `Host` and were not touched when the resolution moved onto the effective view,
    /// so they are the evidence that the move changed no rule.
    pub fn for_host(host: &Host, defaults: &ConnectionDefaults) -> anyhow::Result<Transport> {
        Self::for_vars(&host.name, &host.vars, defaults)
    }

    /// This transport with its `ssh` runs sharing one connection per inventory host, the
    /// socket under `dir` (from [`super::control_dir`]; `None` shares nothing). `host` is the host
    /// whose driver holds the link, and `delegate` the host it reaches for a delegated task:
    /// a delegated link is kept by its driver for the rest of the play, so twenty hosts
    /// delegating to one would put twenty sessions on one master, past sshd's `MaxSessions`
    /// of 10, if they shared the delegate's own. Options the operator wrote win: a second
    /// `ControlPath` would only fight theirs.
    pub fn shared(self, dir: Option<&Path>, host: &str, delegate: Option<&str>) -> Transport {
        match self {
            Transport::Ssh(mut target) => {
                warn_unshared(&target.common_args, &target.extra_args);
                target.control_path = None;
                if !user_sets_control(&target.common_args, &target.extra_args) {
                    target.control_path =
                        dir.and_then(|dir| control_path_for(dir, host, delegate, &target));
                }
                Transport::Ssh(target)
            }
            local => local,
        }
    }

    /// The user the link logs in or runs as, when one is set.
    pub fn user(&self) -> Option<&str> {
        match self {
            Transport::Local | Transport::Ssm(_) | Transport::Python(_) => None,
            Transport::Ssh(target) => target.user.as_deref(),
            Transport::Exec(target) => target.user.as_deref(),
        }
    }

    /// Whether this transport's `ssh` runs share a connection, through [`Transport::shared`].
    pub fn is_shared(&self) -> bool {
        matches!(self, Transport::Ssh(target) if target.control_path.is_some())
    }

    /// Makes the master of this host's shared connection exit, if there is one, so the next
    /// `ssh` opens a fresh connection instead of riding one the host may have dropped without a
    /// word. Used before reconnecting to a host that went away.
    pub async fn stop_shared(&self) {
        if let Transport::Ssh(target) = self {
            target.stop_master().await;
        }
    }

    pub async fn connect(
        &self,
        agents: &AgentSource,
        escalation: Option<&Escalation>,
    ) -> Result<AgentLink, ConnectError> {
        self.connect_for("localhost", agents, escalation).await
    }

    /// Whether a link's bytes cross a pipe and no network: a local host, and a container or a
    /// directory reached through a command of this machine.
    fn over_pipe(&self) -> bool {
        match self {
            Transport::Local => true,
            Transport::Exec(target) => target.kind != "kubectl",
            Transport::Ssh(_) | Transport::Ssm(_) | Transport::Python(_) => false,
        }
    }

    /// [`Transport::connect`] for `host`, the name a local link's `-vvv` lines carry.
    pub async fn connect_for(
        &self,
        host: &str,
        agents: &AgentSource,
        escalation: Option<&Escalation>,
    ) -> Result<AgentLink, ConnectError> {
        let mut link = self.open(host, agents, escalation).await?;
        if self.over_pipe() {
            link.blobs().set_over_pipe();
        }
        Ok(link)
    }

    async fn open(
        &self,
        host: &str,
        agents: &AgentSource,
        escalation: Option<&Escalation>,
    ) -> Result<AgentLink, ConnectError> {
        match self {
            // On Windows a local host is the WSL distribution, reached as an exec target.
            Transport::Local if cfg!(windows) => {
                super::wsl::local_target(host)
                    .connect(agents, escalation)
                    .await
            }
            Transport::Local => {
                let agent = agents
                    .local()
                    .map_err(|e| ConnectError::Unreachable(format!("{e:#}")))?;
                let agent = agent.display().to_string();
                let soft = super::control::started_open_file_limit();
                match escalation {
                    // `su` reads its password from a terminal, so it gets one of its own.
                    Some(e) if e.method == BecomeMethod::Su => {
                        return local_su(host, &agent, e).await;
                    }
                    // `sudo_chdir` to a directory that is not there: the reference's `cd` fails
                    // before `sudo` starts, a task failure with the shell's complaint.
                    Some(e) if e.chdir.as_deref().is_some_and(|d| !Path::new(d).is_dir()) => {
                        return Err(ConnectError::Become(format!(
                            "cd: {}: No such file or directory",
                            e.chdir.as_deref().unwrap_or_default()
                        )));
                    }
                    Some(e) => return local_sudo(host, &agent, e, soft).await,
                    None => {}
                }
                // The agent sets the open file limit the run started with itself, not a hook
                // between fork and exec, which makes the standard library fork on macOS, where a
                // pipe made for one agent can then reach another started at the same moment and
                // keep its link open. Nor a shell in front of it: a host with no `sh`, such as an
                // image built `FROM scratch`, could not start its agent.
                let mut command = Command::new(&agent);
                if let Some(soft) = soft {
                    command.arg("--open-files").arg(soft.to_string());
                }
                if let Some(dir) = agents.local_tmp() {
                    command.arg("--remote-tmp").arg(dir);
                }
                super::trace::local_link(host, &command);
                let child = command
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .kill_on_drop(true)
                    .spawn_alone()
                    .map_err(|e| {
                        ConnectError::Unreachable(format!("starting agent {agent}: {e}"))
                    })?;
                AgentLink::new_with_preamble(child, None)
                    .await
                    .map_err(|e| ConnectError::Unreachable(format!("{e:#}")))
            }
            Transport::Ssh(target) => target.connect(agents, escalation).await,
            Transport::Exec(target) => target.connect(agents, escalation).await,
            Transport::Ssm(target) => target.connect(agents, escalation).await,
            // The driver sends this host's tasks to the helper and never connects it.
            Transport::Python(target) => Err(ConnectError::Unreachable(format!(
                "no agent runs behind the connection '{}': its tasks run in the Python helper",
                target.plugin
            ))),
        }
    }
}
