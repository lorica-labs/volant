// SPDX-License-Identifier: GPL-3.0-or-later
//! The connection variables ansible-core 2.19.12 adds to a task's variables before it reads the
//! task's `when` and arguments, from `PlayContext.update_vars`: `ansible_connection`,
//! `ansible_timeout` and the others of `MAGIC_VARIABLE_MAPPING` that are not about `become`.
//!
//! Each setting takes the first of its names the variables set, or the delegate's variables for a
//! delegated item, else what the command line, `ansible.cfg` and the task's keywords say. Each of
//! its names the task's variables do not set then gets that value, unless it has none. The values
//! stay out of `hostvars` and of `vars`, as there: measured, `'ansible_connection' in vars` is
//! false while `lookup('vars', 'ansible_timeout')` answers. Nor does the connection read them: the
//! reference configures it from the variables as they were.

use crate::tags::TagTree;
use crate::transport::{ConnectionDefaults, ConnectionKeywords};
use crate::value::{Map, Value};
use crate::vars::HostVars;

/// The addresses ansible-core takes for the controller itself (`C.LOCALHOST`).
const LOCALHOST: [&str; 3] = ["127.0.0.1", "localhost", "::1"];

/// The settings in `MAGIC_VARIABLE_MAPPING`'s order, `become` and its kin left out.
const SETTINGS: [(&str, &[&str]); 19] = [
    ("connection", &["ansible_connection"]),
    ("module_compression", &["ansible_module_compression"]),
    ("shell", &["ansible_shell_type"]),
    ("executable", &["ansible_shell_executable"]),
    ("remote_addr", &["ansible_ssh_host", "ansible_host"]),
    ("remote_user", &["ansible_ssh_user", "ansible_user"]),
    ("password", &["ansible_ssh_pass", "ansible_password"]),
    ("port", &["ansible_ssh_port", "ansible_port"]),
    (
        "pipelining",
        &["ansible_ssh_pipelining", "ansible_pipelining"],
    ),
    ("timeout", &["ansible_ssh_timeout", "ansible_timeout"]),
    (
        "private_key_file",
        &["ansible_ssh_private_key_file", "ansible_private_key_file"],
    ),
    ("network_os", &["ansible_network_os"]),
    ("connection_user", &["ansible_connection_user"]),
    ("ssh_executable", &["ansible_ssh_executable"]),
    ("ssh_common_args", &["ansible_ssh_common_args"]),
    ("sftp_extra_args", &["ansible_sftp_extra_args"]),
    ("scp_extra_args", &["ansible_scp_extra_args"]),
    ("ssh_extra_args", &["ansible_ssh_extra_args"]),
    ("ssh_transfer_method", &["ansible_ssh_transfer_method"]),
];

/// A setting's names, its value with the value's tags, and whether a variable set it.
type Chosen = (
    &'static [&'static str],
    Option<(Value, Option<TagTree>)>,
    bool,
);

/// Whether `name` is one [`update_vars`] may add.
pub(crate) fn is_connection_name(name: &str) -> bool {
    SETTINGS.iter().any(|(_, names)| names.contains(&name))
}

/// What the run says for the settings a task's variables leave out.
pub(super) struct Fallbacks<'a> {
    pub defaults: &'a ConnectionDefaults,
    pub keywords: &'a ConnectionKeywords,
    pub pipelining: bool,
}

/// Adds the connection variables to one item's `vars`. `delegate` names the host the item
/// delegates to, whose inventory variables decide in place of the item's own.
pub(super) fn update_vars(vars: &mut HostVars, delegate: Option<&str>, run: &Fallbacks<'_>) {
    let delegated: Option<Map<String, Value>> = delegate.map(|name| {
        vars.hostvars
            .get(name)
            .map(|entry| crate::vars::settled(entry).into_owned())
            .unwrap_or_default()
    });
    let mut chosen: Vec<Chosen> = SETTINGS
        .iter()
        .map(|(setting, names)| {
            let set = match &delegated {
                Some(own) => names
                    .iter()
                    .find_map(|name| own.get(*name).map(|v| (v.clone(), None))),
                None => names.iter().find_map(|name| {
                    crate::vars::host_setting(vars, name)
                        .map(|v| (v.clone(), vars.tree(name).cloned()))
                }),
            };
            let found = set.is_some();
            let set = set.or_else(|| fallback(setting, run, delegate).map(|v| (v, None)));
            (*names, set, found)
        })
        .collect();
    let value_of = |chosen: &[Chosen], at: usize| chosen[at].1.as_ref().map(|(v, _)| v.clone());
    let (connection, remote_addr, remote_user, connection_user) = (0, 4, 5, 12);
    if delegate.is_some() && !chosen[connection].2 {
        let addr = value_of(&chosen, remote_addr);
        let decided = delegated_connection(value_of(&chosen, connection), addr.as_ref(), delegate);
        chosen[connection].1 = Some((decided, None));
    }
    if chosen[connection_user].1.is_none()
        && value_of(&chosen, connection)
            .as_ref()
            .and_then(Value::as_str)
            == Some("local")
    {
        chosen[connection_user].1 = value_of(&chosen, remote_user).map(|v| (v, None));
    }
    for (names, set, _) in chosen {
        let Some((value, tree)) = set.filter(|(v, _)| !v.is_null()) else {
            continue;
        };
        for name in names {
            if vars.get(name).is_none() {
                vars.insert_tagged((*name).to_string(), value.clone(), tree.clone());
                super::vars::apart_from_vars(vars, name);
                super::vars::listed_under(vars, crate::template::TEMPLATES_ONLY, name);
            }
        }
    }
}

/// The names of [`SETTINGS`] an action plugin still reads: `C.COMMON_CONNECTION_VARS` without the
/// password, which ansible-core keeps out.
const IN_ACTION: [&str; 10] = [
    "ansible_connection",
    "ansible_host",
    "ansible_module_compression",
    "ansible_pipelining",
    "ansible_port",
    "ansible_private_key_file",
    "ansible_shell_executable",
    "ansible_shell_type",
    "ansible_timeout",
    "ansible_user",
];

impl super::Item {
    /// The variables the item's action reads, which are not those its arguments and keywords were
    /// rendered with: a file `template` renders, `debug: var`, `assert`, and the conditions on the
    /// result. Measured on ansible-core 2.22.1, the names [`update_vars`] added are not among
    /// them: the connection adds its own (`ConnectionBase.update_vars`), which are [`IN_ACTION`].
    /// A name the user set stays.
    pub(in crate::executor) fn action_vars(&self) -> &HostVars {
        self.action_vars.get_or_init(|| for_action(&self.vars))
    }
}

/// The shell ansible-core's own connection `name` loads. `None` for any other, a collection's for
/// one: its plugin picks the shell, so the helper names it once it loaded the connection.
fn shell_of(name: &str) -> Option<&'static str> {
    let short = name
        .strip_prefix("ansible.builtin.")
        .or_else(|| name.strip_prefix("ansible.legacy."))
        .unwrap_or(name);
    match short {
        "ssh" | "local" | "paramiko_ssh" => Some("sh"),
        "winrm" => Some("cmd"),
        "psrp" => Some("powershell"),
        _ => None,
    }
}

pub(super) fn for_action(vars: &HostVars) -> HostVars {
    let mut vars = vars.clone();
    let Some(Value::Array(added)) = vars.get(crate::template::TEMPLATES_ONLY).cloned() else {
        return vars;
    };
    for name in added.iter().filter_map(Value::as_str) {
        if !IN_ACTION.contains(&name) {
            vars.map.remove(name);
        }
    }
    // A setting of the host, else what `update_vars` put there for the play or the delegate.
    let put = |name: &str| {
        let ours = added.iter().any(|n| n.as_str() == Some(name));
        ours.then(|| vars.get(name)).flatten()
    };
    let shell = crate::vars::host_setting(&vars, "ansible_shell_type");
    if shell.or_else(|| put("ansible_shell_type")).is_none() {
        let connection = crate::vars::host_setting(&vars, "ansible_connection")
            .or_else(|| put("ansible_connection"))
            .and_then(Value::as_str);
        let Some(shell) = connection.and_then(shell_of) else {
            return vars;
        };
        vars.insert("ansible_shell_type".into(), Value::from(shell));
        super::vars::apart_from_vars(&mut vars, "ansible_shell_type");
        let list = crate::template::TEMPLATES_ONLY;
        super::vars::listed_under(&mut vars, list, "ansible_shell_type");
    }
    vars
}

/// A setting's value when no variable sets it: the task's keyword, the command line,
/// `ansible.cfg`, ansible-core's default. A delegate with no address of its own is reached at its
/// name, and with no user of its own as the task's user.
fn fallback(setting: &str, run: &Fallbacks<'_>, delegate: Option<&str>) -> Option<Value> {
    let defaults = run.defaults;
    match setting {
        "connection" => Some(Value::from(
            run.keywords
                .connection
                .as_deref()
                .or(defaults.connection.as_deref())
                .unwrap_or("ssh"),
        )),
        "module_compression" => Some(Value::from("ZIP_DEFLATED")),
        "executable" => Some(Value::from(
            defaults
                .plugins
                .chroot
                .executable
                .as_deref()
                .unwrap_or("/bin/sh"),
        )),
        "remote_addr" => delegate.map(Value::from),
        "remote_user" => run
            .keywords
            .user
            .as_deref()
            .or(defaults.remote_user.as_deref())
            .map(Value::from),
        "password" => crate::askpass::run_password().map(Value::from),
        "port" => defaults.plugins.paramiko.defaults_port.map(Value::from),
        "pipelining" => Some(Value::Bool(run.pipelining)),
        "timeout" => Some(Value::from(defaults.connect_timeout.as_secs())),
        "private_key_file" => defaults
            .private_key
            .as_ref()
            .map(|key| Value::from(key.display().to_string())),
        _ => None,
    }
}

/// The connection of a delegated item whose delegate names none: measured on ansible-core
/// 2.19.12, a delegate that is the controller, by address and by name, connects locally, and a
/// `local` connection does not carry over to a delegate that is not.
fn delegated_connection(
    chosen: Option<Value>,
    remote_addr: Option<&Value>,
    delegate: Option<&str>,
) -> Value {
    let local = |v: Option<&str>| v.is_some_and(|v| LOCALHOST.contains(&v));
    let addr_local = local(remote_addr.and_then(Value::as_str));
    let name_local = local(delegate);
    match chosen {
        _ if addr_local && name_local => Value::from("local"),
        Some(Value::String(c)) if c.as_str() == "local" => Value::from("ssh"),
        Some(other) => other,
        None => Value::from("ssh"),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::transport::{ConnectionKeywords, Transport};
    use crate::value::Value;
    use crate::vars::HostVars;

    /// The shell each connection of ansible-core loads, by every name of it, and none for a
    /// connection that picks its own. A shell the user set stays.
    #[rstest::rstest]
    #[case::short("winrm", None, Some("cmd"))]
    #[case::builtin("ansible.builtin.winrm", None, Some("cmd"))]
    #[case::legacy("ansible.legacy.psrp", None, Some("powershell"))]
    #[case::ssh("ansible.builtin.ssh", None, Some("sh"))]
    #[case::collection("acme.tools.winrm", None, None)]
    #[case::set("acme.tools.winrm", Some("cmd"), Some("cmd"))]
    fn an_action_reads_the_shell_its_connection_loads(
        #[case] connection: &str,
        #[case] set: Option<&str>,
        #[case] read: Option<&str>,
    ) {
        let mut vars = HostVars::default();
        vars.insert("ansible_connection".into(), Value::from(connection));
        if let Some(shell) = set {
            vars.insert("ansible_shell_type".into(), Value::from(shell));
        }
        let run = super::Fallbacks {
            defaults: &crate::testing::defaults(),
            keywords: &ConnectionKeywords::default(),
            pipelining: false,
        };
        super::update_vars(&mut vars, None, &run);
        let seen = super::for_action(&vars);
        let shell = seen.get("ansible_shell_type").and_then(Value::as_str);
        assert_eq!(shell, read);
        // Only the user's is sent: the helper names the one its connection loaded.
        let sent = crate::action_plugins::bridged::task_vars_of(&seen);
        let sent = sent.get("ansible_shell_type").and_then(Value::as_str);
        assert_eq!(sent, set);
    }

    /// Measured on ansible-core 2.19.12: `[paramiko_connection] timeout = 2` keeps a paramiko
    /// connection's timeout at 2 although the task's templates read `ansible_ssh_timeout` as 10.
    #[test]
    fn the_connection_is_configured_without_the_variables_added_for_templates() {
        let mut defaults = crate::testing::defaults();
        defaults.connect_timeout = Duration::from_secs(10);
        defaults.plugins.paramiko.timeout = Some(Duration::from_secs(2));
        let keywords = ConnectionKeywords::default();
        let mut vars = HostVars::default();
        vars.insert("ansible_connection".into(), Value::from("paramiko_ssh"));
        let run = super::Fallbacks {
            defaults: &defaults,
            keywords: &keywords,
            pipelining: false,
        };
        super::update_vars(&mut vars, None, &run);
        assert_eq!(vars.get("ansible_ssh_timeout"), Some(&Value::from(10)));
        let Ok(Transport::Ssh(target)) = Transport::for_task("h", &vars, &defaults, &keywords)
        else {
            panic!("a paramiko host connects over ssh");
        };
        assert_eq!(target.connect_timeout, Duration::from_secs(2));
    }
}
