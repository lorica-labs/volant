// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const MANIFEST: &str = r#"
python = "3.13.16"
python-release = "20261013"
ansible-core = "2.19.12"

[platform.x86_64-unknown-linux-gnu.python]
url = "https://example.invalid/cpython.tar.gz"
sha256 = "PYTHON_HASH"

[[platform.x86_64-unknown-linux-gnu.wheel]]
name = "ansible-core"
version = "2.19.12"
url = "https://example.invalid/ansible_core-2.19.12-py3-none-any.whl"
sha256 = "WHEEL_HASH"
"#;

fn manifest() -> Manifest {
    Manifest::parse(
        &MANIFEST
            .replace("PYTHON_HASH", &"a".repeat(64))
            .replace("WHEEL_HASH", &"b".repeat(64)),
    )
    .unwrap()
}

/// The whole operation is one start of `sh` in the distribution, the script on its command line,
/// well under the 32,767 characters Windows allows one.
#[test]
fn an_operation_is_one_shell_in_the_distribution() {
    let command = command("installed", &["cpython-x"]);
    let args: Vec<_> = command
        .get_args()
        .map(|arg| arg.to_str().unwrap())
        .collect();
    let tail = ["-c", SCRIPT, "volant", "installed", "cpython-x"];
    assert!(args.ends_with(&tail), "{args:?}");
    if cfg!(windows) {
        assert_eq!(command.get_program(), "wsl.exe");
        let at = args.len() - tail.len();
        assert_eq!(&args[at - 2..at], ["-e", "/bin/sh"]);
    } else {
        assert_eq!(command.get_program(), "sh");
    }
    assert!(SCRIPT.len() < 16_384, "{}", SCRIPT.len());
}

/// What `install` is told is the manifest's pins for the distribution's platform, and the record
/// the runtime keeps.
#[test]
fn the_install_carries_the_pins_of_the_platform() {
    let manifest = manifest();
    let args = install_args(&manifest, "x86_64-unknown-linux-gnu").unwrap();
    assert_eq!(args[0], manifest.id());
    assert_eq!(
        args[1..5],
        [
            "https://example.invalid/cpython.tar.gz".to_string(),
            "a".repeat(64),
            "cpython.tar.gz".to_string(),
            "2.19.12".to_string(),
        ]
    );
    let record: crate::value::Value = serde_json::from_str(&args[5]).unwrap();
    assert_eq!(record["triple"], "x86_64-unknown-linux-gnu");
    assert_eq!(
        args[6..],
        [
            "ansible-core".to_string(),
            "2.19.12".to_string(),
            "https://example.invalid/ansible_core-2.19.12-py3-none-any.whl".to_string(),
            "b".repeat(64),
            "ansible_core-2.19.12-py3-none-any.whl".to_string(),
        ]
    );
    let refused = install_args(&manifest, "aarch64-unknown-linux-musl").unwrap_err();
    assert!(refused.contains("aarch64-unknown-linux-musl"), "{refused}");
}

#[cfg(unix)]
mod script {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A home and a `PATH` of the tools the script needs, `skip` left out, plus `fakes`.
    struct Distro {
        _dir: tempfile::TempDir,
        home: PathBuf,
        bin: PathBuf,
    }

    impl Distro {
        fn new(skip: &[&str], fakes: &[(&str, &str)]) -> Distro {
            let dir = crate::testing::scratch();
            let home = dir.path().join("home");
            let bin = dir.path().join("bin");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&bin).unwrap();
            for tool in [
                "sh",
                "mkdir",
                "mktemp",
                "ln",
                "cat",
                "rm",
                "mv",
                "sha256sum",
                "sleep",
                "ls",
                "tr",
                "basename",
                "head",
                "env",
                "uname",
                "tar",
                "gzip",
                "printf",
            ] {
                if skip.contains(&tool) {
                    continue;
                }
                let found = Command::new("sh")
                    .args(["-c", &format!("command -v {tool}")])
                    .output()
                    .unwrap();
                let path = String::from_utf8_lossy(&found.stdout).trim().to_string();
                if path.starts_with('/') {
                    std::os::unix::fs::symlink(path, bin.join(tool)).unwrap();
                }
            }
            for (name, body) in fakes {
                let path = bin.join(name);
                std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            Distro {
                _dir: dir,
                home,
                bin,
            }
        }

        fn command(&self, op: &str, args: &[&str]) -> Command {
            let mut command = command(op, args);
            command
                .env_clear()
                .env("HOME", &self.home)
                .env("PATH", &self.bin);
            command
        }

        fn runtimes(&self) -> PathBuf {
            self.home.join(".local/share/volant/runtime")
        }
    }

    fn failure(distro: &Distro, op: &str, args: &[&str]) -> String {
        let out = distro.command(op, args).output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    fn install_args(url: &str) -> Vec<String> {
        let mut args = super::install_args(&manifest(), "x86_64-unknown-linux-gnu").unwrap();
        args[1] = url.to_string();
        args
    }

    #[test]
    fn the_runtimes_live_under_the_data_home_of_the_distribution() {
        let distro = Distro::new(&[], &[]);
        let out = distro.command("root", &[]).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            distro.runtimes().display().to_string()
        );
        let out = distro
            .command("root", &[])
            .env("XDG_DATA_HOME", "/data")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "/data/volant/runtime");
    }

    /// A distribution with neither downloader, without `tar`, or whose home cannot be written
    /// is told so by the program that failed.
    #[test]
    fn what_the_distribution_lacks_is_named() {
        let args = install_args("https://example.invalid/cpython.tar.gz");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();

        let bare = Distro::new(&["tar"], &[]);
        let said = failure(&bare, "install", &args);
        assert!(
            said.contains("neither curl nor wget is installed"),
            "{said}"
        );

        // The download is the empty file the fake writes, which hashes to the pin given.
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let mut pinned = args.clone();
        pinned[2] = empty;
        let curl = Distro::new(
            &["tar"],
            &[("curl", r#"while [ "$1" != -o ]; do shift; done; : > "$2""#)],
        );
        let said = failure(&curl, "install", &pinned);
        assert!(said.contains("tar is not installed"), "{said}");

        let said = failure(&curl, "install", &args);
        assert!(said.contains("does not match its pinned hash"), "{said}");

        // SAFETY: `geteuid` reads this process's own credentials and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            let readonly = Distro::new(&[], &[]);
            std::fs::set_permissions(&readonly.home, std::fs::Permissions::from_mode(0o555))
                .unwrap();
            let said = failure(&readonly, "install", &args);
            assert!(said.contains("mkdir could not create"), "{said}");
        }
    }

    /// A lock left by a process that is gone is taken over; the install then goes on, and the
    /// lock goes away with it.
    #[test]
    fn a_lock_left_by_a_dead_process_is_taken_over() {
        let distro = Distro::new(&[], &[("curl", "exit 7")]);
        let id = manifest().id();
        std::fs::create_dir_all(distro.runtimes()).unwrap();
        let mut gone = Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        let lock = distro.runtimes().join(format!(".{id}.lock"));
        std::fs::write(&lock, format!("{pid}\n")).unwrap();
        let args = install_args("https://example.invalid/cpython.tar.gz");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let said = failure(&distro, "install", &args);
        assert!(said.contains("curl could not download"), "{said}");
        assert!(!said.contains("Waiting"), "{said}");
        assert!(!lock.exists());
    }

    /// The facts are one operation: the runtimes directory and the distribution, then, once the
    /// runtime is installed, what its interpreter says of itself.
    #[test]
    fn the_facts_are_one_operation() {
        let distro = Distro::new(&[], &[]);
        let id = "cpython-x";
        let ask = || {
            let out = distro
                .command("facts", &[id, &facts::script()])
                .env("WSL_DISTRO_NAME", "Debian")
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            facts::Facts::parse(id, String::from_utf8_lossy(&out.stdout).trim_end()).unwrap()
        };
        let bare = ask();
        assert_eq!(bare.root, distro.runtimes().display().to_string());
        assert_eq!(bare.distro.as_deref(), Some("Debian"));
        assert_eq!(bare.runtime, None);

        let dir = distro.runtimes().join(id);
        std::fs::create_dir_all(dir.join("python/bin")).unwrap();
        std::fs::write(dir.join("RUNTIME.json"), "{}").unwrap();
        let Some(python3) = crate::testing::python3() else {
            return;
        };
        let python3 = Command::new("sh")
            .args(["-c", &format!("command -v {python3}")])
            .output()
            .unwrap();
        let python3 = String::from_utf8_lossy(&python3.stdout).trim().to_string();
        std::os::unix::fs::symlink(python3, dir.join("python/bin/python3")).unwrap();
        let facts = ask();
        assert_eq!(
            facts.runtime.as_ref().unwrap().dir,
            dir.display().to_string()
        );
        let python = facts.python().unwrap();
        assert_eq!(facts.stat(&python).unwrap().found, python);
        let record = dir.join("RUNTIME.json").display().to_string();
        assert_eq!(facts.stat(&record).unwrap().len, 2);

        // An interpreter that cannot run leaves the rest of the answer standing.
        std::fs::write(dir.join("python/bin/python3.broken"), "").unwrap();
        std::fs::rename(
            dir.join("python/bin/python3.broken"),
            dir.join("python/bin/python3"),
        )
        .unwrap();
        let broken = ask();
        assert_eq!(broken.root, distro.runtimes().display().to_string());
        let runtime = broken.runtime.unwrap();
        assert_eq!((runtime.ansible, runtime.stats.len()), (None, 0));
    }

    /// An archive is installed once the controller accepts the record it holds, and left out
    /// when it refuses it.
    #[test]
    fn a_packed_runtime_is_installed_only_when_its_record_is_accepted() {
        let distro = Distro::new(&[], &[]);
        let id = manifest().id();
        let packed = distro.home.join("packed");
        let python = packed.join(&id).join("python/bin/python3");
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(packed.join(&id).join("RUNTIME.json"), r#"{"triple": "t"}"#).unwrap();
        std::fs::write(&python, "#!/bin/sh\nprintf 2.19.12\n").unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        let archive = distro.home.join("rt.tar.gz");
        let made = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&packed)
            .arg(&id)
            .status()
            .unwrap();
        assert!(made.success());
        let archive = archive.to_str().unwrap();
        let asked = |verdict: Result<(), String>| {
            talk(
                distro.command("install-from", &[&id, archive, "2.19.12"]),
                |record, answer| {
                    assert!(record.contains(r#""triple": "t""#), "{record}");
                    answer
                        .write_all(if verdict.is_ok() { b"go\n" } else { b"stop\n" })
                        .unwrap();
                    verdict.clone()
                },
            )
        };
        let refused = asked(Err("it was packed for t".into())).unwrap_err();
        assert_eq!(refused, "it was packed for t");
        assert!(!distro.runtimes().join(&id).exists());
        let said = asked(Ok(())).unwrap();
        assert_eq!(
            said.trim(),
            format!("installed {}", distro.runtimes().join(&id).display())
        );
        let out = distro.command("list", &[]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), id);
    }

    /// An extras set is installed once with no dependency resolution, then added to the record,
    /// and asked for again it changes nothing.
    #[test]
    fn an_extras_set_is_installed_once_and_recorded() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let distro = Distro::new(
            &[],
            &[("curl", r#"while [ "$1" != -o ]; do shift; done; : > "$2""#)],
        );
        let id = manifest().id();
        let runtime = distro.runtimes().join(&id);
        let python = runtime.join("python/bin/python3");
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(runtime.join("RUNTIME.json"), r#"{"id": "r"}"#).unwrap();
        let real = Command::new("sh")
            .args(["-c", "command -v python3"])
            .output()
            .unwrap();
        let real = String::from_utf8_lossy(&real.stdout).trim().to_string();
        let pip = distro.home.join("pip.log");
        std::fs::write(
            &python,
            format!(
                "#!/bin/sh
if [ \"$2\" = -m ]; then echo \"$@\" > {pip}; for last; do :; done; cat \"$last\" >> {pip}; exit 0; fi
exec {real} \"$@\"
",
                pip = pip.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        let wheel = Wheel {
            name: "pywinrm".into(),
            version: "0.5.0".into(),
            file: crate::runtime::manifest::Artifact {
                url: "https://example.invalid/pywinrm-0.5.0-py3-none-any.whl".into(),
                sha256: empty.into(),
            },
        };
        let mut args = extras_args(&id, "windows", std::slice::from_ref(&wheel)).unwrap();
        assert_eq!(args[2], "winrm, pypsrp");
        args[2] = "json".into();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let installed = || talk(distro.command("extras", &args), |_, _| Ok(()));
        installed().unwrap();
        let said = std::fs::read_to_string(&pip).unwrap();
        assert!(said.contains("--no-deps"), "{said}");
        assert!(
            said.contains(&format!("pywinrm==0.5.0 --hash=sha256:{empty}")),
            "{said}"
        );
        let text = std::fs::read_to_string(runtime.join("RUNTIME.json")).unwrap();
        let record: crate::value::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(record["id"], "r");
        assert_eq!(record["extras"]["windows"][0]["version"], "0.5.0");
        std::fs::remove_file(&pip).unwrap();
        installed().unwrap();
        assert!(!pip.exists());
    }
}

/// The pinned runtime installed for real into a scratch data home of the distribution.
#[test]
#[ignore = "downloads the pinned Python and ansible-core, about 50 MB"]
fn the_pinned_runtime_installs_in_a_scratch_data_home() {
    let manifest = Manifest::pinned().unwrap();
    let args = install_args(&manifest, &triple().unwrap()).unwrap();
    let mut argv = vec!["-c", SCRIPT, "volant", "install"];
    argv.extend(args.iter().map(String::as_str));
    let data = "/tmp/volant-runtime-test";
    let command = if cfg!(windows) {
        crate::wsl::command(
            crate::wsl::distro().as_deref(),
            None,
            "/bin/sh",
            &argv,
            &[("XDG_DATA_HOME", data)],
        )
    } else {
        let mut command = Command::new("sh");
        command.args(&argv).env("XDG_DATA_HOME", data);
        command
    };
    let started = std::time::Instant::now();
    let dir = talk(command, |_, _| Ok(())).unwrap();
    eprintln!("installed in {:?}: {dir}", started.elapsed());
    assert_eq!(
        dir.trim(),
        format!("{data}/volant/runtime/{}", manifest.id())
    );
}
