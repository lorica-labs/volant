// SPDX-License-Identifier: GPL-3.0-or-later
//! `volant console`, ansible-core's own tool run from the interpreter of the reference, and the
//! native `volant pull`. `pull` needs `git`, which every machine that runs the test suite has.
#![cfg(unix)]

#[path = "common/process.rs"]
mod process;
#[path = "common/python.rs"]
mod python;

use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

const VOLANT: &str = env!("CARGO_BIN_EXE_volant");

fn run(command: &mut Command, input: Option<&[u8]>) -> Output {
    process::run_within(command, Duration::from_secs(180), input)
}

fn env_of(command: &mut Command, dir: &Path, python: &Path) {
    command
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("VOLANT_PYTHON", python)
        // A recent `cryptography` warns, on standard error, about what ansible-core imports of it.
        .env("PYTHONWARNINGS", "ignore")
        .env_remove("ANSIBLE_CONFIG")
        .env_remove("ANSIBLE_COLLECTIONS_PATH");
}

const INVENTORY: &str = "web:\n  hosts:\n    h1:\n    h2:\ndb:\n  hosts:\n    h3:\nall:\n  vars:\n    ansible_connection: local\n";

/// A piped session: modules, shell lines and every console command but the bare `help`, whose
/// listing depends on the collections installed.
const SESSION: &[u8] =
    b"ping\nshell echo hi\necho hi there\n!echo hi\ncommand echo mod\n# comment\n\n\
list\nlist groups\nlist x\ncd web\ncd nosuch\ncd h1:h2\nforks 2\nforks 0\nforks\nbecome yes\n\
become_user\nbecome_method\ncheck\ncheck yes\ndiff\ndiff no\ntimeout -1\ntimeout x\ntimeout\n\
verbosity x\nverbosity\nhelp forks\nhelp cd\nhelp help\nhelp nosuchxx\nhelp command\nhelp shell\n\
help exit\ncd\ncd /\nverbosity 1\nbecome_method\ncollections a.b, c.d\ncollections none\nexit\n";

/// With the commands on a pipe, the console prints what the reference prints on both outputs
/// and ends at `exit` with code 0; the history file it writes is private.
#[test]
fn the_console_reads_its_commands_from_a_pipe() {
    let Some(python) = python::reference_python() else {
        return;
    };
    let args = ["-i", "inventory.yml", "-f", "1"];
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for dir in [a.path(), b.path()] {
        std::fs::write(dir.join("inventory.yml"), INVENTORY).unwrap();
    }
    let mut ours = Command::new(VOLANT);
    ours.arg("console").args(args).env("ANSIBLE_NOCOLOR", "1");
    env_of(&mut ours, a.path(), &python);
    let mine = run(&mut ours, Some(SESSION));
    let mut theirs = Command::new(&python);
    theirs
        .args([
            "-P",
            "-c",
            "import sys\nfrom ansible.cli.console import main\nsys.argv[0] = 'x'\nmain()",
        ])
        .args(args)
        .env("ANSIBLE_NOCOLOR", "1");
    env_of(&mut theirs, b.path(), &python);
    let theirs = run(&mut theirs, Some(SESSION));
    assert_eq!(mine.status.code(), Some(0), "{mine:?}");
    assert_eq!(mine.status, theirs.status);
    assert_eq!(
        String::from_utf8_lossy(&mine.stdout),
        String::from_utf8_lossy(&theirs.stdout)
    );
    // ansible-core 2.22 warns about its own internal collection, by its path on this machine.
    let said = String::from_utf8_lossy(&theirs.stderr);
    let said: String = said
        .split_inclusive('\n')
        .filter(|line| !line.contains("_protomatter' does not have a MANIFEST.json"))
        .collect();
    assert_eq!(String::from_utf8_lossy(&mine.stderr), said);
    let history = std::fs::metadata(a.path().join(".ansible-console_history")).unwrap();
    assert_eq!(history.permissions().mode() & 0o777, 0o600);
}

/// The console with no runtime installed and no interpreter named: a module needing Python would
/// print the runtime's installation into the session.
#[test]
fn the_console_runs_without_python() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("inventory.yml"), INVENTORY).unwrap();
    let mut command = Command::new(VOLANT);
    command
        .args(["console", "-i", "inventory.yml", "web"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .env("LOGNAME", "u")
        .env("ANSIBLE_NOCOLOR", "1")
        .env_remove("VOLANT_PYTHON")
        .env_remove("VIRTUAL_ENV")
        .env_remove("ANSIBLE_CONFIG");
    let out = run(&mut command, Some(b"list\nforks 1\nshell echo hi\nexit\n"));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Welcome to the ansible console. Type help or ? to list commands.\n\n\
         u@web (2)[f:5]$ h1\nh2\nu@web (2)[f:5]$ u@web (2)[f:1]$ \
         h1 | CHANGED | rc=0 >>\nhi\nh2 | CHANGED | rc=0 >>\nhi\nu@web (2)[f:1]$ \n\
         Ansible-console was exited.\n"
    );
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.email=a@example.org", "-c", "user.name=n"])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

fn pull(python: &Path, dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(VOLANT);
    command.arg("pull").args(args);
    env_of(&mut command, dir, python);
    run(&mut command, None)
}

/// `volant pull` with no Python anywhere: `PATH` holds `git` alone and no interpreter is named.
fn pull_alone(dir: &Path, path: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(VOLANT);
    command
        .arg("pull")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("PATH", path)
        .env_remove("VOLANT_PYTHON")
        .env_remove("VIRTUAL_ENV")
        .env_remove("ANSIBLE_CONFIG");
    run(&mut command, None)
}

fn commit_site(repo: &Path, msg: &str) {
    std::fs::write(
        repo.join("site.yml"),
        format!(
            "- hosts: localhost
  gather_facts: false
  tasks:
    - debug: {{msg: {msg}}}
"
        ),
    )
    .unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", msg]);
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The native pull with no Python: shallow clone and run, `-o` twice, `--clean` over local edits,
/// a missing playbook (exit 5), an unreachable URL (exit 2), and `--purge`.
#[test]
fn a_pull_checks_out_and_runs_without_python() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .expect("git is installed");
    std::os::unix::fs::symlink(found, bin.join("git")).unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    commit_site(&repo, "one");
    commit_site(&repo, "two");
    let (url, dest) = (repo.to_str().unwrap(), dir.path().join("dest"));
    let base = ["-U", url, "-d", dest.to_str().unwrap()];
    let go = |extra: &[&str]| pull_alone(dir.path(), &bin, &[&base[..], extra].concat());

    let first = go(&["site.yml"]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    let shown = text(&first);
    assert!(shown.starts_with("Starting Ansible Pull at "), "{shown}");
    assert!(shown.contains("localhost | CHANGED => {"), "{shown}");
    assert!(shown.contains("\"before\": null,"), "{shown}");
    assert!(shown.contains("\"msg\": \"two\""), "{shown}");
    let count = Command::new("git")
        .args(["rev-list", "--count", "HEAD"])
        .current_dir(&dest)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&count.stdout).trim(),
        "1",
        "a shallow clone"
    );

    let again = go(&["-o", "site.yml"]);
    assert_eq!(again.status.code(), Some(0));
    let shown = text(&again);
    assert!(
        shown.contains("Repository has not changed, quitting: b'localhost | SUCCESS => {\\n"),
        "{shown}"
    );
    assert!(!shown.contains("PLAY ["), "{shown}");

    commit_site(&repo, "three");
    let newer = go(&["-o", "site.yml"]);
    assert_eq!(newer.status.code(), Some(0));
    assert!(
        text(&newer).contains("\"msg\": \"three\""),
        "{}",
        text(&newer)
    );

    std::fs::write(
        dest.join("site.yml"),
        "edited
",
    )
    .unwrap();
    let refused = go(&["site.yml"]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        text(&refused).contains("Local modifications exist in the destination: "),
        "{}",
        text(&refused)
    );
    let cleaned = go(&["--clean", "site.yml"]);
    assert_eq!(cleaned.status.code(), Some(0), "{}", text(&cleaned));

    let missing = go(&["nosuch.yml"]);
    assert_eq!(missing.status.code(), Some(5));
    let err = String::from_utf8_lossy(&missing.stderr);
    assert!(
        err.ends_with(
            "[ERROR]: Could not find a playbook to run.
"
        ),
        "{err}"
    );

    let absent = dir.path().join("absent");
    let gone = pull_alone(
        dir.path(),
        &bin,
        &["-U", absent.to_str().unwrap(), "-d", "d2", "site.yml"],
    );
    assert_eq!(gone.status.code(), Some(2));
    assert!(text(&gone).contains("[ERROR]: Task failed: Module failed: fatal: "));

    let purged = go(&["--purge", "site.yml"]);
    assert_eq!(purged.status.code(), Some(0));
    assert!(!dest.exists());
}

/// A pseudo-terminal: our end, and the end the child gets.
fn terminal() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: both descriptors are written by `openpty` and owned by nothing else.
    let opened = unsafe {
        libc::openpty(
            &raw mut master,
            &raw mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "a pseudo-terminal opens");
    // SAFETY: `openpty` just returned them, and each is wrapped once.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn type_in(master: &OwnedFd, bytes: &[u8]) {
    // SAFETY: `bytes` is valid for its length and `master` is open.
    let n = unsafe { libc::write(master.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
    assert_eq!(usize::try_from(n).ok(), Some(bytes.len()));
}

/// Reads the terminal until `shown` holds `want` `times` times, or `limit` has passed.
fn read_until(
    master: &OwnedFd,
    shown: &mut String,
    want: &str,
    times: usize,
    limit: Duration,
) -> bool {
    let start = std::time::Instant::now();
    while shown.matches(want).count() < times {
        if start.elapsed() > limit {
            return false;
        }
        let mut poll = libc::pollfd {
            fd: master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid `pollfd`.
        if unsafe { libc::poll(&raw mut poll, 1, 100) } <= 0 {
            continue;
        }
        let mut chunk = [0_u8; 4096];
        // SAFETY: `chunk` is valid for its length and `master` is open.
        let n = unsafe { libc::read(master.as_raw_fd(), chunk.as_mut_ptr().cast(), chunk.len()) };
        match usize::try_from(n) {
            Ok(n) if n > 0 => shown.push_str(&String::from_utf8_lossy(&chunk[..n])),
            _ => return false,
        }
    }
    true
}

/// [`read_until`] with a limit of a minute, failing with what the screen holds.
fn wait_for(master: &OwnedFd, shown: &mut String, want: &str, times: usize) {
    let seen = read_until(master, shown, want, times, Duration::from_secs(60));
    assert!(seen, "waiting for {want:?}, the screen holds {shown:?}");
}

/// On a terminal the console shows its banner and prompt, ignores ctrl-C at the prompt (Volant
/// stays up and the console goes on), and ends at `exit` with code 0.
#[test]
fn the_console_on_a_terminal_survives_ctrl_c() {
    let Some(python) = python::reference_python() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (master, slave) = terminal();
    let mut command = Command::new(VOLANT);
    command
        .arg("console")
        .args(["-i", "localhost,", "-c", "local"]);
    env_of(&mut command, dir.path(), &python);
    command
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    // SAFETY: only async-signal-safe calls between fork and exec: a session of its own, with the
    // terminal as its controlling one, so ctrl-C reaches the child's process group.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            // The request's type differs between Linux and macOS.
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            Ok(())
        });
    }
    let mut child = command.spawn().expect("volant starts");
    drop(command);
    drop(slave);
    let mut shown = String::new();
    wait_for(&master, &mut shown, "[f:5]$ ", 1);
    assert!(
        shown.contains("Welcome to the ansible console. Type help or ? to list commands."),
        "{shown:?}"
    );
    // The console takes ctrl-C as "start the prompt again": the banner and prompt come twice. A
    // ctrl-C sent before the console reads its first line can be lost, so it is sent again.
    let mut again = false;
    for _ in 0..10 {
        type_in(&master, &[3]);
        again = read_until(&master, &mut shown, "[f:5]$ ", 2, Duration::from_secs(3));
        if again {
            break;
        }
    }
    assert!(again, "no prompt after ctrl-C: {shown:?}");
    assert!(
        child.try_wait().unwrap().is_none(),
        "volant ended at ctrl-C: {shown:?}"
    );
    type_in(
        &master, b"exit
",
    );
    wait_for(&master, &mut shown, "Ansible-console was exited.", 1);
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0), "{shown:?}");
}

/// A repository with a one-task playbook, and the `file://` URL of it.
fn repository(dir: &Path) -> String {
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(
        repo.join("site.yml"),
        "- hosts: localhost
  gather_facts: false
  tasks:
    - ansible.builtin.debug: {msg: local site}
",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "site"]);
    format!("file://{}", repo.display())
}

/// What a pull printed, with its times, its destination and the program path of its command
/// line masked.
fn masked(out: &Output, dest: &Path) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .replace(&dest.display().to_string(), "<dest>")
        .lines()
        .map(|line| {
            if line.starts_with("Starting Ansible Pull at") {
                "Starting Ansible Pull at <time>".to_owned()
            } else if let Some((_, rest)) = line
                .split_once("ansible-pull -")
                .or_else(|| line.split_once("volant pull -"))
            {
                format!("<argv0> -{rest}")
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// `volant pull` against the reference `ansible-pull` of the same interpreter and repository.
#[test]
fn a_pull_prints_what_the_reference_pull_prints() {
    // Compared: the exit codes and every line of both outputs, with the times and the program path
    // masked. On a pipe the reference prints its two header lines after its children's output,
    // Volant first, as both do on a terminal: they are compared apart. No `-i`: with one, the
    // reference discovers an interpreter for the checkout and prints it in the result, where the
    // native checkout starts none.
    let Some(python) = python::reference_python() else {
        return;
    };
    let bin = python.parent().expect("the interpreter has a directory");
    for name in ["ansible-pull", "ansible", "ansible-playbook"] {
        assert!(
            bin.join(name).is_file(),
            "the reference needs {name} beside {}",
            python.display()
        );
    }
    let work = tempfile::tempdir().unwrap();
    let url = repository(work.path());
    let reference = |dir: &Path, args: &[&str]| {
        let mut command = Command::new(&python);
        command
            .args([
                "-P",
                "-c",
                "import sys
from ansible.cli.pull import main
sys.argv[0] = sys.argv[1]
del sys.argv[1]
main()",
            ])
            .arg(bin.join("ansible-pull"))
            .args(args);
        env_of(&mut command, dir, &python);
        run(&mut command, None)
    };
    // Names of one length: an error block cuts the arguments it quotes at a width.
    let (mine_dir, theirs_dir) = (work.path().join("mine"), work.path().join("them"));
    std::fs::create_dir(&mine_dir).unwrap();
    std::fs::create_dir(&theirs_dir).unwrap();
    let repo = work.path().join("repo");
    git(&repo, &["checkout", "-q", "-b", "side"]);
    let side = |msg: &str| commit_site(&repo, msg);
    let local_commit = || {
        for dir in [&mine_dir, &theirs_dir] {
            std::fs::write(dir.join("dest").join("local"), "x").unwrap();
            git(&dir.join("dest"), &["add", "."]);
            git(&dir.join("dest"), &["commit", "-qm", "local"]);
        }
    };
    let absent = format!("file://{}", work.path().join("absent").display());
    let steps: [(&str, &str, &[&str]); 8] = [
        ("a clone", &url, &[]),
        ("nothing new", &url, &["-o"]),
        ("another branch", &url, &["--full", "-C", "side"]),
        ("a newer branch", &url, &["--full", "-C", "side"]),
        ("a local commit", &url, &["--full", "-C", "side"]),
        (
            "a dropped commit",
            &url,
            &["--full", "-C", "side", "--clean"],
        ),
        ("a newer branch, shallow", &url, &["-C", "side"]),
        ("no repository", &absent, &[]),
    ];
    for (label, url, extra) in steps {
        match label {
            "a newer branch" | "a newer branch, shallow" => side(label),
            "a local commit" => local_commit(),
            _ => {}
        }
        let args = [&["-U", url, "-d", "dest"], extra, &["site.yml"]].concat();
        let mine = pull(&python, &mine_dir, &args);
        let theirs = reference(&theirs_dir, &args);
        let shown = |out: &Output, dir: &Path| {
            let (header, rest): (Vec<_>, Vec<_>) = masked(out, &dir.join("dest"))
                .into_iter()
                .partition(|l| l.starts_with("Starting Ansible Pull") || l.starts_with("<argv0>"));
            let warned: Vec<String> = String::from_utf8_lossy(&out.stderr)
                .lines()
                .filter(|l| !l.contains("_protomatter' does not have a MANIFEST.json"))
                .map(str::to_owned)
                .collect();
            (out.status.code(), header, rest, warned)
        };
        assert_eq!(
            shown(&mine, &mine_dir),
            shown(&theirs, &theirs_dir),
            "{label}"
        );
    }
}
