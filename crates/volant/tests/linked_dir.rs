// SPDX-License-Identifier: GPL-3.0-or-later
//! A playbook run through a linked directory. Measured on ansible-core 2.19.12: `playbook_dir`,
//! the task banner of a role named from it and the `Origin:` of a duplicate key keep the link's
//! path, and `role_path` is the role's real directory.

#![cfg(unix)]

#[test]
fn a_playbook_run_through_a_link_keeps_the_links_path() {
    let work = std::env::temp_dir().join(format!("volant-linked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let real = work.join("real");
    std::fs::create_dir_all(real.join("own/tasks")).expect("the project is writable");
    std::os::unix::fs::symlink(&real, work.join("link")).expect("the link is made");
    std::fs::write(
        real.join("own/tasks/main.yml"),
        "- debug: {msg: \"role_path={{ role_path }}\"}\n",
    )
    .expect("the role is written");
    std::fs::write(
        real.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  roles:\n    - role: \"{{ playbook_dir }}/own\"\n  \
         tasks:\n    - debug: {msg: \"playbook_dir={{ playbook_dir }}\", msg: again}\n    \
         - debug: {msg: \"playbook_dir={{ playbook_dir }}\"}\n",
    )
    .expect("the play is written");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_volant"))
        .args(["playbook", "-i", "localhost,", "-c", "local"])
        .arg(work.join("link/play.yml"))
        .env("NO_COLOR", "1")
        .output()
        .expect("volant runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    let (link, real) = (work.join("link"), work.join("real"));
    let (link, real) = (link.display(), real.canonicalize().unwrap());
    for line in [
        format!("TASK [{link}/own : debug]"),
        format!("\"msg\": \"role_path={}/own\"", real.display()),
        format!("\"msg\": \"playbook_dir={link}\""),
    ] {
        assert!(stdout.contains(&line), "{line} in\n{stdout}");
    }
    let origin = format!("Origin: {link}/play.yml:6:");
    assert!(stderr.contains(&origin), "{origin} in\n{stderr}");
    let _ = std::fs::remove_dir_all(&work);
}
