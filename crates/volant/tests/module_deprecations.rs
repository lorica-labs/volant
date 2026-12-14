// SPDX-License-Identifier: GPL-3.0-or-later
//! The deprecation of a module a collection routes away, printed on every run as the reference
//! prints it, the run that finds the payload in its cache too.

#[path = "common/python.rs"]
mod python;

#[test]
fn a_deprecated_module_is_announced_on_every_run() {
    let Some(python) = python::reference_python() else {
        return;
    };
    let work = std::env::temp_dir().join(format!("volant-deprecated-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let meta = work.join("collections/ansible_collections/acme/old/meta");
    std::fs::create_dir_all(&meta).expect("the collection is writable");
    std::fs::write(
        meta.join("runtime.yml"),
        "plugin_routing:\n  modules:\n    gone:\n      redirect: ansible.builtin.ping\n      \
         deprecation:\n        removal_version: 2.0.0\n        warning_text: Use ping.\n",
    )
    .expect("the routing is written");
    std::fs::write(
        work.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - acme.old.gone:\n",
    )
    .expect("the play is written");
    let line = "[DEPRECATION WARNING]: acme.old.gone has been deprecated. Use ping.";
    for run in ["built", "cached"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_volant"))
            .args(["playbook", "-i", "localhost,", "-c", "local"])
            .arg(work.join("play.yml"))
            .env("VOLANT_PYTHON", &python)
            .env("VOLANT_RUNTIME", "system")
            .env("NO_COLOR", "1")
            .env("XDG_CACHE_HOME", work.join("cache"))
            .env("ANSIBLE_COLLECTIONS_PATH", work.join("collections"))
            .output()
            .expect("volant runs");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{run}: {stderr}");
        assert_eq!(stderr.matches(line).count(), 1, "{run}: {stderr}");
    }
    let _ = std::fs::remove_dir_all(&work);
}
