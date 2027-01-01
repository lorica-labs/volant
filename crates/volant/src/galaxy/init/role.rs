// SPDX-License-Identifier: GPL-3.0-or-later
//! ansible-core's role skeletons, one for each value of `--type`, as its `galaxy/data` holds
//! them. Every one also has the empty `files/` and `templates/` directories.

macro_rules! skeleton {
    ($kind:literal: $($path:literal),+ $(,)?) => {
        &[$((
            $path,
            include_str!(concat!("../skeleton/role/", $kind, "/", $path)),
        )),+]
    };
}

/// The files of the skeleton of `role_type`, if ansible-core has one.
pub(super) fn files(role_type: &str) -> Option<&'static [(&'static str, &'static str)]> {
    let files: &'static [(&'static str, &'static str)] = match role_type {
        "default" => skeleton!("default":
            "README.md",
            "defaults/main.yml.j2",
            "handlers/main.yml.j2",
            "meta/main.yml.j2",
            "tasks/main.yml.j2",
            "tests/inventory",
            "tests/test.yml.j2",
            "vars/main.yml.j2",
        ),
        "container" => skeleton!("container":
            "README.md",
            "defaults/main.yml.j2",
            "handlers/main.yml.j2",
            "meta/container.yml.j2",
            "meta/main.yml.j2",
            "tasks/main.yml.j2",
            "tests/ansible.cfg",
            "tests/inventory",
            "tests/test.yml.j2",
            "vars/main.yml.j2",
        ),
        "apb" => skeleton!("apb":
            "Dockerfile.j2",
            "Makefile.j2",
            "README.md",
            "apb.yml.j2",
            "defaults/main.yml.j2",
            "handlers/main.yml.j2",
            "meta/main.yml.j2",
            "playbooks/deprovision.yml.j2",
            "playbooks/provision.yml.j2",
            "tasks/main.yml.j2",
            "tests/ansible.cfg",
            "tests/inventory",
            "tests/test.yml.j2",
            "vars/main.yml.j2",
        ),
        "network" => skeleton!("network":
            "README.md",
            "cliconf_plugins/example.py.j2",
            "defaults/main.yml.j2",
            "library/example_command.py.j2",
            "library/example_config.py.j2",
            "library/example_facts.py.j2",
            "meta/main.yml.j2",
            "module_utils/example.py.j2",
            "netconf_plugins/example.py.j2",
            "tasks/main.yml.j2",
            "terminal_plugins/example.py.j2",
            "tests/inventory",
            "tests/test.yml.j2",
            "vars/main.yml.j2",
        ),
        _ => return None,
    };
    Some(files)
}
