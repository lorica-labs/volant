// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rstest::rstest;

fn words(command: &Command) -> Vec<String> {
    command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The tool name, `sys.argv[0]` and the arguments follow the program text, untouched.
#[rstest]
#[case(false, &["-P", "-c"])]
#[case(true, &["-I", "-P", "-c"])]
fn the_arguments_reach_the_tool_unchanged(#[case] managed: bool, #[case] head: &[&str]) {
    let args = [OsString::from("-h"), OsString::from("--no-such")];
    let built = command("/py", managed, "doc", Path::new("/bin/ansible-doc"), &args);
    let got = words(&built);
    let at = got.iter().position(|word| word == head[0]).unwrap();
    assert_eq!(got[at..at + head.len()], *head);
    assert_eq!(
        got[at + head.len() + 1..],
        ["doc", "/bin/ansible-doc", "-h", "--no-such"]
    );
}

#[rstest]
#[case("ANSIBLE_CONFIG", true)]
#[case("TERM", true)]
#[case("PAGER", true)]
#[case("PYTHONPATH", false)]
#[case("PYTHONHOME", false)]
#[case("PIP_INDEX_URL", false)]
fn only_what_changes_the_interpreter_is_dropped(#[case] name: &str, #[case] kept: bool) {
    assert_eq!(forwarded(OsStr::new(name)), kept);
}

/// The managed child keeps the user's settings and sets the runtime's own; any other interpreter gets no change at all.
#[cfg(unix)]
#[test]
fn only_the_managed_child_gets_the_runtime_environment() {
    let built = command("/py", true, "doc", Path::new("/x"), &[]);
    let env: std::collections::BTreeMap<_, _> = built.get_envs().collect();
    assert_eq!(env[OsStr::new("PYTHONNOUSERSITE")], Some(OsStr::new("1")));
    let own = command("/py", false, "doc", Path::new("/x"), &[]);
    assert_eq!(own.get_envs().count(), 0);
}

/// On Windows the tool runs in WSL, where its location and the Windows paths it is given are
/// read through `/mnt`, and the collections path goes with it.
#[cfg(windows)]
#[test]
fn a_windows_controller_starts_the_tool_in_wsl() {
    let args = [OsString::from(r"C:\work\ansible.cfg"), OsString::from("-v")];
    let built = in_wsl(
        "/py",
        true,
        "config",
        Path::new(r"C:\bin\volant.exe"),
        &args,
        r"C:\cols",
    );
    assert_eq!(built.get_program(), "wsl.exe");
    let got = words(&built);
    assert!(
        got.ends_with(
            &[
                "config",
                "/mnt/c/bin/volant.exe",
                "/mnt/c/work/ansible.cfg",
                "-v"
            ]
            .map(str::to_string)
        ),
        "{got:?}"
    );
    let env: std::collections::BTreeMap<_, _> = built.get_envs().collect();
    assert_eq!(
        env[OsStr::new("ANSIBLE_COLLECTIONS_PATH")],
        Some(OsStr::new("/mnt/c/cols"))
    );
}
