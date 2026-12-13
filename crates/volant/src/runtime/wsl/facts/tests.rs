// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const RUNTIME: &str = "/home/u/.local/share/volant/runtime";

fn stat(found: &str, len: u64, mtime_ns: i128) -> Stat {
    Stat {
        found: found.to_string(),
        real: found.to_string(),
        len,
        mtime_ns,
        script: false,
    }
}

#[test]
fn the_answer_names_the_directory_the_distribution_and_the_runtime() {
    let said = format!(
        "{RUNTIME}\nDebian\n{RUNTIME}/cp\n[\"/a/__init__.py\", [[\"{RUNTIME}/cp/python/bin/python3\", \
         \"/usr/bin/python3.13\", 10, 20, false], [\"{RUNTIME}/cp/RUNTIME.json\", \
         \"{RUNTIME}/cp/RUNTIME.json\", 3, 4, false]]]"
    );
    let facts = Facts::parse("cp", &said).unwrap();
    assert_eq!(facts.root, RUNTIME);
    assert_eq!(facts.distro.as_deref(), Some("Debian"));
    let python = facts.python().unwrap();
    assert_eq!(python, format!("{RUNTIME}/cp/python/bin/python3"));
    let found = facts.stat(&python).unwrap();
    assert_eq!(
        (found.real.as_str(), found.len, found.mtime_ns),
        ("/usr/bin/python3.13", 10, 20)
    );
    let runtime = facts.runtime.unwrap();
    assert_eq!(runtime.ansible.as_deref(), Some("/a/__init__.py"));
    assert_eq!(runtime.stats.len(), 2);

    let bare = Facts::parse("cp", &format!("{RUNTIME}\n\n")).unwrap();
    assert_eq!((bare.distro, bare.runtime), (None, None));
    let failed = Facts::parse(
        "cp",
        &format!("{RUNTIME}\nDebian\n{RUNTIME}/cp\n[null, []]"),
    )
    .unwrap();
    assert_eq!(failed.runtime.unwrap().ansible, None);
    // An interpreter that cannot start leaves the directory and the distribution standing.
    let broken = Facts::parse("cp", &format!("{RUNTIME}\nDebian\n{RUNTIME}/cp")).unwrap();
    assert_eq!(broken.root, RUNTIME);
    let runtime = broken.runtime.unwrap();
    assert_eq!((runtime.ansible, runtime.stats.len()), (None, 0));
}

#[test]
fn kept_facts_stand_only_while_every_file_is_as_it_was() {
    let kept = [stat("/p", 1, 2), stat("/r", 3, 4)];
    let now = |len: u64| [Some(stat("/p", 1, 2)), Some(stat("/r", len, 4))];
    assert!(same(&kept, &now(3)));
    assert!(!same(&kept, &now(5)));
    assert!(!same(&kept, &[Some(stat("/p", 1, 2)), None]));
    assert!(!same(&kept, &[]));
}

/// Facts kept by an earlier run are vouched for in the one start of `wsl.exe` that checks the
/// union's sources, and dropped when a file they hold changed, the entry then refused.
#[cfg(windows)]
#[test]
fn kept_facts_ride_on_the_start_that_checks_the_union() {
    use crate::union_cache::{Source, unchanged};
    let python = crate::testing::python3().expect("an interpreter of 3.11 or later");
    let found = crate::python::crossing::stat(&python, &["/etc/os-release", "/bin/sh"])
        .expect("the interpreter answers");
    let [Some(source), Some(shell)] = found.as_slice() else {
        panic!("{found:?}");
    };
    let sources = [Source {
        path: source.found.clone().into(),
        len: source.len,
        mtime_ns: source.mtime_ns,
    }];
    let facts = |len: u64| Facts {
        id: "cp".into(),
        root: RUNTIME.into(),
        distro: Some("Debian".into()),
        runtime: Some(Runtime {
            dir: format!("{RUNTIME}/cp"),
            ansible: Some(String::new()),
            stats: vec![Stat {
                len,
                ..shell.clone()
            }],
        }),
    };
    let starts = || crate::wsl::STARTS.with(std::cell::Cell::get);

    hold(facts(shell.len), false);
    let before = starts();
    assert!(unchanged(&sources, python.as_ref()));
    assert_eq!(starts() - before, 1);
    assert!(unvouched().is_empty(), "vouched for");
    assert_eq!(held_distro().as_deref(), Some("Debian"));

    hold(facts(shell.len + 1), false);
    let before = starts();
    assert!(
        !unchanged(&sources, python.as_ref()),
        "the key was taken from them"
    );
    assert_eq!(starts() - before, 1);
    assert_eq!(held_distro(), None, "dropped");
}
