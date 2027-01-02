// SPDX-License-Identifier: GPL-3.0-or-later
//! Every integration test, in one binary: one link of the library instead of one per file.

// Each file declares the shared helpers it uses (`#[path = "common/..."]`), with the dead-code
// expectations that fit its own use, as it did when it was a binary of its own.
#![allow(clippy::duplicate_mod)]

mod adhoc_cli;
mod agent_frames;
mod aggregate_cli;
mod ask_pass;
mod askpass;
mod askpass_windows;
mod aws_ssm_e2e;
mod buildah_e2e;
mod check_cli;
mod chroot_e2e;
mod compat_record;
mod console_pull;
mod corpus;
mod doc;
mod docker_e2e;
mod exec_transport;
mod facts;
mod fetch_dest;
mod galaxy_golden;
mod galaxy_ignore_certs;
mod galaxy_role_requirements;
mod host_named_paths;
mod inventory_cli;
mod inventory_golden;
mod kubectl_e2e;
mod linked_dir;
mod local_transport;
mod local_wsl;
mod lock_cli;
mod loop_memory;
mod lxd_e2e;
mod module_deprecations;
mod network_cli;
mod owned_cli;
mod parity;
mod persistent_cli;
mod play_hosts;
mod playbook_cli;
mod podman_e2e;
mod reference;
mod reference_modules;
mod shadow_golden;
mod shadow_replay;
mod shims;
mod ssh_e2e;
mod ssh_windows_e2e;
mod tools_cli;
mod vault_cli;
mod version;
mod windows_hosts;

/// With `autotests = false`, a file left out of the list above would never compile or run.
#[test]
fn every_test_file_is_declared_here() {
    let root = include_str!("integration.rs");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if let Some(module) = name.strip_suffix(".rs").filter(|m| *m != "integration") {
            assert!(
                root.contains(&format!("\nmod {module};\n")),
                "tests/{name} is not declared in tests/integration.rs"
            );
        }
    }
}
