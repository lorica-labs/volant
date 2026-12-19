// SPDX-License-Identifier: GPL-3.0-or-later
use super::fetch::{extract, fetch, fetch_with, sha256_of};
use super::manifest::{EXTRAS, Manifest};
use super::*;
use crate::testing::scratch;

use rstest::rstest;
use std::fs;

#[rstest]
#[case::glibc_linux("linux", "x86_64", false, Ok("x86_64-unknown-linux-gnu"))]
#[case::musl_linux("linux", "aarch64", true, Ok("aarch64-unknown-linux-musl"))]
#[case::macos_ignores_libc("macos", "aarch64", true, Ok("aarch64-apple-darwin"))]
#[case::other_arch("linux", "riscv64", false, Err("not supported on linux riscv64"))]
#[case::other_os("windows", "x86_64", false, Err("not supported on windows x86_64"))]
fn the_triple_follows_the_host(
    #[case] os: &str,
    #[case] arch: &str,
    #[case] musl: bool,
    #[case] expected: Result<&str, &str>,
) {
    match (triple(os, arch, || musl), expected) {
        (Ok(triple), Ok(expected)) => assert_eq!(triple, expected),
        (Err(e), Err(expected)) => assert!(e.contains(expected) && e.contains(INSTEAD), "{e}"),
        (got, expected) => panic!("got {got:?}, expected {expected:?}"),
    }
}

#[rstest]
#[case::glibc("ldd (Ubuntu GLIBC 2.39-0ubuntu8) 2.39", true, false)]
#[case::other_glibc_wording("ldd (GNU libc) 2.40", true, false)]
#[case::musl("musl libc (x86_64)\nVersion 1.2.5", false, true)]
#[case::no_ldd_musl_loader("", true, true)]
#[case::no_ldd_no_loader("", false, false)]
fn the_libc_is_read_from_ldd_then_the_loader(
    #[case] ldd: &str,
    #[case] loader: bool,
    #[case] musl: bool,
) {
    let ldd = Some(ldd).filter(|text| !text.is_empty());
    assert_eq!(is_musl(ldd, loader), musl);
}

/// The built-in manifest pins the six triples, each with ansible-core and the host's among them,
/// and its id reads the same from the top-level keys alone.
#[test]
fn the_pinned_manifest_covers_every_triple() {
    let manifest = Manifest::pinned().unwrap();
    assert_eq!(Manifest::pinned_id().unwrap(), manifest.id());
    for triple in [
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
    ] {
        let platform = manifest.platform(triple).unwrap();
        let archive = format!(
            "cpython-{}%2B{}-{triple}-",
            manifest.python, manifest.python_release
        );
        assert!(
            platform.python.url.contains(&archive),
            "{}",
            platform.python.url
        );
        assert!(platform.wheels.len() > 1, "{triple} pins no dependency");
        // Every set on every platform, none repeating a base wheel.
        for (name, _) in EXTRAS {
            let set = &platform.extras[name];
            assert!(!set.is_empty(), "{triple} pins nothing for {name}");
            for wheel in set {
                assert!(
                    !platform.wheels.iter().any(|base| base.name == wheel.name),
                    "{triple}: {name} repeats {}",
                    wheel.name
                );
            }
        }
        let names: Vec<&str> = platform.extras["windows"]
            .iter()
            .map(|wheel| wheel.name.as_str())
            .collect();
        assert!(
            names.contains(&"pywinrm") && names.contains(&"pypsrp"),
            "{names:?}"
        );
    }
    assert_eq!(manifest.ansible_core, "2.22.1");
    // On Windows the host is the WSL distribution.
    if crate::testing::needs_linux() {
        manifest.platform(&host_triple().unwrap()).unwrap();
    }
}

fn manifest(edit: (&str, &str)) -> String {
    let text = r#"
python = "3.13.16"
python-release = "20261013"
ansible-core = "2.19.12"

[platform.x86_64-unknown-linux-gnu.python]
url = "https://example.invalid/python.tar.gz"
sha256 = "PYTHON_HASH"

[[platform.x86_64-unknown-linux-gnu.wheel]]
name = "ansible-core"
version = "2.19.12"
url = "https://example.invalid/ansible_core.whl"
sha256 = "WHEEL_HASH"
"#;
    text.replacen(edit.0, edit.1, 1)
        .replace("PYTHON_HASH", &"a".repeat(64))
        .replace("WHEEL_HASH", &"b".repeat(64))
}

#[rstest]
#[case::not_toml(("[platform", "[[platform"), "TOML parse error")]
#[case::no_version(("ansible-core = ", "core = "), "ansible-core is missing")]
#[case::no_python(("[platform.", "[other."), "python is missing or not a table")]
#[case::no_wheel(("[[platform.x86_64-unknown-linux-gnu.wheel]]", "[[other]]"), "wheel is missing")]
#[case::plain_http(("https://example.invalid/python", "http://example.invalid/python"), "python.url is not an https URL")]
#[case::no_filename(("ansible_core.whl", ""), "wheel[0].url: https://example.invalid/ does not end with a file name")]
#[case::dot_dot_filename(("ansible_core.whl", ".."), "does not end with a file name")]
#[case::query_filename(("python.tar.gz", "python.tar.gz?x=1"), "does not end with a file name")]
#[case::short_hash(("PYTHON_HASH", "abc"), "python.sha256 is not 64 lowercase hex digits")]
#[case::upper_hash(("WHEEL_HASH", "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"), "wheel[0].sha256 is not 64 lowercase")]
#[case::no_ansible_core(("name = \"ansible-core\"", "name = \"jinja2\""), "has no ansible-core 2.19.12")]
fn a_broken_manifest_is_refused(#[case] edit: (&str, &str), #[case] expected: &str) {
    let text = manifest(edit);
    assert_ne!(text, manifest(("", "")), "the edit changed nothing");
    let e = Manifest::parse(&text).unwrap_err();
    assert!(
        e.starts_with("the runtime manifest is invalid: ") && e.contains(expected),
        "{e}"
    );
}

#[test]
fn a_triple_with_no_build_is_refused() {
    let manifest = Manifest::parse(&manifest(("", ""))).unwrap();
    let wheel = &manifest
        .platform("x86_64-unknown-linux-gnu")
        .unwrap()
        .wheels[0];
    assert_eq!(wheel.file.filename().unwrap(), "ansible_core.whl");
    let e = manifest.platform("aarch64-apple-darwin").unwrap_err();
    assert!(
        e.contains("aarch64-apple-darwin") && e.contains(INSTEAD),
        "{e}"
    );
    assert_eq!(
        manifest
            .platform("x86_64-unknown-linux-gnu")
            .unwrap()
            .wheels[0]
            .file
            .sha256,
        "b".repeat(64)
    );
}

/// The downloader writes `served`; only a matching hash reaches `dest`, and nothing else is left.
#[rstest]
#[case::matching(b"pinned bytes".as_slice(), None)]
#[case::altered(b"other bytes".as_slice(), Some("does not match its pinned hash"))]
fn only_a_matching_download_reaches_dest(#[case] served: &[u8], #[case] refusal: Option<&str>) {
    let dir = scratch();
    let pinned = dir.path().join("pinned");
    fs::write(&pinned, b"pinned bytes").unwrap();
    let sha256 = sha256_of(&pinned).unwrap();
    fs::remove_file(&pinned).unwrap();
    let dest = dir.path().join("python.tar.gz");

    let result = fetch_with(
        |_, out| fs::write(out, served).map_err(|e| e.to_string()),
        "https://example.invalid/x",
        &sha256,
        &dest,
    );

    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    match refusal {
        None => {
            result.unwrap();
            assert_eq!(fs::read(&dest).unwrap(), served);
            assert_eq!(left, ["python.tar.gz"]);
        }
        Some(refusal) => {
            let e = result.unwrap_err();
            let actual = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(served));
            assert!(
                e.contains(refusal) && e.contains(&sha256) && e.contains(&actual),
                "{e}"
            );
            assert!(left.is_empty(), "left behind: {left:?}");
        }
    }
}

/// A failed download leaves nothing, and a URL that is not https never reaches a downloader.
#[test]
fn a_failed_download_leaves_nothing() {
    let dir = scratch();
    let dest = dir.path().join("python.tar.gz");
    let e = fetch_with(
        |_, _| Err("no network".to_owned()),
        "https://example.invalid/x",
        &"a".repeat(64),
        &dest,
    )
    .unwrap_err();
    assert_eq!(e, "no network");
    let e = fetch("file:///etc/hostname", &"a".repeat(64), &dest).unwrap_err();
    assert!(e.contains("only https downloads are supported"), "{e}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[rstest]
#[case::install_only("python/bin/python3", false, None)]
#[case::other_layout("bin/python3", false, Some("holds no python/bin/python3"))]
#[case::stale_interpreter("bin/python3", true, Some("is not empty"))]
fn extract_finds_the_interpreter(
    #[case] member: &str,
    #[case] stale: bool,
    #[case] refusal: Option<&str>,
) {
    let dir = scratch();
    let runtime = dir.path().join("runtime");
    if stale {
        fs::create_dir_all(runtime.join("python/bin")).unwrap();
        fs::write(runtime.join("python/bin/python3"), "").unwrap();
    }
    let source = dir.path().join("source");
    fs::create_dir_all(source.join(member).parent().unwrap()).unwrap();
    fs::write(source.join(member), "#!/bin/sh\n").unwrap();
    let tarball = dir.path().join("python.tar.gz");
    let packed = Command::new("tar")
        .arg("-czf")
        .arg(&tarball)
        .arg("-C")
        .arg(&source)
        .arg(member.split('/').next().unwrap())
        .status()
        .unwrap();
    assert!(packed.success());

    let result = extract(&tarball, &runtime);
    match refusal {
        None => assert_eq!(result.unwrap(), runtime.join("python/bin/python3")),
        Some(refusal) => {
            let e = result.unwrap_err();
            assert!(e.contains(refusal), "{e}");
        }
    }
}

use super::resolve::{Mode, Origin, candidates, hint, may_install};

/// The resolution order: `VOLANT_PYTHON` alone, then Volant's runtime when installed (not under
/// `system`), then the virtualenv and `python3` (not under `managed`).
#[rstest]
#[case::explicit_wins_in_every_mode(Mode::Managed, Some("/opt/py"), true, &[("/opt/py", Origin::Explicit)])]
#[case::auto_runtime_first(Mode::Auto, None, true, &[("/rt/python3", Origin::Managed), ("/venv/bin/python", Origin::VirtualEnv), ("python3", Origin::Path)])]
#[case::auto_without_runtime(Mode::Auto, None, false, &[("/venv/bin/python", Origin::VirtualEnv), ("python3", Origin::Path)])]
#[case::managed_only_runtime(Mode::Managed, None, true, &[("/rt/python3", Origin::Managed)])]
#[case::managed_without_runtime(Mode::Managed, None, false, &[])]
#[case::system_ignores_runtime(Mode::System, None, true, &[("/venv/bin/python", Origin::VirtualEnv), ("python3", Origin::Path)])]
fn the_candidates_follow_the_mode(
    #[case] mode: Mode,
    #[case] explicit: Option<&str>,
    #[case] runtime: bool,
    #[case] expected: &[(&str, Origin)],
) {
    let managed = runtime.then(|| PathBuf::from("/rt/python3"));
    let got: Vec<(String, Origin)> = candidates(mode, explicit, Some("/venv"), managed)
        .into_iter()
        .map(|candidate| (candidate.python, candidate.origin))
        .collect();
    let expected: Vec<(String, Origin)> = expected
        .iter()
        .map(|(python, origin)| ((*python).to_owned(), *origin))
        .collect();
    assert_eq!(got, expected);
}

/// Only `auto` and `managed` install, never over `VOLANT_PYTHON`; the refusal names the way out
/// the mode leaves.
#[rstest]
#[case::auto(Mode::Auto, false, true, ", or run `volant runtime install`")]
#[case::managed(Mode::Managed, false, true, ", or run `volant runtime install`")]
#[case::system(
    Mode::System,
    false,
    false,
    "used when `[volant] runtime` is not `system`"
)]
#[case::explicit(Mode::Auto, true, false, "")]
fn installing_follows_the_mode(
    #[case] mode: Mode,
    #[case] explicit: bool,
    #[case] installs: bool,
    #[case] says: &str,
) {
    let explicit = explicit.then_some("/opt/py");
    assert_eq!(may_install(mode, explicit), installs);
    let hint = hint(mode, explicit.is_some());
    assert!(
        hint.contains(says) && hint.is_empty() == says.is_empty(),
        "{hint}"
    );
}

#[rstest]
#[case::appended(&["/u/one", "/u/two"], Some("/rt/collections"), &["/u/one", "/u/two", "/rt/collections"])]
#[case::kept_in_place(&["/rt/collections", "/u/one"], Some("/rt/collections"), &["/rt/collections", "/u/one"])]
#[case::no_runtime(&["/u/one"], None, &["/u/one"])]
fn the_runtimes_collections_come_after_the_users(
    #[case] user: &[&str],
    #[case] runtime: Option<&str>,
    #[case] expected: &[&str],
) {
    let got = collections::after(
        user.iter().map(PathBuf::from).collect(),
        runtime.map(PathBuf::from),
    );
    assert_eq!(got, expected.iter().map(PathBuf::from).collect::<Vec<_>>());
}

#[rstest]
#[case::name("community.general", &["community.general"], &[])]
#[case::versioned("ns.c:1.2.3", &["ns.c:1.2.3"], &[])]
#[case::existing_file("req.yml", &[], &["req.yml"])]
#[case::yaml_extension("req.yaml", &[], &["req.yaml"])]
#[case::missing_file_is_a_name("gone.yml", &["gone.yml"], &[])]
#[case::existing_non_yaml("req.txt", &["req.txt"], &[])]
fn a_collections_argument_is_a_file_only_when_it_is_a_yaml_file(
    #[case] arg: &str,
    #[case] names: &[&str],
    #[case] files: &[&str],
) {
    let exists = |path: &Path| path.to_str().is_some_and(|p| p.starts_with("req"));
    let (got_names, got_files) = collections::split(&[arg.to_owned()], exists);
    assert_eq!(got_names, names);
    assert_eq!(
        got_files,
        files.iter().map(PathBuf::from).collect::<Vec<_>>()
    );
}

/// The controller's interpreter: the first candidate that imports ansible-core, else the path an
/// install will leave, else nothing.
#[cfg(unix)]
#[test]
fn the_controller_python_is_the_first_candidate_with_ansible_or_the_install_path() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = scratch();
    let script = |name: &str, code: i32| {
        let path = tmp.path().join(name);
        fs::write(
            &path,
            format!(
                "#!/bin/sh
exit {code}
"
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    };
    let without = script("without", 1);
    let with = script("with", 0);
    let missing = tmp.path().join("missing").display().to_string();
    let list = |paths: &[&str]| -> Vec<resolve::Candidate> {
        paths
            .iter()
            .map(|python| resolve::Candidate {
                python: (*python).to_owned(),
                origin: Origin::Path,
            })
            .collect()
    };
    let later = || Some("/rt/python3".to_owned());
    assert_eq!(
        resolve::pick(&list(&[&missing, &without, &with]), later),
        Some(with.clone())
    );
    assert_eq!(
        resolve::pick(&list(&[&without]), later),
        Some("/rt/python3".to_owned()),
        "none has ansible-core: the install's interpreter"
    );
    assert_eq!(resolve::pick(&list(&[&without]), || None), None);
}

/// Started as `ansible-playbook`, the implicit localhost's Python is the one on the `#!` line of
/// the next `ansible-playbook` on `PATH`, past Volant's own link; a `#!/usr/bin/env` line, a
/// missing interpreter or a shell's wrapper gives none.
#[test]
fn the_playbook_python_is_read_from_the_program_the_link_hides() {
    let tmp = scratch();
    let python = tmp.path().join("python3");
    fs::write(&python, "").unwrap();
    let dirs = ["links", "venv", "env", "gone", "wrapper"].map(|dir| {
        fs::create_dir(tmp.path().join(dir)).unwrap();
        tmp.path().join(dir)
    });
    let own_link = dirs[0].join("tool");
    fs::write(&own_link, "").unwrap();
    fs::write(
        dirs[1].join("tool"),
        format!("#!{}\nimport x\n", python.display()),
    )
    .unwrap();
    fs::write(dirs[2].join("tool"), "#!/usr/bin/env python3\n").unwrap();
    fs::write(dirs[3].join("tool"), "#!/nowhere/python3\n").unwrap();
    let shell = tmp.path().join("sh");
    fs::write(&shell, "").unwrap();
    fs::write(dirs[4].join("tool"), format!("#!{}\n", shell.display())).unwrap();
    let shadowed = |own: &Path, list: &[&PathBuf]| {
        let path = std::env::join_paths(list).unwrap();
        resolve::shadowed("tool".as_ref(), &own.canonicalize().unwrap(), &path)
    };
    let found = python.display().to_string();
    assert_eq!(shadowed(&own_link, &[&dirs[0], &dirs[1]]), Some(found));
    assert_eq!(shadowed(&own_link, &[&dirs[0], &dirs[2], &dirs[1]]), None);
    assert_eq!(shadowed(&own_link, &[&dirs[3]]), None);
    assert_eq!(shadowed(&own_link, &[&dirs[4], &dirs[1]]), None);
    assert_eq!(shadowed(&own_link, &[&dirs[0]]), None);
}

/// A `json.py` or `ansible.py` in the working directory does not decide the probe's answer, which
/// `python -c` alone would let it do by putting that directory first on the module path.
#[test]
fn a_file_in_the_working_directory_is_not_imported_by_the_probe() {
    if !crate::testing::needs_linux() {
        return;
    }
    let tmp = scratch();
    fs::write(tmp.path().join("json.py"), "raise SystemExit(7)\n").unwrap();
    // The control: started without the probe's flags, the same directory does shadow the module.
    let Some(python) = crate::testing::python3() else {
        return;
    };
    let shadowed = crate::python::crossing::command(&python, &["-c", "import json"], &[])
        .current_dir(tmp.path())
        .status()
        .expect("python3 is on PATH wherever these tests run");
    assert_eq!(shadowed.code(), Some(7), "the file is not shadowing json");
    assert!(resolve::imports(&python, "json", Some(tmp.path())).is_some());
}

/// The runtime's Python commands do not import a module from
/// the working directory in place of the real one.
#[test]
fn the_runtimes_commands_do_not_import_from_the_working_directory() {
    let tmp = scratch();
    fs::write(tmp.path().join("json.py"), "raise SystemExit(7)\n").unwrap();
    let status = install::python_command(Path::new("python3"))
        .args(["-m", "json.tool", "--help"])
        .current_dir(tmp.path())
        .stdout(Stdio::null())
        .status()
        .expect("python3 is on PATH wherever these tests run");
    assert!(status.success(), "{status:?}");
}

/// A file is checked against the hash given before it is unpacked: a match and no hash pass, a
/// changed byte or a different hash is refused showing both.
#[rstest]
#[case::match_given(false, true, None)]
#[case::no_hash_given(false, false, None)]
#[case::byte_flipped(true, true, Some("does not match the given hash (expected sha256 "))]
fn a_pack_is_checked_against_its_hash(
    #[case] flip: bool,
    #[case] give: bool,
    #[case] refusal: Option<&str>,
) {
    if !crate::testing::needs_linux() {
        return;
    }
    let dir = scratch();
    let file = dir.path().join("runtime.tar.gz");
    fs::write(&file, b"packed bytes").unwrap();
    let hash = sha256_of(&file).unwrap();
    if flip {
        fs::write(&file, b"packed bytez").unwrap();
    }
    let result = pack::verify(&file, give.then_some(hash.as_str()));
    match refusal {
        None => assert_eq!(result.unwrap(), hash),
        Some(refusal) => {
            let e = result.unwrap_err();
            assert!(e.contains(refusal) && e.contains(&hash), "{e}");
            assert!(
                e.contains(&format!("found {}", sha256_of(&file).unwrap())),
                "{e}"
            );
        }
    }
}
