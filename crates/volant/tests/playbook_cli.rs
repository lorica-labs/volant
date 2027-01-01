// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(unix)]
use rstest::rstest;
use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Output};

#[path = "common/process.rs"]
mod process;

#[path = "common/python.rs"]
mod python;

fn fixture(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
        .display()
        .to_string()
}

/// The deadline a run gets when the test did not name one. Generous, because a test that reaches
/// it has hung rather than been slow.
///
/// What it is for is that the shared spawner has no unbounded form: a fixture becomes blockable
/// the day it gains an `include_tasks` or a `meta: flush_handlers`, and the test driving it says
/// nothing about that, so the bound belongs to the spawner rather than to the caller's memory.
const DEFAULT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

fn volant(args: &[&str]) -> Output {
    volant_within_with_path(args, DEFAULT_DEADLINE, None, &[])
}

/// Runs volant and fails if it has not finished within `deadline`. A barrier that never opens
/// hangs instead of returning, and a hung run only ends at the harness's own timeout, so the
/// tests that prove a wait ends say so with a deadline rather than with elapsed time alone.
fn volant_within(args: &[&str], deadline: std::time::Duration) -> Output {
    volant_within_with_path(args, deadline, None, &[])
}

/// `volant_within`, with extra environment variables -- the form the configuration tests need,
/// since a setting read from the environment can only be given to the process before it starts.
fn volant_within_env(
    args: &[&str],
    deadline: std::time::Duration,
    envs: &[(&str, &str)],
) -> Output {
    volant_within_with_path(args, deadline, None, envs)
}

/// `volant_within`, with an optional directory prepended to `PATH` -- the form `run_probe` needs
/// for the escalation probes, which put a fake `sudo` ahead of the real one rather than resting
/// on properties of the machine.
fn volant_within_with_path(
    args: &[&str],
    deadline: std::time::Duration,
    path: Option<&Path>,
    envs: &[(&str, &str)],
) -> Output {
    volant_within_full(args, deadline, path, None, None, None, envs)
}

/// `volant_within`, with `PATH` replaced outright rather than prepended to, a working directory
/// of its own, and a line fed to standard input -- the three forms the escalation and the
/// configuration tests need, and the reason none of them has to build its own `Command` and lose
/// the deadline with it.
fn volant_within_full(
    args: &[&str],
    deadline: std::time::Duration,
    path: Option<&Path>,
    replace_path: Option<&Path>,
    cwd: Option<&Path>,
    stdin_line: Option<&str>,
    envs: &[(&str, &str)],
) -> Output {
    assert!(
        path.is_none() || replace_path.is_none(),
        "path and replace_path both set: replace_path silently wins, dropping path's fixture"
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_volant"));
    // Nobody types at a prompt a test opens: standard input is empty unless the test feeds it.
    command.stdin(std::process::Stdio::null());
    command
        .args(args)
        .env("NO_COLOR", "1")
        .env_remove("COLUMNS")
        .env_remove("ANSIBLE_ROLES_PATH")
        .env_remove("ANSIBLE_RUN_TAGS")
        .env_remove("ANSIBLE_SKIP_TAGS")
        .env_remove("VOLANT_BATCHING")
        // The controller's own Python, which a play that gathers facts needs: taken from the
        // machine rather than from whatever virtualenv the developer running the suite happens
        // to have active, so a run reads the same here and on CI. A test that wants a particular
        // interpreter names it through `envs`, which is applied below and wins.
        .env_remove("VIRTUAL_ENV")
        .env_remove("VOLANT_PYTHON")
        // Nor does a run install Volant's runtime behind the test's back; a test that wants one
        // says so through `envs`.
        .env("VOLANT_RUNTIME", "system");
    for (name, value) in envs {
        command.env(name, value);
    }
    if let Some(dir) = path {
        command.env(
            "PATH",
            format!(
                "{}:{}",
                dir.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
    }
    if let Some(dir) = replace_path {
        command.env("PATH", dir.display().to_string());
    }
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    // Never the developer's terminal: a play that asks a question would wait for them.
    if stdin_line.is_none() {
        command.stdin(std::process::Stdio::null());
    }
    process::run_within(&mut command, deadline, stdin_line.map(str::as_bytes))
}

fn settings() -> insta::Settings {
    let mut s = insta::Settings::clone_current();
    s.add_filter(r#""start": "[^"]*""#, r#""start": "[time]""#);
    s.add_filter(r#""end": "[^"]*""#, r#""end": "[time]""#);
    s.add_filter(r#""delta": "[^"]*""#, r#""delta": "[time]""#);
    s.add_filter(r#"The error was: [^"]*"#, "The error was: [engine message]");
    s.add_filter(r"Origin: \S*/tests/fixtures/", "Origin: [fixtures]/");
    s
}

/// Measured on ansible-core 2.19.12 with two hosts and standard input not a terminal: a `pause`
/// runs for the first host alone.
#[test]
fn a_pause_runs_once_for_the_first_host() {
    let inventory = fixture("controller/two-hosts.ini");
    let run = |playbook: &str| {
        volant_within_full(
            &["playbook", "-i", &inventory, &fixture(playbook)],
            DEFAULT_DEADLINE,
            None,
            None,
            None,
            Some(""),
            &[],
        )
    };
    let out = run("controller/pause-once.yml");
    let text = String::from_utf8(out.stdout).unwrap();
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}{errors}");
    let task = |name: &str| {
        text.split(&format!("TASK [{name}] "))
            .nth(1)
            .and_then(|rest| rest.split("\n\n").next())
            .map(|block| block.lines().skip(1).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    assert_eq!(task("prompt"), ["ok: [h1]"], "{text}");
    assert_eq!(
        task("seen"),
        [
            "ok: [h1] => {",
            "    \"msg\": true",
            "}",
            "ok: [h2] => {",
            "    \"msg\": false",
            "}"
        ],
        "{text}"
    );
    assert_eq!(task("only h2"), ["skipping: [h1]"], "{text}");
    assert!(
        text.contains("h1                         : ok=2    changed=0    unreachable=0    failed=0    skipped=1")
            && text.contains("h2                         : ok=1    changed=0    unreachable=0    failed=0    skipped=0"),
        "{text}"
    );

    let out = run("controller/pause-fails.yml");
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(!text.contains("after") && !text.contains("[h2]"), "{text}");
    assert!(!text.contains("\nh2 "), "h2 has no recap entry: {text}");
}

/// A play whose pattern matches no host is skipped whole, so the pre-flight does not refuse a
/// prompting `pause` in it even on a terminal.
#[cfg(target_os = "linux")]
#[test]
fn a_prompting_pause_in_a_play_with_no_host_is_not_refused() {
    let command = format!(
        "'{}' playbook '{}'",
        env!("CARGO_BIN_EXE_volant"),
        fixture("controller/pause-no-host.yml")
    );
    // util-linux `script` runs the command with a terminal on its standard input; `-e` passes
    // its exit code through.
    let mut child = Command::new("script")
        .args(["-qec", &command, "/dev/null"])
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("this test needs util-linux `script` to give the run a terminal");
    let started = std::time::Instant::now();
    while child.try_wait().expect("script is waitable").is_none() {
        if started.elapsed() >= PROBE_DEADLINE {
            let _ = child.kill();
            panic!("volant under script did not finish within {PROBE_DEADLINE:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let out = child.wait_with_output().expect("script output");
    let text = String::from_utf8_lossy(&out.stdout).replace('\r', "");
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("skipping: no hosts matched"), "{text}");
    assert!(text.contains(r#""msg": "after""#), "{text}");
}

/// A run under util-linux `script`, which gives it a terminal. Output is read as it comes so a test
/// can answer a prompt only once it is shown; whatever is still running at the deadline is killed
/// by the fixture's name, the program under `script` included.
#[cfg(target_os = "linux")]
struct Pty {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    output: std::sync::mpsc::Receiver<Vec<u8>>,
    seen: String,
    marker: String,
}

#[cfg(target_os = "linux")]
impl Pty {
    fn start(args: &str, playbook: &str) -> Self {
        use std::io::Read as _;
        let marker = fixture(playbook);
        // `stty -a` last, to show the terminal's state once the run is over.
        let command = format!(
            "'{}' playbook {args} '{marker}'; echo EXIT=$?; stty -a",
            env!("CARGO_BIN_EXE_volant")
        );
        let mut child = Command::new("script")
            .args(["-qc", &command, "/dev/null"])
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("this test needs util-linux `script` to give the run a terminal");
        let mut stdout = child.stdout.take().expect("script's stdout");
        let (tx, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 || tx.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let input = child.stdin.take();
        Self {
            child,
            input,
            output,
            seen: String::new(),
            marker,
        }
    }

    fn kill(&mut self) {
        let _ = Command::new("pkill")
            .args(["-KILL", "-f", &self.marker])
            .status();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Reads until `needle` has been printed, or kills the run at the deadline.
    fn wait_for(&mut self, needle: &str) {
        let end = std::time::Instant::now() + PROBE_DEADLINE;
        while !self.seen.contains(needle) {
            let left = end.saturating_duration_since(std::time::Instant::now());
            if let Ok(bytes) = self.output.recv_timeout(left) {
                self.seen
                    .push_str(&String::from_utf8_lossy(&bytes).replace('\r', ""));
            } else {
                self.kill();
                panic!(
                    "`{needle}` never appeared within {PROBE_DEADLINE:?}: {}",
                    self.seen
                );
            }
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        use std::io::Write as _;
        let input = self.input.as_mut().expect("script's stdin");
        input.write_all(bytes).and_then(|()| input.flush()).unwrap();
    }

    /// Everything the run printed, up to the end of `stty -a`.
    fn finish(mut self) -> String {
        self.wait_for("EXIT=");
        self.wait_for("extproc");
        self.seen.clone()
    }
}

/// A `pause` without a duration prompts on a terminal and reports the answer in `user_input`;
/// a hidden answer is never echoed and the terminal echoes again afterwards.
#[cfg(target_os = "linux")]
#[test]
fn a_pause_on_a_terminal_reads_its_answer() {
    let mut run = Pty::start("", "controller/pause-answer.yml");
    run.wait_for("[pause]\nEnter name:");
    run.send(b"alice\n");
    run.wait_for("[pause]\nSecret (output is hidden):");
    run.send(b"s3cret\n");
    let text = run.finish();
    assert!(text.contains("EXIT=0"), "{text}");
    // The hidden answer is a secret of the run: what prints it masks it.
    assert!(text.contains("alice $REDACTED$ False"), "{text}");
    assert!(!text.contains("s3cret"), "the answer was echoed: {text}");
    let flags = text.split("EXIT=0").nth(1).unwrap();
    assert!(
        flags.split_whitespace().any(|flag| flag == "echo"),
        "echo was left off: {flags}"
    );
}

/// With two hosts the prompt is asked once and h2 registers nothing, as the reference does.
#[cfg(target_os = "linux")]
#[test]
fn a_pause_on_a_terminal_asks_once_for_two_hosts() {
    let inventory = fixture("controller/two-hosts.ini");
    let mut run = Pty::start(
        &format!("-i '{inventory}'"),
        "controller/pause-two-hosts.yml",
    );
    run.wait_for("[pause]\nEnter name:");
    run.send(b"alice\n");
    let text = run.finish();
    assert_eq!(text.matches("Enter name:").count(), 1, "{text}");
    assert!(
        text.contains("h1 alice") && text.contains("h2 none"),
        "{text}"
    );
}

/// Ctrl+C at the prompt ends the run: the read a person abandoned does not hold the process.
#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_at_a_pause_prompt_ends_the_run() {
    let mut run = Pty::start("", "controller/pause-only.yml");
    run.wait_for("[pause]\nEnter name:");
    run.send(&[3]);
    run.wait_for("EXIT=");
    run.kill();
}

/// `--start-at-task` leaves out the tasks in front of the first match, a first-task match still gathers
/// facts and runs an empty argument check first, as ansible-core 2.22.1 does, and a name nothing matches prints an empty recap, the error, and exit code 0.
#[rstest]
#[case::exact("controller/step.yml", "second task", &["second task", "third task", "tail task"])]
#[case::glob("controller/step.yml", "tai*", &["tail task"])]
#[case::first("controller/step.yml", "first task", &["Gathering Facts", "Validating arguments against arg spec None", "first task", "second task", "third task", "tail task"])]
#[case::none("controller/step.yml", "nomatch", &[])]
#[case::second_play("controller/step-two-plays.yml", "beta*", &["Gathering Facts", "Gathering Facts", "Validating arguments against arg spec None", "beta one", "beta two"])]
fn start_at_task_begins_at_the_first_match(
    #[case] book: &str,
    #[case] name: &str,
    #[case] ran: &[&str],
) {
    // A play that gathers facts needs the controller's ansible-core; without it the row has
    // nothing to say.
    let python = python::reference_python().map(|p| p.display().to_string());
    if ran.contains(&"Gathering Facts") && python.is_none() {
        return;
    }
    let envs: Vec<(&str, &str)> = python
        .iter()
        .map(|p| ("VOLANT_PYTHON", p.as_str()))
        .collect();
    let out = volant_within_env(
        &["playbook", "--start-at-task", name, &fixture(book)],
        PROBE_DEADLINE,
        &envs,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    let banners: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("TASK ["))
        .map(|l| l.split(']').next().unwrap())
        .collect();
    assert_eq!(banners, ran, "{text}");
    assert!(text.contains("PLAY [localhost]"), "{text}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.contains(&format!(
            "[ERROR]: No matching task \"{name}\" found. Note: --start-at-task can only follow static includes."
        )),
        ran.is_empty(),
        "{stderr}"
    );
}

/// `--step` without a terminal refuses at once, with the exit code of the reference's crash.
#[test]
fn step_without_a_terminal_stops_with_250() {
    let out = volant_within(
        &["playbook", "--step", &fixture("controller/step.yml")],
        PROBE_DEADLINE,
    );
    assert_eq!(out.status.code(), Some(250));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--step asks on the terminal"));
    assert!(out.stdout.is_empty());
}

/// `--step` asks per task: `n` skips it silently, `y` runs it, `c` runs it and stops the questions.
#[cfg(target_os = "linux")]
#[test]
fn step_asks_before_each_task_until_continue() {
    let mut run = Pty::start("--step", "controller/step.yml");
    let prompt = |task: &str| format!("Perform task: TASK: {task} (N)o/(y)es/(c)ontinue: ");
    run.wait_for(&prompt("first task"));
    run.send(
        b"n
",
    );
    run.wait_for(&prompt("second task"));
    run.send(
        b"y
",
    );
    run.wait_for(&prompt("third task"));
    run.send(
        b"c
",
    );
    let text = run.finish();
    assert!(text.contains("EXIT=0"), "{text}");
    assert!(!text.contains(&prompt("tail task")), "{text}");
    assert!(!text.contains("TASK [first task]"), "{text}");
    for shown in ["second task", "third task", "tail task"] {
        assert!(text.contains(&format!("TASK [{shown}]")), "{text}");
    }
    assert!(text.contains("ok=3 "), "{text}");
}

/// Under `free` and `host_pinned` the question is asked for each host and names it, and an answer
/// counts for that host alone.
#[cfg(target_os = "linux")]
#[rstest]
#[case::free("controller/step-free.yml")]
#[case::host_pinned("controller/step-host-pinned.yml")]
fn step_asks_for_each_host_that_runs_on_its_own(#[case] playbook: &str) {
    let mut run = Pty::start("--step -i h1,h2, -c local", playbook);
    let prompt =
        |host: &str| format!("Perform task: TASK: only task on {host} (N)o/(y)es/(c)ontinue: ");
    run.wait_for("(c)ontinue: ");
    // Either host may get to the question first.
    let (declined, accepted) = if run.seen.contains(&prompt("h1")) {
        ("h1", "h2")
    } else {
        ("h2", "h1")
    };
    run.wait_for(&prompt(declined));
    run.send(b"n\n");
    run.wait_for(&prompt(accepted));
    run.send(b"y\n");
    let text = run.finish();
    assert!(text.contains(&format!("ok: [{accepted}]")), "{text}");
    assert!(!text.contains(&format!("ok: [{declined}]")), "{text}");
}

/// The debugger prompt reads a pipe line by line: `p`, an empty line repeating it, a bare
/// expression, a name that is not there, `h`, then `c` keeps the failure.
#[test]
fn the_debugger_answers_its_commands_from_a_pipe() {
    let stdin = "p task\n\np host\np task_vars[\"x\"]\ntask_vars[\"y\"] = [1]\nlen(task_vars[\"y\"])\nfoo\nh c\nc\n";
    let out = volant_within_full(
        &["playbook", &fixture("controller/debugger.yml")],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some(stdin),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let prompt = "[localhost] TASK: failing (debug)> ";
    let expected = [
        "TASK: failing",
        "TASK: failing",
        "localhost",
        "1",
        "",
        "1",
        "***NameError:NameError(\"name 'foo' is not defined\")",
        "Continue to next result",
    ]
    // An assignment prints nothing, not even a newline: the next prompt follows on its line.
    .map(|line| {
        if line.is_empty() {
            prompt.to_string()
        } else {
            format!("{prompt}{line}\n")
        }
    })
    .concat();
    assert!(text.contains(&format!("{expected}{prompt}")), "{text}");
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("failed=1"), "{text}");
    assert!(!text.contains("TASK [after]"), "{text}");
}

/// `q`, and the end of a pipe, end the run with 99 and no recap.
#[rstest]
#[case::quit("q\n")]
#[case::end_of_input("")]
fn the_debugger_quits_on_q_and_on_the_end_of_input(#[case] stdin: &str) {
    let out = volant_within_full(
        &["playbook", &fixture("controller/debugger.yml")],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some(stdin),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(99), "{text}");
    assert!(
        text.contains("[localhost] TASK: failing (debug)> User interrupted execution"),
        "{text}"
    );
    assert!(!text.contains("PLAY RECAP"), "{text}");
}

/// `r` runs the task again with the arguments edited at the prompt, directly or through `u`:
/// the new result shows, no prompt follows it, and the first failure counts for nothing.
#[rstest]
#[case::edited_args("task.args[\"_raw_params\"] = \"true\"\nr\n")]
#[case::updated_vars("task_vars[\"cmd\"] = \"true\"\nu\nr\n")]
fn the_debugger_redoes_a_task_with_its_edits(#[case] stdin: &str) {
    let out = volant_within_full(
        &["playbook", &fixture("controller/debugger-redo.yml")],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some(stdin),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let (_, after) = text
        .split_once("(debug)> changed: [localhost]")
        .expect("the redo's result behind the last prompt");
    assert!(!after.contains("(debug)> "), "{text}");
    assert!(text.contains("TASK [after]"), "{text}");
    assert!(text.contains("ok=2    changed=1 "), "{text}");
    assert!(text.contains("failed=0"), "{text}");
}

/// A module that runs on the controller is redone with the arguments edited at the prompt, as
/// ansible-core 2.22.1 redoes it: the new value is data, so text typed as a condition is refused
/// and a template stays text, and an argument that did not render is replaced before the next try.
#[rstest]
#[case::assert_list("assert", "task.args['that'] = []", "All assertions passed")]
#[case::assert_bool("assert", "task.args['that'] = True", "All assertions passed")]
#[case::assert_text(
    "assert",
    "task.args['that'] = '1 == 1'",
    "Encountered untrusted template or expression."
)]
#[case::assert_msg("assert", "task.args['fail_msg'] = 'edited'", "\"msg\": \"edited\"")]
#[case::fail("fail", "task.args['msg'] = 'x {{ 1 }}'", "\"msg\": \"x {{ 1 }}\"")]
#[case::debug("debug", "task.args['msg'] = 'x {{ 1 }}'", "\"msg\": \"x {{ 1 }}\"")]
#[case::debug_var(
    "debug",
    "task.args = {'var': 'inventory_hostname'}",
    "Error while resolving `var` expression: Encountered untrusted template or expression."
)]
#[case::set_fact("set_fact", "task.args['x'] = 'x {{ 1 }}'", "\"x\": \"x {{ 1 }}\"")]
fn the_debugger_redoes_a_controller_module_with_its_edits(
    #[case] tag: &str,
    #[case] edit: &str,
    #[case] shown: &str,
) {
    let out = volant_within_full(
        &[
            "playbook",
            "-t",
            tag,
            &fixture("controller/debugger-redo-local.yml"),
        ],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some(&format!("{edit}\nr\nc\n")),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let (_, after) = text.split_once("(debug)> ").expect("the prompt");
    assert!(after.contains(shown), "{text}");
}

/// The edit holds for the next redo of the same task, and `u` takes it back.
#[test]
fn the_debugger_keeps_an_edit_until_the_task_is_updated() {
    let out = volant_within_full(
        &[
            "playbook",
            "-t",
            "fail",
            &fixture("controller/debugger-redo-local.yml"),
        ],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some("task.args['msg'] = 'edited'\nr\np task.args\nr\nu\nr\nc\n"),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let shown: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_once("\"msg\": \""))
        .map(|(_, msg)| msg.trim_end_matches("\"}"))
        .collect();
    assert_eq!(shown, ["written", "edited", "edited", "written"], "{text}");
    assert!(text.contains("(debug)> {'msg': 'edited'}"), "{text}");
}

/// A redo that fails again shows the failure and the prompt again.
#[test]
fn the_debugger_prompts_again_when_a_redo_fails() {
    let out = volant_within_full(
        &["playbook", &fixture("controller/debugger-redo.yml")],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some("r\nc\n"),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert_eq!(text.matches("(debug)> ").count(), 2, "{text}");
    assert_eq!(text.matches("fatal: [localhost]").count(), 2, "{text}");
    assert!(text.contains("failed=1"), "{text}");
}

/// `r` on a passed result under `throttle: 1`, with a fork per host and with one: the host at
/// the prompt gives its turn and fork back, so the other host still reaches its own prompt.
#[rstest]
#[case::two_forks(&[])]
#[case::one_fork(&["-f", "1"])]
fn the_debugger_redoes_under_throttle_and_few_forks(#[case] extra: &[&str]) {
    let inventory = fixture("controller/two-hosts.ini");
    let playbook = fixture("controller/debugger-throttle.yml");
    let mut args = vec!["playbook", "-i", &inventory];
    args.extend_from_slice(extra);
    args.push(&playbook);
    let out = volant_within_full(
        &args,
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some("r\nc\nc\n"),
        &[],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(text.matches("TASK: probe (debug)> ").count(), 3, "{text}");
    assert_eq!(text.matches("changed=1 ").count(), 2, "{text}");
}

/// `r` behind an include (same result, asked again), a loop (every item takes the edit) and an
/// unreachable host (line and prompt again), as measured on ansible-core 2.19.12.
#[rstest]
#[case::include(&["controller/debugger-redo-include.yml"], "r\nc\n", 0, 2, "\"msg\": \"included once\"", 1)]
#[case::loop_edited(&["controller/debugger-redo-loop.yml"], "task.args[\"_raw_params\"] = \"true\"\nr\n", 0, 2, "changed: [localhost] => (item=", 3)]
#[case::unreachable(&["-i", "controller/debugger-unreachable.ini", "controller/debugger-unreachable.yml"], "r\nc\n", 4, 2, "UNREACHABLE!", 2)]
fn the_debugger_redoes_every_kind_of_task(
    #[case] files: &[&str],
    #[case] stdin: &str,
    #[case] code: i32,
    #[case] prompts: usize,
    #[case] line: &str,
    #[case] lines: usize,
) {
    let mut args = vec!["playbook".to_string()];
    args.extend(files.iter().map(|f| {
        if f.starts_with('-') {
            (*f).to_string()
        } else {
            fixture(f)
        }
    }));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = volant_within_full(&args, DEFAULT_DEADLINE, None, None, None, Some(stdin), &[]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(code), "{text}");
    assert_eq!(text.matches("(debug)> ").count(), prompts, "{text}");
    assert_eq!(text.matches(line).count(), lines, "{text}");
}

/// A `debugger` value the reference does not know loads, and fails the task when it runs.
#[test]
fn an_invalid_debugger_value_fails_the_task_when_it_runs() {
    let out = volant_within(
        &["playbook", &fixture("controller/debugger-invalid.yml")],
        DEFAULT_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("TASK [failing]"), "{text}");
    assert!(
        text.contains("[ERROR]: Task failed: Error processing keyword 'debugger': 'sometimes' is not a valid value for debugger. Must be one of never, on_unreachable, on_skipped, on_failed, always"),
        "{text}"
    );
    assert!(
        text.contains("<<< caused by >>>\n\nError processing keyword 'debugger'."),
        "{text}"
    );
    assert!(!text.contains("TASK [after]"), "{text}");
}

/// `enable_task_debugger` in `ansible.cfg` opens the prompt on a failure without a keyword.
#[test]
fn the_debugger_opens_from_ansible_cfg() {
    let cfg = fixture("controller/debugger.cfg");
    let out = volant_within_full(
        &["playbook", &fixture("controller/debugger-default.yml")],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some("c\n"),
        &[("ANSIBLE_CONFIG", &cfg)],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains("[localhost] TASK: failing (debug)> "),
        "{text}"
    );
}

/// On a terminal the prompt waits for the operator's line.
#[cfg(target_os = "linux")]
#[test]
fn the_debugger_prompts_on_a_terminal() {
    let mut run = Pty::start("", "controller/debugger.yml");
    run.wait_for("[localhost] TASK: failing (debug)> ");
    run.send(b"p task.name\n");
    run.wait_for("'failing'");
    run.send(b"c\n");
    let text = run.finish();
    assert!(text.contains("EXIT=2"), "{text}");
}

/// `volant playbook --version` names Volant and the ansible-core release it matches.
#[test]
fn version_names_the_matching_ansible_core() {
    let out = volant_within(&["playbook", "--version"], PROBE_DEADLINE);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    let release = include_str!("golden/ANSIBLE_VERSION").trim();
    assert!(
        text.starts_with("volant ")
            && text.contains(&format!("(ansible-core {release} compatible)")),
        "{text}"
    );
}

/// `retries` is rendered per item, on the agent path, the controller-side one and an action
/// plugin's.
#[test]
fn retries_are_rendered_per_item() {
    let check = |text: &str, tasks: &[&str], changed: usize| {
        for task in tasks {
            assert!(
                text.contains(&format!(r#""msg": "{task} 1,2,-,-""#)),
                "{text}"
            );
            for (left, count) in [(1, 1), (0, 2)] {
                assert_eq!(
                    text.matches(&format!("[localhost]: {task} ({left} retries left)."))
                        .count(),
                    count,
                    "{text}"
                );
            }
        }
        assert_eq!(
            text.matches(
                r#""msg": "Task failed: Error processing keyword 'retries': The value 'x' could not be converted to 'int'.""#
            )
            .count(),
            tasks.len(),
            "{text}"
        );
        assert_eq!(
            text.matches(r#""changed": true"#).count(),
            changed,
            "{text}"
        );
    };
    let out = volant_within(
        &["playbook", &fixture("controller/retries-per-item.yml")],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    check(&text, &["remote", "local"], 0);
    // `copy` names a Python module, which the run builds before it starts.
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let out = volant_within_env(
        &[
            "playbook",
            &fixture("controller/retries-per-item-plugin.yml"),
        ],
        std::time::Duration::from_secs(120),
        &[("VOLANT_PYTHON", &python)],
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    check(&text, &["plugin"], 1);
}

/// `retries` and `delay` are converted as the reference converts them, and a `delay` its
/// `time.sleep` refuses fails the item after the retry line.
#[test]
fn retries_and_delay_are_converted_as_the_reference_does() {
    let out = volant_within(
        &["playbook", &fixture("controller/retry-values.yml")],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    for task in ["remote", "local"] {
        assert_eq!(
            text.matches(&format!("[localhost]: {task} (0 retries left)."))
                .count(),
            3,
            "{text}"
        );
    }
    for msg in [
        "Task failed: Invalid value NaN (not a number)",
        "Task failed: timestamp out of range for C PyTime_t",
        "Task failed: Error processing keyword 'delay': The value 'x' could not be converted to 'float'.",
        "Task failed: Error processing keyword 'retries': The value '2.5' could not be converted to 'int'.",
    ] {
        assert_eq!(
            text.matches(&format!(r#""msg": "{msg}""#)).count(),
            2,
            "{msg}: {text}"
        );
    }
}

/// A result's warnings are shown once by the driver, a module's and an action's alike, and are
/// registered.
#[test]
fn a_result_s_warnings_are_shown_once_and_registered() {
    let out = volant_within_full(
        &["playbook", &fixture("controller/pause-warning.yml")],
        DEFAULT_DEADLINE,
        None,
        None,
        None,
        Some(""),
        &[],
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}{errors}");
    assert_eq!(
        errors
            .matches("[WARNING]: Not waiting for response to prompt as stdin is not interactive")
            .count(),
        1,
        "{text}{errors}"
    );
    assert!(
        text.contains(
            "\"q.warnings\": [\n        \"Not waiting for response to prompt as stdin is not interactive\""
        ),
        "{text}"
    );
}

/// An agent that dies under its task fails that task the way ansible-core 2.19.12 fails a module
/// that dies: `rc` 143 for `kill $PPID`, and the host is not lost.
#[test]
fn an_agent_that_dies_mid_batch_fails_its_task() {
    let out = volant(&["playbook", &fixture("dying-agent.yml")]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains(r#"fatal: [localhost]: FAILED! => {"changed": false, "module_stderr": "Terminated\n", "module_stdout": "", "msg": "Module result deserialization failed: No start of json char found", "rc": 143}"#),
        "{text}"
    );
    assert!(
        !text.contains("Never reached"),
        "tasks after the failed one must not run: {text}"
    );
    assert!(text.contains("unreachable=0    failed=1"), "{text}");
    assert_eq!(out.status.code(), Some(2), "{text}");
}

#[test]
fn the_playbook_alias_takes_the_same_arguments() {
    let alias = Path::new(env!("CARGO_BIN_EXE_volant")).with_file_name("volant-playbook");
    let out = Command::new(alias)
        .args(["-i", &fixture("inventory.ini"), &fixture("site.yml")])
        .env("NO_COLOR", "1")
        .env("VOLANT_RUNTIME", "system")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
}

/// A skipped `meta` is no result the recap counts, and at `-v` it carries the reference's words.
#[test]
fn a_skipped_meta_says_what_the_reference_says_and_counts_for_nothing() {
    let out = volant(&[
        "playbook",
        "-v",
        "-i",
        &fixture("controller/two-hosts.ini"),
        &fixture("controller/meta-skipped.yml"),
    ]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    for line in [
        r#"skipping: [h1] => {"changed": false, "msg": "end_play", "skip_reason": "end_play conditional evaluated to False, continuing play"}"#,
        r#"skipping: [h1] => {"changed": false, "msg": "end_host conditional evaluated to false, continuing execution for h1", "skip_reason": "end_host conditional evaluated to False, continuing execution for h1"}"#,
        r#"skipping: [h1] => {"changed": false, "msg": "flush_handlers", "skip_reason": "flush_handlers conditional evaluated to False, not running handlers for h1"}"#,
        r#"skipping: [h1] => {"changed": false, "msg": "clear_facts", "skip_reason": "clear_facts conditional evaluated to False, not clearing facts and fact cache for h1"}"#,
        r#"skipping: [h1] => {"changed": false, "msg": "clear_host_errors", "skip_reason": "clear_host_errors conditional evaluated to False, not clearing host error state for h1"}"#,
        r#"skipping: [h1] => {"changed": false, "msg": "end_batch", "skip_reason": "end_batch conditional evaluated to False, continuing current batch"}"#,
    ] {
        assert!(
            text.contains(line),
            "missing {line}:
{text}"
        );
    }
    assert!(!text.contains("skipped=1"), "{text}");
}

#[test]
fn a_deferred_render_error_does_not_resurrect_a_host_that_already_failed() {
    let out = volant(&[
        "playbook",
        "-i",
        &fixture("vars/inventory.ini"),
        &fixture("deferred-error-after-failure.yml"),
    ]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    let survivors = text
        .split("TASK [Survivors only]")
        .nth(1)
        .expect("second play ran");
    assert!(survivors.contains("changed: [alpha]"), "{text}");
    assert!(
        !survivors.contains("[beta]"),
        "beta must be gone from the second play: {text}"
    );
    assert!(
        text.contains(
            "beta                       : ok=0    changed=0    unreachable=0    failed=1"
        ),
        "{text}"
    );
}

#[test]
fn ansible_cfg_supplies_the_inventory_when_none_is_given() {
    let out = volant_within_env(
        &["playbook", &fixture("cfg/site.yml")],
        DEFAULT_DEADLINE,
        &[("ANSIBLE_CONFIG", &fixture("cfg/ansible.cfg"))],
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("ok: [one]") && text.contains("ok: [two]"),
        "{text}"
    );
}

#[test]
fn a_limit_that_matches_nothing_is_an_error() {
    let out = volant(&[
        "playbook",
        "-i",
        &fixture("cfg/hosts.ini"),
        "-l",
        "nobody",
        &fixture("cfg/site.yml"),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no hosts"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A `--limit` naming a host that is not there narrows the run and says so, rather than narrowing
/// it silently.
#[test]
fn a_limit_naming_a_host_that_is_not_there_warns_and_runs_the_rest() {
    let out = volant(&[
        "playbook",
        "-i",
        &fixture("cfg/hosts.ini"),
        "-l",
        "one,not-a-host",
        &fixture("cfg/site.yml"),
    ]);
    let text = String::from_utf8(out.stdout).unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}\n{err}");
    assert!(
        format!("{text}{err}")
            .contains("Could not match supplied host pattern, ignoring: not-a-host"),
        "the mistyped name is named: {text}\n{err}"
    );
    assert!(
        text.contains("ok: [one]") && !text.contains("ok: [two]"),
        "the limit still applies: {text}"
    );
}

/// A playbook that is there and does not parse exits 4, not 1.
#[test]
fn a_playbook_that_does_not_parse_exits_4() {
    let dir = std::env::temp_dir().join(format!("volant-parse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cases = [
        ("yaml.yml", "- hosts: all\n  tasks: [unclosed\n"),
        (
            "keyword.yml",
            "- hosts: all\n  strategy: mitogen_free\n  tasks: []\n",
        ),
        ("not-a-list.yml", "hosts: all\n"),
    ];
    for (name, body) in cases {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let out = volant(&["playbook", &path.display().to_string()]);
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(4), "{name}: {err}");
        assert!(
            String::from_utf8_lossy(&out.stdout).is_empty(),
            "{name}: nothing runs"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A configuration file that is there and cannot be read is ignored, and the run goes on.
#[test]
fn an_unreadable_ansible_cfg_is_ignored_with_a_warning() {
    let dir = std::env::temp_dir().join(format!("volant-badcfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("ansible.cfg");
    std::fs::write(&cfg, b"[defaults]\ninventory = ./hosts.ini\n# \xff\xfe\n").unwrap();
    let out = volant_within_env(
        &["playbook", &fixture("cfg/site.yml")],
        DEFAULT_DEADLINE,
        &[("ANSIBLE_CONFIG", &cfg.display().to_string())],
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(
        out.status.code(),
        Some(0),
        "the reference runs the playbook and exits 0: {text}\n{err}"
    );
    assert!(
        err.contains("[WARNING]") && err.contains("ansible.cfg"),
        "the file it could not read is named: {text}\n{err}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A planted `ansible.cfg` in a world-writable directory (sticky bit or not) is ignored with the
/// reference's warning on stderr; a directory without the world-write bit is read as before.
#[rstest]
#[case::world_writable(0o777, false)]
#[case::sticky_and_world_writable(0o1777, false)]
#[case::only_the_world_bit(0o757, false)]
#[case::group_writable(0o770, true)]
#[case::owner_only(0o755, true)]
fn an_ansible_cfg_in_a_world_writable_directory_is_ignored_with_a_warning(
    #[case] mode: u32,
    #[case] read: bool,
) {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let work = dir.path();
    std::fs::write(
        work.join("ansible.cfg"),
        "[defaults]\nvault_password_file = ./pw.sh\n",
    )
    .unwrap();
    std::fs::write(work.join("pw.sh"), "#!/bin/sh\ntouch PLANTED\necho pw\n").unwrap();
    std::fs::set_permissions(work.join("pw.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        work.join("inventory.ini"),
        "[all]\nh1 ansible_connection=local\n",
    )
    .unwrap();
    std::fs::write(
        work.join("playbook.yml"),
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - debug:\n        msg: hi\n",
    )
    .unwrap();
    std::fs::set_permissions(work, std::fs::Permissions::from_mode(mode)).unwrap();
    let out = volant_within_full(
        &["playbook", "-i", "inventory.ini", "playbook.yml"],
        DEFAULT_DEADLINE,
        None,
        None,
        Some(work),
        None,
        &[("HOME", &home.path().display().to_string())],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}\n{err}");
    assert!(
        text.contains("\"msg\": \"hi\""),
        "the play still runs: {text}\n{err}"
    );
    assert_eq!(work.join("PLANTED").exists(), read, "{text}\n{err}");
    let warning = format!(
        "[WARNING]: Ansible is being run in a world writable directory ({}), ignoring it as an \
         ansible.cfg source. For more information see \
         https://docs.ansible.com/ansible/devel/reference_appendices/config.html#cfg-in-world-writable-dir\n",
        work.canonicalize().unwrap().display()
    );
    assert_eq!(err.contains(&warning), !read, "{err}");
    assert!(
        !text.contains("world writable"),
        "the warning is on stderr: {text}"
    );
    std::fs::set_permissions(work, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_agent_connection_survives_across_plays() {
    let out = volant(&["playbook", &fixture("reuse.yml")]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(r#""msg": "same""#),
        "the shell's parent must be the same agent in both plays: {text}"
    );
}

/// Six one-second sleeps, run six at a time and then one at a time.
#[test]
fn forks_bounds_the_hosts_running_at_once() {
    let dir = std::env::temp_dir().join(format!("volant-forks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let inv: String = (1..=6).fold(String::new(), |mut out, i| {
        let _ = writeln!(out, "h{i} ansible_connection=local");
        out
    });
    std::fs::write(dir.join("inv.ini"), inv).unwrap();
    std::fs::write(
        dir.join("sleep.yml"),
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - shell: sleep 1\n",
    )
    .unwrap();
    let inv_path = dir.join("inv.ini").display().to_string();
    let pb = dir.join("sleep.yml").display().to_string();
    let started = std::time::Instant::now();
    let out = volant(&["playbook", "-i", &inv_path, "-f", "6", &pb]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let wide = started.elapsed();
    let started = std::time::Instant::now();
    let out = volant(&["playbook", "-i", &inv_path, "-f", "1", &pb]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let narrow = started.elapsed();
    assert!(
        narrow.as_secs_f64() >= 5.0,
        "forks=1 must serialise six one-second sleeps (narrow {narrow:?})"
    );
    assert!(
        wide.as_secs_f64() < 3.0,
        "forks=6 must run six one-second sleeps together (wide {wide:?})"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A run setting nobody can use is refused before any play, with the reference's code and words;
/// a `remote_tmp` whose `~` names a user is not one of them.
#[rstest]
#[case::zero_forks(&["-f", "0"], &[], 2, &["The number of processes (--forks) must be >= 1"])]
#[case::unparsable_forks_in_ansible_cfg(
    &[],
    &[("ANSIBLE_CONFIG", "cfg/bad-forks.cfg")],
    5,
    &["Config 'DEFAULT_FORKS'", "Invalid value provided for 'integer'"]
)]
#[case::a_substitution_in_remote_tmp_s_home_part(
    &[],
    &[("ANSIBLE_CONFIG", "cfg/bad-remote-tmp.cfg")],
    5,
    &["~$(id)/x"]
)]
#[case::a_bare_tilde(&[], &[("ANSIBLE_CONFIG", "cfg/ansible.cfg"), ("ANSIBLE_REMOTE_TMP", "~")], 0, &[])]
#[case::a_tilde_user(&[], &[("ANSIBLE_CONFIG", "cfg/ansible.cfg"), ("ANSIBLE_REMOTE_TMP", "~root")], 0, &[])]
#[case::a_dotted_tilde_user(
    &[],
    &[("ANSIBLE_CONFIG", "cfg/ansible.cfg"), ("ANSIBLE_REMOTE_TMP", "~some.user-1")],
    0,
    &[]
)]
fn a_run_setting_is_refused_before_any_play_or_honoured(
    #[case] flags: &[&str],
    #[case] envs: &[(&str, &str)],
    #[case] code: i32,
    #[case] says: &[&str],
) {
    // A configuration file is a fixture; any other value is passed as written.
    let envs: Vec<(&str, String)> = envs
        .iter()
        .map(|(k, v)| {
            let v = if v.ends_with(".cfg") {
                fixture(v)
            } else {
                (*v).to_string()
            };
            (*k, v)
        })
        .collect();
    let envs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut args = vec!["playbook"];
    args.extend_from_slice(flags);
    let book = if flags.is_empty() {
        fixture("cfg/site.yml")
    } else {
        fixture("site.yml")
    };
    args.push(&book);
    let out = volant_within_env(&args, DEFAULT_DEADLINE, &envs);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(code), "{stdout}\n{stderr}");
    for words in says {
        assert!(stderr.contains(words), "{stderr}");
    }
    if code != 0 {
        assert!(!stdout.contains("PLAY"), "a refusal runs no play: {stdout}");
    }
}

/// The reference reports the run's own `forks` through `ansible_forks`, whatever the host
/// count; a fixed five would have lied as soon as `-f` existed.
#[test]
fn ansible_forks_reports_the_run_setting() {
    let out = volant(&["playbook", "-f", "3", &fixture("forks-var.yml")]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains(r#""ansible_forks": 3"#), "{text}");
    let out = volant(&["playbook", &fixture("forks-var.yml")]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains(r#""ansible_forks": 5"#),
        "the default is five: {text}"
    );
}

/// The account these tests escalate from. Asked of the system rather than read from `USER`,
/// which a container or a service manager can leave unset while the account is perfectly real.
fn me() -> String {
    let out = Command::new("id").arg("-un").output().unwrap();
    assert!(out.status.success(), "'id -un' failed");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A directory holding one executable `sudo` that behaves the way `body` says, first on `PATH`.
fn fake_sudo(name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sudo = dir.join("sudo");
    std::fs::write(&sudo, body).unwrap();
    std::fs::set_permissions(&sudo, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// An `ssh` on `PATH` that prints its own command line and fails the way an unreachable host does.
fn fake_ssh_echoing(name: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ssh = dir.join("ssh");
    std::fs::write(&ssh, "#!/bin/sh\necho \"fake-ssh $*\" >&2\nexit 255\n").unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// A host that is this machine behind fakes: `ssh` runs the remote command here, `su` prompts,
/// reads one line and lets the command in only for `FAKE_SU_PASSWORD` (or says nothing at all
/// under `FAKE_SU_SILENT`), logging its arguments, and `stty` succeeds without a terminal. The
/// `su` path runs end to end with no terminal and no second account; `ssh_e2e` has the real one.
fn fake_su_host(name: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let scripts = [
        (
            "ssh",
            "#!/bin/sh\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\n[ $# -gt 1 ] || exit 0\nexec sh -c \"$2\"\n",
        ),
        (
            "su",
            "#!/bin/sh\necho \"$*\" >> \"$FAKE_SU_LOG\"\n[ -n \"$FAKE_SU_SILENT\" ] && exec sleep 600\nprintf 'Password: '\nIFS= read -r answer\nif [ \"$answer\" != \"$FAKE_SU_PASSWORD\" ]; then printf '\\r\\nsu: Authentication failure\\r\\n'; exit 1; fi\nprintf '\\r\\n'\nwhile [ $# -gt 0 ] && [ \"$1\" != -c ]; do shift; done\nexec sh -c \"$2\"\n",
        ),
        ("stty", "#!/bin/sh\nexit 0\n"),
    ];
    for (file, body) in scripts {
        let path = dir.join("bin").join(file);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The agent this workspace built, under the name the controller uploads to a host of this
    // machine's architecture.
    let triple = volant::transport::triple_for(std::env::consts::ARCH)
        .expect("this architecture has an agent triple");
    std::os::unix::fs::symlink(
        std::path::PathBuf::from(env!("CARGO_BIN_EXE_volant")).with_file_name("volant-agent"),
        dir.join("agents").join(format!("volant-agent-{triple}")),
    )
    .unwrap();
    dir
}

/// `su` through [`fake_su_host`]: the password answers the prompt, off every command line; a wrong,
/// a missing one and a silent `su` end as the reference ends them (`-T 1`: a 3-second timeout).
#[rstest]
#[case::the_password(Some("s3cret-su"), false, 0, "changed: [box]")]
#[case::a_wrong_password(
    Some("wrong"),
    false,
    2,
    r#"fatal: [box]: FAILED! => {"changed": false, "msg": "Task failed: Incorrect su password"}"#
)]
#[case::no_password(
    None,
    false,
    4,
    "Task failed: Timeout (3s) waiting for privilege escalation prompt:"
)]
#[case::no_prompt(
    Some("s3cret-su"),
    true,
    4,
    "Task failed: Timeout (3s) waiting for privilege escalation prompt:"
)]
fn su_answers_its_prompt_with_the_password(
    #[case] password: Option<&str>,
    #[case] silent: bool,
    #[case] code: i32,
    #[case] says: &str,
) {
    let dir = fake_su_host(&format!("su-{code}-{silent}"));
    let mut inventory = format!(
        "box ansible_host=fake-host ansible_remote_tmp={}\n",
        dir.join("remote").display()
    );
    if let Some(password) = password {
        inventory = inventory.replace('\n', &format!(" ansible_become_password={password}\n"));
    }
    std::fs::write(dir.join("inv.ini"), inventory).unwrap();
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: box\n  gather_facts: false\n  tasks:\n    - command: id -un\n      become: true\n      become_method: su\n",
    )
    .unwrap();
    let log = dir.join("su.log");
    let (inv, play, log_text, agents) = (
        dir.join("inv.ini").display().to_string(),
        dir.join("play.yml").display().to_string(),
        log.display().to_string(),
        dir.join("agents").display().to_string(),
    );
    let mut envs = vec![
        ("FAKE_SU_PASSWORD", "s3cret-su"),
        ("FAKE_SU_LOG", log_text.as_str()),
        ("VOLANT_AGENT_DIR", agents.as_str()),
    ];
    if silent {
        envs.push(("FAKE_SU_SILENT", "1"));
    }
    let out = volant_within_with_path(
        &["playbook", "-T", "1", "-i", &inv, &play],
        DEFAULT_DEADLINE,
        Some(&dir.join("bin")),
        &envs,
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(code), "{text}");
    assert!(text.contains(says), "{text}");
    let asked = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        asked.starts_with("root -c "),
        "su was run for root: {asked}"
    );
    assert!(
        !asked.contains("s3cret-su") && !text.contains("s3cret-su"),
        "the password reaches neither su's arguments nor the output"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// [`fake_su_host`] with an `ssh` that wants a password. It logs its program name and arguments
/// to `ssh.log` and its environment to `ssh.log.env`, and lets the command in only when it was
/// started with `BatchMode=no` and its askpass answers the password in `expected`. Anything else
/// is `Permission denied`, as `sshd` says it. `ssh-alt` is the same program under another name.
fn fake_password_host(name: &str, expected: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = fake_su_host(name);
    std::fs::write(dir.join("expected"), expected).unwrap();
    let script = "#!/bin/sh\n\
        printf '%s\n' \"$0 $*\" >> \"$FAKE_SSH_DIR/ssh.log\"\n\
        env | sort >> \"$FAKE_SSH_DIR/ssh.log.env\"\n\
        ask=\n\
        case \" $* \" in *' BatchMode=no '*) ask=1;; esac\n\
        given=\n\
        [ -n \"$ask\" ] && [ -n \"$SSH_ASKPASS\" ] && given=$(\"$SSH_ASKPASS\" \"tester@fake-host's password: \")\n\
        if [ \"$given\" != \"$(cat \"$FAKE_SSH_DIR/expected\")\" ]; then\n\
          echo 'tester@fake-host: Permission denied (publickey,password).' >&2\n\
          exit 255\n\
        fi\n\
        while [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\n\
        [ $# -gt 1 ] || exit 0\n\
        exec sh -c \"$2\"\n";
    for file in ["ssh", "ssh-alt"] {
        let path = dir.join("bin").join(file);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

/// A password variable reaches `ssh` only through `SSH_ASKPASS`, in the reference's name order and
/// over the password file: at `-vvvv` no output, argument or environment holds it.
#[rstest]
#[case::password("ansible_password=s3cret-conn-pw", &[], 0, "changed: [box]")]
#[case::ssh_pass("ansible_ssh_pass=s3cret-conn-pw", &[], 0, "changed: [box]")]
#[case::ssh_password("ansible_ssh_password=s3cret-conn-pw", &[], 0, "changed: [box]")]
#[case::ssh_pass_over_password(
    "ansible_password=wrong-conn-pw ansible_ssh_pass=s3cret-conn-pw", &[], 0, "changed: [box]"
)]
#[case::password_under_ssh_pass(
    "ansible_password=s3cret-conn-pw ansible_ssh_pass=wrong-conn-pw", &[], 4, "Permission denied"
)]
#[case::wrong_password("ansible_password=wrong-conn-pw", &[], 4, "Permission denied")]
#[case::empty_password("ansible_password=''", &[], 4, "Permission denied")]
#[case::no_password("", &[], 4, "Permission denied")]
#[case::variable_over_file(
    "ansible_password=s3cret-conn-pw", &["wrong-conn-pw"], 0, "changed: [box]"
)]
#[case::wrong_variable_over_file(
    "ansible_password=wrong-conn-pw", &["s3cret-conn-pw"], 4, "Permission denied"
)]
#[case::file_alone("", &["s3cret-conn-pw"], 0, "changed: [box]")]
#[case::own_ssh_program(
    "ansible_password=s3cret-conn-pw ansible_ssh_executable={dir}/bin/ssh-alt", &[], 0, "changed: [box]"
)]
fn a_connection_password_variable_reaches_ssh_through_askpass_only(
    #[case] vars: &str,
    #[case] file: &[&str],
    #[case] code: i32,
    #[case] says: &str,
) {
    // One directory per case: the cases run side by side under `cargo test`.
    let name = {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (vars, file).hash(&mut hasher);
        format!("pw-{:x}", hasher.finish())
    };
    let dir = fake_password_host(&name, "s3cret-conn-pw");
    let vars = vars.replace("{dir}", &dir.display().to_string());
    std::fs::write(
        dir.join("inv.ini"),
        format!(
            "box ansible_host=fake-host ansible_user=tester ansible_remote_tmp={} {vars}\n",
            dir.join("remote").display()
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: box\n  gather_facts: false\n  tasks:\n    - command: id -un\n",
    )
    .unwrap();
    let (inv, play, agents, dir_text) = (
        dir.join("inv.ini").display().to_string(),
        dir.join("play.yml").display().to_string(),
        dir.join("agents").display().to_string(),
        dir.display().to_string(),
    );
    let mut args = vec!["playbook", "-vvvv", "-i", &inv];
    let file_text;
    if let Some(password) = file.first() {
        std::fs::write(dir.join("conn.pw"), password).unwrap();
        file_text = dir.join("conn.pw").display().to_string();
        args.extend(["--connection-password-file", &file_text]);
    }
    args.push(&play);
    let out = volant_within_with_path(
        &args,
        DEFAULT_DEADLINE,
        Some(&dir.join("bin")),
        &[("VOLANT_AGENT_DIR", &agents), ("FAKE_SSH_DIR", &dir_text)],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(code), "{text}");
    assert!(text.contains(says), "{text}");
    let ran = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
    let (log, env) = (ran("ssh.log"), ran("ssh.log.env"));
    assert!(!log.is_empty(), "the fake ssh never ran: {text}");
    for password in ["s3cret-conn-pw", "wrong-conn-pw"] {
        for (what, seen) in [
            ("the output", &text),
            ("an argument of ssh", &log),
            ("the environment of ssh", &env),
        ] {
            assert!(!seen.contains(password), "{password} is in {what}:\n{seen}");
        }
    }
    if vars.contains("ssh_executable") {
        assert!(
            log.lines().all(|line| line.contains("/bin/ssh-alt ")),
            "a call went to another program than the host named: {log}"
        );
    }
    if let Some(offered) = env
        .lines()
        .find_map(|line| line.strip_prefix("VOLANT_ASKPASS_FILE="))
    {
        assert!(
            !Path::new(offered).exists(),
            "the password file outlived the run: {offered}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A `python3` on `PATH` with no ansible-core behind it, so a probe that needs the controller to
/// have none reads the same on a machine that has one.
fn fake_python3_without_ansible(name: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let python = dir.join("python3");
    std::fs::write(&python, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// Needs passwordless sudo for the current user, as on the development machine and on the CI
/// runner.
#[test]
fn become_switches_user_and_back() {
    let out = volant(&["playbook", &fixture("become.yml")]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains(&format!(r#""msg": "root then {}""#, me())),
        "{text}"
    );
}

/// Six escalated tasks, each closing its batch with a `register`.
#[test]
fn escalated_links_survive_a_batch_that_a_register_closed() {
    let escalations = |envs: &[(&str, &str)]| {
        let dir = fake_sudo(
            "countsudo",
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$VOLANT_SUDO_LOG\"\n\
             while [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
        );
        let log = dir.join("sudo.log");
        let mut all = vec![("VOLANT_SUDO_LOG", log.display().to_string())];
        all.extend(envs.iter().map(|(k, v)| (*k, (*v).to_string())));
        let borrowed: Vec<(&str, &str)> = all.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let out = volant_within_with_path(
            &["playbook", &fixture("become-registered.yml")],
            DEFAULT_DEADLINE,
            Some(&dir),
            &borrowed,
        );
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let recorded = std::fs::read_to_string(&log).expect("the fake sudo wrote its log");
        let launches = recorded.lines().count();
        let _ = std::fs::remove_dir_all(&dir);
        (launches, recorded)
    };

    let (batched, recorded) = escalations(&[("VOLANT_BATCHING", "1")]);
    assert_eq!(
        batched, 1,
        "one escalated agent for six tasks with batching:\n{recorded}"
    );
    let (strict, recorded) = escalations(&[]);
    assert_eq!(
        strict, 1,
        "one escalated agent for six tasks under the strict default too:\n{recorded}"
    );
}

/// One fork, two hosts, and a step waiting for the other host right behind a `register` that
/// ended a batch: the run finishes, with and without batching.
#[rstest]
fn a_barrier_behind_a_registered_task_opens_with_one_fork(#[values(false, true)] batching: bool) {
    let envs: &[(&str, &str)] = if batching {
        &[("VOLANT_BATCHING", "1")]
    } else {
        &[]
    };
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            &fixture("vars/inventory.ini"),
            "-f",
            "1",
            &fixture("hostvars-barrier.yml"),
        ],
        std::time::Duration::from_secs(20),
        envs,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("stamped-alpha"), "beta read alpha: {text}");
    assert_eq!(
        text.matches("failed=0").count(),
        2,
        "both hosts reach the recap: {text}"
    );
}

/// One fork, two hosts, and a flush point behind a `register` that ended a batch: the run
/// finishes, with and without batching.
#[rstest]
fn a_flush_point_behind_a_registered_task_opens_with_one_fork(
    #[values(false, true)] batching: bool,
) {
    let envs: &[(&str, &str)] = if batching {
        &[("VOLANT_BATCHING", "1")]
    } else {
        &[]
    };
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            &fixture("handlers/inv.ini"),
            "-f",
            "1",
            &fixture("handlers/flush-behind-a-register.yml"),
        ],
        std::time::Duration::from_secs(20),
        envs,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        text.matches("handler-ran").count(),
        2,
        "the handler runs on both hosts: {text}"
    );
    assert_eq!(
        text.matches("ok=3").count(),
        2,
        "both hosts reach the recap: {text}"
    );
}

/// An escalation that cannot happen fails the task, never the host: a `sudo` wanting a password,
/// one refusing the password given, and no `sudo` at all.
#[rstest]
#[case::a_missing_password(
    Some("#!/bin/sh\necho 'sudo: a password is required' >&2\nexit 1\n"),
    None,
    "sudo: a password is required"
)]
#[case::a_rejected_password(
    Some(
        "#!/bin/sh\n\
         while [ \"$1\" != -p ]; do shift; done\n\
         echo \"$2\" >&2\n\
         read -r given\n\
         echo 'Sorry, try again.' >&2\n\
         echo \"$2\" >&2\n\
         read -r given\n"
    ),
    Some("not-the-password\n"),
    "Duplicate become password prompt encountered"
)]
#[case::no_sudo_at_all(None, None, "sudo")]
fn an_escalation_that_cannot_happen_fails_the_task(
    #[case] sudo: Option<&str>,
    #[case] password: Option<&str>,
    #[case] says: &str,
) {
    let dir = if let Some(body) = sudo {
        fake_sudo(&format!("sudo-{}", says.len()), body)
    } else {
        let dir = std::env::temp_dir().join(format!("volant-nosudo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let book = fixture("become.yml");
    let args: Vec<&str> = if password.is_some() {
        vec!["playbook", "-K", &book]
    } else {
        vec!["playbook", &book]
    };
    // A fake `sudo` goes in front of the real one; with none, `PATH` holds nothing at all.
    let (front, only) = if sudo.is_some() {
        (Some(dir.as_path()), None)
    } else {
        (None, Some(dir.as_path()))
    };
    let out = volant_within_full(&args, DEFAULT_DEADLINE, front, only, None, password, &[]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("fatal: [localhost]: FAILED!") && text.contains(says),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !text.contains("UNREACHABLE"),
        "escalation failure is a task failure: {text}"
    );
    assert_eq!(out.status.code(), Some(2), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `become_method` other than `sudo` and `su` stops the run before anything executes, named.
#[test]
fn unsupported_become_methods_are_refused_by_name() {
    let dir = std::env::temp_dir().join(format!("volant-su-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("su.yml");
    std::fs::write(
        &path,
        "- hosts: localhost\n  gather_facts: false\n  become: true\n  become_method: doas\n  tasks:\n    - command: \"true\"\n",
    )
    .unwrap();
    let out = volant(&["playbook", &path.display().to_string()]);
    assert_eq!(out.status.code(), Some(2));
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        text.contains("doas") && text.contains("not supported"),
        "{text}"
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).is_empty(),
        "nothing runs: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let out = volant_within_env(
        &["playbook", &fixture("become.yml")],
        DEFAULT_DEADLINE,
        &[("ANSIBLE_BECOME_METHOD", "doas")],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("doas"),
        "the environment variable is refused by name too: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The same environment against a playbook that escalates nowhere: the method is never used,
    // so there is nothing to refuse. Refusing here would abort every run on a machine whose
    // operator set the variable for something else entirely.
    let plain = dir.join("plain.yml");
    std::fs::write(
        &plain,
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug:\n        msg: nothing escalates here\n",
    )
    .unwrap();
    let out = volant_within_env(
        &["playbook", &plain.display().to_string()],
        DEFAULT_DEADLINE,
        &[("ANSIBLE_BECOME_METHOD", "doas")],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "a run that never escalates is unaffected: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("nothing escalates here"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Runs `volant` with `dir` first on `PATH` and one line written to stdin, which is where `-K`
/// reads from. The line is a fixture, never a credential: the fake `sudo` these tests put on
/// `PATH` rejects whatever it is given.
fn volant_feeding_stdin(args: &[&str], dir: &Path, line: &str) -> Output {
    volant_within_full(
        args,
        DEFAULT_DEADLINE,
        Some(dir),
        None,
        None,
        Some(line),
        &[],
    )
}

/// The only path the password itself travels: `sudo -S` asks with its prompt and reads it off the
/// link's stdin, ahead of the first protocol frame.
#[test]
fn a_correct_sudo_password_is_consumed_before_the_first_frame() {
    let expected = format!("only-this-run-{}", std::process::id());
    let dir = fake_sudo(
        "goodpassword",
        &format!(
            "#!/bin/sh\n\
             while [ \"$1\" != -p ]; do shift; done\n\
             echo \"$2\" >&2\n\
             IFS= read -r given\n\
             [ \"$given\" = {expected} ] || {{ echo 'sudo: Sorry, try again.' >&2; exit 1; }}\n\
             while [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\n\
             shift\n\
             exec \"$@\"\n"
        ),
    );
    let out = volant_feeding_stdin(
        &["playbook", "-K", &fixture("become-password.yml")],
        &dir,
        &format!("{expected}\n"),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains(r#""msg": "escalated""#), "{text}");
    assert!(
        !text.contains(&expected),
        "the password never reaches the output: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `sudo` that reads no password is never written one, or the line would be read as the agent's
/// first frame.
#[test]
fn a_sudo_that_reads_no_password_is_never_written_one() {
    let dir = fake_sudo(
        "nopasswd",
        "#!/bin/sh\n\
         while [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\n\
         shift\n\
         exec \"$@\"\n",
    );
    let answer = format!("only-this-run-{}", std::process::id());
    let out = volant_feeding_stdin(
        &["playbook", "-K", &fixture("become-password.yml")],
        &dir,
        &format!("{answer}\n"),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains(r#""msg": "escalated""#),
        "the agent's first frame is the handshake, not the password: {text}"
    );
    assert!(!text.contains("UNREACHABLE"), "{text}");
    assert!(
        !text.contains(&answer) && !String::from_utf8_lossy(&out.stderr).contains(&answer),
        "the password never reaches the output: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A directory of its own, an inventory of two local hosts, and the file they append to, for
/// the two order tests below. `slug` keeps the two apart, since they share a process.
fn two_hosts_and_a_trace(slug: &str) -> (std::path::PathBuf, String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("volant-{slug}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let inventory = dir.join("inv.ini");
    std::fs::write(
        &inventory,
        "alpha ansible_connection=local\nbeta ansible_connection=local\n",
    )
    .expect("an inventory");
    let trace = dir.join("trace");
    (dir.clone(), inventory.display().to_string(), trace)
}

/// The trace the fixture wrote, split into the host that appended each line and the task that
/// made it. Which of the two hosts is served first is a race -- with one fork they queue on the
/// same permit and either may take it -- so what a test asserts is the shape of the sequence,
/// never the names in it.
fn trace_steps(trace: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(trace)
        .expect("the trace")
        .lines()
        .map(|line| {
            let (host, step) = line.rsplit_once('-').expect("a host-step line");
            (host.to_string(), step.to_string())
        })
        .collect()
}

/// `linear` means the hosts of a batch meet in front of every task. Two hosts append a line each to
/// one file, twice; with one fork the order is fully determined, and it says which engine ran.
#[test]
fn every_task_is_a_barrier_by_default() {
    let (dir, inventory, trace) = two_hosts_and_a_trace("order-strict");

    let out = volant_within(
        &[
            "playbook",
            "-i",
            &inventory,
            "-f",
            "1",
            "-e",
            &format!("trace={}", trace.display()),
            &fixture("order/shared-file.yml"),
        ],
        std::time::Duration::from_secs(60),
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let steps = trace_steps(&trace);
    let order: Vec<&str> = steps.iter().map(|(_, step)| step.as_str()).collect();
    assert_eq!(
        order,
        ["1", "1", "2", "2"],
        "both hosts must finish task 1 before either starts task 2: {steps:?}"
    );
    assert_ne!(
        steps[0].0, steps[1].0,
        "one line per host per task: {steps:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The other direction: with batching asked for, a host carries on through the tasks between two
/// barriers, which is the whole point of the option.
#[test]
fn batching_lets_a_host_run_ahead_when_it_is_asked_for() {
    let (dir, inventory, trace) = two_hosts_and_a_trace("order-batching");

    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            &inventory,
            "-f",
            "1",
            "-e",
            &format!("trace={}", trace.display()),
            &fixture("order/shared-file.yml"),
        ],
        std::time::Duration::from_secs(60),
        &[("VOLANT_BATCHING", "1")],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let steps = trace_steps(&trace);
    let order: Vec<&str> = steps.iter().map(|(_, step)| step.as_str()).collect();
    assert_eq!(
        order,
        ["1", "2", "1", "2"],
        "a host asked to batch runs both of its tasks before the next host starts: {steps:?}"
    );
    assert_eq!(
        steps[0].0, steps[1].0,
        "the same host wrote both: {steps:?}"
    );
    assert_ne!(steps[0].0, steps[2].0, "then the other one did: {steps:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A templated task name shows what it rendered to when the step ran, not what the host's variables
/// say by the time the banner prints.
#[test]
fn a_banner_shows_the_name_as_it_rendered_at_its_step() {
    let (dir, inventory, _) = two_hosts_and_a_trace("banner-at-its-step");
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  vars:\n    release: 1\n  tasks:\n\
         \x20   - name: Beta is slow\n      command: sleep 2\n      when: inventory_hostname == 'beta'\n\
         \x20   - name: \"Deploy {{ release }}\"\n      debug:\n        msg: deploying\n\
         \x20   - set_fact:\n        release: 2\n",
    )
    .expect("a playbook");
    let out = volant_within_env(
        &["playbook", "-i", &inventory, play.to_str().expect("a path")],
        std::time::Duration::from_secs(60),
        &[("VOLANT_BATCHING", "1")],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("TASK [Deploy 1]"), "{stdout}");
    assert!(!stdout.contains("Deploy 2"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A lookup reads the controller when its task renders, and every task of a batch is rendered
/// before the batch goes out, so a task calling one starts its own batch.
#[test]
fn a_lookup_reads_the_controller_after_the_tasks_in_front_of_it() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("volant-lookup-cut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    std::fs::write(dir.join("key"), "old\n").expect("a file");
    std::fs::write(dir.join("inv.ini"), "probe ansible_connection=local\n").expect("an inventory");
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  tasks:\n\
         \x20   - shell: \"echo new > {{ dir }}/key\"\n\
         \x20   - shell: \"echo {{ lookup('file', dir ~ '/key') }} > {{ dir }}/out\"\n",
    )
    .expect("a playbook");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            "-e",
            &format!("dir={}", dir.display()),
            play.to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(120),
        &[("VOLANT_BATCHING", "1"), ("VOLANT_PYTHON", &python)],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let written = std::fs::read_to_string(dir.join("out")).expect("the shell wrote its file");
    assert_eq!(written.trim(), "new");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What `module_defaults` and `collections` say when they cannot be honoured, in the reference's
/// words and with its code.
#[rstest]
#[case::group_nobody_declares(
    "group_nobody_declares",
    "  module_defaults:\n    group/nosuchgroup: {a: 1}\n",
    4,
    "could not resolve the module_defaults group ansible.builtin.nosuchgroup"
)]
#[case::key_nothing_answers_to(
    "key_nothing_answers_to",
    "  module_defaults:\n    nosuchmod: {a: 1}\n",
    4,
    "Could not resolve action ansible.legacy.nosuchmod in module_defaults"
)]
#[case::not_a_mapping(
    "not_a_mapping",
    "  module_defaults: 3\n",
    4,
    "The field 'module_defaults' is supposed to be a dictionary or list of dictionaries"
)]
fn module_defaults_and_collections_that_cannot_be_honoured_say_why(
    #[case] name: &str,
    #[case] keywords: &str,
    #[case] code: i32,
    #[case] said: &str,
) {
    // The names ansible-core resolves need it; the other rows are said by the controller alone.
    let python = python::reference_python().map(|p| p.display().to_string());
    if python.is_none() && keywords.contains("nosuch") {
        return;
    }
    let envs: Vec<(&str, &str)> = python
        .iter()
        .map(|python| ("VOLANT_PYTHON", python.as_str()))
        .collect();
    let dir = probe_dir(&format!("defaults-refused-{name}"));
    let body = format!(
        "- hosts: localhost\n  gather_facts: false\n{keywords}  tasks:\n    - debug: msg=hi\n"
    );
    let (got, text) = run_probe_env(&dir, "refused", &body, &[], None, &envs);
    assert_eq!(got, code, "{text}");
    assert!(text.contains(said), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A module no collection holds prints the reference's error block, then Volant's hint on its own
/// line when a collection would have to be installed.
#[rstest]
#[case::missing_collection(
    "foo.bar.baz",
    "
The collection 'foo.bar' is not installed on the controller: install it with volant runtime install --collections foo.bar"
)]
#[case::not_a_reference(
    "sub.hello",
    "
"
)]
fn a_module_nothing_holds_prints_the_reference_error_block(
    #[case] module: &str,
    #[case] hint: &str,
) {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("missing-collection");
    let body = format!(
        "- hosts: localhost
  gather_facts: false
  tasks:
    - {module}:
"
    );
    let (code, text) = run_probe_env(
        &dir,
        "site",
        &body,
        &["-i", "localhost,"],
        None,
        &[("VOLANT_PYTHON", &python)],
    );
    let file = dir.join("site.yml").display().to_string();
    assert_eq!(code, 4, "{text}");
    let tail = format!(
        "couldn't resolve module/action '{module}'. This often indicates a misspelling, missing collection, or incorrect module path."
    );
    let block = format!(
        "[ERROR]: {tail}
Origin: {file}:4:7

2   gather_facts: false
3   tasks:
4     - {module}:
        ^ column 7{hint}
"
    );
    assert!(text.ends_with(&block), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A connection nobody installed fails the task without a warning, whether a collection took
/// the name over or not.
#[rstest]
#[case::docker("docker")]
#[case::network_cli("network_cli")]
#[case::bogus("bogus")]
fn a_missing_connection_plugin_fails_without_a_warning(#[case] connection: &str) {
    let dir = probe_dir(&format!("missing-connection-{connection}"));
    std::fs::write(
        dir.join("inv.ini"),
        format!(
            "h ansible_connection={connection}
"
        ),
    )
    .expect("an inventory");
    let inventory = dir.join("inv.ini").display().to_string();
    let body = "- hosts: all
  gather_facts: false
  tasks:
    - command: \"true\"
";
    let (_, text) = run_probe_env(&dir, "site", body, &["-i", &inventory], None, &[]);
    assert!(text.contains("was not found"), "{text}");
    assert!(!text.contains("[WARNING]"), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// Every task of a batch is rendered before the batch goes out, so a task that writes facts ends
/// its batch.
#[test]
fn a_task_behind_a_fact_writing_module_renders_the_new_facts() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("volant-facts-cut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("facts.d")).expect("a facts directory");
    std::fs::write(dir.join("facts.d/probe.fact"), "{\"v\": \"old\"}\n").expect("a fact");
    std::fs::write(dir.join("inv.ini"), "probe ansible_connection=local\n").expect("an inventory");
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  tasks:\n\
         \x20   - setup:\n        gather_subset: ['!all', '!min', 'local']\n        fact_path: \"{{ dir }}/facts.d\"\n\
         \x20   - copy:\n        content: '{\"v\": \"new\"}'\n        dest: \"{{ dir }}/facts.d/probe.fact\"\n\
         \x20   - setup:\n        gather_subset: ['!all', '!min', 'local']\n        fact_path: \"{{ dir }}/facts.d\"\n\
         \x20   - shell: \"echo {{ ansible_local.probe.v }} > {{ dir }}/out\"\n",
    )
    .expect("a playbook");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            "-e",
            &format!("dir={}", dir.display()),
            // The Python `setup`: `fact_path` is its own, and the native collector hands back
            // on it or leaves `ansible_local` out.
            "--facts",
            "python",
            play.to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(120),
        &[("VOLANT_BATCHING", "1"), ("VOLANT_PYTHON", &python)],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let written = std::fs::read_to_string(dir.join("out")).expect("the shell wrote its file");
    assert_eq!(written.trim(), "new");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Measured against the reference: `beta` reads the stamp `alpha` registered at the previous
/// task, and both hosts see each other in the play's live list.
#[rstest]
fn a_host_reading_hostvars_waits_for_the_others(#[values(false, true)] batching: bool) {
    let envs: &[(&str, &str)] = if batching {
        &[("VOLANT_BATCHING", "1")]
    } else {
        &[]
    };
    // Batching lets a host run ahead, so its race is given ten chances to show.
    for _ in 0..if batching { 10 } else { 1 } {
        let out = volant_within_env(
            &[
                "playbook",
                "-i",
                &fixture("vars/inventory.ini"),
                &fixture("hostvars-barrier.yml"),
            ],
            std::time::Duration::from_secs(20),
            envs,
        );
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            text.contains("ok: [beta] => {\n    \"msg\": \"stamped-alpha\"\n}"),
            "{text}"
        );
        assert!(
            text.contains("ok: [alpha] => {\n    \"msg\": \"alpha,beta of alpha,beta\"\n}")
                && text.contains("ok: [beta] => {\n    \"msg\": \"alpha,beta of alpha,beta\"\n}"),
            "both hosts are still in the play: {text}"
        );
    }
}

/// The failure path the barrier has to survive: `beta` waits for a host that is dying, so the
/// live set shrinks under it and the wait ends instead of outliving `alpha`.
#[test]
fn a_waiting_host_is_released_when_the_others_die() {
    let dir = std::env::temp_dir().join(format!("volant-release-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("die.yml"),
        "- hosts: web\n  gather_facts: false\n  tasks:\n    - command: \"{{ (inventory_hostname == 'alpha') | ternary('false', 'true') }}\"\n    - debug:\n        msg: \"{{ hostvars['beta'].inventory_hostname }}\"\n",
    )
    .unwrap();
    let started = std::time::Instant::now();
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("vars/inventory.ini"),
            &dir.join("die.yml").display().to_string(),
        ],
        std::time::Duration::from_secs(20),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains("ok: [beta] => {\n    \"msg\": \"beta\"\n}"),
        "{text}"
    );
    assert!(
        started.elapsed().as_secs() < 5,
        "beta must not wait for a dead alpha"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A host that fails still reports the task it failed on, so the test above is released by the
/// play's progress rather than by the live set shrinking.
#[test]
fn a_waiting_host_is_released_when_the_others_never_report() {
    // `alpha` is unreachable at once through an `ssh` that exits 255, so the test measures the
    // barrier and not how long this machine takes to refuse a connection.
    let (dir, _) = fake_ssh(
        "silent",
        "[web]\nalpha ansible_connection=ssh ansible_host=192.0.2.1\nbeta ansible_connection=local\n",
    );
    std::fs::write(
        dir.join("silent.yml"),
        "- hosts: web\n  gather_facts: false\n  tasks:\n    - command: \"true\"\n    - debug:\n        msg: \"{{ hostvars['beta'].inventory_hostname }}\"\n",
    )
    .unwrap();
    let out = volant_within_with_path(
        &[
            "playbook",
            "-i",
            &dir.join("inv.ini").display().to_string(),
            &dir.join("silent.yml").display().to_string(),
        ],
        std::time::Duration::from_secs(60),
        Some(&dir.join("bin")),
        &[],
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("fatal: [alpha]: UNREACHABLE!"), "{text}");
    assert!(
        text.contains("ok: [beta] => {\n    \"msg\": \"beta\"\n}"),
        "{text}"
    );
    assert_eq!(out.status.code(), Some(4), "unreachable alpha: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The lines one task printed: everything between its header and the next banner.
fn section<'a>(text: &'a str, task: &str) -> &'a str {
    banner_section(text, &format!("TASK [{task}]"))
}

/// The same, for a handler: its banner reads `RUNNING HANDLER [name]`.
fn handler_section<'a>(text: &'a str, name: &'a str) -> &'a str {
    banner_section(text, &format!("RUNNING HANDLER [{name}]"))
}

fn banner_section<'a>(text: &'a str, banner: &str) -> &'a str {
    let after = text
        .split_once(banner)
        .unwrap_or_else(|| panic!("no {banner} in:\n{text}"))
        .1;
    match after
        .find("\nTASK [")
        .into_iter()
        .chain(after.find("\nRUNNING HANDLER ["))
        .chain(after.find("\nPLAY "))
        .min()
    {
        Some(end) => &after[..end],
        None => after,
    }
}

/// A loop naming an undefined variable under a true `when` fails the task. The scenario
/// `loops-skipped` has the false and the rendering cases; the reference words this error as a chain.
#[test]
fn an_undefined_loop_under_a_true_when_fails_the_task() {
    let dir = std::env::temp_dir().join(format!("volant-loop-when-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("true.yml");
    std::fs::write(
        &path,
        "- hosts: localhost
  gather_facts: false
  tasks:
    - when: nope is not defined
      block:
        - name: Copy
          debug: { msg: ran }
          loop: \"{{ nope }}\"
",
    )
    .unwrap();
    let out = volant_within(&["playbook", &path.display().to_string()], PROBE_DEADLINE);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    let copy = section(&text, "Copy");
    assert!(
        copy.contains("Task failed: 'nope' is undefined") && copy.contains("<<< caused by >>>"),
        "{text}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Measured against the reference: an undefined variable is the only `vars_files` template failure
/// it forgives.
#[test]
fn a_broken_vars_files_template_fails_the_run() {
    for case in ["illegal-operation", "bad-filter", "unclosed"] {
        let out = volant(&[
            "playbook",
            "-i",
            &fixture("vars/inventory.ini"),
            &fixture(&format!("vars-file-errors/{case}.yml")),
        ]);
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{case}: {text}\n{err}");
        assert!(
            err.contains("[ERROR]: rendering vars_files entry"),
            "{case}: the run says which entry it could not render: {err}"
        );
        assert!(
            !err.contains("undefined variable") && !text.contains("undefined variable"),
            "{case}: a broken template is not an undefined variable: {err}"
        );
        assert!(
            !text.contains("PLAY RECAP") && !text.contains("Never reached"),
            "{case}: the play does not run: {text}"
        );
    }
}

/// Measured against the reference: a `vars_files` entry that renders to something other than a
/// string prints "Invalid `vars_files` value of type 'int'.
#[test]
fn a_vars_files_entry_that_is_not_a_string_is_refused() {
    let out = volant(&[
        "playbook",
        "-i",
        &fixture("vars/inventory.ini"),
        &fixture("vars-file-errors/not-a-string.yml"),
    ]);
    let text = String::from_utf8(out.stdout).unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(4), "{text}\n{err}");
    assert!(
        err.contains(
            "Invalid `vars_files` value of type 'int'. A `vars_files` value should either be a \
             string or list of strings."
        ),
        "the reference's wording, verbatim: {err}"
    );
    assert!(
        !text.contains("PLAY RECAP"),
        "the play does not run: {text}"
    );
}

/// Measured against the reference: a `vars_files` entry that names no file is skipped without a
/// word and the play runs; an entry whose template has no value is skipped with one warning.
#[test]
fn a_missing_vars_files_entry_is_skipped() {
    let out = volant(&[
        "playbook",
        "-i",
        &fixture("vars/inventory.ini"),
        &fixture("bad-vars-file.yml"),
    ]);
    // Both streams: the play's own output is on stdout and the warning is on stderr, where
    // ansible-playbook puts every warning it prints.
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("ok: [alpha] => {\n    \"msg\": \"reached on alpha\"\n}")
            && text.contains("ok: [beta] => {\n    \"msg\": \"reached on beta\"\n}"),
        "both hosts run the play: {text}"
    );
    assert!(
        text.contains("[WARNING]: skipping vars_files item due to an undefined variable"),
        "the unresolvable entry is warned about: {text}"
    );
    assert_eq!(
        text.matches("skipping vars_files item").count(),
        1,
        "one warning for the entry, not one per host: {text}"
    );
    assert!(
        !text.contains("does-not-exist.yml"),
        "a missing file is skipped without a word: {text}"
    );
    assert!(
        text.contains("alpha                      : ok=1")
            && text.contains("beta                       : ok=1"),
        "the recap has a line per host: {text}"
    );
}

/// The bounded event channel at scale: seventy hosts, seventy forks, each sending several events
/// while the coordinator waits on the slowest one, and every one of them reaching the recap.
#[test]
fn seventy_hosts_finish_with_a_full_recap() {
    let dir = std::env::temp_dir().join(format!("volant-many-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let inv: String = (1..=70).fold(String::new(), |mut out, i| {
        let _ = writeln!(out, "h{i:02} ansible_connection=local");
        out
    });
    std::fs::write(dir.join("inv.ini"), inv).unwrap();
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &dir.join("inv.ini").display().to_string(),
            "-f",
            "70",
            &fixture("many-hosts.yml"),
        ],
        std::time::Duration::from_secs(60),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        text.matches("ok=2").count(),
        70,
        "every host must reach the recap: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An agent that dies in the middle of a section fails its task, which the section's rescue takes,
/// as ansible-core 2.19.12 takes a module that dies.
#[test]
fn an_agent_that_dies_partway_through_a_block_is_rescued() {
    let out = volant_within(
        &["playbook", &fixture("blocks/agent-dies.yml")],
        std::time::Duration::from_secs(20),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(!text.contains("TASK [Never reached]"), "{text}");
    for present in [
        "TASK [Rescue task]",
        "TASK [Always task]",
        "TASK [After the block]",
    ] {
        assert!(text.contains(present), "{present} must run: {text}");
    }
    assert!(text.contains("rescued=1"), "{text}");
}

// The keyword tables, covered in both directions. Every row of `keywords::TASK_KEYWORDS`,
// `keywords::PLAY_KEYWORDS` and `keywords::LOOP_CONTROL_KEYWORDS` has to do what its `Support`
// claims: a `Runs` row changes something an operator can see, a `Partial` row changes something
// too and says under the generated table what it leaves out, and a `Preflight` row stops the run
// before anything is printed. The rows owing a proof are walked from the tables themselves,
// everything that is not `Preflight`, rather than written out here, so a row added without its
// proof fails the suite instead of slipping through - which is how a keyword would come to be
// accepted by the loader, waved past the pre-flight and then ignored, the failure this whole
// split exists to prevent.
//
// The `Preflight` half walks the same tables in `preflight.rs`'s own unit tests, in one
// process; only "nothing comes out before the refusal" needs a real run, and three fixtures
// below carry it.

use volant::keywords::{
    BLOCK_KEYWORDS, HANDLER_KEYWORDS, LOOP_CONTROL_KEYWORDS, PLAY_KEYWORDS, TASK_KEYWORDS,
};

/// A slow runner needs more than a quick one; a hang still ends as a failure here.
const PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// A directory for generated probes, emptied first so a previous run cannot answer for this one.
/// A fresh directory under the temporary one, named after `kind`, this process and a number:
/// the cases of one test share their name and run side by side.
fn numbered_dir(kind: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("volant-{kind}-{pid}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn probe_dir(kind: &str) -> std::path::PathBuf {
    let dir = numbered_dir(&format!("probe-{kind}"));
    std::fs::create_dir_all(&dir).expect("a probe directory");
    dir
}

fn run_probe(
    dir: &Path,
    kw: &str,
    body: &str,
    extra: &[&str],
    path: Option<&Path>,
) -> (i32, String) {
    run_probe_env(dir, kw, body, extra, path, &[])
}

fn run_probe_env(
    dir: &Path,
    kw: &str,
    body: &str,
    extra: &[&str],
    path: Option<&Path>,
    envs: &[(&str, &str)],
) -> (i32, String) {
    let file = dir.join(format!("{kw}.yml"));
    std::fs::write(&file, body).expect("the probe is written");
    let mut args: Vec<&str> = vec!["playbook"];
    args.extend_from_slice(extra);
    let shown = file.display().to_string();
    args.push(&shown);
    let out = volant_within_with_path(&args, PROBE_DEADLINE, path, envs);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

/// A fact read under its top-level name is deprecated where the template is written, once per
/// place, while `inject_facts_as_vars` keeps its default. `ansible_facts` never is.
#[rstest]
#[case::default(&[], 3)]
#[case::set_to_the_default(&[("ANSIBLE_INJECT_FACT_VARS", "true")], 0)]
fn a_fact_read_at_the_top_level_is_deprecated(#[case] envs: &[(&str, &str)], #[case] said: usize) {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir(&format!("injected-facts-{said}"));
    let body = "- hosts: localhost
  connection: local
  gather_facts: false
  tasks:
    - setup: {gather_subset: ['!all']}
    - debug: msg=\"{{ ansible_system }}\"
      loop: [1, 2]
    - debug: var=ansible_system
    - debug: msg=\"{{ ansible_facts.system }}\"
      when: ansible_system is defined
";
    let envs = [envs, &[("VOLANT_PYTHON", python.as_str())]].concat();
    let (code, text) = run_probe_env(&dir, "site", body, &["-i", "localhost,"], None, &envs);
    assert_eq!(code, 0, "{text}");
    let notice = "INJECT_FACTS_AS_VARS default to `True` is deprecated";
    assert_eq!(text.matches(notice).count(), said, "{text}");
    for place in ["site.yml:6:14", "site.yml:8:14", "site.yml:10:13"] {
        assert_eq!(text.contains(place), said > 0, "{place}: {text}");
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// The `vars` dictionary is deprecated where it is read; the lookup of that name is not.
#[test]
fn the_vars_dictionary_is_deprecated() {
    let dir = probe_dir("vars-dictionary");
    let body = "- hosts: localhost
  connection: local
  gather_facts: false
  tasks:
    - debug: msg=\"{{ vars.inventory_hostname }}\"
      loop: [1, 2]
    - debug: var=vars.inventory_hostname
    - debug: msg=\"{{ lookup('vars', 'inventory_hostname') }}\"
    - debug: msg=seen
      when: vars is mapping
";
    let (code, text) = run_probe_env(&dir, "site", body, &["-i", "localhost,"], None, &[]);
    assert_eq!(code, 0, "{text}");
    let notice = "The internal \"vars\" dictionary is deprecated";
    assert_eq!(text.matches(notice).count(), 3, "{text}");
    for place in ["site.yml:5:14", "site.yml:7:14", "site.yml:10:13"] {
        assert!(text.contains(place), "{place}: {text}");
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// On a terminal `vars_prompt` asks (default, visible, hidden) and `-e` is never asked; the
/// answers are typed ahead into a pty and the run dies at the deadline if it waits for more.
#[test]
fn vars_prompt_asks_on_a_terminal() {
    use std::os::fd::{FromRawFd as _, OwnedFd};

    let dir = probe_dir("pty");
    let file = dir.join("ask.yml");
    std::fs::write(
        &file,
        "- hosts: localhost
  gather_facts: false
  vars_prompt:
    - {name: a, prompt: Enter a, default: dflt, private: false}
    - {name: b, prompt: Enter b, private: false}
    - {name: c, prompt: Enter c}
    - {name: d, prompt: Enter d}
  tasks:
    - debug: msg=\"[{{ a }}|{{ b }}|{{ c }}|{{ d }}]\"
",
    )
    .expect("the probe is written");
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
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // Typed ahead: the terminal holds each line until the run reads it.
    let typed = b"
second
hidden
";
    // SAFETY: `typed` is valid for its length and `master` is open.
    let written = unsafe {
        libc::write(
            std::os::fd::AsRawFd::as_raw_fd(&master),
            typed.as_ptr().cast(),
            typed.len(),
        )
    };
    assert_eq!(usize::try_from(written).ok(), Some(typed.len()));
    let mut command = Command::new(env!("CARGO_BIN_EXE_volant"));
    command
        .args(["playbook", "-e", "d=cli"])
        .arg(&file)
        .env("NO_COLOR", "1")
        .env_remove("VOLANT_PYTHON")
        .env("VOLANT_RUNTIME", "system")
        .stdin(std::process::Stdio::from(slave));
    let out = process::run_within(&mut command, DEFAULT_DEADLINE, None);
    drop(master);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{stdout}
{stderr}"
    );
    assert!(stdout.contains("Enter a [dflt]: Enter b: "), "{stdout}");
    assert!(stdout.contains("[dflt|second|$REDACTED$|cli]"), "{stdout}");
    assert!(stderr.contains("Enter c: "), "{stderr}");
    assert!(!stderr.contains("Not prompting"), "{stderr}");
    assert!(!stderr.contains("Enter d"), "-e is never asked: {stderr}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// An escalation the host refuses hands its fork back before the driver carries on.
#[test]
fn a_refused_escalation_hands_its_fork_back_before_waiting() {
    let dir = fake_sudo(
        "forkflush",
        "#!/bin/sh\necho 'sudo: a password is required' >&2\nexit 1\n",
    );
    let out = volant_within_with_path(
        &[
            "playbook",
            "-f",
            "1",
            "-i",
            &fixture("handlers/inv.ini"),
            &fixture("handlers/flush-past-a-refused-become.yml"),
        ],
        std::time::Duration::from_secs(20),
        Some(&dir),
        &[],
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        section(&text, "recovered").contains("[h1]")
            && section(&text, "recovered").contains("[h2]"),
        "the refused escalation is a task failure the block's rescue takes: {text}"
    );
    for host in ["h1", "h2"] {
        assert!(
            text.contains(&format!(
                "{host}                         : ok=3    changed=1    unreachable=0    failed=0    skipped=0    rescued=1"
            )),
            "{text}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `notify` naming nothing stops the run with the reference's own sentence and exit 1, once
/// the task has changed something.
#[test]
fn an_unknown_handler_ends_the_run_with_exit_1() {
    let out = volant_within(
        &["playbook", &fixture("handlers/unknown.yml")],
        std::time::Duration::from_secs(20),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1), "{err}{text}");
    assert!(
        err.contains(
            "The requested handler 'nobody' was not found in either the main handlers list nor in the listening handlers list"
        ),
        "{err}"
    );
    assert!(!text.contains("PLAY RECAP"), "{text}");
}

/// A `notify` in an included file naming no handler ends the run at exit 1, whatever
/// `ignore_errors` or a `rescue` says.
#[test]
fn a_notify_in_an_include_naming_no_handler_ends_the_run() {
    for playbook in ["include/notify-typo.yml", "include/notify-typo-rescue.yml"] {
        let out = volant_within(
            &[
                "playbook",
                "-i",
                &fixture("include/inv.ini"),
                &fixture(playbook),
            ],
            PROBE_DEADLINE,
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let errors = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(1), "{playbook}: {text}{errors}");
        assert!(
            errors.contains(
                "The requested handler 'Reoad app' was not found in either the main handlers list nor in the listening handlers list"
            ),
            "{playbook}: {errors}"
        );
        assert!(!text.contains("PLAY RECAP"), "{playbook}: {text}");
        for never in ["reloaded", "rescued", "after", "...ignoring"] {
            assert!(!text.contains(never), "{playbook} printed {never}: {text}");
        }
    }
}

/// A templated `notify` in an included file is rendered for the host and finds the play's handler.
#[test]
fn a_templated_notify_in_an_include_finds_its_handler() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("include/inv.ini"),
            &fixture("include/notify-templated.yml"),
            "-e",
            "svc=web",
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}{errors}");
    assert!(text.contains("restarted"), "{text}{errors}");
}

/// A local failure that steps over an include, with fewer forks than hosts.
#[rstest]
fn a_failure_that_steps_over_an_include_gives_its_fork_permit_back(
    #[values(false, true)] batching: bool,
) {
    let envs: &[(&str, &str)] = if batching {
        &[("VOLANT_BATCHING", "1")]
    } else {
        &[]
    };
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            &fixture("include/inv.ini"),
            "-f",
            "1",
            &fixture("include/fail-then-splice.yml"),
        ],
        PROBE_DEADLINE,
        envs,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains("rescued on h1") && text.contains("rescued on h2"),
        "both hosts got through the jump and into the rescue: {text}"
    );
    assert!(
        text.contains(
            "h1                         : ok=2    changed=1    unreachable=0    failed=0    skipped=0    rescued=1"
        ) && text.contains(
            "h2                         : ok=2    changed=1    unreachable=0    failed=0    skipped=0    rescued=1"
        ),
        "{text}"
    );
}

/// A flush point stepped over from the step immediately in front of it, with that step still in the
/// batch.
#[test]
fn a_flush_point_right_behind_a_running_task_is_reached_with_the_batch_empty() {
    let out = volant_within(
        &[
            "playbook",
            "--skip-tags",
            "dropped",
            &fixture("handlers/flush-behind-a-task.yml"),
        ],
        std::time::Duration::from_secs(20),
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        handler_section(&text, "the handler").contains("handler-ran"),
        "the notification survives the flush nobody entered: {text}"
    );
    assert!(
        section(&text, "after the block").contains("\"msg\": \"after\""),
        "{text}"
    );
    assert!(
        text.contains(
            "localhost                  : ok=3    changed=1    unreachable=0    failed=0    skipped=0    rescued=0"
        ),
        "{text}"
    );
}

/// An `until` expression that cannot be evaluated ends the task there.
#[test]
fn an_until_that_cannot_be_evaluated_stops_the_attempts() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("until/condition-error.yml"),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    let failing = section(&text, "the condition cannot be evaluated");
    assert!(
        failing.contains("fatal: [localhost]: FAILED!")
            && failing.contains(
                "Task failed: An 'until' expression failed: Error while evaluating conditional:"
            )
            && failing.contains("...ignoring"),
        "{failing}"
    );
    assert!(
        !failing.contains("FAILED - RETRYING") && !failing.contains("attempts"),
        "a condition that throws is not a false one: {failing}"
    );
    assert!(
        section(&text, "after").contains(r#""msg": "after""#),
        "{text}"
    );
}

/// `delay` is waited after each failed run but the last, proved from the epoch seconds the
/// attempts record rather than from the clock.
#[test]
fn the_delay_is_waited_between_two_attempts() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("until/delay.yml"),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    let seconds = section(&text, "seconds");
    let shown = seconds
        .split_once(r#""msg": ""#)
        .unwrap_or_else(|| panic!("no message in:\n{seconds}"))
        .1;
    let shown = &shown[..shown.find('"').expect("a closing quote")];
    let stamps: Vec<i64> = shown
        .split_whitespace()
        .map(|s| s.parse().expect("an epoch second"))
        .collect();
    assert_eq!(stamps.len(), 3, "{shown}");
    assert!(
        stamps[1] - stamps[0] >= 4,
        "the last of three runs came {} second(s) after the task before, not the two delays of \
         two seconds `retries: 2` waits",
        stamps[1] - stamps[0]
    );
}

/// A `no_log` task's error block keeps its prefixes and censors the rest, for a `fail` message, a
/// failed command and an unreachable host, at every verbosity (the reference leaks the first).
#[rstest]
fn a_no_log_failure_s_error_block_never_shows_the_secret(
    #[values("", "-v", "-vvv")] verbosity: &str,
) {
    let inventory = fixture("nolog/secret-failure.ini");
    let book = fixture("nolog/secret-failure.yml");
    // The secret arrives as an extra var, so the source excerpt under each block cannot show it.
    let mut args = vec![
        "playbook",
        "-i",
        &inventory,
        "-e",
        "password=s3cr3t-pw",
        &book,
    ];
    if !verbosity.is_empty() {
        args.push(verbosity);
    }
    let out = volant_within(&args, DEFAULT_DEADLINE);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains("s3cr3t-pw") && !stderr.contains("s3cr3t-pw"),
        "{verbosity}: the secret reached the terminal:\n{stdout}\n{stderr}"
    );
    for block in [
        "[ERROR]: Task failed: Action failed: <error censored due to no log>",
        "[ERROR]: Task failed: Module failed: <error censored due to no log>",
        "[ERROR]: Task failed: Failed to connect to the host via ssh: <error censored due to no log>",
    ] {
        assert!(stdout.contains(block), "{verbosity}: {block}\n{stdout}");
    }
    assert_eq!(out.status.code(), Some(4), "{stdout}\n{stderr}");
}

/// Every line of a `no_log` task is censored at verbosity 0, `-v` and `-vvv`, and the registered
/// value is not (ansible-core 2.19.12).
#[test]
#[expect(clippy::too_many_lines)]
fn no_log_censors_every_line_and_leaves_the_registered_value_alone() {
    const CENSORED: &str = "the output has been hidden due to the fact that 'no_log: true' was specified for this result";
    let inventory = fixture("inventory.ini");
    let nolog = fixture("nolog.yml");
    for verbosity in ["", "-v", "-vvv"] {
        let mut args = vec!["playbook", "-i", &inventory];
        if !verbosity.is_empty() {
            args.push(verbosity);
        }
        args.push(&nolog);
        let out = volant_within(&args, PROBE_DEADLINE);
        let text = String::from_utf8(out.stdout).unwrap();
        let at = format!(
            "at {}",
            if verbosity.is_empty() {
                "-v0"
            } else {
                verbosity
            }
        );
        assert_eq!(out.status.code(), Some(0), "{at}: {text}");

        let ok = section(&text, "secret ok");
        let failed = section(&text, "secret fails");
        let looped = section(&text, "secret loop");
        let shown = section(&text, "secret debug");
        for (what, body) in [
            ("ok", ok),
            ("failed", failed),
            ("loop", looped),
            ("debug", shown),
        ] {
            assert!(
                !body.contains("secret\"") && !body.contains(r#""msg": "hidden""#),
                "{at}: the {what} line leaked: {body}"
            );
        }
        // The registered variable is the real result, at every verbosity.
        assert!(
            text.contains(r#""stdout": "secret""#),
            "{at}: the register must keep the real value: {text}"
        );
        // From `-vvv` on every body is indented, a censored one too.
        let censored_line = if verbosity == "-vvv" {
            format!(
                "fatal: [localhost]: FAILED! => {{\n    \"censored\": \"{CENSORED}\",\n    \"changed\": true\n}}"
            )
        } else {
            format!(
                r#"fatal: [localhost]: FAILED! => {{"censored": "{CENSORED}", "changed": true}}"#
            )
        };
        assert!(
            failed.contains(&censored_line) && failed.contains("...ignoring"),
            "{at}: {failed}"
        );
        assert_eq!(
            looped
                .matches("changed: [localhost] => (item=(censored due to no_log))")
                .count(),
            2,
            "{at}: {looped}"
        );
        // The section starts with the tail of its own banner, so the body is what follows it.
        let body = |s: &str| {
            s.lines()
                .skip(1)
                .filter(|l| !l.trim().is_empty())
                .collect::<Vec<_>>()
                .join(
                    "
",
                )
        };
        if verbosity.is_empty() {
            assert_eq!(body(ok), "changed: [localhost]", "{ok}");
            assert_eq!(body(shown), "ok: [localhost]", "{shown}");
        } else if verbosity == "-vvv" {
            assert!(
                ok.contains(&format!(
                    "changed: [localhost] => {{\n    \"censored\": \"{CENSORED}\",\n    \"changed\": true\n}}"
                )),
                "{at}: {ok}"
            );
            assert!(
                shown.contains(&format!(
                    "ok: [localhost] => {{\n    \"censored\": \"{CENSORED}\"\n}}"
                )),
                "{at}: {shown}"
            );
        } else {
            assert!(
                ok.contains(&format!(
                    r#"changed: [localhost] => {{"censored": "{CENSORED}", "changed": true}}"#
                )),
                "{at}: {ok}"
            );
            assert!(
                shown.contains(&format!(
                    r#"ok: [localhost] => {{"censored": "{CENSORED}"}}"#
                )),
                "{at}: {shown}"
            );
        }
        assert!(
            text.contains(
                "localhost                  : ok=5    changed=3    unreachable=0    failed=0    skipped=0    rescued=0    ignored=1"
            ),
            "{at}: {text}"
        );
    }
}

/// `environment`: the play's layer and the task's are both in force, the task's winning, and a
/// templated value is rendered (ansible-core 2.19.12).
#[test]
fn environment_layers_merge_with_the_task_winning() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("env.yml"),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}{errors}");
    assert!(text.contains(r#""e.stdout": "play templated""#), "{text}");
    assert!(text.contains(r#""n.stdout": "42""#), "{text}");
    assert!(
        errors.contains(
            "could not parse environment value, skipping: [{'PLAY_ENV': 'play'}, 'notadict']"
        ),
        "the warning goes to stderr: {errors}"
    );
    assert!(
        section(&text, "env not a dict").contains("changed: [localhost]"),
        "a layer we cannot read does not fail the task: {text}"
    );
    assert!(
        section(&text, "a lookup is not the task's environment").contains(r#""msg": "blk ""#),
        "{text}"
    );
    assert!(
        text.contains(
            "localhost                  : ok=7    changed=4    unreachable=0    failed=0    skipped=0    rescued=0    ignored=0"
        ),
        "{text}"
    );
}

/// A `Runs` row and what proves it: the playbook to run, the arguments to run it with, the exit
/// code to expect and a string the run has to print.
struct RunsProbe {
    table: &'static str,
    kw: &'static str,
    body: &'static str,
    args: &'static [&'static str],
    code: i32,
    expect: &'static str,
}

const fn runs(
    table: &'static str,
    kw: &'static str,
    body: &'static str,
    args: &'static [&'static str],
    code: i32,
    expect: &'static str,
) -> RunsProbe {
    RunsProbe {
        table,
        kw,
        body,
        args,
        code,
        expect,
    }
}

/// The `with_*` rows whose lookup runs in the controller's Python helper.
const BRIDGED_LOOPS: &[&str] = &[
    "with_config",
    "with_csvfile",
    "with_dict",
    "with_indexed_items",
    "with_ini",
    "with_lines",
    "with_list",
    "with_nested",
    "with_password",
    "with_random_choice",
    "with_sequence",
    "with_subelements",
    "with_together",
    "with_url",
];

/// One proof per `Runs` row, every one of them a real run of this binary. Each body is written
/// so that deleting the keyword's handling changes the run: the task stops failing, the loop
/// stops looping, the refusal stops coming.
///
/// Nothing here is proved by naming a test somewhere else. Three escalation rows used to be,
/// and the name was inert text: no compiler and no assertion checked that the named test still
/// existed, those tests are `#[ignore]`d so an ordinary run proved none of the three, and the
/// same hatch would have marked any future row `Runs` with no proof at all. Escalating to an
/// account that does not exist needs no privileged host and no second suite: `sudo` refuses by
/// naming the account, which is a `become_user` that reached it intact, and dropping either
/// escalation keyword lets the task run as the invoking user and succeed.
const RUNS_PROBES: &[RunsProbe] = &[
    // A failure on one host fails every host of the batch: h1 skipped the failing task and never
    // runs the one behind it, so its recap shows no `ok`. Without the keyword h1 runs it.
    runs(
        "task",
        "any_errors_fatal",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      fail:\n      when: inventory_hostname == 'h2'\n      any_errors_fatal: true\n    - debug: msg=second\n",
        &[],
        2,
        "h1                         : ok=0    changed=0    unreachable=0    failed=0    skipped=1",
    ),
    runs(
        "play",
        "any_errors_fatal",
        "- hosts: all\n  gather_facts: false\n  any_errors_fatal: true\n  tasks:\n    - name: Probe task\n      fail:\n      when: inventory_hostname == 'h2'\n    - debug: msg=second\n",
        &[],
        2,
        "h1                         : ok=0    changed=0    unreachable=0    failed=0    skipped=1",
    ),
    runs(
        "block",
        "any_errors_fatal",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          fail:\n          when: inventory_hostname == 'h2'\n      any_errors_fatal: true\n    - debug: msg=second\n",
        &[],
        2,
        "h1                         : ok=0    changed=0    unreachable=0    failed=0    skipped=1",
    ),
    // An unreachable host stays in the play: the line says `...ignoring` and the run exits 0.
    runs(
        "task",
        "ignore_unreachable",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: \"true\"\n      ignore_unreachable: true\n",
        &[],
        0,
        "...ignoring",
    ),
    runs(
        "play",
        "ignore_unreachable",
        "- hosts: all\n  gather_facts: false\n  ignore_unreachable: true\n  tasks:\n    - name: Probe task\n      command: \"true\"\n",
        &[],
        0,
        "...ignoring",
    ),
    runs(
        "block",
        "ignore_unreachable",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: \"true\"\n      ignore_unreachable: true\n",
        &[],
        0,
        "...ignoring",
    ),
    // The play's `ignore_errors` covers a failing task like the task's own.
    runs(
        "play",
        "ignore_errors",
        "- hosts: localhost\n  gather_facts: false\n  ignore_errors: true\n  tasks:\n    - name: Probe task\n      command: nosuchbinary-volant-probe\n",
        &[],
        0,
        "...ignoring",
    ),
    // More failures than the percentage allows end the run, and the reference says so.
    runs(
        "play",
        "max_fail_percentage",
        "- hosts: all\n  gather_facts: false\n  max_fail_percentage: 0\n  tasks:\n    - name: Probe task\n      fail:\n      when: inventory_hostname == 'h2'\n    - debug: msg=second\n",
        &[],
        2,
        "NO MORE HOSTS LEFT",
    ),
    runs(
        "task",
        "remote_user",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      remote_user: probe-user\n",
        &[],
        4,
        "-l probe-user",
    ),
    runs(
        "play",
        "remote_user",
        "- hosts: h1\n  gather_facts: false\n  remote_user: probe-user\n  tasks:\n    - name: Probe task\n      command: echo hi\n",
        &[],
        4,
        "-l probe-user",
    ),
    runs(
        "block",
        "remote_user",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      remote_user: probe-user\n",
        &[],
        4,
        "-l probe-user",
    ),
    runs(
        "task",
        "port",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      port: 2222\n",
        &[],
        4,
        "-p 2222",
    ),
    runs(
        "play",
        "port",
        "- hosts: h1\n  gather_facts: false\n  port: 2222\n  tasks:\n    - name: Probe task\n      command: echo hi\n",
        &[],
        4,
        "-p 2222",
    ),
    runs(
        "block",
        "port",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      port: 2222\n",
        &[],
        4,
        "-p 2222",
    ),
    runs(
        "task",
        "connection",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      connection: local\n",
        &[],
        0,
        "changed: [h1]",
    ),
    runs(
        "play",
        "connection",
        "- hosts: h1\n  gather_facts: false\n  connection: local\n  tasks:\n    - name: Probe task\n      command: echo hi\n",
        &[],
        0,
        "changed: [h1]",
    ),
    runs(
        "block",
        "connection",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      connection: local\n",
        &[],
        0,
        "changed: [h1]",
    ),
    runs(
        "task",
        "action",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      action: command echo hi\n      connection: local\n",
        &[],
        0,
        "changed: [h1]",
    ),
    runs(
        "task",
        "local_action",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      local_action: command echo hi\n",
        &[],
        0,
        "changed: [h1 -> localhost]",
    ),
    runs(
        "task",
        "args",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      args:\n        chdir: /nonexistent-volant-probe\n",
        &[],
        2,
        "nonexistent-volant-probe",
    ),
    runs(
        "task",
        "become",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      become: true\n      become_user: nosuchuser-volant-probe\n",
        &[],
        2,
        "nosuchuser-volant-probe",
    ),
    runs(
        "task",
        "become_method",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      become: true\n      become_method: su\n",
        &[],
        4,
        "'su' 'root' -c",
    ),
    runs(
        "task",
        "become_exe",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      become: true\n      become_exe: probe-exe\n",
        &[],
        4,
        "'probe-exe' '-H' '-n' -u 'root'",
    ),
    runs(
        "task",
        "become_flags",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      become: true\n      become_flags: --probe-flag\n",
        &[],
        4,
        "'sudo' '--probe-flag' '-n' -u 'root'",
    ),
    runs(
        "task",
        "become_user",
        "- hosts: localhost\n  gather_facts: false\n  become: true\n  tasks:\n    - name: Probe task\n      command: echo hi\n      become_user: nosuchuser-volant-probe\n",
        &[],
        2,
        "nosuchuser-volant-probe",
    ),
    // The playbook asks for a task that cannot succeed and then excludes it by tag. Selecting
    // nothing leaves the failure in the run, so deleting the selection turns exit 0 into exit 2
    // -- a red that cannot be produced by the tag being read and then ignored.
    runs(
        "task",
        "tags",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      tags: [probe]\n    - name: Never selected\n      command: nosuchbinary-volant-probe\n      tags: [other]\n",
        &["--tags", "probe"],
        0,
        "\"msg\": \"probe\"",
    ),
    runs(
        "task",
        "changed_when",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      changed_when: true\n",
        &[],
        0,
        "changed: [localhost]",
    ),
    runs(
        "task",
        "failed_when",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      failed_when: true\n",
        &[],
        2,
        "fatal: [localhost]: FAILED!",
    ),
    runs(
        "task",
        "ignore_errors",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: nosuchbinary-volant-probe\n      ignore_errors: true\n",
        &[],
        0,
        "ignoring",
    ),
    runs(
        "task",
        "loop",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      loop: [alpha]\n",
        &[],
        0,
        "(item=alpha)",
    ),
    runs(
        "task",
        "loop_control",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ thing }}\"\n      loop: [alpha]\n      loop_control:\n        loop_var: thing\n",
        &[],
        0,
        "\"msg\": \"alpha\"",
    ),
    runs(
        "task",
        "name",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: A named probe\n      debug:\n        msg: probe\n",
        &[],
        0,
        "TASK [A named probe]",
    ),
    runs(
        "task",
        "register",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - command: echo probe-registered\n      register: out\n    - debug:\n        msg: \"{{ out.stdout }}\"\n",
        &[],
        0,
        "\"msg\": \"probe-registered\"",
    ),
    // Started in the background and polled: without the keyword the task runs in front of the
    // controller and prints no `ASYNC` line.
    runs(
        "task",
        "async",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    ansible_async_dir: \"{{ playbook_dir }}/jobs\"\n  tasks:\n    - name: Probe task\n      command: \"true\"\n      async: 5\n      poll: 1\n",
        &[],
        0,
        "ASYNC OK on localhost: jid=j",
    ),
    // Started and left: without the keyword the job is polled to its end and reads finished.
    runs(
        "task",
        "poll",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    ansible_async_dir: \"{{ playbook_dir }}/jobs\"\n  tasks:\n    - name: Probe task\n      command: \"true\"\n      async: 5\n      poll: 0\n      register: r\n    - debug: var=r.finished\n",
        &[],
        0,
        "\"r.finished\": false",
    ),
    runs(
        "task",
        "timeout",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: sleep 5\n      timeout: 1\n",
        &[],
        2,
        "Timed out after 1 second(s).",
    ),
    runs(
        "task",
        "vars",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ probe }}\"\n      vars:\n        probe: task-value\n",
        &[],
        0,
        "\"msg\": \"task-value\"",
    ),
    runs(
        "task",
        "when",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      when: false\n",
        &[],
        0,
        "skipping: [localhost]",
    ),
    runs(
        "task",
        "with_items",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_items:\n        - [alpha]\n",
        &[],
        0,
        "(item=alpha)",
    ),
    // The probe's own playbook, `task-<kw>.yml`, is the one file each lookup can find.
    runs(
        "task",
        "with_fileglob",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item | basename }}\"\n      with_fileglob:\n        - \"{{ playbook_dir }}/task-with_fileglob.y*ml\"\n",
        &[],
        0,
        "\"msg\": \"task-with_fileglob.yml\"",
    ),
    runs(
        "task",
        "with_first_found",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item | basename }}\"\n      with_first_found:\n        - \"{{ playbook_dir }}/nosuch.yml\"\n        - \"{{ playbook_dir }}/task-with_first_found.yml\"\n      loop_control:\n        label: one\n",
        &[],
        0,
        // The found file is the loop's first and only item, straight under the banner: a loop
        // over the terms themselves would show `nosuch.yml` on that line.
        "*
ok: [localhost] => (item=one) => {
    \"msg\": \"task-with_first_found.yml\"
}

",
    ),
    runs(
        "task",
        "with_env",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_env: [PATH]\n      loop_control: {label: one}\n",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_file",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_file: [\"{{ playbook_dir }}/task-with_file.yml\"]\n      loop_control: {label: one}\n",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_inventory_hostnames",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_inventory_hostnames: localhost\n",
        &[],
        0,
        "(item=localhost)",
    ),
    runs(
        "task",
        "with_config",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_config: [DEFAULT_FORKS]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_csvfile",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_csvfile: [\"bob file={{ playbook_dir }}/probe.csv delimiter=, col=1\"]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_dict",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_dict: {probe_key: probe_value}
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_indexed_items",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_indexed_items: [probe_x]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_ini",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_ini: [\"name section=main file={{ playbook_dir }}/probe.ini\"]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_lines",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_lines: [\"echo lined\"]
",
        &[],
        0,
        "(item=lined)",
    ),
    runs(
        "task",
        "with_list",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_list: [probe_a, [probe_b]]
",
        &[],
        0,
        "(item=probe_a)",
    ),
    runs(
        "task",
        "with_nested",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_nested: [[probe_a], [probe_b]]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_password",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_password: [\"{{ playbook_dir }}/probe.pw length=8\"]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_random_choice",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_random_choice: [probe_only]
",
        &[],
        0,
        "(item=probe_only)",
    ),
    runs(
        "task",
        "with_sequence",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_sequence: start=1 end=2
",
        &[],
        0,
        "(item=2)",
    ),
    runs(
        "task",
        "with_subelements",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_subelements: [[{name: ann, tags: [x]}], tags]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_together",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_together: [[probe_a], [probe_b]]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_url",
        "- hosts: localhost
  gather_facts: false
  tasks:
    - name: Probe task
      debug:
        msg: \"{{ item }}\"
      with_url: [\"file://{{ playbook_dir }}/task-with_url.yml\"]
      loop_control: {label: one}
",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_pipe",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_pipe: [\"echo piped\"]\n",
        &[],
        0,
        "(item=piped)",
    ),
    runs(
        "task",
        "with_template",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: done\n      with_template: [\"{{ playbook_dir }}/task-with_template.yml\"]\n      loop_control: {label: one}\n",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_unvault",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_unvault: [\"{{ playbook_dir }}/task-with_unvault.yml\"]\n      loop_control: {label: one}\n",
        &[],
        0,
        "(item=one)",
    ),
    runs(
        "task",
        "with_varnames",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    probe_one: alpha\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_varnames: [\"^probe_one$\"]\n",
        &[],
        0,
        "(item=probe_one)",
    ),
    runs(
        "task",
        "with_vars",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    probe_one: alpha\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ item }}\"\n      with_vars: [probe_one]\n",
        &[],
        0,
        "(item=alpha)",
    ),
    runs(
        "play",
        "become",
        "- hosts: localhost\n  gather_facts: false\n  become: true\n  tasks:\n    - command: echo hi\n",
        &["--become-method", "doas"],
        2,
        "become_method 'doas' is not supported yet",
    ),
    runs(
        "play",
        "become_method",
        "- hosts: h1\n  gather_facts: false\n  become: true\n  become_method: su\n  tasks:\n    - command: echo hi\n",
        &[],
        4,
        "'su' 'root' -c",
    ),
    runs(
        "play",
        "become_exe",
        "- hosts: h1\n  gather_facts: false\n  become: true\n  become_exe: probe-exe\n  tasks:\n    - command: echo hi\n",
        &[],
        4,
        "'probe-exe' '-H' '-n' -u 'root'",
    ),
    runs(
        "play",
        "become_flags",
        "- hosts: h1\n  gather_facts: false\n  become: true\n  become_flags: --probe-flag\n  tasks:\n    - command: echo hi\n",
        &[],
        4,
        "'sudo' '--probe-flag' '-n' -u 'root'",
    ),
    runs(
        "play",
        "become_user",
        "- hosts: localhost\n  gather_facts: false\n  become: true\n  become_user: nosuchuser-volant-probe\n  tasks:\n    - name: Probe task\n      command: echo hi\n",
        &[],
        2,
        "nosuchuser-volant-probe",
    ),
    // `gather_facts: true` is obeyed now rather than answered: the play opens with the
    // reference's `setup`, which the controller builds before the first connection. A controller
    // that cannot build it refuses the run, and that refusal is the observable - it exists only
    // because the play asked for facts, and the same playbook writing `false` exits 0 on the same
    // machine. The probe puts a `python3` with no ansible-core in front of whatever this machine
    // has, so the row reads the same either way.
    // The three gathering keywords are read when the play starts, before any host is asked for
    // facts: a value of the wrong type stops the run with the reference's words. Without the
    // keyword the play would be refused as unsupported instead.
    runs(
        "play",
        "gather_subset",
        "- hosts: localhost
  gather_facts: false
  gather_subset: [1]
  tasks:
    - debug: msg=probe
",
        &[],
        4,
        "Keyword 'gather_subset' items must be of type 'str', not 'int'.",
    ),
    runs(
        "play",
        "gather_timeout",
        "- hosts: localhost
  gather_facts: false
  gather_timeout: probe
  tasks:
    - debug: msg=probe
",
        &[],
        4,
        "The value 'probe' could not be converted to 'int'.",
    ),
    runs(
        "play",
        "fact_path",
        "- hosts: localhost
  gather_facts: false
  fact_path: [probe]
  tasks:
    - debug: msg=probe
",
        &[],
        4,
        "The field 'fact_path' is supposed to be a string type",
    ),
    // With no terminal on standard input the entry takes its default; `-e` would win over it.
    runs(
        "play",
        "vars_prompt",
        "- hosts: localhost
  gather_facts: false
  vars_prompt:
    - name: probe
      default: dflt
  tasks:
    - debug: msg=\"[{{ probe }}]\"
",
        &[],
        0,
        "[$REDACTED$]",
    ),
    runs(
        "play",
        "gather_facts",
        "- hosts: localhost\n  gather_facts: true\n  tasks:\n    - command: echo hi\n",
        &[],
        4,
        "no Python interpreter with ansible-core",
    ),
    // The recap, not the banner: `PLAY [localhost]` is `name` falling back to `hosts`, so it
    // would still read the same if `hosts` never reached the inventory. A host only reaches the
    // recap by having been selected and run.
    runs(
        "play",
        "hosts",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - command: echo hi\n",
        &[],
        0,
        "localhost                  : ok=1",
    ),
    runs(
        "play",
        "name",
        "- name: A named probe\n  hosts: localhost\n  gather_facts: false\n  tasks:\n    - command: echo hi\n",
        &[],
        0,
        "PLAY [A named probe]",
    ),
    // The three section keywords roles brought in. Each body does nothing but the section it
    // names, so deleting the section's handling leaves the run with nothing to print: the role's
    // task never reaches a host, and the `pre_tasks` and `post_tasks` lists are dropped on the
    // floor. The role directory these read is written by the probe runner beside the playbook,
    // which is the first place the reference looks for one.
    runs(
        "play",
        "roles",
        "- hosts: localhost\n  gather_facts: false\n  roles: [probe_role]\n",
        &[],
        0,
        "\"msg\": \"role-body\"",
    ),
    runs(
        "play",
        "pre_tasks",
        "- hosts: localhost\n  gather_facts: false\n  pre_tasks:\n    - name: Probe task\n      debug:\n        msg: pre-ran\n",
        &[],
        0,
        "\"msg\": \"pre-ran\"",
    ),
    runs(
        "play",
        "post_tasks",
        "- hosts: localhost\n  gather_facts: false\n  post_tasks:\n    - name: Probe task\n      debug:\n        msg: post-ran\n",
        &[],
        0,
        "\"msg\": \"post-ran\"",
    ),
    runs(
        "play",
        "strategy",
        "- hosts: localhost\n  gather_facts: false\n  strategy: debug\n  tasks:\n    - name: Probe task\n      fail:\n",
        &[],
        99,
        "[localhost] TASK: Probe task (debug)> User interrupted execution",
    ),
    // Standard input is empty, which the prompt reads as the end of input: the run ends there
    // with 99. Without the keyword the task passes and nothing is asked.
    runs(
        "task",
        "debugger",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      debugger: always\n",
        &[],
        99,
        "[localhost] TASK: Probe task (debug)> User interrupted execution",
    ),
    runs(
        "block",
        "debugger",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          debug:\n            msg: probe\n      debugger: always\n",
        &[],
        99,
        "[localhost] TASK: Probe task (debug)> User interrupted execution",
    ),
    runs(
        "play",
        "debugger",
        "- hosts: localhost\n  gather_facts: false\n  debugger: always\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n",
        &[],
        99,
        "[localhost] TASK: Probe task (debug)> User interrupted execution",
    ),
    // Two hosts make a directory, wait and remove it. Together one of them finds it there and
    // fails; one after the other both pass, which is what `throttle: 1` asks for.
    runs(
        "task",
        "throttle",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      shell: mkdir {{ playbook_dir }}/task-throttle.lock && sleep 1 && rmdir {{ playbook_dir }}/task-throttle.lock\n      throttle: 1\n",
        &[],
        0,
        "h2                         : ok=1    changed=1",
    ),
    runs(
        "block",
        "throttle",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          shell: mkdir {{ playbook_dir }}/block-throttle.lock && sleep 1 && rmdir {{ playbook_dir }}/block-throttle.lock\n      throttle: 1\n",
        &[],
        0,
        "h2                         : ok=1    changed=1",
    ),
    runs(
        "play",
        "throttle",
        "- hosts: all\n  gather_facts: false\n  throttle: 1\n  tasks:\n    - name: Probe task\n      shell: mkdir {{ playbook_dir }}/play-throttle.lock && sleep 1 && rmdir {{ playbook_dir }}/play-throttle.lock\n",
        &[],
        0,
        "h2                         : ok=1    changed=1",
    ),
    runs(
        "play",
        "order",
        "- hosts: all\n  gather_facts: false\n  order: reverse_inventory\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n",
        &[],
        0,
        "ok: [h2] => {\n    \"msg\": \"probe\"\n}\nok: [h1]",
    ),
    runs(
        "play",
        "timeout",
        "- hosts: localhost\n  gather_facts: false\n  timeout: 1\n  tasks:\n    - name: Probe task\n      command: sleep 5\n",
        &[],
        2,
        "Timed out after 1 second(s).",
    ),
    runs(
        "play",
        "tasks",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: A named probe\n      command: echo hi\n",
        &[],
        0,
        "TASK [A named probe]",
    ),
    // The play's tags have to reach the task under it: the task carries none of its own, so
    // `--tags probe` selects it only through the play. Deleting the inheritance selects nothing,
    // the command that cannot succeed never runs, and the exit code drops from 2 to 0.
    runs(
        "play",
        "tags",
        "- hosts: localhost\n  gather_facts: false\n  tags: [probe]\n  tasks:\n    - name: Probe task\n      command: nosuchbinary-volant-probe\n",
        &["--tags", "probe"],
        2,
        "nosuchbinary-volant-probe",
    ),
    runs(
        "play",
        "vars",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    probe: play-value\n  tasks:\n    - debug:\n        msg: \"{{ probe }}\"\n",
        &[],
        0,
        "\"msg\": \"play-value\"",
    ),
    runs(
        "play",
        "vars_files",
        "- hosts: localhost\n  gather_facts: false\n  vars_files:\n    - vars_files.vars.yml\n  tasks:\n    - debug:\n        msg: \"{{ probe }}\"\n",
        &[],
        0,
        "\"msg\": \"file-value\"",
    ),
    runs(
        "play",
        "validate_argspec",
        "- hosts: localhost\n  gather_facts: false\n  validate_argspec: probe\n  tasks: []\n",
        &[],
        4,
        "A playbook meta file is required. Considered:",
    ),
    // A block has a grammar of its own, so it carries its own rows. Every one of these bodies
    // is written so that dropping the block's handling changes the run: the inherited keyword
    // stops reaching the task under it, or the section stops running at all.
    runs(
        "block",
        "block",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Inside the block\n          command: echo hi\n",
        &[],
        0,
        "TASK [Inside the block]",
    ),
    // Measured on ansible-core 2.19.12: a task failing in the body runs the `always` section
    // and only then leaves the play.
    runs(
        "block",
        "always",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: nosuchbinary-volant-probe\n      always:\n        - name: Always probe\n          command: echo hi\n",
        &[],
        2,
        "TASK [Always probe]",
    ),
    // Measured on ansible-core 2.19.12: a task failing in the body sends the host into the
    // rescue, and the run exits 0 with `rescued=1`. Written so the failure is the only thing
    // that can end the run: drop the rescue's handling and the failure stands, exit 2.
    runs(
        "block",
        "rescue",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: nosuchbinary-volant-probe\n      rescue:\n        - name: Rescue probe\n          command: echo hi\n",
        &[],
        0,
        "TASK [Rescue probe]",
    ),
    // A block's own name is shown nowhere - measured, neither as a banner nor in a listing -
    // so what proves the keyword is read is that the block still runs with one written on it.
    runs(
        "block",
        "name",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: A named block\n      block:\n        - name: Inside a named block\n          command: echo hi\n",
        &[],
        0,
        "TASK [Inside a named block]",
    ),
    runs(
        "block",
        "become",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      become: true\n",
        &["--become-method", "doas"],
        2,
        "become_method 'doas' is not supported yet",
    ),
    runs(
        "block",
        "become_method",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - command: echo hi\n          become: true\n      become_method: su\n",
        &[],
        4,
        "'su' 'root' -c",
    ),
    runs(
        "block",
        "become_exe",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - command: echo hi\n          become: true\n      become_exe: probe-exe\n",
        &[],
        4,
        "'probe-exe' '-H' '-n' -u 'root'",
    ),
    runs(
        "block",
        "become_flags",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - command: echo hi\n          become: true\n      become_flags: --probe-flag\n",
        &[],
        4,
        "'sudo' '--probe-flag' '-n' -u 'root'",
    ),
    runs(
        "block",
        "become_user",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n          become: true\n      become_user: nosuchuser-volant-probe\n",
        &[],
        2,
        "nosuchuser-volant-probe",
    ),
    runs(
        "block",
        "ignore_errors",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: nosuchbinary-volant-probe\n      ignore_errors: true\n",
        &[],
        0,
        "...ignoring",
    ),
    // Same shape one level in: the task carries no tag of its own and is selected only through
    // the block's. Deleting the inheritance selects nothing and the run exits 0 instead of 2.
    runs(
        "block",
        "tags",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: nosuchbinary-volant-probe\n      tags: [probe]\n",
        &["--tags", "probe"],
        2,
        "nosuchbinary-volant-probe",
    ),
    runs(
        "block",
        "timeout",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: sleep 5\n      timeout: 1\n",
        &[],
        2,
        "Timed out after 1 second(s).",
    ),
    runs(
        "block",
        "vars",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          debug:\n            msg: \"{{ probe }}\"\n      vars:\n        probe: block-value\n",
        &[],
        0,
        "\"msg\": \"block-value\"",
    ),
    runs(
        "block",
        "when",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          debug:\n            msg: probe\n      when: false\n",
        &[],
        0,
        "skipping: [localhost]",
    ),
    // `loop_control` is a mapping, so its sub-keys carry their own rows and their own proofs.
    // Reading two of them and dropping the rest is how a keyword the table vouches for goes on
    // ignoring most of what was written under it.
    runs(
        "loop_control",
        "label",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      loop: [alpha]\n      loop_control:\n        label: shown-instead\n",
        &[],
        0,
        "(item=shown-instead)",
    ),
    runs(
        "loop_control",
        "loop_var",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ thing }}\"\n      loop: [alpha]\n      loop_control:\n        loop_var: thing\n",
        &[],
        0,
        "\"msg\": \"alpha\"",
    ),
    runs(
        "loop_control",
        "index_var",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"idx={{ i }}\"\n      loop: [alpha]\n      loop_control:\n        index_var: i\n",
        &[],
        0,
        "\"msg\": \"idx=0\"",
    ),
    runs(
        "loop_control",
        "extended",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"n={{ ansible_loop.index }}\"\n      loop: [alpha]\n      loop_control:\n        extended: true\n",
        &[],
        0,
        "\"msg\": \"n=1\"",
    ),
    runs(
        "loop_control",
        "extended_allitems",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ ansible_loop.allitems | default('dropped') }}\"\n      loop: [alpha]\n      loop_control:\n        extended: true\n        extended_allitems: false\n",
        &[],
        0,
        "\"msg\": \"dropped\"",
    ),
    runs(
        "loop_control",
        "pause",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      loop: [alpha, beta]\n      loop_control:\n        pause: 0.01\n    - name: Probe pause refused\n      debug:\n        msg: probe\n      loop: [alpha]\n      loop_control:\n        pause: abc\n",
        &[],
        2,
        "Error processing keyword 'pause'",
    ),
    runs(
        "loop_control",
        "break_when",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n        msg: probe\n      loop: [1, 2, 3]\n      loop_control:\n        break_when: item == 1\n      register: r\n    - debug:\n        msg: \"ran={{ r.results | length }}\"\n",
        &[],
        0,
        "\"msg\": \"ran=1\"",
    ),
    // The handler keywords. Each body is written so that dropping the keyword's handling leaves
    // the probe with nothing to print: no handler list means no handler to notify, no `notify`
    // means nothing asks for one, no `listen` means the name reaches nothing, and without
    // `force_handlers` the failed host leaves before its handler.
    runs(
        "play",
        "handlers",
        "- hosts: localhost\n  gather_facts: false\n  handlers:\n    - name: Probe handler\n      debug:\n        msg: handler-ran\n  tasks:\n    - name: Probe task\n      command: echo hi\n      notify: Probe handler\n",
        &[],
        0,
        "RUNNING HANDLER [Probe handler]",
    ),
    runs(
        "task",
        "notify",
        "- hosts: localhost\n  gather_facts: false\n  handlers:\n    - name: Probe handler\n      command: nosuchbinary-volant-probe\n  tasks:\n    - name: Probe task\n      command: echo hi\n      notify: Probe handler\n",
        &[],
        2,
        "nosuchbinary-volant-probe",
    ),
    // A `notify` on the block, not on the task under it: the task carries none of its own, so
    // dropping the inheritance leaves the handler unnotified and the run exits 0.
    runs(
        "block",
        "notify",
        "- hosts: localhost\n  gather_facts: false\n  handlers:\n    - name: Probe handler\n      command: nosuchbinary-volant-probe\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      notify: Probe handler\n",
        &[],
        2,
        "nosuchbinary-volant-probe",
    ),
    // The notified name is one no handler carries as its `name`, so only `listen` can reach it.
    runs(
        "handler",
        "listen",
        "- hosts: localhost\n  gather_facts: false\n  handlers:\n    - name: Probe handler\n      command: nosuchbinary-volant-probe\n      listen: probe-group\n  tasks:\n    - name: Probe task\n      command: echo hi\n      notify: probe-group\n",
        &[],
        2,
        "nosuchbinary-volant-probe",
    ),
    // The host fails after notifying, so the handler only runs because of the flag. Without it
    // the run still exits 2, which is why the proof is the handler's own output line.
    // The retry keywords. `until` is proved by a task that **passes** and is retried anyway, so
    // dropping the keyword leaves a run that succeeds instead of one that fails; `retries` by a
    // count no default produces (three is what `until` alone gives); and `delay` by a value it
    // cannot read, which is the only half of that keyword one process can see - that the wait
    // actually happens is `the_delay_is_waited_between_two_attempts`, which reads three epoch
    // seconds out of the results, the last pair proving the wait after the last attempt too.
    runs(
        "task",
        "until",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: \"true\"\n      until: false\n      retries: 2\n      delay: 0\n",
        &[],
        2,
        "FAILED - RETRYING: [localhost]: Probe task (0 retries left).",
    ),
    runs(
        "task",
        "retries",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: \"true\"\n      until: false\n      retries: 5\n      delay: 0\n      ignore_errors: true\n",
        &[],
        0,
        "(4 retries left).",
    ),
    runs(
        "task",
        "delay",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: \"true\"\n      retries: 1\n      delay: notanumber\n",
        &[],
        2,
        "Error processing keyword 'delay'",
    ),
    // `no_log` at every level: the failing task's own line carries the censored body at
    // verbosity 0, so dropping the keyword puts the module's real result there instead.
    runs(
        "task",
        "no_log",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: \"false\"\n      no_log: true\n      ignore_errors: true\n",
        &[],
        0,
        "the output has been hidden due to the fact",
    ),
    runs(
        "play",
        "no_log",
        "- hosts: localhost\n  gather_facts: false\n  no_log: true\n  tasks:\n    - name: Probe task\n      command: \"false\"\n      ignore_errors: true\n",
        &[],
        0,
        "the output has been hidden due to the fact",
    ),
    runs(
        "block",
        "no_log",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: \"false\"\n          ignore_errors: true\n      no_log: true\n",
        &[],
        0,
        "the output has been hidden due to the fact",
    ),
    // `environment` at every level, each written where only that level can supply the value:
    // dropping the layer leaves the task echoing an empty string.
    runs(
        "task",
        "environment",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      shell: echo \"$PROBE_ENV\"\n      environment:\n        PROBE_ENV: task-value\n      register: e\n    - debug:\n        msg: \"{{ e.stdout }}\"\n",
        &[],
        0,
        "\"msg\": \"task-value\"",
    ),
    runs(
        "play",
        "environment",
        "- hosts: localhost\n  gather_facts: false\n  environment:\n    PROBE_ENV: play-value\n  tasks:\n    - name: Probe task\n      shell: echo \"$PROBE_ENV\"\n      register: e\n    - debug:\n        msg: \"{{ e.stdout }}\"\n",
        &[],
        0,
        "\"msg\": \"play-value\"",
    ),
    runs(
        "block",
        "environment",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          shell: echo \"$PROBE_ENV\"\n          register: e\n        - debug:\n            msg: \"{{ e.stdout }}\"\n      environment:\n        PROBE_ENV: block-value\n",
        &[],
        0,
        "\"msg\": \"block-value\"",
    ),
    // The default is what the task prints; dropping the keyword leaves `Hello world!`.
    runs(
        "task",
        "module_defaults",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      debug:\n      module_defaults:\n        debug:\n          msg: task-default\n",
        &[],
        0,
        "\"msg\": \"task-default\"",
    ),
    runs(
        "play",
        "module_defaults",
        "- hosts: localhost\n  gather_facts: false\n  module_defaults:\n    ansible.builtin.debug:\n      msg: play-default\n  tasks:\n    - name: Probe task\n      debug:\n",
        &[],
        0,
        "\"msg\": \"play-default\"",
    ),
    runs(
        "block",
        "module_defaults",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          debug:\n      module_defaults:\n        debug:\n          msg: block-default\n",
        &[],
        0,
        "\"msg\": \"block-default\"",
    ),
    // `probe_hello` lives only in the collection the keyword lists: dropping the keyword leaves a
    // name nothing resolves, and the run stops before any task.
    runs(
        "task",
        "collections",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    ansible_python_interpreter: /usr/bin/python3\n  tasks:\n    - name: Probe task\n      probe_hello:\n      collections: [probe.col]\n      register: r\n    - debug:\n        msg: \"{{ r.who }}\"\n",
        &[],
        0,
        "\"msg\": \"probe-col\"",
    ),
    runs(
        "play",
        "collections",
        "- hosts: localhost\n  gather_facts: false\n  collections: [probe.col]\n  vars:\n    ansible_python_interpreter: /usr/bin/python3\n  tasks:\n    - name: Probe task\n      probe_hello:\n      register: r\n    - debug:\n        msg: \"{{ r.who }}\"\n",
        &[],
        0,
        "\"msg\": \"probe-col\"",
    ),
    runs(
        "block",
        "collections",
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    ansible_python_interpreter: /usr/bin/python3\n  tasks:\n    - block:\n        - name: Probe task\n          probe_hello:\n          register: r\n        - debug:\n            msg: \"{{ r.who }}\"\n      collections: [probe.col]\n",
        &[],
        0,
        "\"msg\": \"probe-col\"",
    ),
    // `check_mode: true` keeps the command from running: the agent's `command` skips it, where
    // it would report a change if the keyword were dropped on the way.
    runs(
        "task",
        "check_mode",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      check_mode: true\n",
        &[],
        0,
        "skipping: [localhost]",
    ),
    runs(
        "play",
        "check_mode",
        "- hosts: localhost\n  gather_facts: false\n  check_mode: true\n  tasks:\n    - name: Probe task\n      command: echo hi\n",
        &[],
        0,
        "skipping: [localhost]",
    ),
    runs(
        "block",
        "check_mode",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      check_mode: true\n",
        &[],
        0,
        "skipping: [localhost]",
    ),
    // `diff: true` hands `file` to its Python module, which adds the `diff` key a native answer
    // and a run without the keyword leave out. `/` is a directory already: nothing changes.
    runs(
        "task",
        "diff",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      file: path=/ state=directory\n      diff: true\n      register: r\n    - debug:\n        msg: \"diff={{ r.diff is defined }}\"\n",
        &[],
        0,
        "\"msg\": \"diff=True\"",
    ),
    runs(
        "play",
        "diff",
        "- hosts: localhost\n  gather_facts: false\n  diff: true\n  tasks:\n    - name: Probe task\n      file: path=/ state=directory\n      register: r\n    - debug:\n        msg: \"diff={{ r.diff is defined }}\"\n",
        &[],
        0,
        "\"msg\": \"diff=True\"",
    ),
    runs(
        "block",
        "diff",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          file: path=/ state=directory\n          register: r\n      diff: true\n    - debug:\n        msg: \"diff={{ r.diff is defined }}\"\n",
        &[],
        0,
        "\"msg\": \"diff=True\"",
    ),
    // `serial` cuts the two hosts of the probe's own inventory into two batches, and each one
    // reads `ansible_play_batch` as itself alone. Without the keyword the play is one batch and
    // both hosts print `h1,h2`, which carries neither expected line.
    runs(
        "play",
        "serial",
        "- hosts: all\n  gather_facts: false\n  serial: 1\n  tasks:\n    - name: Probe task\n      debug:\n        msg: \"{{ ansible_play_batch | join(',') }}\"\n",
        &[],
        0,
        "\"msg\": \"h2\"",
    ),
    // `run_once` runs the task on the first live host of the batch and hands its registered
    // variable to every other one. Without the keyword both hosts run it and each registers its
    // own name, so `h1 on h2` never appears; with it, h2 reads what h1 registered.
    runs(
        "task",
        "run_once",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo \"{{ inventory_hostname }}\"\n      run_once: true\n      register: o\n    - name: Probe read\n      debug:\n        msg: \"{{ o.stdout }} on {{ inventory_hostname }}\"\n",
        &[],
        0,
        "\"msg\": \"h1 on h2\"",
    ),
    runs(
        "block",
        "run_once",
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo \"{{ inventory_hostname }}\"\n          register: o\n      run_once: true\n    - name: Probe read\n      debug:\n        msg: \"{{ o.stdout }} on {{ inventory_hostname }}\"\n",
        &[],
        0,
        "\"msg\": \"h1 on h2\"",
    ),
    // A play's `run_once` reaches every task under it, the read included, so the read lives in
    // a second play. Measured on ansible-core 2.19.12 with this exact shape: `changed: [h1]`
    // alone in the first play, then `h1 on h1` and `h1 on h2` in the second.
    runs(
        "play",
        "run_once",
        "- hosts: all\n  gather_facts: false\n  run_once: true\n  tasks:\n    - name: Probe task\n      command: echo \"{{ inventory_hostname }}\"\n      register: o\n- hosts: all\n  gather_facts: false\n  tasks:\n    - name: Probe read\n      debug:\n        msg: \"{{ o.stdout }} on {{ inventory_hostname }}\"\n",
        &[],
        0,
        "\"msg\": \"h1 on h2\"",
    ),
    // `delegate_to` moves the task onto another host's connection and says so in the line.
    // Parked again, the task runs on h1 itself and the line has no arrow at all.
    runs(
        "task",
        "delegate_to",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      command: echo hi\n      delegate_to: h2\n",
        &[],
        0,
        "changed: [h1 -> h2]",
    ),
    runs(
        "block",
        "delegate_to",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          command: echo hi\n      delegate_to: h2\n",
        &[],
        0,
        "changed: [h1 -> h2]",
    ),
    // `delegate_facts` sends what the task set into the delegate's variables instead of into
    // its own host's. Parked again, `hostvars['h2'].probe_fact` is undefined and the line reads
    // `none set`.
    runs(
        "task",
        "delegate_facts",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - name: Probe task\n      set_fact:\n        probe_fact: moved\n      delegate_to: h2\n      delegate_facts: true\n    - name: Probe read\n      debug:\n        msg: \"{{ hostvars['h2'].probe_fact | default('none') }} {{ probe_fact | default('set') }}\"\n",
        &[],
        0,
        "\"msg\": \"moved set\"",
    ),
    runs(
        "block",
        "delegate_facts",
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          set_fact:\n            probe_fact: moved\n      delegate_to: h2\n      delegate_facts: true\n    - name: Probe read\n      debug:\n        msg: \"{{ hostvars['h2'].probe_fact | default('none') }} {{ probe_fact | default('set') }}\"\n",
        &[],
        0,
        "\"msg\": \"moved set\"",
    ),
    runs(
        "play",
        "force_handlers",
        "- hosts: localhost\n  gather_facts: false\n  force_handlers: true\n  handlers:\n    - name: Probe handler\n      debug:\n        msg: forced-handler-ran\n  tasks:\n    - name: Probe task\n      command: echo hi\n      notify: Probe handler\n    - name: Probe failure\n      command: nosuchbinary-volant-probe\n",
        &[],
        2,
        "\"msg\": \"forced-handler-ran\"",
    ),
];

/// Every keyword the table says this release answers -- `Runs` or `Partial` -- has a proof, and
/// every proof belongs to a row.
#[test]
fn every_answered_keyword_has_a_proof_and_every_proof_has_a_row() {
    let mut declared: Vec<(&str, &str)> = [
        ("task", TASK_KEYWORDS),
        ("play", PLAY_KEYWORDS),
        ("loop_control", LOOP_CONTROL_KEYWORDS),
        ("block", BLOCK_KEYWORDS),
        ("handler", HANDLER_KEYWORDS),
    ]
    .into_iter()
    .flat_map(|(table, keywords)| keywords.iter().map(move |k| (table, k.name)))
    .collect();
    let mut proved: Vec<(&str, &str)> = RUNS_PROBES.iter().map(|p| (p.table, p.kw)).collect();
    declared.sort_unstable();
    proved.sort_unstable();
    assert_eq!(declared, proved);
}

/// Each `Runs` proof, run. The bodies are written so that deleting the keyword's handling
/// changes what comes out: `when: false` stops skipping, `timeout: 1` stops killing `sleep`,
/// `register` stops carrying the output to the next task, `strategy: debug` stops opening the prompt,
/// `become_user` stops naming an account `sudo` cannot find.
/// A fake `sudo` for the three escalation rows in `RUNS_PROBES` (`task.become`,
/// `task.become_user`, `play.become_user`): it resolves `-u <user>` itself, the way a
/// real `sudo` resolves the account before it ever consults policy, and refuses only the one
/// name these probes write. Every other user -- in particular `root`, the default `become_user`
/// -- succeeds without a password and simply runs the command it was handed.
///
/// This replaces two properties of the machine the probes used to rest on instead of on this
/// engine's own code: that the local `sudo` resolves an unknown user before policy (so the
/// message names the account) and that `sudo` to root needs no password (so the run reaches the
/// task at all). Neither is guaranteed on every CI runner or contributor machine; what the fake
/// proves instead is the one thing these rows are for, that `become_user` reaches `sudo`'s argv.
const FAKE_SUDO_FOR_BECOME_USER: &str = "#!/bin/sh\n\
 user=\n\
 prev=\n\
 for arg in \"$@\"; do\n\
 [ \"$prev\" = -u ] && user=\"$arg\"\n\
 prev=\"$arg\"\n\
 done\n\
 if [ \"$user\" = nosuchuser-volant-probe ]; then\n\
 echo 'sudo: unknown user nosuchuser-volant-probe' >&2\n\
 exit 1\n\
 fi\n\
 while [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\n\
 shift\n\
 exec \"$@\"\n";

/// Whether a `RunsProbe` row is one of the three escalation rows that route through
/// [`FAKE_SUDO_FOR_BECOME_USER`] instead of the machine's real `sudo`.
fn is_become_user_probe(probe: &RunsProbe) -> bool {
    matches!(
        (probe.table, probe.kw),
        ("task", "become" | "become_user") | ("play" | "block", "become_user")
    )
}

#[test]
#[expect(clippy::too_many_lines)]
fn every_runs_keyword_changes_something_observable() {
    let dir = probe_dir("runs");
    let sudo_dir = fake_sudo("runs-become-user", FAKE_SUDO_FOR_BECOME_USER);
    let no_ansible = fake_python3_without_ansible("runs-gather-facts");
    let ssh_dir = fake_ssh_echoing("runs-connection");
    // The role the `play.roles` row reads, beside the playbook where the reference looks first.
    std::fs::create_dir_all(dir.join("roles/probe_role/tasks")).expect("the probe role is written");
    std::fs::write(
        dir.join("roles/probe_role/tasks/main.yml"),
        "- name: Probe task\n  debug:\n    msg: role-body\n",
    )
    .expect("the probe role's tasks are written");
    // The collection the `collections` rows list, beside the playbook where the reference looks.
    let modules = dir.join("collections/ansible_collections/probe/col/plugins/modules");
    std::fs::create_dir_all(&modules).expect("the probe collection is written");
    std::fs::write(
        modules.join("probe_hello.py"),
        "#!/usr/bin/python
from ansible.module_utils.basic import AnsibleModule
m = AnsibleModule(argument_spec={})
m.exit_json(changed=False, who='probe-col')
",
    )
    .expect("the probe module is written");
    // Every probe runs before anything is asserted, so one failing run reports every row that
    // broke rather than only the first: a change that touches several keywords is read once.
    let python = python::reference_python().map(|p| p.display().to_string());
    assert!(
        python.is_some() || std::env::var_os("VOLANT_PYTHON").is_none(),
        "VOLANT_PYTHON is set but names no ansible-core: the bridged loop probes cannot run"
    );
    std::fs::write(
        dir.join("probe.csv"),
        "bob,2
",
    )
    .expect("the probe's csv is written");
    std::fs::write(
        dir.join("probe.ini"),
        "[main]
name = vol
",
    )
    .expect("the probe's ini is written");
    // Each probe writes only files named after it, so the probes run side by side, one thread
    // per core: most of a probe's time is a process starting and waiting.
    let run_row = |probe: &RunsProbe| -> Option<String> {
        let body = probe.body;
        let name = format!("{}-{}", probe.table, probe.kw);
        if probe.kw == "vars_files" {
            std::fs::write(dir.join(format!("{name}.vars.yml")), "probe: file-value\n")
                .expect("the probe's vars file is written");
        }
        let body = body.replace("vars_files.vars.yml", &format!("{name}.vars.yml"));
        let path = match (is_become_user_probe(probe), probe.kw) {
            (true, _) => Some(sudo_dir.as_path()),
            (
                _,
                "remote_user" | "port" | "connection" | "action" | "local_action" | "become_method"
                | "become_exe" | "become_flags" | "ignore_unreachable",
            ) => Some(ssh_dir.as_path()),
            (_, "gather_facts") => Some(no_ansible.as_path()),
            _ => None,
        };
        // `serial` needs more than one host to cut a batch out of, `run_once` needs a second
        // host to hand its result to, and `delegate_to` needs a second host to run on. They run
        // against an inventory of two written beside the probe rather than against the implicit
        // localhost.
        let mut args: Vec<&str> = probe.args.to_vec();
        let inventory = dir.join(format!("{name}.inv.ini")).display().to_string();
        if matches!(
            probe.kw,
            "serial"
                | "throttle"
                | "order"
                | "run_once"
                | "delegate_to"
                | "delegate_facts"
                | "any_errors_fatal"
                | "max_fail_percentage"
        ) {
            std::fs::write(
                &inventory,
                "h1 ansible_connection=local\nh2 ansible_connection=local\n",
            )
            .expect("the probe's inventory is written");
            args.extend(["-i", inventory.as_str()]);
        }
        // The second host is the unreachable one: the `ssh` on `PATH` is the stub that fails the
        // way a refused connection does, so the row never waits on the machine's network stack:
        // what this row proves is the keyword, not the network.
        if probe.kw == "ignore_unreachable" {
            std::fs::write(
                &inventory,
                "h1 ansible_connection=local\nh2 ansible_connection=ssh ansible_host=127.0.0.1 ansible_port=1\n",
            )
            .expect("the probe's inventory is written");
            args.extend(["-i", inventory.as_str()]);
        }
        // The connection rows name `h1`, an address nothing answers: the `ssh` on `PATH` is a stub
        // that says how it was called and fails, so the run shows which user and port it chose.
        if matches!(
            probe.kw,
            "remote_user"
                | "port"
                | "connection"
                | "action"
                | "local_action"
                | "become_method"
                | "become_exe"
                | "become_flags"
        ) {
            std::fs::write(&inventory, "h1 ansible_host=probe-host\n")
                .expect("the probe's inventory is written");
            args.extend(["-i", inventory.as_str()]);
        }
        // These loops read through the controller's Python helper, and `diff` needs the Python
        // `file` module it builds; with no ansible-core to run it the row is skipped, as every
        // other reference-dependent test is.
        let mut envs: Vec<(&str, &str)> = Vec::new();
        if BRIDGED_LOOPS.contains(&probe.kw) || matches!(probe.kw, "collections" | "diff") {
            let python = python.as_ref()?;
            envs.push(("VOLANT_PYTHON", python));
        }
        let (code, text) = run_probe_env(&dir, &name, &body, &args, path, &envs);
        (code != probe.code || !text.contains(probe.expect)).then(|| {
            format!(
                "{name}: wanted exit {} and {:?}, got exit {code}:\n{text}",
                probe.code, probe.expect
            )
        })
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    let mut failures: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut failures = Vec::new();
                    while let Some(row) =
                        RUNS_PROBES.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        failures.extend(run_row(row));
                    }
                    failures
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} keyword(s) stopped doing what the table says:\n{}",
        failures.len(),
        failures.join("\n")
    );
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
    std::fs::remove_dir_all(&sudo_dir).expect("the fake sudo directory is removed");
    std::fs::remove_dir_all(&no_ansible).expect("the fake python directory is removed");
}

/// A loop variable named after one of the values the whole inventory shares renders the item, not
/// the inventory.
#[test]
fn a_loop_variable_wins_over_the_inventory_wide_value_it_is_named_after() {
    let dir = probe_dir("loop-var-shadows-shared");
    let (code, text) = run_probe(
        &dir,
        "shadow",
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug:\n        msg: \"{{ play_hosts }}\"\n      loop: [1, 2]\n      loop_control:\n        loop_var: play_hosts\n",
        &[],
        None,
    );
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains(r#""msg": 1"#) && text.contains(r#""msg": 2"#),
        "each item renders itself: {text}"
    );
    assert!(
        !text.contains(r#""msg": ["localhost"]"#),
        "and never the play's host list: {text}"
    );
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A play's roles, read from the directory beside the playbook and spliced into the step list.
/// A role's `defaults` and `vars` stay visible to the rest of the play. `vars:` on a role entry
/// loses to a fact, and a free key beside `role:` is a parameter, which beats it.
#[test]
fn a_role_is_found_next_to_the_playbook_and_named_in_every_banner() {
    // Through the deadline, not bare: this play carries an `include_role`, so it reaches a
    // splice point and can block there. An assertion on elapsed time cannot fail on a hang.
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("roles/roles.yml"),
        ],
        PROBE_DEADLINE,
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    settings().bind(|| insta::assert_snapshot!(String::from_utf8(out.stdout).unwrap()));
}

/// A role nobody can find stops the run before the first banner, naming every directory it looked
/// in at the entry that named it, and exits **1**.
#[test]
fn a_missing_role_names_every_directory_searched_and_exits_1() {
    let out = volant(&["playbook", &fixture("roles/missing.yml")]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("[ERROR]: The role 'nosuchrole' was not found in: "),
        "{err}"
    );
    assert!(
        err.contains("\nOrigin: ") && err.contains("^ column"),
        "{err}"
    );
    // Matched by their tails: the compiler resolves the playbook's directory, so the prefix a
    // fixture path is spelled with is not always the prefix the refusal prints.
    assert!(err.contains("fixtures/roles/roles:"), "{err}");
    assert!(err.contains("/usr/share/ansible/roles"), "{err}");
    assert!(err.contains("/etc/ansible/roles"), "{err}");
    assert!(
        err.lines()
            .find(|line| line.starts_with("[ERROR]: "))
            .unwrap_or_default()
            .ends_with("fixtures/roles"),
        "{err}"
    );
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("PLAY ["),
        "nothing runs before a role is found"
    );
}

/// Two identical entries are one role; two that differ in what they hand it are two.
#[test]
fn identical_role_entries_run_once_and_different_parameters_run_twice() {
    let out = volant(&[
        "playbook",
        "-i",
        &fixture("inventory.ini"),
        &fixture("roles/roles-dup.yml"),
    ]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert_eq!(
        text.matches("TASK [base : base task]").count(),
        2,
        "two entries, not three and not one: {text}"
    );
    assert!(text.contains("p=none"), "{text}");
    assert!(text.contains("p=twice"), "{text}");
    assert!(
        text.contains("\"argument_errors\": [\"missing required arguments: needed\"]"),
        "{text}"
    );
    assert!(text.contains("\"argument_spec_name\": \"main\""), "{text}");
    assert!(text.contains("failed=1"), "{text}");
}

/// A ring of roles importing each other, and a file importing itself, are refused before the
/// recursion runs out of stack.
#[test]
fn a_ring_of_imports_is_refused_instead_of_exhausting_the_stack() {
    let deadline = std::time::Duration::from_secs(20);
    let roles = volant_within(&["playbook", &fixture("roles/role-cycle.yml")], deadline);
    let err = String::from_utf8(roles.stderr).unwrap();
    assert_eq!(roles.status.code(), Some(1), "{err}");
    assert!(
        err.contains("A recursion loop was detected with the roles specified."),
        "{err}"
    );

    let imports = volant_within(&["playbook", &fixture("roles/self-import.yml")], deadline);
    let err = String::from_utf8(imports.stderr).unwrap();
    assert_eq!(imports.status.code(), Some(1), "{err}");
    assert!(
        err.contains("imports nest deeper than 32 levels at "),
        "{err}"
    );
    assert!(err.contains("self-loop.yml"), "{err}");
}

/// An argument an import statement does not take is refused by its own name, rather than read past
/// and dropped.
#[test]
fn an_import_statement_refuses_an_argument_it_does_not_take() {
    for (file, message) in [
        (
            "roles/bad-role-option.yml",
            "Invalid options for import_role: typo",
        ),
        (
            "roles/bad-import-option.yml",
            "Invalid options for import_tasks: apply",
        ),
    ] {
        let out = volant(&["playbook", &fixture(file)]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(4), "{err}");
        assert!(err.contains(message), "{err}");
    }
}

/// A file that includes itself is bounded rather than followed.
#[test]
fn an_include_that_includes_itself_is_bounded() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("include/inv.ini"),
            &fixture("include/self-include.yml"),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains("includes nest deeper than 32 levels"),
        "{text}"
    );
    assert!(
        !text.contains("\"msg\": \"never\""),
        "the host left at the ceiling: {text}"
    );
}

/// `include_tasks` takes `file`, `_raw_params` and `apply`, and refuses any other key.
#[test]
fn include_tasks_refuses_an_unknown_key() {
    let dir = probe_dir("include-tasks-options");
    std::fs::write(dir.join("sub.yml"), "- name: T\n  command: echo hi\n")
        .expect("the probe include target is written");
    std::fs::write(dir.join("site.yml"), "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - include_tasks:\n        file: sub.yml\n        nosuchkey: true\n").expect("the probe playbook is written");
    let path = dir.join("site.yml");
    let out = volant(&["playbook", &path.display().to_string()]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(
        text.contains("Invalid options for include_tasks: nosuchkey"),
        "{text}"
    );
    assert!(!text.contains("PLAY ["), "nothing runs before it: {text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// An `import_tasks` naming a file that is not there stops the run at exit 1, in the reference's
/// own words, before anything has run.
#[test]
fn an_import_tasks_naming_a_missing_file_stops_the_run() {
    let dir = probe_dir("import-missing");
    std::fs::write(
        dir.join("site.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - import_tasks: nosuchfile.yml\n",
    )
    .expect("the probe playbook is written");
    let path = dir.join("site.yml");
    let out = volant(&["playbook", &path.display().to_string()]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("Unable to retrieve file contents."), "{err}");
    // The path is matched by its tail rather than by the whole string: the compiler resolves the
    // playbook's directory, and on macOS a temporary directory resolves to a different prefix
    // than the one it was handed.
    assert!(
        err.contains("Could not find or access '") && err.contains("nosuchfile.yml'"),
        "{err}"
    );
    assert!(
        err.contains("' on the Ansible Controller: [Errno 2]"),
        "{err}"
    );
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// An included file that imports a missing one fails the host with the loader's sentence.
#[test]
fn an_import_missing_from_an_included_file_fails_the_host() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    std::fs::write(
        dir.path().join("site.yml"),
        "- hosts: localhost
  gather_facts: false
  tasks:
    - include_tasks: inc.yml
",
    )
    .expect("the playbook is written");
    std::fs::write(
        dir.path().join("inc.yml"),
        "- import_tasks: nosuch.yml
",
    )
    .expect("the included file is written");
    let path = dir.path().join("site.yml");
    let out = volant(&["playbook", &path.display().to_string()]);
    let text = String::from_utf8(out.stderr).unwrap() + &String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains(": \"Unable to retrieve file contents. Could not find or access '")
            && text.contains("nosuch.yml' on the Ansible Controller: [Errno 2]"),
        "{text}"
    );
}

/// `import_playbook` is a play-level statement; written as a task, the reference cannot run it
/// either, and dies with its own traceback rather than a message naming what was wrong.
#[test]
fn import_playbook_written_as_a_task_is_refused_by_its_own_name() {
    let dir = probe_dir("import-playbook-as-task");
    std::fs::write(
        dir.join("site.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - import_playbook: sub.yml\n",
    )
    .expect("the probe playbook is written");
    let path = dir.join("site.yml");
    let out = volant(&["playbook", &path.display().to_string()]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(
        err.contains(
            "Task failed: Action 'ansible.builtin.import_playbook' does not support raw params."
        ),
        "{err}"
    );
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A templated `tags` on an `import_playbook` is refused, so that `--skip-tags` cannot run what the
/// reference would skip: it would otherwise be a literal tag named `{{ pkgtag }}`.
#[test]
fn templated_import_tags_are_refused_whatever_the_tag_selection() {
    let dir = probe_dir("import-templated-tags");
    std::fs::write(
        dir.join("sub.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug: {msg: ran}\n",
    )
    .expect("the imported playbook is written");
    std::fs::write(
        dir.join("site.yml"),
        "- import_playbook: sub.yml\n  tags: ['{{ pkgtag }}']\n",
    )
    .expect("the probe playbook is written");
    let path = dir.join("site.yml").display().to_string();
    for selection in [
        &["--skip-tags", "packages"][..],
        &["--tags", "packages"][..],
    ] {
        let mut args = vec!["playbook", "-e", "pkgtag=packages"];
        args.extend_from_slice(selection);
        args.push(&path);
        let out = volant(&args);
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(4), "{text}{err}");
        assert!(err.contains("holds a template"), "{err}");
        assert!(!text.contains("TASK"), "{text}");
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A `run_once` runner nothing can reach ends the play for the hosts waiting on it, and the exit
/// code stays the unreachable one.
#[test]
fn an_unreachable_run_once_runner_releases_the_hosts_waiting_on_it() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("delegate/run-once-unreachable.ini"),
            &fixture("delegate/run-once-unreachable.yml"),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(text.contains("fatal: [h1]: UNREACHABLE!"), "{text}");
    assert!(
        !text.contains("on h2"),
        "the waiting host leaves rather than running the rest: {text}"
    );
    assert!(!text.contains("h2                         :"), "{text}");
}

/// A delegate nothing can reach takes the **delegating** host out of the run, and the line carries
/// the arrow.
#[test]
fn an_unreachable_delegate_is_the_delegating_hosts_failure() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("delegate/unreachable.ini"),
            &fixture("delegate/delegate-unreachable.yml"),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(text.contains("fatal: [h1 -> gone]: UNREACHABLE!"), "{text}");
    assert!(text.contains("Connection refused"), "{text}");
    assert!(
        text.contains("h1                         : ok=0    changed=0    unreachable=1"),
        "{text}"
    );
    assert!(!text.contains("gone                 "), "{text}");
    assert!(!text.contains(r#""msg": "after""#), "{text}");
}

/// A directory of this test's own, with a payload file whose text is a Jinja expression that
/// creates a marker, and a local inventory. The marker is what the trust tests assert on: it is
/// the effect of the expression, not the text a snapshot would show.
fn trust_dir(name: &str, hosts: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = numbered_dir(&format!("trust-{name}"));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let marker = dir.join("marker");
    std::fs::write(
        dir.join("payload.txt"),
        format!("{{{{ lookup('pipe', 'touch {}') }}}}", marker.display()),
    )
    .expect("the payload");
    // The same expression without the markers around it. A string a `debug: var:` names is
    // compiled as an expression rather than rendered as a template, so the payload that reaches
    // that site carries no braces at all.
    std::fs::write(
        dir.join("bare.txt"),
        format!("lookup('pipe', 'touch {}')", marker.display()),
    )
    .expect("the bare payload");
    std::fs::write(dir.join("inv.ini"), hosts).expect("an inventory");
    (dir, marker)
}

/// A fact whose value came from a managed host still cannot name the variable a `debug: var:`
/// compiles.
#[test]
fn a_fact_carrying_a_result_cannot_name_a_variable() {
    let (dir, marker) = trust_dir("result-fact-name", "h1 ansible_connection=local\n");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            "-e",
            &format!("payload={}", dir.join("bare.txt").display()),
            &fixture("trust/result-fact-name.yml"),
        ],
        std::time::Duration::from_secs(30),
    );
    assert!(
        !marker.exists(),
        "the expression a carried fact named ran on the controller:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Encountered untrusted template or expression"),
        "the carried result should be refused:\n{stdout}"
    );
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `delegate_to` built from text a managed host returned names a host of that text: it stays
/// text in the delegate's variables, `hostvars` and output, and nothing of it runs here.
#[rstest]
#[case::run_once("delegate-run-once.yml", "UNREACHABLE")]
#[case::loop_("delegate-loop.yml", "UNREACHABLE")]
#[case::each_item_names_one("delegate-loop-item.yml", "")]
#[case::facts_written_on_it("delegate-facts.yml", "changed: [h1 -> {{ lookup('pipe', 'touch ")]
#[case::its_name_in_a_variable(
    "delegate-name-in-vars.yml",
    "changed: [h1 -> {{ lookup('pipe', 'touch "
)]
#[case::braces_built_in_a_loop("delegate-braces-loop.yml", "UNREACHABLE")]
#[case::braces_built_in_a_handler("delegate-braces-handler.yml", "UNREACHABLE")]
#[case::a_host_add_host_made("delegate-added-host.yml", "changed: [h1 -> lookup('pipe', 'touch ")]
#[case::a_host_the_playbook_made(
    "delegate-added-host-by-author.yml",
    "changed: [h1 -> made-by-the-playbook]"
)]
fn a_delegate_named_by_a_result_stays_text(#[case] playbook: &str, #[case] shown: &str) {
    let (dir, marker) = trust_dir(
        &format!("delegate-{}", playbook.trim_end_matches(".yml")),
        "h1 ansible_connection=local\n",
    );
    // `add_host` is the controller's ansible-core action: without it the row has nothing to say.
    let python = python::reference_python().map(|p| p.display().to_string());
    if playbook.contains("added-host") && python.is_none() {
        return;
    }
    let envs: Vec<(&str, &str)> = python
        .iter()
        .map(|p| ("VOLANT_PYTHON", p.as_str()))
        .collect();
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            "-e",
            &format!("payload={}", dir.join("payload.txt").display()),
            "-e",
            &format!("bare={}", dir.join("bare.txt").display()),
            &fixture(&format!("trust/{playbook}")),
        ],
        std::time::Duration::from_secs(30),
        &envs,
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !marker.exists(),
        "the text a host returned ran on the controller:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains(shown), "{playbook}:\n{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Text a managed host printed is text, whatever raw tags it holds: a raw block around an
/// expression, or tags that close one the author wrote, never makes the expression run.
#[test]
fn host_text_holding_raw_tags_is_never_rendered() {
    let (dir, marker) = trust_dir("raw-wrapped", "h1 ansible_connection=local\n");
    let call = format!("{{{{ lookup('pipe', 'touch {}') }}}}", marker.display());
    let payloads = [
        ("wrapped", format!("{{% raw %}}{call}{{% endraw %}}")),
        ("split", format!("{{% endraw %}}{call}{{% raw %}}")),
        ("opened", format!("{{% raw %}}{{% endraw %}}{call}")),
    ];
    for (name, text) in payloads {
        let payload = dir.join(format!("{name}.txt"));
        std::fs::write(&payload, &text).expect("the payload");
        let out = volant_within(
            &[
                "playbook",
                "-i",
                dir.join("inv.ini").to_str().expect("a path"),
                "-e",
                &format!("payload={}", payload.display()),
                &fixture("trust/raw-wrapped-host-text.yml"),
            ],
            std::time::Duration::from_secs(30),
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !marker.exists(),
            "{name}: text from a host ran on the controller:\n{stdout}"
        );
        assert_eq!(out.status.code(), Some(0), "{name}: {stdout}");
        let shown = text.replace('"', "\\\"");
        assert!(
            stdout.contains(&format!(
                "\"msg\": \"{shown}|{{{{ r.stdout }}}}|{{{{ r.stdout }}}}|{shown}\""
            )),
            "{name}: the text is shown as it came:\n{stdout}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A directory holding one executable `ssh` that writes `marker` and exits 255, first on `PATH`,
/// beside an inventory file holding `inventory`. Nothing here reaches the network: the fake is
/// what a run opening an ssh connection finds, and the marker is what it leaves behind.
fn fake_ssh(name: &str, inventory: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).expect("a bin dir");
    let marker = dir.join("ssh-was-called");
    let ssh = dir.join("bin/ssh");
    std::fs::write(
        &ssh,
        format!("#!/bin/sh\ntouch {}\nexit 255\n", marker.display()),
    )
    .expect("the fake ssh");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).expect("make it run");
    std::fs::write(dir.join("inv.ini"), inventory).expect("an inventory");
    (dir, marker)
}

/// Like `fake_ssh`, but keeps every invocation's whole argv instead of a bare marker: task 8's
/// proof needs to inspect what actually reached the remote command line, not just that ssh ran.
fn fake_ssh_recording(name: &str, inventory: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).expect("a bin dir");
    let log = dir.join("ssh.log");
    let ssh = dir.join("bin/ssh");
    std::fs::write(
        &ssh,
        format!("#!/bin/sh\necho \"$@\" >> {}\nexit 255\n", log.display()),
    )
    .expect("the fake ssh");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).expect("make it run");
    std::fs::write(dir.join("inv.ini"), inventory).expect("an inventory");
    (dir, log)
}

/// A `remote_tmp` substitution never reaches the command line the fake `ssh` records.
#[test]
fn a_remote_tmp_substitution_never_reaches_the_recorded_ssh_command_line() {
    let (dir, log) = fake_ssh_recording(
        "remote-tmp-substitution",
        "node ansible_connection=ssh ansible_host=192.0.2.1 ansible_remote_tmp=~$(id)/x\n",
    );
    let out = volant_within_with_path(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            &fixture("connection/local-override.yml"),
        ],
        std::time::Duration::from_secs(30),
        Some(&dir.join("bin")),
        &[],
    );
    let recorded = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        !recorded.contains("$("),
        "the substitution reached the ssh command line: {recorded}\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.status.code(),
        Some(4),
        "a host refused for its own remote_tmp is unreachable, not failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // The refusal says which host and which value, because a run of two hundred hosts that only
    // says a `remote_tmp` was refused sends its operator looking through the inventory by hand.
    // Both streams, because this one travels as an `UNREACHABLE` line on stdout while a refusal
    // read from the configuration goes to stderr - reading one of them would pass while the text
    // was on the other.
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(shown.contains("node"), "the refusal names no host: {shown}");
    assert!(
        shown.contains("~$(id)/x"),
        "the refusal names no value: {shown}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The other half of the guard, and the one the exit-code test above cannot see: a user name still
/// reaches the wire **bare**, because the remote shell is the only thing that can expand it.
#[test]
fn an_ordinary_tilde_user_reaches_the_ssh_command_line_bare() {
    let (dir, log) = fake_ssh_recording(
        "remote-tmp-bare-tilde",
        "node ansible_connection=ssh ansible_host=192.0.2.1 ansible_remote_tmp=~root/x\n",
    );
    let out = volant_within_with_path(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            &fixture("connection/local-override.yml"),
        ],
        std::time::Duration::from_secs(30),
        Some(&dir.join("bin")),
        &[],
    );
    let recorded = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        recorded.contains("~root/"),
        "the tilde did not reach the command line unquoted: {recorded}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !recorded.contains("'~root"),
        "the tilde was quoted, so the remote shell cannot expand it: {recorded}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Whether a run calls `ssh`, through a fake one that leaves a marker: the connection an extra
/// var, a task's vars or a host or group file asks for, with and without batching.
#[rstest]
#[case::an_extra_var_switches_to_local(
    "node ansible_connection=ssh ansible_host=192.0.2.1\n",
    &["-e", "ansible_connection=local"],
    "connection/local-override.yml",
    &[],
    false,
    Some(0),
    None
)]
#[case::a_task_that_changes_the_connection_opens_its_own_link(
    "node ansible_connection=local\n",
    &[],
    "connection/task-vars-switch.yml",
    &[],
    true,
    None,
    Some("fatal: [node]: UNREACHABLE!")
)]
#[case::a_batch_splits_where_the_connection_changes(
    "node ansible_connection=local\n",
    &[],
    "connection/task-vars-switch.yml",
    &[("VOLANT_BATCHING", "1")],
    true,
    None,
    Some("fatal: [node]: UNREACHABLE!")
)]
#[case::a_group_file_does_not_move_the_implicit_localhost(
    "node ansible_connection=local\n",
    &[],
    "connection/implicit-local/play.yml",
    &[],
    false,
    Some(0),
    None
)]
#[case::a_host_file_does_move_the_implicit_localhost(
    "node ansible_connection=local\n",
    &[],
    "connection/host-file-wins/play.yml",
    &[],
    true,
    None,
    None
)]
fn the_connection_a_run_asks_for_decides_whether_ssh_runs(
    #[case] inventory: &str,
    #[case] extra: &[&str],
    #[case] playbook: &str,
    #[case] envs: &[(&str, &str)],
    #[case] ssh_runs: bool,
    #[case] code: Option<i32>,
    #[case] shows: Option<&str>,
) {
    let name = format!(
        "conn-{}-{}-{}",
        playbook.replace('/', "-"),
        extra.len(),
        envs.len()
    );
    let (dir, marker) = fake_ssh(&name, inventory);
    let inv = dir.join("inv.ini");
    let mut args = vec!["playbook", "-i", inv.to_str().expect("a path")];
    args.extend_from_slice(extra);
    let book = fixture(playbook);
    args.push(&book);
    let out = volant_within_with_path(
        &args,
        std::time::Duration::from_secs(30),
        Some(&dir.join("bin")),
        envs,
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        marker.exists(),
        ssh_runs,
        "ssh ran: {}\n{stdout}\n{stderr}",
        marker.exists()
    );
    if let Some(code) = code {
        assert_eq!(out.status.code(), Some(code), "{stdout}\n{stderr}");
    }
    if let Some(line) = shows {
        assert!(stdout.contains(line), "{stdout}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `no_log` covers every event a task produces, not only its result.
#[test]
fn no_log_covers_the_environment_warning() {
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("nolog/environment.yml"),
        ],
        std::time::Duration::from_secs(30),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains("CANARY-7f3a9c") && !stderr.contains("CANARY-7f3a9c"),
        "the secret reached the terminal:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains("[WARNING]: could not parse environment value, skipping: ['{{ secret }}']"),
        "the warning did not report the source the reference reports:\nstderr:\n{stderr}"
    );
    assert_eq!(out.status.code(), Some(0));
}

/// A timeout covers the task, not the first process of it.
#[test]
fn a_timeout_covers_a_descendant_holding_the_pipes() {
    // A `sleep` duration that doubles as the `pgrep -f` marker, as in `local_transport.rs`.
    let marker = format!("5.{}", std::process::id());
    let started = std::time::Instant::now();
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("timeout/descendant.yml"),
            "-e",
            &format!("marker={marker}"),
        ],
        std::time::Duration::from_secs(30),
    );
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert!(
        stdout.contains(r#""msg": "Task failed: Timed out after 1 second(s).""#),
        "the task did not report the reference's timeout text:\n{stdout}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(3000),
        "the run took {elapsed:?}: the deadline did not reach the readers"
    );
    assert_no_survivor(&marker);
}

/// Fails naming any process whose command line still carries `marker` a moment after the run:
/// the descendant of a timed-out task has to die with its process group.
fn assert_no_survivor(marker: &str) {
    std::thread::sleep(std::time::Duration::from_millis(200));
    let survivors = Command::new("pgrep")
        .args(["-f", marker])
        .output()
        .expect("pgrep runs");
    assert!(
        survivors.stdout.is_empty(),
        "the timed-out task's descendant survived: {}",
        String::from_utf8_lossy(&survivors.stdout)
    );
}

/// The same deadline over the other pipe.
#[test]
fn a_timeout_covers_a_descendant_holding_stdin() {
    // An argument the descendant ignores, carried on its command line for `pgrep -f`.
    let marker = format!("volant-stdin-descendant-{}", std::process::id());
    let started = std::time::Instant::now();
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &fixture("inventory.ini"),
            &fixture("timeout/stdin-descendant.yml"),
            "-e",
            &format!("marker={marker}"),
        ],
        std::time::Duration::from_secs(30),
    );
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert!(
        stdout.contains(r#""msg": "Task failed: Timed out after 1 second(s).""#),
        "the task did not report the reference's timeout text:\n{stdout}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(3000),
        "the run took {elapsed:?}: the deadline did not reach the write to stdin"
    );
    assert_no_survivor(&marker);
}

/// A fake controller-side Python, so the wiring below is proved without an ansible-core on the
/// machine running the tests -- and without the 631 KB the real helper would build.
///
/// It answers the two requests the controller makes, the playbook's plugin directories and then
/// the build, and holds its end of the pipe open: the controller writes each request before it
/// reads the answer, and a helper that had already exited would break that write instead of
/// answering it. Every start appends a line to `starts.log`,
/// which is what counts them.
fn fake_python(dir: &Path) -> std::path::PathBuf {
    fake_python_answering(
        dir,
        &[br#"{"zip_b64":"UEsDBA==","modules":{"lineinfile":{"module_fqn":"ansible.modules.lineinfile","profile":"legacy","rlimit_nofile":1024,"extensions":{}}}}"#],
    )
}

/// [`fake_python`], answering each request of the run in turn with the next of `answers`.
fn fake_python_answering(dir: &Path, answers: &[&[u8]]) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    // The helper starts with a frame naming its ansible-core. Its first answer is to the plugin
    // directories the controller hands it before anything else, which it takes with an empty frame.
    let mut frame = Vec::new();
    let start: [&[u8]; 2] = [br#"{"core":"2.22.1"}"#, b"{}"];
    for answer in start.into_iter().chain(answers.iter().copied()) {
        frame.extend_from_slice(&u32::try_from(answer.len()).unwrap().to_be_bytes());
        frame.extend_from_slice(answer);
    }
    std::fs::write(dir.join("answer.bin"), &frame).unwrap();
    let script = dir.join("python");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             for word in \"$@\"; do case \"$word\" in 'import sys, ansible;'*) exit 0 ;; esac; done\n\
             echo start >> '{dir}/starts.log'\n\
             cat '{dir}/answer.bin'\n\
             cat > /dev/null\n",
            dir = dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// Every blob the agent cached under `remote_tmp`, whatever uid the cache directory carries.
///
/// A cache entry is named by its hash alone since protocol 5, so the name is what is matched: 64
/// lowercase hex characters. A staged copy lives in the connection's own `stage-<host>-<pid>/`
/// directory, which this one-level scan never enters and which is gone once the connection ends;
/// the scan also walks the agent's own `volant-agent-<version>/` directory.
fn cached_blobs(remote_tmp: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(remote_tmp) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dir in entries.flatten() {
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                out.push(file.path());
            }
        }
    }
    out
}

/// A playbook naming a Python module reaches its hosts carrying the payload this run built for it,
/// and the helper that built it starts **once for the whole run**.
#[test]
fn a_run_builds_one_payload_and_sends_it_to_every_host() {
    let dir = std::env::temp_dir().join(format!("volant-pypayload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let remote_tmp = dir.join("tmp");
    std::fs::create_dir_all(&remote_tmp).unwrap();
    let python = fake_python(&dir);
    std::fs::write(
        dir.join("hosts.ini"),
        format!(
            "[web]\nalpha ansible_connection=local ansible_remote_tmp={tmp}\nbeta ansible_connection=local ansible_remote_tmp={tmp}\n",
            tmp = remote_tmp.display()
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("py.yml"),
        "- hosts: web\n  gather_facts: false\n  tasks:\n    - lineinfile: path=/tmp/volant-a line=a\n    - lineinfile: path=/tmp/volant-b line=b\n",
    )
    .unwrap();
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            &dir.join("hosts.ini").display().to_string(),
            &dir.join("py.yml").display().to_string(),
        ],
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", &python.display().to_string() as &str),
            // The local agent inherits this run's environment, and `VOLANT_REMOTE_TMP` is where
            // it caches a payload: the blob lands under this directory instead of the shared one.
            ("VOLANT_REMOTE_TMP", &remote_tmp.display().to_string()),
        ],
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.contains("PLAY ["),
        "the pre-flight refused a module that has a payload path:\n{text}"
    );
    assert!(
        !text.contains("built none for it"),
        "the run reached its hosts with no payload for a module it built one for:\n{text}"
    );
    let starts = std::fs::read_to_string(dir.join("starts.log")).unwrap_or_default();
    assert_eq!(
        starts.lines().count(),
        1,
        "one helper for the run, not one per host, batch or task:\n{starts}"
    );
    let blobs = cached_blobs(&remote_tmp);
    assert_eq!(blobs.len(), 1, "one payload cached, got {blobs:?}\n{text}");
    assert_eq!(
        std::fs::read(&blobs[0]).unwrap(),
        b"PK\x03\x04",
        "the bytes the helper handed over are the bytes the host holds"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A role's `vars/main.yml` holding only a comment is an empty mapping, not a refusal, as published
/// Galaxy roles rely on.
#[test]
fn a_comment_only_vars_file_is_an_empty_mapping_not_a_refusal() {
    let dir = std::env::temp_dir().join(format!("volant-emptyvars-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("roles/blank/vars")).unwrap();
    std::fs::create_dir_all(dir.join("roles/blank/tasks")).unwrap();
    std::fs::write(
        dir.join("roles/blank/vars/main.yml"),
        "---\n# This space intentionally left blank.\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("roles/blank/tasks/main.yml"),
        "- debug:\n    msg: ok\n",
    )
    .unwrap();
    let path = dir.join("site.yml");
    std::fs::write(
        &path,
        "- hosts: localhost\n  gather_facts: false\n  roles:\n    - blank\n",
    )
    .unwrap();
    let out = volant(&["playbook", &path.display().to_string()]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "stdout={text}\nstderr={err}");
    assert!(
        text.contains("ok: [localhost] => {\n    \"msg\": \"ok\"\n}"),
        "{text}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A role applied with `tags: [t]` and run with `--tags t` runs the tasks of a file its
/// `tasks/main.yml` includes (ansible-core 2.19.12).
#[test]
fn a_role_s_tags_reach_the_tasks_of_a_file_it_includes() {
    let dir = probe_dir("include-role-tags");
    let tasks = dir.join("roles/r/tasks");
    std::fs::create_dir_all(&tasks).expect("a role");
    std::fs::write(dir.join("inv.ini"), "h1 ansible_connection=local\n").expect("an inventory");
    std::fs::write(tasks.join("main.yml"), "- include_tasks: inc.yml\n").expect("main.yml");
    let marker = dir.join("marker");
    std::fs::write(
        tasks.join("inc.yml"),
        format!("- command: touch {}\n", marker.display()),
    )
    .expect("inc.yml");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: h1\n  gather_facts: false\n  roles:\n    - { role: r, tags: [t] }\n",
    )
    .expect("the play");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
            "--tags",
            "t",
        ],
        std::time::Duration::from_secs(30),
    );
    assert!(
        marker.exists(),
        "the included task never ran under --tags t:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Python module named only in a dynamically included file runs, though the payload union is
/// built before the first connection.
#[test]
fn a_python_module_in_a_dynamically_included_file_runs() {
    let Ok(python) = std::env::var("VOLANT_PYTHON") else {
        eprintln!(
            "skipped: VOLANT_PYTHON not set. Set it to a real ansible-core python to run this test."
        );
        return;
    };
    let dir = probe_dir("include-python-module");
    std::fs::write(dir.join("inv.ini"), "h1 ansible_connection=local\n").expect("an inventory");
    std::fs::write(dir.join("inc.yml"), "- stat: path=/\n").expect("inc.yml");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - include_tasks: inc.yml\n",
    )
    .expect("the play");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[("VOLANT_PYTHON", &python)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && !stdout.contains("needs a python payload"),
        "the included stat did not run:\n{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The implicit `localhost` runs Python modules under the controller's interpreter and names it
/// in `hostvars`, as the reference does, with no discovery warning.
#[test]
fn the_implicit_localhost_runs_under_the_controller_python() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("implicit-localhost-python");
    std::fs::write(
        dir.join("inv.ini"),
        "h1 ansible_connection=local
",
    )
    .expect("an inventory");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost
  gather_facts: false
  tasks:
    - stat: path=/
    - debug:
        msg: \"{{ hostvars['localhost'].ansible_python_interpreter }}\"
",
    )
    .expect("the play");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[("VOLANT_PYTHON", &python)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "the run failed:
{stdout}{stderr}"
    );
    assert!(
        stdout.contains(&format!("\"msg\": \"{python}\"")),
        "hostvars does not name the controller's Python:
{stdout}"
    );
    assert!(
        !stdout.contains("discovered Python interpreter") && !stderr.contains("discovered Python"),
        "the interpreter was discovered:
{stdout}{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ansible_playbook_python` names the controller's interpreter for a host's own interpreter; one
/// naming a variable with no value fails the task by that name, and `raw` still runs.
#[test]
fn ansible_playbook_python_names_the_controller_python() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("playbook-python");
    std::fs::write(
        dir.join("inv.ini"),
        "h1 ansible_connection=local ansible_python_interpreter=\"{{ ansible_playbook_python }}\"
h2 ansible_connection=local ansible_python_interpreter=\"{{ nopy }}\"
",
    )
    .expect("an inventory");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: all
  gather_facts: false
  tasks:
    - ping:
      ignore_errors: true
    - raw: /bin/true
    - debug:
        msg: \"{{ ansible_playbook_python }} {{ ansible_python_interpreter }}\"
      when: inventory_hostname == 'h1'
",
    )
    .expect("the play");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[("VOLANT_PYTHON", &python)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains(&format!("\"msg\": \"{python} {python}\"")),
        "the variable does not name the controller's Python:
{stdout}{stderr}"
    );
    assert!(
        stdout.contains("ok: [h1]") && stdout.contains("'nopy' is undefined"),
        "the interpreter was not read as a variable:
{stdout}{stderr}"
    );
    assert!(
        !stdout.contains("starting {{"),
        "a template was run as a path:
{stdout}{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An inventory with no host warns once, as ansible-core 2.19.12 does, unless `localhost_warning`
/// is off.
#[rstest::rstest]
#[case::no_host("", &[], true)]
#[case::a_host("h1 ansible_connection=local\n", &[], false)]
#[case::silenced_by_the_environment("", &[("ANSIBLE_LOCALHOST_WARNING", "false")], false)]
#[case::the_environment_can_ask_for_it("", &[("ANSIBLE_LOCALHOST_WARNING", "true")], true)]
fn an_inventory_with_no_host_warns_that_only_localhost_is_left(
    #[case] inventory: &str,
    #[case] envs: &[(&str, &str)],
    #[case] warns: bool,
) {
    let dir = probe_dir(&format!(
        "empty-inventory-{}-{}",
        inventory.len(),
        envs.len()
    ));
    std::fs::write(dir.join("inv.ini"), inventory).expect("an inventory");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug: msg=ok\n",
    )
    .expect("the play");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        envs,
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the run failed: {stderr}");
    assert_eq!(
        stderr.matches(
            "[WARNING]: provided hosts list is empty, only localhost is available. Note that the implicit localhost does not match 'all'"
        )
        .count(),
        usize::from(warns),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `localhost_warning` that is not a boolean stops the run before it starts, as the other
/// boolean settings do, and names the setting and where it was set.
#[rstest::rstest]
#[case::env("env", "ANSIBLE_LOCALHOST_WARNING", "maybe")]
#[case::ini("ini", "ANSIBLE_CONFIG", "maybe")]
fn a_localhost_warning_that_is_not_a_boolean_is_refused(
    #[case] source: &str,
    #[case] var: &str,
    #[case] value: &str,
) {
    let dir = probe_dir(&format!("bad-localhost-warning-{source}"));
    std::fs::write(dir.join("inv.ini"), "h1 ansible_connection=local\n").expect("an inventory");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: h1\n  gather_facts: false\n  tasks:\n    - debug: msg=ok\n",
    )
    .expect("the play");
    let cfg = dir.join("ansible.cfg");
    std::fs::write(&cfg, format!("[defaults]\nlocalhost_warning = {value}\n")).expect("a config");
    let setting = if source == "env" {
        value.to_string()
    } else {
        cfg.display().to_string()
    };
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[(var, &setting)],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(5), "{stderr}");
    assert!(
        stderr.contains("Config 'LOCALHOST_WARNING' from") && stderr.contains("'maybe'"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The register of the controller host is data when it is read through any of the three
/// spellings, from any inventory shape: the text comes back as it was, never rendered.
#[rstest::rstest]
fn the_controller_s_register_stays_data_through_every_spelling(
    #[values("localhost", "127.0.0.1", "::1")] ran_as: &str,
    #[values("localhost", "127.0.0.1", "::1")] read_as: &str,
    #[values(
        "",
        "localhost ansible_connection=local\n",
        "localhost ansible_host=192.0.2.9 ansible_connection=local\n"
    )]
    listed: &str,
) {
    let dir = probe_dir(&format!(
        "controller-data-{}-{}-{}",
        ran_as.len(),
        read_as.len(),
        listed.len()
    ));
    std::fs::write(
        dir.join("inv.ini"),
        format!("[web]\nw1 ansible_connection=local\n{listed}"),
    )
    .expect("an inventory");
    std::fs::write(dir.join("text.txt"), "{{ 'MARK' ~ 'ED' }}").expect("the text");
    let play = format!(
        "- hosts: \"{ran_as}\"
  gather_facts: false
  tasks:
    - command: cat {dir}/text.txt
      register: r
- hosts: w1
  gather_facts: false
  vars:
    from_vars: \"{{{{ hostvars['{read_as}'].r.stdout }}}}\"
  tasks:
    - set_fact:
        copied: \"{{{{ hostvars['{read_as}'].r.stdout }}}}\"
        whole: \"{{{{ hostvars['{read_as}'].r }}}}\"
    - debug:
        msg: \"read={{{{ hostvars['{read_as}'].r.stdout }}}} copied={{{{ copied }}}} vars={{{{ from_vars }}}} whole={{{{ whole.stdout }}}}\"
",
        dir = dir.display()
    );
    std::fs::write(dir.join("play.yml"), play).expect("the play");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(
        !stdout.contains("MARKED"),
        "the text was rendered: {stdout}"
    );
    assert!(
        stdout.contains("read={{ 'MARK' ~ 'ED' }} copied={{ 'MARK' ~ 'ED' }} vars={{ 'MARK' ~ 'ED' }} whole={{ 'MARK' ~ 'ED' }}"),
        "{stdout}{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A module that answers `<name> says <word>`, as a `library/` holds one.
fn library_module(dir: &Path, name: &str, field: &str) {
    std::fs::create_dir_all(dir).expect("a library directory");
    std::fs::write(
        dir.join(format!("{name}.py")),
        format!(
            "from ansible.module_utils.basic import AnsibleModule\n\
             m = AnsibleModule(argument_spec={{'word': {{'type': 'str', 'default': 'x'}}}})\n\
             m.exit_json(changed=False, {field}='{name} says ' + m.params['word'])\n"
        ),
    )
    .expect("the module");
}

/// A cache plugin of the playbook's own, in `cache_plugins/`, keeps facts from one run to the next.
#[test]
fn an_own_cache_plugin_keeps_the_facts() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("own-cache-plugin");
    std::fs::create_dir_all(dir.join("cache_plugins")).expect("the plugin directory");
    std::fs::write(
        dir.join("cache_plugins").join("mine.py"),
        "import json\nimport os\n\nfrom ansible.plugins.cache import BaseCacheModule\n\n\nclass CacheModule(BaseCacheModule):\n    def get(self, key):\n        try:\n            with open(key + '.json') as stored:\n                return json.load(stored)\n        except FileNotFoundError:\n            raise KeyError(key)\n\n    def set(self, key, value):\n        with open(key + '.json', 'w') as stored:\n            json.dump(value, stored)\n\n    def keys(self):\n        return []\n\n    def contains(self, key):\n        return os.path.exists(key + '.json')\n\n    def delete(self, key):\n        if self.contains(key):\n            os.remove(key + '.json')\n\n    def flush(self):\n        pass\n\n    def copy(self):\n        return {}\n",
    )
    .expect("the plugin");
    std::fs::write(
        dir.join("write.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - set_fact: {foo: bar, cacheable: true}\n",
    )
    .expect("the play");
    std::fs::write(
        dir.join("read.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug: {msg: 'kept {{ ansible_facts.foo }}'}\n",
    )
    .expect("the play");
    for (play, flag, wanted) in [
        ("write.yml", None, None),
        ("read.yml", None, Some("kept bar")),
        (
            "read.yml",
            Some("--flush-cache"),
            Some("has no attribute 'foo'"),
        ),
    ] {
        let mut args = vec!["playbook", "-i", "localhost,", play];
        args.extend(flag);
        let out = volant_within_full(
            &args,
            std::time::Duration::from_secs(60),
            None,
            None,
            Some(&dir),
            None,
            &[("ANSIBLE_CACHE_PLUGIN", "mine"), ("VOLANT_PYTHON", &python)],
        );
        let shown = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            wanted.is_none_or(|text| shown.contains(text) || err.contains(text)),
            "{shown}{err}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A stdout callback the controller's ansible-core finds beside the playbook is refused with
/// its file named.
#[test]
fn an_own_stdout_callback_prints_the_run() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("own-callback");
    let plugins = dir.join("callback_plugins");
    std::fs::create_dir_all(&plugins).expect("the plugin directory");
    std::fs::write(
        plugins.join("mine.py"),
        "from ansible.plugins.callback import CallbackBase\n\nclass CallbackModule(CallbackBase):\n    CALLBACK_NAME = 'mine'\n    CALLBACK_TYPE = 'stdout'\n\n    def v2_playbook_on_stats(self, stats):\n        print('mine heard the stats')\n",
    )
    .expect("the plugin");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks: []\n",
    )
    .expect("the play");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            "localhost,",
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", &python),
            ("ANSIBLE_STDOUT_CALLBACK", "mine"),
            (
                "ANSIBLE_CALLBACK_PLUGINS",
                plugins.to_str().expect("a path"),
            ),
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "mine heard the stats\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A strategy plugin that subclasses a builtin one and adds nothing walks the play as that one;
/// a plugin with code of its own is refused by name.
#[test]
fn a_strategy_plugin_runs_only_when_it_adds_nothing() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("own-strategy");
    let plugins = dir.join("strategy_plugins");
    std::fs::create_dir_all(&plugins).expect("the plugin directory");
    let head = "from ansible.plugins.strategy.linear import StrategyModule as Linear\n\nclass StrategyModule(Linear):\n";
    std::fs::write(plugins.join("same.py"), format!("{head}    pass\n")).expect("the plugin");
    std::fs::write(
        plugins.join("own.py"),
        format!("{head}    def run(self, iterator, play_context):\n        return 0\n"),
    )
    .expect("the plugin");
    let play = |name: &str| {
        let path = dir.join(format!("{name}.yml"));
        std::fs::write(
            &path,
            format!(
                "- hosts: localhost\n  gather_facts: false\n  strategy: {name}\n  tasks:\n    - debug: {{msg: walked}}\n"
            ),
        )
        .expect("the play");
        volant_within_env(
            &[
                "playbook",
                "-i",
                "localhost,",
                path.to_str().expect("a path"),
            ],
            std::time::Duration::from_secs(60),
            &[("VOLANT_PYTHON", &python)],
        )
    };
    let same = play("same");
    let shown = String::from_utf8_lossy(&same.stdout);
    let err = String::from_utf8_lossy(&same.stderr);
    assert!(same.status.success(), "{shown}{err}");
    assert!(shown.contains("walked"), "{shown}");
    assert!(err.contains("Use of strategy plugins"), "{err}");
    let own = play("own");
    let err = String::from_utf8_lossy(&own.stderr);
    assert_eq!(own.status.code(), Some(4), "{err}");
    assert!(err.contains("strategy 'own' is not supported yet"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `display_traceback` shows what failed in `gather_facts` and its fact modules; it stays off by
/// default, where each failure frames its message alone.
#[test]
fn display_traceback_shows_the_failed_fact_modules() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("fact-tracebacks");
    std::fs::create_dir_all(dir.join("library")).expect("the library");
    for name in ["bang1", "bang2"] {
        std::fs::write(
            dir.join("library").join(format!("{name}.py")),
            format!(
                "from ansible.module_utils.basic import AnsibleModule\n\nAnsibleModule({{}}).fail_json('{name} went bang')\n"
            ),
        )
        .expect("the module");
    }
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  vars:\n    ansible_facts_modules: [bang1, bang2]\n  tasks:\n    - gather_facts:\n        parallel: false\n",
    )
    .expect("the play");
    let run = |env: &[(&str, &str)]| {
        let out = volant_within_env(
            &[
                "playbook",
                "-i",
                "localhost,",
                "-c",
                "local",
                dir.join("play.yml").to_str().expect("a path"),
            ],
            std::time::Duration::from_secs(60),
            env,
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let plain = run(&[("VOLANT_PYTHON", &python)]);
    assert_eq!(plain.matches("End Sub-Event").count(), 1, "{plain}");
    assert!(!plain.contains("Sub-Traceback"), "{plain}");
    assert!(plain.contains("(traceback unavailable)"), "{plain}");
    let shown = run(&[
        ("VOLANT_PYTHON", &python),
        ("ANSIBLE_DISPLAY_TRACEBACK", "error"),
    ]);
    for wanted in [
        "Sub-Traceback 2 of 2",
        "action/gather_facts.py",
        "bang1 went bang",
    ] {
        assert!(shown.contains(wanted), "{wanted}: {shown}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run with no Python callback starts no helper: no interpreter is needed for this.
#[test]
fn a_run_with_no_python_callback_looks_for_no_interpreter() {
    let dir = probe_dir("no-callback");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks: []\n",
    )
    .expect("the play");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            "localhost,",
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[("VOLANT_PYTHON", "/nonexistent/python")],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("callback"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `log_path` gets every displayed line, a record each in the reference's format.
#[test]
fn log_path_writes_what_the_run_displays() {
    let dir = probe_dir("log-path");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: normal task\n      debug: {msg: hi}\n",
    )
    .expect("the play");
    let log = dir.join("run.log");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            "localhost,",
            dir.join("play.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[("ANSIBLE_LOG_PATH", log.to_str().expect("a path"))],
    );
    assert_eq!(out.status.code(), Some(0));
    let text = std::fs::read_to_string(&log).expect("the log");
    let tasks: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("TASK [normal task]"))
        .collect();
    assert_eq!(tasks.len(), 1, "{text}");
    let task = tasks[0];
    assert!(task.contains(" p=") && task.contains(" u="), "{task}");
    assert!(
        task.contains(" n=ansible INFO| TASK [normal task] ***"),
        "{task}"
    );
    // The date, the time and its milliseconds, as Python's logging writes them.
    let stamp = &task[..23];
    assert!(
        stamp.as_bytes()[4] == b'-' && stamp.as_bytes()[10] == b' ' && stamp.as_bytes()[19] == b',',
        "{task}"
    );
    assert!(text.contains("INFO| PLAY RECAP"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Python module run for a `no_log` task is told so, as ansible-core tells it with
/// `_ansible_no_log`: `AnsibleModule.log` then writes nothing to the system log.
#[test]
fn a_no_log_task_tells_its_python_module() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("module-no-log");
    std::fs::create_dir_all(dir.join("library")).expect("a library directory");
    std::fs::write(
        dir.join("library").join("quiet.py"),
        "from ansible.module_utils.basic import AnsibleModule\n\
         m = AnsibleModule(argument_spec={})\n\
         m.exit_json(changed=False, quiet=m.no_log)\n",
    )
    .expect("the module");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - quiet:\n      register: loud\n    - quiet:\n      register: hidden\n      no_log: true\n    - debug: {msg: \"{{ loud.quiet }} {{ hidden.quiet }}\"}\n",
    )
    .expect("the play");
    let cache = dir.join("cache");
    let out = volant_within_env(
        &["playbook", dir.join("play.yml").to_str().expect("a path")],
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", &python),
            ("XDG_CACHE_HOME", cache.to_str().expect("a path")),
        ],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains(r#""msg": "False True""#), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A module in `library/` beside the playbook, and one in a role's `library/`, both run.
#[test]
fn a_module_in_the_playbook_s_library_or_a_role_s_runs() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("library-modules");
    library_module(&dir.join("library"), "pb_probe", "msg");
    let role = dir.join("roles").join("r");
    library_module(&role.join("library"), "role_probe", "msg");
    std::fs::create_dir_all(role.join("tasks")).expect("the role's tasks");
    std::fs::write(
        role.join("tasks").join("main.yml"),
        "- role_probe: word=from-role\n  register: r\n- debug: var=r.msg\n",
    )
    .expect("the role's tasks");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  roles: [r]\n  tasks:\n    - pb_probe: word=from-playbook\n      register: p\n    - debug: var=p.msg\n",
    )
    .expect("the play");
    let cache = dir.join("cache");
    let out = volant_within_env(
        &["playbook", dir.join("play.yml").to_str().expect("a path")],
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", &python),
            ("XDG_CACHE_HOME", cache.to_str().expect("a path")),
        ],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(r#""p.msg": "pb_probe says from-playbook""#),
        "{text}"
    );
    assert!(
        text.contains(r#""r.msg": "role_probe says from-role""#),
        "{text}"
    );
    // Measured there too: a word that is not `key=value` fails the task with "Action 'pb_probe'
    // does not support raw params." while the play runs, `ignore_errors` takes it, and the
    // play it fails exits 2.
    std::fs::write(
        dir.join("stray.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - pb_probe: word=a stray\n      ignore_errors: true\n    - pb_probe: word=a stray\n",
    )
    .expect("the play");
    let out = volant_within_env(
        &["playbook", dir.join("stray.yml").to_str().expect("a path")],
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", &python),
            ("XDG_CACHE_HOME", cache.to_str().expect("a path")),
        ],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert_eq!(
        text.matches(r#"fatal: [localhost]: FAILED! => {"changed": false, "msg": "Task failed: Action 'pb_probe' does not support raw params."}"#)
            .count(),
        2,
        "{text}"
    );
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// Sets `path`'s mtime `ago` seconds back, a directory's included. A kept union is only written
/// when every file and directory it depends on is older than two seconds (the racy-timestamp
/// rule), so a test that wants one kept ages what it has just written.
fn backdate(path: &Path, ago: u64) {
    std::fs::File::open(path)
        .and_then(|file| {
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(ago))
        })
        .unwrap_or_else(|e| panic!("backdating {}: {e}", path.display()));
}

/// The zip and deflated form of every kept union with its mtime: a run that hits the cache
/// rewrites neither. It does refresh the manifest's mtime, which marks the entry as used.
fn kept_unions(cache: &Path) -> Vec<(std::path::PathBuf, std::time::SystemTime)> {
    let mut out: Vec<_> = std::fs::read_dir(cache.join("volant").join("unions"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_none_or(|ext| ext != "json"))
                .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// A `library/` written beside the playbook after a run rebuilds the kept union, so the playbook's
/// `ping` answers.
#[test]
fn a_module_written_in_the_playbook_s_library_rebuilds_a_kept_union() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("library-cache");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost
  gather_facts: false
  tasks:
    - ping:
      register: p
    - debug: var=p.ping
",
    )
    .expect("the play");
    let home = dir.join("home");
    std::fs::create_dir_all(home.join(".ansible").join("tmp")).expect("a home");
    for path in [
        dir.join("play.yml"),
        home.join(".ansible").join("tmp"),
        home.join(".ansible"),
        home.clone(),
        dir.clone(),
    ] {
        backdate(&path, 60);
    }
    let cache = dir.join("cache");
    let run = || {
        let out = volant_within_env(
            &["playbook", dir.join("play.yml").to_str().expect("a path")],
            std::time::Duration::from_secs(60),
            &[
                ("VOLANT_PYTHON", &python),
                ("XDG_CACHE_HOME", cache.to_str().expect("a path")),
                ("HOME", home.to_str().expect("a path")),
            ],
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(0), "{text}");
        text
    };
    let first = run();
    assert!(first.contains(r#""p.ping": "pong""#), "{first}");
    let kept = kept_unions(&cache);
    assert!(
        !kept.is_empty(),
        "the first run kept no union, so nothing is proven:
{first}"
    );
    let again = run();
    assert_eq!(
        kept_unions(&cache),
        kept,
        "a run with nothing changed rebuilt the union, so the next one proves nothing:
{again}"
    );
    let library = dir.join("library");
    library_module(&library, "ping", "ping");
    // Older than two seconds, so the key can vouch for it, and newer than anything the first
    // run saw, so its stamp is its own.
    backdate(&library.join("ping.py"), 10);
    backdate(&library, 10);
    let third = run();
    assert!(third.contains(r#""p.ping": "ping says x""#), "{third}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A warning repeated by two loop items and a later task prints once, while each result still
/// registers its own copy.
#[test]
fn a_warning_repeated_by_two_items_prints_once() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("warning-once");
    let library = dir.join("library");
    std::fs::create_dir_all(&library).expect("a library directory");
    std::fs::write(
        library.join("warn_probe.py"),
        "from ansible.module_utils.basic import AnsibleModule\n\
         m = AnsibleModule(argument_spec={})\n\
         m.warn('probe warning')\n\
         m.exit_json(changed=False)\n",
    )
    .expect("the module");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - warn_probe:\n      loop: [1, 2]\n      register: w\n    - debug: msg=\"{{ w.warnings | length }}\"\n    - warn_probe:\n      register: v\n    - debug: msg=\"{{ v.warnings | length }}\"\n",
    )
    .expect("the play");
    let cache = dir.join("cache");
    let out = volant_within_env(
        &["playbook", dir.join("play.yml").to_str().expect("a path")],
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", &python),
            ("XDG_CACHE_HOME", cache.to_str().expect("a path")),
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    assert_eq!(
        stderr.matches("[WARNING]: probe warning").count(),
        1,
        "{stderr}"
    );
    assert!(stdout.contains("\"msg\": 2\n}"), "{stdout}");
    assert!(stdout.contains("\"msg\": 1\n}"), "{stdout}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A `ping` module answering `tag` in `dir/ping.py`.
fn ping_module(dir: &Path, tag: &str) {
    std::fs::create_dir_all(dir).expect("a library directory");
    std::fs::write(
        dir.join("ping.py"),
        format!(
            "from ansible.module_utils.basic import AnsibleModule\n\
             m = AnsibleModule(argument_spec={{}})\n\
             m.exit_json(changed=False, ping='{tag}')\n"
        ),
    )
    .expect("the module");
}

/// A role `name` under `base/roles` whose task prints what `ping` answers, shipping its own
/// `ping` answering `tag` when there is one.
fn ping_role(base: &Path, name: &str, tag: Option<&str>) {
    let role = base.join("roles").join(name);
    std::fs::create_dir_all(role.join("tasks")).expect("the role's tasks");
    std::fs::write(
        role.join("tasks").join("main.yml"),
        format!("- ping:\n  register: q\n- debug: msg=\"{{{{ q.ping }}}} in role {name}\"\n"),
    )
    .expect("the role's tasks");
    if let Some(tag) = tag {
        ping_module(&role.join("library"), tag);
    }
}

/// A play printing what `ping` answers, as `label`, with `roles` in front of it.
fn ping_play(label: &str, roles: &str) -> String {
    format!(
        "- hosts: localhost\n  gather_facts: false\n{roles}  tasks:\n    - ping:\n      register: q\n    - debug: msg=\"{{{{ q.ping }}}} in {label}\"\n"
    )
}

/// Every `msg` a run printed, in order, and its exit code and error output.
fn ping_run(python: &str, cache: &Path, playbooks: &[&Path]) -> (Option<i32>, Vec<String>, String) {
    let mut args = vec!["playbook".to_string()];
    args.extend(playbooks.iter().map(|p| p.display().to_string()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = volant_within_env(
        &args,
        std::time::Duration::from_secs(60),
        &[
            ("VOLANT_PYTHON", python),
            ("XDG_CACHE_HOME", cache.to_str().expect("a path")),
        ],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let msgs = stdout
        .split(r#""msg": ""#)
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_string)
        .collect();
    (
        out.status.code(),
        msgs,
        format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)),
    )
}

/// Library directories join the module search in the reference's order across plays, roles and
/// named playbooks.
#[test]
fn library_directories_join_the_search_in_the_reference_s_order() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let root = probe_dir("library-order");
    let cache = root.join("cache");

    let one = root.join("one");
    ping_role(&one, "r2", Some("r2lib"));
    std::fs::write(
        one.join("p.yml"),
        ping_play("play1", "") + &ping_play("play2", "  roles: [r2]\n"),
    )
    .expect("the play");
    let (code, msgs, text) = ping_run(&python, &cache, &[&one.join("p.yml")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        msgs,
        ["r2lib in play1", "r2lib in role r2", "r2lib in play2"],
        "{text}"
    );

    let (a, b) = (root.join("two").join("a"), root.join("two").join("b"));
    ping_role(&a, "ra", Some("ralib"));
    ping_module(&b.join("library"), "blib");
    std::fs::write(a.join("a.yml"), ping_play("A", "  roles: [ra]\n")).expect("the play");
    std::fs::write(b.join("b.yml"), ping_play("B", "")).expect("the play");
    let (code, msgs, text) = ping_run(&python, &cache, &[&a.join("a.yml"), &b.join("b.yml")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        msgs,
        ["blib in role ra", "blib in A", "blib in B"],
        "{text}"
    );

    let imp = root.join("import");
    ping_role(&imp, "ra", Some("ralib"));
    ping_module(&imp.join("sub").join("library"), "sublib");
    std::fs::write(
        imp.join("main.yml"),
        ping_play("main", "  roles: [ra]\n") + "- import_playbook: sub/b.yml\n",
    )
    .expect("the play");
    std::fs::write(imp.join("sub").join("b.yml"), ping_play("sub", "")).expect("the play");
    let (code, msgs, text) = ping_run(&python, &cache, &[&imp.join("main.yml")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(
        msgs,
        ["ralib in role ra", "ralib in main", "ralib in sub"],
        "{text}"
    );

    let (a, b) = (root.join("late").join("a"), root.join("late").join("b"));
    std::fs::create_dir_all(&a).expect("a directory");
    ping_role(&b, "rb", Some("rblib"));
    std::fs::write(a.join("a.yml"), ping_play("A", "")).expect("the play");
    std::fs::write(b.join("b.yml"), ping_play("B", "  roles: [rb]\n")).expect("the play");
    let (code, _, text) = ping_run(&python, &cache, &[&a.join("a.yml"), &b.join("b.yml")]);
    assert_eq!(code, Some(4), "{text}");
    assert!(
        text.contains("module 'ping' is found in ") && text.contains("rb/library only once"),
        "{text}"
    );

    let inc = root.join("include");
    ping_role(&inc, "ri", Some("rilib"));
    std::fs::write(
        inc.join("p.yml"),
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - ping:\n    - include_role: name=ri\n",
    )
    .expect("the play");
    let (code, _, text) = ping_run(&python, &cache, &[&inc.join("p.yml")]);
    assert_eq!(code, Some(4), "{text}");
    assert!(text.contains("ri/library only once"), "{text}");
    std::fs::remove_dir_all(&root).expect("the probe directory is removed");
}

/// A library module answers its short name and `ansible.legacy`, never `ansible.builtin`, which
/// runs ansible-core's own.
#[test]
fn a_library_module_answers_its_short_name_and_never_ansible_builtin() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("library-builtin");
    let library = dir.join("library");
    ping_module(&library, "lib");
    std::fs::write(
        library.join("setup.py"),
        "from ansible.module_utils.basic import AnsibleModule\n\
         m = AnsibleModule(argument_spec={}, supports_check_mode=True)\n\
         m.exit_json(changed=False, ansible_facts={'probe_from': 'lib'})\n",
    )
    .expect("the module");
    std::fs::write(
        dir.join("p.yml"),
        "- hosts: localhost\n  tasks:\n    - ping:\n      register: a\n    - ansible.builtin.ping:\n      register: b\n    - ansible.legacy.ping:\n      register: c\n    - debug: msg=\"{{ a.ping }} {{ b.ping }} {{ c.ping }} {{ probe_from | default('core') }}\"\n",
    )
    .expect("the play");
    let (code, msgs, text) = ping_run(&python, &dir.join("cache"), &[&dir.join("p.yml")]);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(msgs, ["lib pong lib lib"], "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// `retries` on a task an action plugin backs, through the real driver on the local connection.
#[test]
fn a_task_an_action_plugin_backs_retries_through_the_driver() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("plugin-retries");
    let (code, text) = {
        let body = format!(
            "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: copy that succeeds\n      copy:\n        content: \"x\\n\"\n        dest: {dir}/ok.txt\n      retries: 3\n      register: ok\n    - debug: var=ok.attempts\n    - name: copy into a missing directory\n      copy:\n        content: \"x\\n\"\n        dest: {dir}/nosuch/x.txt\n      retries: 2\n      delay: 0\n      ignore_errors: true\n    - name: shell that appends\n      shell: \"echo run >> {dir}/runs.txt; exit 1\"\n      retries: 2\n      delay: 0\n      register: s\n      ignore_errors: true\n    - debug: var=s.attempts\n",
            dir = dir.display()
        );
        let file = dir.join("retries.yml");
        std::fs::write(&file, body).expect("the playbook is written");
        let out = volant_within_env(
            &["playbook", file.to_str().expect("a path")],
            std::time::Duration::from_secs(60),
            &[("VOLANT_PYTHON", &python)],
        );
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains(r#""ok.attempts": 1"#), "{text}");
    assert!(
        !text.contains("FAILED - RETRYING: [localhost]: copy that succeeds"),
        "{text}"
    );
    let failing = section(&text, "copy into a missing directory");
    for left in [1, 0] {
        assert!(
            failing.contains(&format!(
                "FAILED - RETRYING: [localhost]: copy into a missing directory ({left} retries left)."
            )),
            "{failing}"
        );
    }
    assert!(
        failing.contains(r#""attempts": 2"#) && failing.contains("...ignoring"),
        "{failing}"
    );
    // A module under the same rule runs once and then twice more: measured on ansible-core
    // 2.19.12 with this very task, three lines in the file and `"attempts": 2`.
    let runs = std::fs::read_to_string(dir.join("runs.txt")).expect("the shell ran");
    assert_eq!(runs.lines().count(), 3, "{runs}\n{text}");
    assert!(text.contains(r#""s.attempts": 2"#), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A task an action plugin backs runs over the link the host already has, and leaves it for the
/// next task: the agent that answers before a `copy` is the one that answers after it.
#[test]
fn a_task_an_action_plugin_backs_leaves_the_link_for_the_next_task() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = probe_dir("plugin-link");
    let file = dir.join("link.yml");
    std::fs::write(
        &file,
        format!(
            "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - command: sh -c 'echo $PPID'\n      register: a\n    - copy:\n        content: \"x\\n\"\n        dest: {dir}/x.txt\n    - command: sh -c 'echo $PPID'\n      register: b\n    - assert:\n        that: a.stdout == b.stdout\n",
            dir = dir.display()
        ),
    )
    .expect("the playbook is written");
    let out = volant_within_env(
        &["playbook", file.to_str().expect("a path")],
        std::time::Duration::from_secs(60),
        &[("VOLANT_PYTHON", &python)],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("All assertions passed"), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// `ansible_run_tags` and `ansible_skip_tags` are the run's own tag options.
#[test]
fn the_tag_options_reach_ansible_run_tags_and_ansible_skip_tags() {
    let dir = probe_dir("run-tags");
    let body = "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: Show\n      debug:\n        msg: \"run={{ ansible_run_tags | join(',') }} skip={{ ansible_skip_tags | join(',') }}\"\n      tags: always\n";
    for (args, want) in [
        (&[][..], "run=all skip="),
        (&["--tags", "x"][..], "run=x skip="),
        (&["--skip-tags", "y"][..], "run=all skip=y"),
    ] {
        let (code, text) = run_probe(&dir, "run-tags", body, args, None);
        assert_eq!(code, 0, "{args:?}: {text}");
        assert!(
            text.contains(&format!("\"msg\": \"{want}\"")),
            "{args:?}: {text}"
        );
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A word that is not `key=value` on a collection module, or on a `library/` module, fails that
/// task while the play runs, as the reference does, rather than stopping the run before it starts.
#[test]
fn a_raw_argument_on_a_collection_module_fails_only_that_task() {
    let dir = std::env::temp_dir().join(format!("volant-rawparams-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let python = fake_python_answering(
        &dir,
        &[
            br#"{"resolved":{"lib_probe":{"module":"lib_probe","collection":null},"ns.coll.m":{"module":"ns.coll.m","collection":["ns.coll","1.0.0"]}}}"#,
            br#"{"zip_b64":"UEsDBA==","modules":{"lib_probe":{"module_fqn":"ansible.legacy.lib_probe","profile":"legacy","rlimit_nofile":1024,"extensions":{}},"ns.coll.m":{"module_fqn":"ansible_collections.ns.coll.plugins.modules.m","profile":"legacy","rlimit_nofile":1024,"extensions":{}}}}"#,
        ],
    );
    std::fs::write(dir.join("inv.ini"), "probe ansible_connection=local\n").expect("an inventory");
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  tasks:\n\
         \x20   - ns.coll.m: v=1 stray\n\
         \x20     register: r1\n\
         \x20     ignore_errors: true\n\
         \x20   - debug: {var: r1.exception}\n\
         \x20   - block:\n\
         \x20       - ns.coll.m: v=1 stray\n\
         \x20     rescue:\n\
         \x20       - debug: {msg: \"rescued {{ ansible_failed_result.msg }}\"}\n\
         \x20   - ns.coll.m: v=1 stray\n\
         \x20     when: false\n\
         \x20   - lib_probe: v=1 stray\n\
         \x20     ignore_errors: true\n\
         \x20   - ns.coll.m: v=1 stray\n\
         \x20   - debug: {msg: never}\n",
    )
    .expect("a playbook");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            play.to_str().expect("a path"),
        ],
        DEFAULT_DEADLINE,
        &[("VOLANT_PYTHON", python.to_str().expect("a path"))],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{text}\n{err}");
    let line = r#"fatal: [probe]: FAILED! => {"changed": false, "msg": "Task failed: Action 'ns.coll.m' does not support raw params."}"#;
    assert_eq!(text.matches(line).count(), 3, "{text}");
    assert!(
        text.contains(r#"fatal: [probe]: FAILED! => {"changed": false, "msg": "Task failed: Action 'lib_probe' does not support raw params."}"#),
        "{text}"
    );
    assert!(text.contains("...ignoring"), "{text}");
    assert!(
        text.contains(r#""r1.exception": "(traceback unavailable)""#),
        "{text}"
    );
    assert!(
        text.contains("rescued Task failed: Action 'ns.coll.m' does not support raw params."),
        "{text}"
    );
    assert!(text.contains("skipping: [probe]"), "{text}");
    assert!(!text.contains("never"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A word that is not `key=value` on a core module that takes no raw parameters fails that task
/// while the play runs.
#[test]
fn a_raw_argument_on_a_core_module_fails_only_that_task() {
    let dir = std::env::temp_dir().join(format!("volant-rawcore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let entry = |name: &str| {
        format!(
            r#""{name}":{{"module_fqn":"ansible.modules.{name}","profile":"legacy","rlimit_nofile":1024,"extensions":{{}}}}"#
        )
    };
    let answer = format!(
        r#"{{"zip_b64":"UEsDBA==","modules":{{{}}}}}"#,
        ["ping", "copy", "stat", "file", "slurp"]
            .map(entry)
            .join(",")
    );
    let python = fake_python_answering(&dir, &[answer.as_bytes()]);
    std::fs::write(dir.join("inv.ini"), "probe ansible_connection=local\n").expect("an inventory");
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  tasks:\n\
         \x20   - ping: foo\n\
         \x20     register: r1\n\
         \x20     ignore_errors: true\n\
         \x20   - debug: {var: r1.exception}\n\
         \x20   - block:\n\
         \x20       - debug: foo\n\
         \x20     rescue:\n\
         \x20       - debug: {msg: \"rescued {{ ansible_failed_result.msg }}\"}\n\
         \x20   - copy: foo\n\
         \x20     ignore_errors: true\n\
         \x20   - ping: foo\n\
         \x20   - debug: {msg: never}\n",
    )
    .expect("a playbook");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            play.to_str().expect("a path"),
        ],
        DEFAULT_DEADLINE,
        &[("VOLANT_PYTHON", python.to_str().expect("a path"))],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{text}\n{err}");
    let line = |module: &str| {
        format!(
            r#"fatal: [probe]: FAILED! => {{"changed": false, "msg": "Task failed: Action 'ansible.builtin.{module}' does not support raw params."}}"#
        )
    };
    assert_eq!(text.matches(&line("ping")).count(), 2, "{text}");
    assert_eq!(text.matches(&line("copy")).count(), 1, "{text}");
    assert!(
        text.contains(r#""r1.exception": "(traceback unavailable)""#),
        "{text}"
    );
    assert!(
        text.contains(
            "rescued Task failed: Action 'ansible.builtin.debug' does not support raw params."
        ),
        "{text}"
    );
    assert!(!text.contains("never"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two local hosts, `h1` and `h2`, for the strategy probes below.
fn two_hosts(dir: &Path) -> String {
    let inventory = dir.join("hosts.ini");
    std::fs::write(
        &inventory,
        "h1 ansible_connection=local\nh2 ansible_connection=local\nh3 ansible_connection=local\n",
    )
    .expect("the probe's inventory is written");
    inventory.display().to_string()
}

/// Under `free` `h2`'s first task can wait for a file `h1`'s second task writes; under `linear`
/// the wait times out, since `h1` cannot get that far first.
#[test]
fn free_hosts_do_not_wait_for_each_other() {
    let dir = probe_dir("free-no-barrier");
    let inventory = two_hosts(&dir);
    for (strategy, code, expect) in [
        ("free", 0, "h2                         : ok=1"),
        ("linear", 2, "h2                         : ok=0"),
    ] {
        let file = dir.join("go");
        let _ = std::fs::remove_file(&file);
        let play = dir.join(format!("{strategy}.yml"));
        std::fs::write(
            &play,
            format!(
                "- hosts: h1,h2\n  strategy: {strategy}\n  gather_facts: false\n  tasks:\n    - name: Wait for the file\n      shell: for i in $(seq 1 60); do [ -e {file} ] && exit 0; sleep 0.1; done; exit 1\n      when: inventory_hostname == 'h2'\n    - name: Write the file\n      shell: touch {file}\n      when: inventory_hostname == 'h1'\n",
                file = file.display()
            ),
        )
        .expect("the probe is written");
        let out = volant_within(
            &["playbook", "-i", &inventory, &play.display().to_string()],
            PROBE_DEADLINE,
        );
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(code), "{strategy}: {text}");
        assert!(text.contains(expect), "{strategy}: {text}");
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// `run_once` and `throttle` under `free` and fewer forks than hosts end, and every host reaches
/// the last task: a host waiting at a point another has stopped short of would hang the run.
#[test]
fn free_with_run_once_and_throttle_terminates() {
    let dir = probe_dir("free-run-once-throttle");
    let inventory = two_hosts(&dir);
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  strategy: free\n  gather_facts: false\n  tasks:\n    - debug: msg=once\n      run_once: true\n    - shell: \"true\"\n      throttle: 1\n    - debug: msg=done\n      run_once: true\n    - debug: msg=last\n",
    )
    .expect("the probe is written");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &inventory,
            "-f",
            "2",
            &play.display().to_string(),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(text.matches("\"msg\": \"last\"").count(), 3, "{text}");
    assert!(text.contains("failed=0"), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// `free` and `host_pinned` run what made them refuse a play before: the keywords that would
/// have the hosts wait warn once each, and a `pause` ends the run with the reference's error.
#[test]
fn a_strategy_that_does_not_wait_warns_or_stops_like_the_reference() {
    let dir = probe_dir("strategy-warnings");
    let inventory = two_hosts(&dir);
    let once = "[WARNING]: Using run_once with the free strategy is not currently supported. This task will still be executed for every host in the inventory list.";
    let fatal = "[WARNING]: Using any_errors_fatal with the free strategy is not supported, as tasks are executed independently on each host";
    let max_fail = "[WARNING]: Using max_fail_percentage with the free strategy is not supported, as tasks are executed independently on each host";
    let pause = "[ERROR]: The 'pause' module bypasses the host loop, which is currently not supported in the free strategy and would instead execute for every host in the inventory list.";
    for (name, play, code, warned) in [
        (
            "pinned-run-once-handler",
            "- hosts: all
  strategy: host_pinned
  gather_facts: false
  handlers:
    - name: later
      debug: msg=later
  tasks:
    - debug: msg=once
      run_once: true
      changed_when: true
      notify: later
    - debug: msg=again
      run_once: true
",
            0,
            &[once][..],
        ),
        (
            "free-max-fail-fatal",
            "- hosts: all
  strategy: free
  max_fail_percentage: 0
  any_errors_fatal: true
  gather_facts: false
  tasks:
    - fail: msg=no
      when: inventory_hostname == 'h1'
    - debug: msg=now
",
            2,
            &[max_fail, fatal][..],
        ),
        (
            "pinned-pause",
            "- hosts: all
  strategy: host_pinned
  gather_facts: false
  tasks:
    - debug: msg=first
    - pause: {seconds: 1}
    - debug: msg=never
",
            1,
            &[pause][..],
        ),
    ] {
        let file = dir.join(format!("{name}.yml"));
        std::fs::write(&file, play).expect("the probe is written");
        let out = volant_within(
            &[
                "playbook",
                "-i",
                &inventory,
                "-f",
                "1",
                &file.display().to_string(),
            ],
            PROBE_DEADLINE,
        );
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert_eq!(out.status.code(), Some(code), "{name}: {stdout}{stderr}");
        for line in warned {
            assert_eq!(stderr.matches(line).count(), 1, "{name}: {stderr}");
        }
        assert_eq!(stdout.contains("PLAY RECAP"), code != 1, "{name}: {stdout}");
        assert!(!stdout.contains("never"), "{name}: {stdout}");
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}
/// Two forks over three `host_pinned` hosts: every host runs its whole play, and a host that
/// finishes hands its fork to the one behind it.
#[test]
fn host_pinned_with_two_forks_runs_every_host_to_the_end() {
    let dir = probe_dir("pinned-two-forks");
    let inventory = two_hosts(&dir);
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  strategy: host_pinned\n  gather_facts: false\n  tasks:\n    - shell: \"true\"\n    - debug: msg=second\n",
    )
    .expect("the probe is written");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &inventory,
            "-f",
            "2",
            &play.display().to_string(),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    for host in ["h1", "h2", "h3"] {
        assert!(
            text.contains(&format!(
                "{host}                         : ok=2    changed=1"
            )),
            "{host}: {text}"
        );
    }
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A `throttle` of one over three hosts runs them one at a time whatever the forks: each makes a
/// directory, waits and removes it, and a second host inside finds it there.
#[test]
fn a_throttled_task_under_free_never_overlaps() {
    let dir = probe_dir("free-throttle");
    let inventory = two_hosts(&dir);
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  strategy: free\n  gather_facts: false\n  tasks:\n    - shell: mkdir {{ playbook_dir }}/gate.lock && sleep 0.3 && rmdir {{ playbook_dir }}/gate.lock\n      throttle: 1\n",
    )
    .expect("the probe is written");
    let out = volant_within(
        &["playbook", "-i", &inventory, &play.display().to_string()],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(text.matches("changed: [h").count(), 3, "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A throttled task whose host cannot be reached and is told to carry on gives its turn back
/// before it waits for the others: with `any_errors_fatal` that wait needs the host behind it.
#[test]
fn a_throttled_unreachable_host_under_any_errors_fatal_gives_its_turn_back() {
    let dir = probe_dir("throttle-unreachable");
    let inventory = dir.join("hosts.ini");
    std::fs::write(
        &inventory,
        "h1 ansible_connection=local\nh2 ansible_connection=ssh ansible_host=127.0.0.1 ansible_port=1\nh3 ansible_connection=local\n",
    )
    .expect("the probe's inventory is written");
    let play = dir.join("play.yml");
    std::fs::write(
        &play,
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - block:\n        - name: Probe task\n          shell: \"true\"\n          throttle: 1\n          any_errors_fatal: true\n          ignore_unreachable: true\n      rescue:\n        - debug: msg=rescued\n",
    )
    .expect("the probe is written");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            &inventory.display().to_string(),
            &play.display().to_string(),
        ],
        PROBE_DEADLINE,
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("PLAY RECAP"), "{text}");
    std::fs::remove_dir_all(&dir).expect("the probe directory is removed");
}

/// A `cacheable` fact is written to the `jsonfile` cache, read back by the next run, removed by
/// `--flush-cache`, and a corrupt file stops the run and is erased.
#[test]
fn the_jsonfile_cache_keeps_cacheable_facts_between_runs() {
    let dir = std::env::temp_dir().join(format!("volant-fact-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let hosts = dir.join("hosts");
    std::fs::write(&hosts, "h1 ansible_connection=local\n").unwrap();
    let setter = dir.join("set.yml");
    std::fs::write(
        &setter,
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - set_fact: {kept: 1, cacheable: true}\n",
    )
    .unwrap();
    let reader = dir.join("read.yml");
    std::fs::write(
        &reader,
        "- hosts: all\n  gather_facts: false\n  tasks:\n    - debug: {msg: \"kept={{ kept | default('none') }}\"}\n",
    )
    .unwrap();
    let cache = dir.join("fc");
    let envs = [
        ("ANSIBLE_CACHE_PLUGIN", "jsonfile"),
        ("ANSIBLE_CACHE_PLUGIN_CONNECTION", cache.to_str().unwrap()),
        ("ANSIBLE_GATHERING", "smart"),
    ];
    let run = |play: &Path, more: &[&str]| {
        let mut args = vec!["playbook", "-i", hosts.to_str().unwrap()];
        args.extend_from_slice(more);
        args.push(play.to_str().unwrap());
        let out = volant_within_env(&args, DEFAULT_DEADLINE, &envs);
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    assert_eq!(run(&setter, &[]).0, Some(0));
    let file = cache.join("s1_h1");
    let bytes = std::fs::read_to_string(&file).unwrap();
    assert!(
        bytes.starts_with(r#"{"__payload__": "{\"kept\": {\"value\": 1,"#),
        "{bytes}"
    );
    let (code, text, _) = run(&reader, &[]);
    assert!(code == Some(0) && text.contains("kept=1"), "{text}");
    let (_, text, _) = run(&reader, &["--flush-cache"]);
    assert!(text.contains("kept=none") && !file.exists(), "{text}");
    std::fs::write(&file, "bad").unwrap();
    let (code, _, err) = run(&reader, &[]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("was corrupt") && !file.exists(), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Under `VOLANT_RUNTIME=system`, a controller with no ansible-core keeps the refusal it always
/// had, with the way to Volant's own runtime added, and installs nothing.
#[test]
fn the_system_runtime_keeps_the_refusal_and_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("play.yml");
    std::fs::write(
        &book,
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - lineinfile: {path: /nonexistent, line: x}\n",
    )
    .unwrap();
    let data = dir.path().join("data");
    let out = volant_within_full(
        &["playbook", &book.display().to_string()],
        DEFAULT_DEADLINE,
        None,
        // No `python3` on `PATH`, whatever the machine has.
        Some(dir.path()),
        None,
        None,
        &[
            ("VOLANT_RUNTIME", "system"),
            ("XDG_DATA_HOME", &data.display().to_string()),
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(4), "{stderr}");
    assert!(
        stderr.contains(
            "no Python interpreter with ansible-core: tried python3. Install ansible-core for one \
             of them, or set VOLANT_PYTHON to an interpreter that has it. Volant can also install \
             its own with `volant runtime install`"
        ),
        "{stderr}"
    );
    assert!(!data.exists(), "a runtime was installed");
}

/// A templated `no_log` hides a failed task's result as a literal one does, at whatever step of
/// preparing it failed; unreadable or not a boolean, the result stays hidden.
#[rstest]
fn a_templated_no_log_hides_a_task_that_failed_before_it_ran(
    #[values(
        "arguments",
        "when",
        "loop",
        "delegate",
        "vars",
        "environment",
        "notify",
        "set_fact",
        "handler"
    )]
    kind: &str,
    #[values("task", "block", "play")] level: &str,
) {
    // A name only this host's inventory entry carries, in the text each of these failures shows.
    let fails = "{{ lookup('file', '/nonexistent/' ~ sec) }}";
    let task = match kind {
        "arguments" => format!("debug: {{msg: \"{fails}\"}}"),
        "when" => format!("debug: {{msg: x}}\nwhen: \"{fails}\""),
        "loop" => format!("debug: {{msg: x}}\nloop: \"{fails}\""),
        "delegate" => format!("debug: {{msg: x}}\ndelegate_to: \"{fails}\""),
        "vars" => format!("debug: {{msg: \"{{{{ v }}}}\"}}\nvars: {{v: \"{fails}\"}}"),
        "environment" => format!("command: \"true\"\nenvironment: {{X: \"{fails}\"}}"),
        "notify" => format!("command: \"true\"\nchanged_when: true\nnotify: \"{fails}\""),
        "set_fact" => format!("set_fact: {{y: \"{fails}\"}}"),
        _ => "command: \"true\"\nchanged_when: true\nnotify: h".to_string(),
    };
    let dir = tempfile::tempdir().unwrap();
    let inventory = dir.path().join("inv.ini");
    std::fs::write(
        &inventory,
        "h1 ansible_connection=local ansible_python_interpreter=/usr/bin/python3 sec=SECRETVALUE\n",
    )
    .unwrap();
    // What `no_log` is written as, and whether the result is then hidden.
    for (written, hidden) in [
        ("\"{{ hide }}\"", true),
        ("\"{{ show }}\"", false),
        ("\"{{ nowhere }}\"", true),
        ("\"{{ 'maybe' }}\"", true),
        ("true", true),
    ] {
        let indent = |text: &str, by: usize| text.replace('\n', &format!("\n{}", " ".repeat(by)));
        let line = format!("no_log: {written}");
        let (play_keyword, body) = match (kind, level) {
            ("handler", _) => (
                String::new(),
                format!(
                    "    - {}\n  handlers:\n    - name: h\n      debug: {{msg: \"{fails}\"}}\n      {line}\n",
                    indent(&task, 6)
                ),
            ),
            (_, "task") => (
                String::new(),
                format!("    - {}\n      {line}\n", indent(&task, 6)),
            ),
            (_, "block") => (
                String::new(),
                format!(
                    "    - block:\n        - {}\n      {line}\n",
                    indent(&task, 10)
                ),
            ),
            _ => (
                format!("  {line}\n"),
                format!("    - {}\n", indent(&task, 6)),
            ),
        };
        let book = dir.path().join("play.yml");
        std::fs::write(
            &book,
            format!(
                "- hosts: h1\n  gather_facts: false\n  vars: {{hide: true, show: false}}\n{play_keyword}  tasks:\n{body}"
            ),
        )
        .unwrap();
        let out = volant_within(
            &[
                "playbook",
                "-i",
                &inventory.display().to_string(),
                &book.display().to_string(),
            ],
            DEFAULT_DEADLINE,
        );
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let what = format!("{kind} at {level} with no_log: {written}\n{shown}");
        if kind == "handler" && level != "task" {
            // The handler is written under `handlers:`, where only its own `no_log` applies.
            continue;
        }
        assert!(shown.contains("FAILED!"), "the task did not fail: {what}");
        if hidden {
            assert!(!shown.contains("SECRETVALUE"), "{what}");
            assert!(shown.contains("the output has been hidden"), "{what}");
        } else {
            assert!(shown.contains("SECRETVALUE"), "{what}");
            // ansible-core 2.22.1 fails on these before it renders `no_log`: the error block
            // shows, and the template hides the result whatever its value.
            let unread = ["when", "loop", "delegate"].contains(&kind);
            assert_eq!(
                shown.contains("the output has been hidden"),
                unread,
                "{what}"
            );
        }
    }
}

/// A host that answers with a YAML document nested far past any real one fails its own task, and
/// the run goes on for the other host instead of the process aborting on a stack overflow.
#[test]
fn a_deeply_nested_yaml_text_from_a_host_fails_only_that_hosts_task() {
    let dir = probe_dir("deep-yaml-text");
    std::fs::write(
        dir.join("inv.ini"),
        "h1 ansible_connection=local\nh2 ansible_connection=local\n",
    )
    .expect("an inventory");
    std::fs::write(dir.join("h1.yml"), format!("{}x\n", "- ".repeat(100_000))).expect("h1.yml");
    std::fs::write(dir.join("h2.yml"), "- fine\n").expect("h2.yml");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: all\n  gather_facts: false\n  tasks:\n    \
         - command: cat {{ inventory_hostname }}.yml\n      register: r\n    \
         - debug: {msg: \"items={{ r.stdout | from_yaml | length }}\"}\n",
    )
    .expect("the play");
    let out = volant_within_full(
        &["playbook", "-i", "inv.ini", "play.yml"],
        PROBE_DEADLINE,
        None,
        None,
        Some(&dir),
        None,
        &[],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // Exit code 2 is a failed host: a SIGABRT has no code at all.
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(!text.contains("overflowed its stack"), "{text}");
    assert!(text.contains("maximum recursion depth exceeded"), "{text}");
    assert!(text.contains(r#""msg": "items=1""#), "{text}");
    let recap = |host: &str| {
        text.lines()
            .find(|l| l.starts_with(host) && l.contains("ok="))
            .unwrap_or_else(|| panic!("no recap line for {host}: {text}"))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(
        recap("h1").contains("ok=1") && recap("h1").contains("failed=1"),
        "{text}"
    );
    assert!(
        recap("h2").contains("ok=2") && recap("h2").contains("failed=0"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file nested past the limit is a load error, as a syntax error is: `vars_files` and the
/// playbook itself exit with 4, `-e @file` with 1.
#[test]
fn a_deeply_nested_yaml_file_is_a_load_error() {
    let dir = probe_dir("deep-yaml-file");
    std::fs::write(dir.join("inv.ini"), "h1 ansible_connection=local\n").expect("an inventory");
    let deep = format!("v:\n  {}x\n", "- ".repeat(100_000));
    std::fs::write(dir.join("deep.yml"), &deep).expect("deep.yml");
    let tasks = "  gather_facts: false\n  tasks:\n    - debug: {msg: ok}\n";
    std::fs::write(
        dir.join("vars_files.yml"),
        format!("- hosts: all\n  vars_files: [deep.yml]\n{tasks}"),
    )
    .expect("the play");
    std::fs::write(dir.join("plain.yml"), format!("- hosts: all\n{tasks}")).expect("the play");
    let in_playbook = format!(
        "- hosts: all\n  gather_facts: false\n  vars:\n    v:\n      {}x\n",
        "- ".repeat(100_000)
    );
    std::fs::write(dir.join("in_playbook.yml"), in_playbook).expect("the deep play");
    for (args, code) in [
        (vec!["vars_files.yml"], 4),
        (vec!["in_playbook.yml"], 4),
        (vec!["plain.yml", "-e", "@deep.yml"], 1),
    ] {
        let mut argv = vec!["playbook", "-i", "inv.ini"];
        argv.extend(args.iter().copied());
        let out = volant_within_full(&argv, PROBE_DEADLINE, None, None, Some(&dir), None, &[]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {stderr}");
        assert!(
            stderr.contains("maximum recursion depth exceeded"),
            "{args:?}: {stderr}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A cacheable fact built from nested host text is read back by the next run, though its file
/// nests deeper than the default recursion limit of `serde_json`.
#[test]
fn a_nested_cacheable_fact_does_not_break_the_next_run() {
    let dir = probe_dir("deep-cached-fact");
    std::fs::write(dir.join("inv.ini"), "h1 ansible_connection=local\n").expect("an inventory");
    std::fs::write(dir.join("doc.yml"), format!("{}x\n", "- ".repeat(200))).expect("doc.yml");
    std::fs::write(
        dir.join("ansible.cfg"),
        format!(
            "[defaults]\nfact_caching = jsonfile\nfact_caching_connection = {}\n",
            dir.join("cache").display()
        ),
    )
    .expect("ansible.cfg");
    std::fs::write(
        dir.join("play.yml"),
        "- hosts: all\n  gather_facts: false\n  tasks:\n    \
         - command: cat doc.yml\n      register: r\n    \
         - set_fact: {deep: \"{{ r.stdout | from_yaml }}\", cacheable: true}\n",
    )
    .expect("the play");
    for run in 1..=2 {
        let out = volant_within_full(
            &["playbook", "-i", "inv.ini", "play.yml"],
            PROBE_DEADLINE,
            None,
            None,
            Some(&dir),
            None,
            &[],
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(0), "run {run}: {text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The terms of a `with_` loop reach the lookup as values. Host-provided text among them stays
/// data, and nothing it holds runs on the controller.
#[rstest::rstest]
#[case::dict("with_dict", r#"{a: "{{ r.stdout }}"}"#, true)]
#[case::together("with_together", r#"[["{{ r.stdout }}"], ["x"]]"#, true)]
#[case::subelements(
    "with_subelements",
    r#"[[{name: x, k: ["{{ r.stdout }}"]}], "k"]"#,
    true
)]
#[case::sequence("with_sequence", r#""{{ r.stdout }}""#, false)]
#[case::template("with_template", r#"["{{ r.stdout }}"]"#, false)]
#[case::url("with_url", r#"["{{ r.stdout }}"]"#, false)]
#[case::varnames("with_varnames", r#"["{{ r.stdout }}"]"#, false)]
#[case::vars("with_vars", r#"["{{ r.stdout }}"]"#, false)]
fn host_text_in_the_terms_of_a_with_loop_stays_data(
    #[case] keyword: &str,
    #[case] terms: &str,
    #[case] prints_the_text: bool,
) {
    let (dir, marker) = trust_dir(keyword, "h1 ansible_connection=local\n");
    let playbook = dir.join("pb.yml");
    std::fs::write(
        &playbook,
        format!(
            "- hosts: h1\n  gather_facts: false\n  tasks:\n    - command: cat {}\n      register: r\n    - debug:\n        msg: \"{{{{ item }}}}\"\n      {keyword}: {terms}\n      ignore_errors: true\n",
            dir.join("payload.txt").display()
        ),
    )
    .expect("the playbook");
    // The lookups that only ansible-core implements need its Python; the others run without it.
    let python = std::env::var("VOLANT_PYTHON").ok();
    let envs: Vec<(&str, &str)> = python
        .iter()
        .map(|p| ("VOLANT_PYTHON", p.as_str()))
        .collect();
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            playbook.to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &envs,
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !marker.exists(),
        "{keyword}: host text in a term ran on the controller:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    if prints_the_text && python.is_some() {
        assert!(stdout.contains("lookup("), "{keyword}: {stdout}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A variable that reads the group names, and a second that reads the first, keep host-provided
/// group names as data.
#[test]
fn group_names_read_through_two_variables_stay_data() {
    // `add_host` is a Python module.
    let Ok(python) = std::env::var("VOLANT_PYTHON") else {
        eprintln!("skipped: VOLANT_PYTHON not set. Set it to a real ansible-core python.");
        return;
    };
    let (dir, marker) = trust_dir("nested-groups", "h1 ansible_connection=local\n");
    let playbook = dir.join("pb.yml");
    std::fs::write(
        &playbook,
        format!(
            "- hosts: h1\n  gather_facts: false\n  vars:\n    gn: \"{{{{ groups }}}}\"\n    gk: \"{{{{ gn | list }}}}\"\n  tasks:\n    - command: cat {}\n      register: r\n    - add_host:\n        name: extra\n        groups: [\"{{{{ r.stdout }}}}\"]\n        ansible_connection: local\n    - debug:\n        msg: after\n",
            dir.join("payload.txt").display()
        ),
    )
    .expect("the playbook");
    let out = volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            playbook.to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
        &[("VOLANT_PYTHON", &python)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !marker.exists(),
        "a group name from a host ran on the controller:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("\"msg\": \"after\""), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Runs `playbook` in `dir` with the local inventory of `trust_dir`, with the ansible-core Python
/// when `VOLANT_PYTHON` names one, and returns the output.
fn run_trust_playbook(dir: &Path, playbook: &str) -> Output {
    let path = dir.join("pb.yml");
    std::fs::write(&path, playbook).expect("the playbook");
    let python = std::env::var("VOLANT_PYTHON").ok();
    let envs: Vec<(&str, &str)> = python
        .iter()
        .map(|p| ("VOLANT_PYTHON", p.as_str()))
        .collect();
    volant_within_env(
        &[
            "playbook",
            "-i",
            dir.join("inv.ini").to_str().expect("a path"),
            path.to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(120),
        &envs,
    )
}

/// The expression of the `k`th variable of a chain: the first reads `source`, each next one the
/// one before.
fn chain_expr(source: &str, k: usize) -> String {
    if k == 1 {
        source.to_string()
    } else {
        format!("v{} | list", k - 1)
    }
}

/// The five variables of a chain, each line indented by `indent`.
fn variable_chain(source: &str, indent: &str) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for k in 1..=5 {
        let _ = writeln!(
            text,
            "{indent}v{k}: \"{{{{ {} }}}}\"",
            chain_expr(source, k)
        );
    }
    text
}

/// One task per depth of the chain, then one that reads nothing.
fn chain_reads(indent: &str) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for k in 1..=5 {
        let _ = writeln!(
            text,
            "{indent}- debug: {{msg: \"{{{{ v{k} | length }}}}\"}}"
        );
    }
    let _ = writeln!(text, "{indent}- debug: {{msg: after}}");
    text
}

/// Host text read through chains of up to five variables, in every layer, never runs on the
/// controller. A `set_fact` stores rendered text, so that layer checks the registered result only.
#[rstest::rstest]
#[case::groups("groups", "name: extra, groups: [\"{{ r.stdout }}\"]")]
#[case::play_hosts("ansible_play_hosts_all", "name: \"{{ r.stdout }}\"")]
#[case::hostvars("hostvars", "name: \"{{ r.stdout }}\"")]
#[case::registered("[r.stdout]", "")]
fn host_text_stays_data_through_chains_of_variables(#[case] source: &str, #[case] added: &str) {
    use std::fmt::Write;
    if !added.is_empty() && std::env::var_os("VOLANT_PYTHON").is_none() {
        eprintln!("skipped: VOLANT_PYTHON not set. Set it to a real ansible-core python.");
        return;
    }
    for layer in [
        "play",
        "task",
        "block",
        "vars_files",
        "set_fact",
        "include_vars",
        "role_defaults",
        "role_vars",
    ] {
        if layer == "set_fact" && !added.is_empty() {
            continue;
        }
        let (dir, marker) = trust_dir(
            &format!("chain-{layer}-{}", source.len()),
            "h1 ansible_connection=local\n",
        );
        let chain_file = variable_chain(source, "");
        std::fs::write(dir.join("chain.yml"), &chain_file).expect("a vars file");
        for part in ["defaults", "vars"] {
            std::fs::create_dir_all(dir.join(format!("roles/ch/{part}"))).expect("a role");
            let wanted = part == layer.trim_start_matches("role_");
            std::fs::write(
                dir.join(format!("roles/ch/{part}/main.yml")),
                if wanted {
                    chain_file.as_str()
                } else {
                    "unused: 1\n"
                },
            )
            .expect("a role file");
        }
        std::fs::create_dir_all(dir.join("roles/ch/tasks")).expect("a role");
        std::fs::write(dir.join("roles/ch/tasks/main.yml"), chain_reads("")).expect("a role task");
        let mut text = String::from("- hosts: h1\n  gather_facts: false\n  ignore_errors: true\n");
        let mut tasks = format!(
            "  tasks:\n    - command: cat {}\n      register: r\n",
            dir.join("payload.txt").display()
        );
        if !added.is_empty() {
            let _ = writeln!(
                tasks,
                "    - add_host: {{{added}, ansible_connection: local}}"
            );
        }
        match layer {
            "play" => {
                let _ = write!(text, "  vars:\n{}", variable_chain(source, "    "));
                tasks.push_str(&chain_reads("    "));
            }
            "task" => {
                for k in 1..=5 {
                    let _ = write!(
                        tasks,
                        "    - debug: {{msg: \"{{{{ v{k} | length }}}}\"}}\n      vars:\n{}",
                        variable_chain(source, "        ")
                    );
                }
                tasks.push_str("    - debug: {msg: after}\n");
            }
            "block" => {
                let _ = write!(
                    tasks,
                    "    - block:\n{}      vars:\n{}",
                    chain_reads("        "),
                    variable_chain(source, "        ")
                );
            }
            "vars_files" => {
                text.push_str("  vars_files: [chain.yml]\n");
                tasks.push_str(&chain_reads("    "));
            }
            "set_fact" => {
                for k in 1..=5 {
                    let _ = writeln!(
                        tasks,
                        "    - set_fact:\n        v{k}: \"{{{{ {} }}}}\"",
                        chain_expr(source, k)
                    );
                }
                tasks.push_str(&chain_reads("    "));
            }
            "include_vars" => {
                tasks.push_str("    - include_vars: {file: chain.yml}\n");
                tasks.push_str(&chain_reads("    "));
            }
            _ => tasks.push_str("    - include_role: {name: ch}\n"),
        }
        text.push_str(&tasks);
        let out = run_trust_playbook(&dir, &text);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !marker.exists(),
            "{layer} over {source}: host text ran on the controller:\n{text}\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.contains("PLAY RECAP"),
            "{layer} over {source}: {stdout}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A chain of three variables over the group names, in play vars and in task vars, with the last
/// one read and with a later task that reads nothing.
#[rstest::rstest]
#[case::play_not_read(
    "  vars:\n    gn: \"{{ groups }}\"\n    gk: \"{{ gn | list }}\"\n    gl: \"{{ gk | last }}\"\n",
    "",
    "hi"
)]
#[case::play_read(
    "  vars:\n    gn: \"{{ groups }}\"\n    gk: \"{{ gn | list }}\"\n    gl: \"{{ gk | last }}\"\n",
    "",
    "{{ gl }}"
)]
#[case::task_not_read(
    "",
    "      vars: {gn: \"{{ groups }}\", gk: \"{{ gn | list }}\", gl: \"{{ gk | last }}\"}\n",
    "hi"
)]
#[case::task_read(
    "",
    "      vars: {gn: \"{{ groups }}\", gk: \"{{ gn | list }}\", gl: \"{{ gk | last }}\"}\n",
    "{{ gl }}"
)]
fn group_names_read_through_three_variables_stay_data(
    #[case] play_vars: &str,
    #[case] task_vars: &str,
    #[case] message: &str,
) {
    let Ok(python) = std::env::var("VOLANT_PYTHON") else {
        eprintln!("skipped: VOLANT_PYTHON not set. Set it to a real ansible-core python.");
        return;
    };
    let _ = python;
    let (dir, marker) = trust_dir("three-variables", "h1 ansible_connection=local\n");
    let text = format!(
        "- hosts: h1\n  gather_facts: false\n  ignore_errors: true\n{play_vars}  tasks:\n    - command: cat {}\n      register: r\n    - add_host: {{name: extra, groups: [\"{{{{ r.stdout }}}}\"], ansible_connection: local}}\n    - debug: {{msg: \"{message}\"}}\n{task_vars}",
        dir.join("payload.txt").display()
    );
    let out = run_trust_playbook(&dir, &text);
    assert!(
        !marker.exists(),
        "a group name from a host ran on the controller:\n{text}\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An inventory name a filter turns into template syntax is text in `groups`, `hostvars`,
/// `group_names` and `inventory_hostname`; ansible-core 2.19.12 creates no file.
#[rstest]
#[case::group(
    "  children:\n    \"LBLB lookup('pipe','touch MARK') }}\":\n      hosts:\n        h1:\n"
)]
#[case::host("    \"LBLB lookup('pipe','touch MARK') }}\":\n      ansible_connection: local\n")]
fn an_inventory_name_a_filter_turns_into_braces_stays_text(#[case] names: &str) {
    let (dir, marker) = trust_dir("built-names", "");
    let names = names.replace("MARK", &marker.display().to_string());
    let inventory = format!("all:\n  hosts:\n    h1:\n      ansible_connection: local\n{names}");
    std::fs::write(dir.join("inv.yml"), inventory).expect("an inventory");
    let play = "- hosts: all\n  gather_facts: false\n  vars:\n    one: \"{{ groups | map('replace', 'LB', '{') | list }}\"\n    all: \"{{ groups | list }}\"\n    two: \"{{ all | map('replace', 'LB', '{') | list }}\"\n    hosts: \"{{ hostvars | list | map('replace', 'LB', '{') | list }}\"\n  tasks:\n    - debug:\n        msg: \"direct={{ groups | list | map('replace', 'LB', '{') | list }} one={{ one }} two={{ two }} hosts={{ hosts }} names={{ group_names | map('replace', 'LB', '{') | list }} self={{ inventory_hostname | replace('LB', '{') }}\"\n";
    std::fs::write(dir.join("pb.yml"), play).expect("the playbook");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            dir.join("inv.yml").to_str().expect("a path"),
            dir.join("pb.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(
        !marker.exists(),
        "a name of the inventory ran on the controller:\n{stdout}{stderr}"
    );
    let shown = format!("{{{{ lookup('pipe','touch {}') }}}}", marker.display());
    assert!(
        stdout.matches(&shown).count() >= 3,
        "the name is not shown as text:\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Inventory names holding template syntax are text in `groups`, `hostvars` and `group_names`,
/// through variables and after a refresh; ansible-core 2.19.12 prints them and creates no file.
#[rstest]
#[case::group(
    "  children:\n    \"{{ lookup('pipe','touch MARK') }}\":\n      hosts:\n        h1:\n"
)]
#[case::host("    \"{{lookup('pipe','touch MARK')}}\":\n      ansible_connection: local\n")]
#[case::lone_brace("  children:\n    \"a{b\":\n      hosts:\n        h1:\n")]
fn an_inventory_name_with_template_syntax_stays_text(
    #[case] names: &str,
    #[values("", "    - meta: refresh_inventory\n")] refresh: &str,
) {
    let (dir, marker) = trust_dir("inventory-names", "");
    let names = names.replace("MARK", &marker.display().to_string());
    let inventory = format!("all:\n  hosts:\n    h1:\n      ansible_connection: local\n{names}");
    std::fs::write(dir.join("inv.yml"), inventory).expect("an inventory");
    let play = format!(
        "- hosts: h1\n  gather_facts: false\n  vars:\n    a: \"{{{{ groups | list }}}}\"\n    b: \"{{{{ a | map('upper') | list }}}}\"\n    c: \"{{{{ hostvars | list }}}}\"\n    d: \"{{{{ group_names }}}}\"\n  tasks:\n{refresh}    - debug:\n        msg: \"a={{{{ a | to_json }}}} b={{{{ b | to_json }}}} c={{{{ c | to_json }}}} d={{{{ d | to_json }}}}\"\n"
    );
    std::fs::write(dir.join("pb.yml"), play).expect("the playbook");
    let out = volant_within(
        &[
            "playbook",
            "-i",
            dir.join("inv.yml").to_str().expect("a path"),
            dir.join("pb.yml").to_str().expect("a path"),
        ],
        std::time::Duration::from_secs(60),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(
        !marker.exists(),
        "a name from the inventory ran on the controller:\n{stdout}{stderr}"
    );
    let shown = names.split('"').nth(1).unwrap_or("a{b");
    assert!(
        stdout.contains(shown),
        "{shown} is not shown as text:\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name a host sent, read through `groups` and then through a filter by other variables, is text:
/// the chain gives its words and runs nothing. The names of the inventory around it resolve.
#[test]
fn a_host_name_read_through_a_filter_stays_text() {
    if python::reference_python().is_none() {
        return;
    }
    let (dir, marker) = trust_dir("filter-name", "h1 ansible_connection=local\n");
    let play = format!(
        "- hosts: h1\n  gather_facts: false\n  vars:\n    gk: \"{{{{ groups.all | list }}}}\"\n    up: \"{{{{ gk | map('upper') | list }}}}\"\n    first: \"{{{{ gk | sort | first }}}}\"\n    last: \"{{{{ gk | sort | last }}}}\"\n  tasks:\n    - command: cat {}\n      register: r\n    - add_host: {{name: \"{{{{ r.stdout }}}}\", ansible_connection: local}}\n    - debug:\n        msg: \"first={{{{ first }}}} up={{{{ up | length }}}} last={{{{ last }}}}\"\n",
        dir.join("payload.txt").display()
    );
    let out = run_trust_playbook(&dir, &play);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !marker.exists(),
        "a host name ran on the controller:\n{stdout}"
    );
    let payload = std::fs::read_to_string(dir.join("payload.txt")).expect("the payload");
    assert!(
        stdout.contains(&format!("first=h1 up=2 last={payload}")),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A group named from a value a host printed (`group_by`) leaves the variables that read `groups`
/// resolving to the right value, through one variable and through two with a filter after them.
#[test]
fn a_group_named_from_a_host_value_reads_through_variables() {
    if python::reference_python().is_none() {
        return;
    }
    let (dir, _) = trust_dir(
        "filter-group-by",
        "h1 ansible_connection=local\nh2 ansible_connection=local\n",
    );
    let play = "- hosts: all\n  gather_facts: false\n  tasks:\n    - command: echo Debian\n      register: family\n    - group_by: {key: \"os_{{ family.stdout }}\"}\n- hosts: h1\n  gather_facts: false\n  vars:\n    os: \"{{ groups['os_Debian'] | sort }}\"\n    os1: \"{{ os | list }}\"\n    os2: \"{{ os1 | map('upper') | list }}\"\n    names: \"{{ groups | list | sort | map('upper') | list }}\"\n  tasks:\n    - debug:\n        msg: \"{{ os2 | join(',') }} {{ names | join(',') }} {{ hostvars[os1 | first].inventory_hostname }}\"\n";
    let out = run_trust_playbook(&dir, play);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("H1,H2 ALL,OS_DEBIAN,UNGROUPED h1"),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name a host printed, added by `add_host` or `group_by` on six routes, stays text in every
/// read of the inventory's names, through variables, a filter and a later play. No file appears.
#[rstest]
#[case::host_name("    - add_host: {name: \"{{ r.stdout }}\", ansible_connection: local}\n")]
#[case::host_name_in_a_loop(
    "    - add_host: {name: \"{{ item }}\", ansible_connection: local}\n      loop: \"{{ r.stdout_lines }}\"\n"
)]
#[case::group_of_a_host(
    "    - add_host: {name: extra, groups: [\"{{ r.stdout }}\"], ansible_connection: local}\n"
)]
#[case::group_by_key_in_a_fact(
    "    - set_fact: {key: \"{{ r.stdout }}\"}\n    - group_by: {key: \"{{ key }}\"}\n"
)]
#[case::group_by_key_in_a_loop(
    "    - group_by: {key: \"{{ item }}\"}\n      loop: \"{{ r.stdout_lines }}\"\n"
)]
#[case::group_by_parents("    - group_by: {key: ok, parents: [\"{{ r.stdout }}\"]}\n")]
fn a_name_a_host_printed_stays_text_on_every_route(#[case] route: &str) {
    if python::reference_python().is_none() {
        return;
    }
    let (dir, marker) = trust_dir("printed-name", "h1 ansible_connection=local\n");
    // A name without a space: `group_by` replaces a space in a group name with a dash.
    let name = format!("{{{{lookup('pipe','touch${{IFS}}{}')}}}}", marker.display());
    std::fs::write(dir.join("name.txt"), &name).expect("the name");
    let play = format!(
        "- hosts: h1\n  gather_facts: false\n  vars:\n    g1: \"{{{{ groups | list }}}}\"\n    g2: \"{{{{ g1 | map('trim') | list }}}}\"\n    ga: \"{{{{ groups.all | map('trim') | list }}}}\"\n    hv: \"{{{{ hostvars | list }}}}\"\n    gn: \"{{{{ group_names | list }}}}\"\n  tasks:\n    - command: cat {}\n      register: r\n{route}    - set_fact:\n        sf: \"{{{{ g2 | join(',') }}}} {{{{ ga | join(',') }}}} {{{{ hv | join(',') }}}} {{{{ gn | join(',') }}}}\"\n    - debug:\n        msg: \"G={{{{ g2 | to_json }}}} V={{{{ lookup('vars', 'g2') | to_json }}}} S={{{{ sf }}}}\"\n- hosts: all\n  gather_facts: false\n  tasks:\n    - debug: {{msg: \"H={{{{ inventory_hostname }}}}\"}}\n",
        dir.join("name.txt").display()
    );
    let out = run_trust_playbook(&dir, &play);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !marker.exists(),
        "a name a host printed ran on the controller:\n{play}\n{stdout}{stderr}"
    );
    assert!(stdout.contains("PLAY RECAP"), "{stdout}{stderr}");
    assert!(
        stdout.matches(&name).count() >= 3,
        "the name is not shown as text:\n{stdout}{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A condition a loop wrote is trusted through a splat, an include and a registered result.
#[test]
fn a_condition_written_in_a_loop_stays_trusted_wherever_the_item_goes() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    std::fs::write(
        dir.path().join("site.yml"),
        "- hosts: localhost
  gather_facts: false
  tasks:
    - assert: '{{ item }}'
      loop:
        - that: 1 == 1
    - include_tasks: inc.yml
      loop:
        - checks: [1 == 1]
    - debug:
        msg: ran
      loop:
        - checks: [1 == 1]
      register: r
    - assert:
        that: '{{ item.item.checks }}'
      loop: '{{ r.results }}'
",
    )
    .expect("the playbook is written");
    std::fs::write(
        dir.path().join("inc.yml"),
        "- assert:
    that: '{{ item.checks }}'
",
    )
    .expect("the included file is written");
    let path = dir.path().join("site.yml");
    let out = volant(&["playbook", &path.display().to_string()]);
    let text = String::from_utf8(out.stderr).unwrap() + &String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
}

/// Started through a link named `ansible-playbook`, the binary answers as `volant playbook`.
#[cfg(unix)]
#[test]
fn a_link_named_ansible_playbook_behaves_as_the_playbook_subcommand() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("ansible-playbook");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_volant"), &link).unwrap();
    // A command result carries start and end times, so the playbook only prints messages.
    let site = dir.path().join("site.yml");
    std::fs::write(
        &site,
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug: msg=hi\n",
    )
    .unwrap();
    let site = site.display().to_string();
    let inventory = "localhost,".to_string();
    let run = |mut cmd: Command, extra: &[&str]| {
        cmd.args(extra)
            .env("NO_COLOR", "1")
            .env("VOLANT_RUNTIME", "system")
            .output()
            .unwrap()
    };
    let by_name = run(Command::new(&link), &["-i", &inventory, &site]);
    let mut subcommand = Command::new(env!("CARGO_BIN_EXE_volant"));
    subcommand.arg("playbook");
    let by_subcommand = run(subcommand, &["-i", &inventory, &site]);
    assert_eq!(by_name.status.code(), Some(0));
    assert_eq!(by_name.status.code(), by_subcommand.status.code());
    assert_eq!(by_name.stdout, by_subcommand.stdout);
    assert_eq!(by_name.stderr, by_subcommand.stderr);

    let bad = run(Command::new(&link), &["--no-such-option"]);
    assert_eq!(bad.status.code(), Some(2));
    let text = String::from_utf8_lossy(&bad.stderr);
    assert!(text.starts_with("usage: ansible-playbook "), "{text}");
    assert!(
        text.contains("ansible-playbook: error: unrecognized arguments: --no-such-option"),
        "{text}"
    );
    assert!(!text.contains("ansible-playbook playbook"), "{text}");
}

/// A prompt with no terminal to write to goes to standard error as the process inherited it:
/// redirected to a file in append mode, what the file already held stays.
#[cfg(unix)]
#[test]
fn a_prompt_keeps_what_a_redirected_standard_error_already_held() {
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("play.yml");
    std::fs::write(
        &book,
        "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - debug: {msg: hi}\n",
    )
    .unwrap();
    let log = dir.path().join("err.log");
    std::fs::write(&log, "earlier line\n").unwrap();
    let err = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_volant"));
    command
        .args(["playbook", "--ask-vault-pass", book.to_str().unwrap()])
        .env("NO_COLOR", "1")
        .env("VOLANT_RUNTIME", "system")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(err);
    // SAFETY: only an async-signal-safe call between fork and exec: a session of its own, with
    // no controlling terminal, so the prompt cannot go to one.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().expect("volant starts");
    child
        .stdin
        .take()
        .expect("stdin piped")
        .write_all(b"secret\n")
        .unwrap();
    assert!(child.wait().unwrap().success());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.starts_with("earlier line\n"), "{text:?}");
    assert!(text.contains("Vault password: "), "{text:?}");
}

/// Measured on ansible-core 2.22.1: a `loop_control.label` that is empty or renders to null shows
/// the item, and an `included:` line leaves out a label Python holds false.
#[test]
fn an_empty_label_shows_the_item_and_an_include_leaves_a_false_one_out() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("play.yml");
    std::fs::write(dir.path().join("inc.yml"), "- meta: noop\n").unwrap();
    std::fs::write(
        &book,
        "- hosts: localhost
  gather_facts: false
  vars: {nothing: null}
  tasks:
    - {debug: msg=x, loop: [a, 0], loop_control: {label: ''}}
    - {debug: msg=x, loop: [b], loop_control: {label: '{{ nothing }}'}}
    - {include_tasks: inc.yml, loop: ['', 0, null, '0']}
    - {include_tasks: inc.yml, loop: [1], loop_control: {label: ''}}
    - {include_tasks: inc.yml, loop: [1], loop_control: {label: \"{{ '' }}\"}}
    - {include_tasks: inc.yml, loop: [0, '0', []], loop_control: {label: '{{ item }}'}}
    - {include_tasks: inc.yml, loop: [0, 1], loop_control: {label: '{{ nothing }}'}}
",
    )
    .unwrap();
    let out = volant(&["playbook", book.to_str().unwrap()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let labels: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with("ok: ") || line.starts_with("included: "))
        .map(|line| line.split_once(" => (item=").map_or("", |(_, label)| label))
        .map(|label| label.split(')').next().unwrap())
        .collect();
    let want = [
        "a", "0", "b", "", "", "", "0", "1", "", "", "0", "", "", "1",
    ];
    assert_eq!(labels, want, "{stdout}");
}

/// Measured on ansible-core 2.22.1: reserved tag names warn at load, a condition that raises is
/// worded as an expression, a `break_when` that is no expression fails its item, and a
/// `loop_var` that names no variable fails the task.
#[test]
fn reserved_tags_broken_conditions_and_bad_loop_names_are_worded_as_the_reference() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("play.yml");
    std::fs::write(
        &book,
        "- hosts: localhost
  gather_facts: false
  tasks:
    - {debug: msg=a, tags: [tagged, x]}
    - {debug: msg=b, changed_when: 1 / 0, ignore_errors: true}
    - {debug: , loop: [1], loop_control: {break_when: {nope: sorry}}, ignore_errors: true, register: r}
    - {debug: , loop: [1], loop_control: {loop_var: '0'}, ignore_errors: true, register: v}
    - debug: {msg: '{{ r.results[0].break_when_result }} / {{ v.msg }}'}
",
    )
    .unwrap();
    let out = volant(&["playbook", book.to_str().unwrap()]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for want in [
        "[WARNING]: Found reserved tagnames in tags: ['tagged'], we do not recommend doing this",
        "A 'changed_when' expression failed: Error rendering expression: division by zero",
        "[ERROR]: A 'break_when' expression failed: Conditional expressions must be strings.",
        "\"msg\": \"Conditional expressions must be strings. / Invalid 'loop_var': Invalid variable name '0'.\"",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
}

/// Over a local connection, a `become_exe` that is not there fails the task with what the shell
/// says of it, as the reference starts every command through `/bin/sh`.
#[cfg(unix)]
#[rstest]
#[case::sudo("sudo")]
#[case::su("su")]
fn a_missing_become_exe_is_told_in_the_shells_words(#[case] method: &str) {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("play.yml");
    std::fs::write(
        &book,
        format!(
            "- hosts: localhost
  gather_facts: false
  tasks:
    - {{command: id, become: true, become_method: {method}, become_exe: /nope/{method}}}
"
        ),
    )
    .unwrap();
    let out = volant(&["playbook", book.to_str().unwrap()]);
    let text = String::from_utf8_lossy(&out.stdout);
    let start =
        "Premature end of stream waiting for become success.\\n>>> Standard Error\\n/bin/sh: ";
    assert!(text.contains(start), "{text}");
    assert!(text.contains(&format!("/nope/{method}: ")), "{text}");
    assert!(!text.contains("os error"), "{text}");
}

/// An action plugin of the playbook runs a module its own arguments name, with no payload built
/// for it: the helper runs it over the link, and takes its temporary directory off the host.
#[test]
fn an_action_plugin_runs_a_module_its_arguments_name() {
    let Some(python) = python::reference_python().map(|p| p.display().to_string()) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let remote_tmp = dir.path().join("tmp");
    std::fs::create_dir(dir.path().join("action_plugins")).unwrap();
    std::fs::write(
        dir.path().join("action_plugins/ask.py"),
        "from ansible.plugins.action import ActionBase


class ActionModule(ActionBase):
    def run(self, tmp=None, task_vars=None):
        result = super().run(tmp, task_vars)
        asked = self._task.args
        result['got'] = self._execute_module(asked['name'], asked.get('args'), task_vars=task_vars)
        return result
",
    )
    .unwrap();
    let book = dir.path().join("play.yml");
    std::fs::write(
        &book,
        format!(
            "- hosts: localhost
  gather_facts: false
  vars: {{ansible_remote_tmp: {}, ansible_python_interpreter: {}}}
  tasks:
    - {{ask: {{name: ping, args: {{data: hé}}}}, register: r}}
    - {{debug: 'msg=<{{{{ r.got.ping }}}}>'}}
    - {{ask: {{name: ansible.builtin.ping, args: {{nope: 1}}}}, register: r}}
    - {{debug: 'msg=<{{{{ r.got.msg }}}}>'}}
    - {{ask: {{name: command, args: {{_raw_params: echo native}}}}, register: r}}
    - {{debug: 'msg=<{{{{ r.got.stdout }}}}>'}}
",
            remote_tmp.display(),
            python
        ),
    )
    .unwrap();
    let out = volant_within_env(
        &["playbook", book.to_str().unwrap()],
        DEFAULT_DEADLINE,
        &[("VOLANT_PYTHON", &python)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let said: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.split_once('<')?.1.split('>').next())
        .collect();
    let refused = "Unsupported parameters for (ansible.builtin.ping) module: nope. Supported parameters include: data.";
    assert_eq!(said, ["hé", refused, "native"], "{out:?}");
    let left = std::fs::read_dir(&remote_tmp).map_or(0, Iterator::count);
    assert_eq!(left, 0, "{out:?}");
}
