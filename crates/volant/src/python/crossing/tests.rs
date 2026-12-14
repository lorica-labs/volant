// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::python::builder::{BOOTSTRAP, exchange, helper_args};
use crate::python::types::HELPER;

#[test]
fn a_wsl_interpreter_names_its_distribution() {
    assert_eq!(
        interpreter("wsl:Debian:/usr/bin/python3"),
        (Some("Debian".to_string()), "/usr/bin/python3")
    );
    assert_eq!(interpreter("/usr/bin/python3").1, "/usr/bin/python3");
    assert_eq!(interpreter("python3").1, "python3");
}

/// The helper's command line holds the bootstrap and never the helper's source, whose 62 KB are
/// over the 32,767 characters a Windows command line may have.
#[test]
fn the_helper_command_line_stays_short() {
    let args = helper_args();
    let total: usize = args.iter().map(|arg| arg.len()).sum();
    assert!(total < 512, "{total} bytes: {args:?}");
    assert!(HELPER.len() > 32_767, "the source fits a command line now");
    assert!(args.iter().all(|arg| !arg.contains("def main")), "{args:?}");
    assert_eq!(args[2], BOOTSTRAP);
}

#[test]
fn controller_paths_reach_the_helper_by_the_rules_of_wsl() {
    assert_eq!(
        linux_form(r"C:\work\my project\roles\web"),
        "/mnt/c/work/my project/roles/web"
    );
    assert_eq!(linux_form(r"roles\web"), "roles/web");
    assert_eq!(linux_form("/home/me/library"), "/home/me/library");
    assert!(is_windows_absolute(r"C:\x") && is_windows_absolute("d:/x"));
    assert!(is_windows_absolute(r"\\server\share"));
    assert!(!is_windows_absolute("C:x") && !is_windows_absolute("/x") && !is_windows_absolute("x"));
}

#[test]
fn a_list_of_windows_paths_becomes_a_list_of_linux_paths() {
    assert_eq!(
        env_value(r"C:\collections;D:\more collections\"),
        "/mnt/c/collections:/mnt/d/more collections/"
    );
    assert_eq!(env_value(r"C:\work\ansible.cfg"), "/mnt/c/work/ansible.cfg");
    for kept in ["yaml", "/home/me/a:/home/me/b", r"yes;C:\x", ""] {
        assert_eq!(env_value(kept), kept);
    }
}

#[test]
fn only_the_variables_that_hold_controller_paths_are_translated() {
    let mut vars = crate::value::json!({
        "playbook_dir": r"C:\work",
        "ansible_search_path": [r"C:\work\roles\web", r"C:\work"],
        "_volant_search_path": [r"C:\work"],
        "win_path": r"C:\Windows",
    });
    linux_vars(vars.as_object_mut().unwrap());
    assert_eq!(
        vars,
        crate::value::json!({
            "playbook_dir": "/mnt/c/work",
            "ansible_search_path": ["/mnt/c/work/roles/web", "/mnt/c/work"],
            "_volant_search_path": ["/mnt/c/work"],
            "win_path": r"C:\Windows",
        })
    );
}

/// The files a union was built from come back as the helper names them, Linux paths, and are
/// read again under the same interpreter: never through the `\\wsl.localhost` share.
#[test]
fn a_traced_list_keeps_the_paths_the_helper_read() {
    let answer = crate::value::json!({
        "zip_b64": "UEsD",
        "modules": {"ping": {"module_fqn": "ansible.modules.ping", "profile": "legacy",
            "rlimit_nofile": 0, "extensions": {}}},
        "sources": [
            {"path": "/home/me/.local/share/volant/runtime/x/basic.py", "len": 1, "mtime_ns": 2},
            {"path": "/mnt/c/work/library/mine.py", "len": 3, "mtime_ns": 4},
        ],
        "interpreter": "/home/me/.local/share/volant/runtime/x/python/bin/python3.13",
    })
    .to_string();
    let mut framed = Vec::new();
    volant_protocol::frame::write_frame(&mut framed, answer.as_bytes()).unwrap();
    let (_, traced) = exchange(Vec::new(), std::io::Cursor::new(framed), &["ping".into()]).unwrap();
    let traced = traced.expect("every source named");
    let paths: Vec<_> = traced
        .sources
        .iter()
        .map(|s| s.path.to_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        [
            "/home/me/.local/share/volant/runtime/x/basic.py",
            "/mnt/c/work/library/mine.py"
        ]
    );
}

/// The interpreter reads each file's size and mtime as the helper's `os.stat` does, a missing
/// file is `None`, and a bare name is found on the `PATH` where it runs.
#[test]
fn the_interpreter_stats_the_files_it_was_asked_about() {
    if !crate::testing::needs_linux() {
        return;
    }
    let tmp = crate::testing::scratch();
    let file = crate::testing::write(tmp.path(), "basic.py", "print()\n");
    let here = crate::union_cache::Source::now(&file).unwrap();
    let file = path_in(file.to_str().unwrap());
    let missing = path_in(tmp.path().join("missing.py").to_str().unwrap());
    let Some(python) = crate::testing::python3() else {
        return;
    };
    let found = stat(&python, &[&file, &missing, "python3"]).expect("python3 answers");
    let first = found[0].as_ref().expect("the file is there");
    assert_eq!((first.len, first.mtime_ns), (here.len, here.mtime_ns));
    assert!(!first.script);
    assert_eq!(found[1], None);
    let python3 = found[2].as_ref().expect("python3 is on PATH");
    assert!(python3.found.starts_with('/'), "{python3:?}");
}

/// On Windows the helper runs as `wsl.exe -e <python> -P -c <bootstrap>`, and what ansible-core
/// reads from its environment is translated, a list entry by entry.
#[cfg(windows)]
#[test]
fn on_windows_the_helper_starts_in_wsl_with_its_paths_translated() {
    let command = command(
        "wsl:Debian:/usr/bin/python3",
        &helper_args(),
        &[
            ("ANSIBLE_COLLECTIONS_PATH", r"C:\a;C:\b c"),
            ("ANSIBLE_CONFIG", r"C:\work\ansible.cfg"),
        ],
    );
    assert_eq!(command.get_program(), "wsl.exe");
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args,
        [
            "-d",
            "Debian",
            "-e",
            "/usr/bin/python3",
            "-P",
            "-c",
            BOOTSTRAP
        ]
    );
    let env: std::collections::BTreeMap<_, _> = command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?, value?.to_str()?)))
        .collect();
    assert_eq!(env["ANSIBLE_COLLECTIONS_PATH"], "/mnt/c/a:/mnt/c/b c");
    assert_eq!(env["ANSIBLE_CONFIG"], "/mnt/c/work/ansible.cfg");
    let shared: Vec<_> = env["WSLENV"].split(':').collect();
    assert!(shared.contains(&"ANSIBLE_COLLECTIONS_PATH"), "{shared:?}");
    assert!(shared.contains(&"ANSIBLE_CONFIG"), "{shared:?}");
    assert_eq!(
        paths_in(&[PathBuf::from(r"C:\work\roles\web")]),
        ["/mnt/c/work/roles/web"]
    );
    assert_eq!(
        path_out("/mnt/c/work/x.txt"),
        std::path::Path::new(r"C:\work\x.txt")
    );
}

/// A union build and a filter call through a real helper, under `VOLANT_TEST_PYTHON` (on
/// Windows, an interpreter in WSL): the trace it reports reads back unchanged.
#[test]
#[ignore = "needs ansible-core 2.19.12 under VOLANT_TEST_PYTHON"]
fn a_real_helper_builds_a_union_and_runs_a_filter() {
    use crate::bridge::{Bridge, PluginKind};
    let python = crate::testing::python3().expect("an interpreter of 3.11 or later");
    let started = std::time::Instant::now();
    let mut builder = crate::python::PythonBuilder::under(&python).expect("the helper starts");
    let (union, traced) = builder.union(&["ping".into()]).expect("ping builds");
    eprintln!("start and build: {:?}", started.elapsed());
    assert!(!union.zip_b64.is_empty());
    let traced = traced.expect("every source named");
    let paths: Vec<&str> = traced
        .sources
        .iter()
        .map(|s| s.path.to_str().unwrap())
        .collect();
    assert!(paths.iter().all(|p| p.starts_with('/')), "{paths:?}");
    let now = stat(&python, &paths).expect("the interpreter answers");
    for (source, now) in traced.sources.iter().zip(now) {
        let now = now.expect("still there");
        assert_eq!((now.len, now.mtime_ns), (source.len, source.mtime_ns));
    }
    let bridge = Bridge::under(PathBuf::from(&python), Vec::new());
    let value = bridge
        .call(
            PluginKind::Filter,
            "ansible.builtin.regex_replace",
            &[
                crate::value::json!("abc"),
                crate::value::json!("b"),
                crate::value::json!("x"),
            ],
            &Map::new(),
            None,
        )
        .expect("the filter runs");
    assert_eq!(value, crate::value::json!("axc"));
}
