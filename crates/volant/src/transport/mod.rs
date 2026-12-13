// SPDX-License-Identifier: GPL-3.0-or-later
//! How the controller reaches a host. Every transport ends up as a process whose stdin and
//! stdout carry protocol frames: the agent itself for `local`, an `ssh` running the agent
//! remotely for `ssh`.

mod agent_dir;
mod bootstrap;
mod buildah;
mod choose;
mod chroot;
mod control;
pub(crate) use control::started_open_file_limit;
mod copy;
mod defaults;
mod docker;
mod escalation;
mod exec;
mod fused;
#[cfg(windows)]
mod keeper;
mod kubectl;
mod login;
mod lxd;
mod names;
mod paramiko;
mod podman;
mod reach;
mod resolve;
mod session;
mod shell;
mod ssh;
mod ssm;
mod tar;
pub mod trace;
mod wsl;

pub use bootstrap::{space_needed_kib, triple_for};
pub use chroot::ChrootSettings;
pub use control::{control_dir, raise_open_file_limit};
pub use copy::{CopyInto, Feed};
pub use defaults::{
    BecomeMethod, ConnectError, ConnectionDefaults, ConnectionFailsTask, ConnectionKeywords,
    Escalation, EscalationProgram, HostOwn, INCORRECT_SU_PASSWORD, INCORRECT_SUDO_PASSWORD,
    MISSING_SUDO_PASSWORD, PythonTarget, SU_PREMATURE_END, Secret, SshTarget, Transport,
    plugin_load_warning, refused_escalation,
};
pub use docker::{DockerSettings, PluginSettings};
pub use exec::{ExecTarget, KeptFile, Lines};
#[cfg(windows)]
pub(crate) use keeper::Lent;
#[cfg(windows)]
pub use keeper::serve_if_asked as serve_keeper_if_asked;
pub use login::login_name;
#[cfg(test)]
pub(crate) use names::all as connection_variables;
pub(crate) use names::{first_set, secret_text};
pub use paramiko::ParamikoSettings;
pub use podman::PodmanSettings;
pub use resolve::{ConnectionNames, Resolution, ResolveConnection};
pub(crate) use shell::validate_remote_tmp;
pub use ssm::SsmTarget;
pub(crate) use trace::shell_quote;
pub use wsl::check_local_agent;

/// `transport`, unless the task escalates with `runas` over a link the agent runs on: ansible-core
/// applies that method inside its `winrm` and `psrp` plugins, so only the helper escalates with it.
pub fn runas_over(
    transport: Transport,
    escalation: Option<&Escalation>,
) -> anyhow::Result<Transport> {
    match escalation {
        Some(e)
            if e.method == BecomeMethod::Runas && !matches!(transport, Transport::Python(_)) =>
        {
            Err(ConnectionFailsTask::refused(
                "become_method 'runas' runs only over the winrm and psrp connections",
            )
            .into())
        }
        _ => Ok(transport),
    }
}

#[cfg(test)]
mod tests;
