// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(unix)]
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::json;
use tokio::process::Command;
use volant::agent::{AgentLink, AgentSource};
use volant::inventory::Host;
use volant::transport::{ConnectionDefaults, Transport};
use volant_protocol::{BatchOutcome, FromAgent, LogLevel, Task, ToAgent};

/// The agent is built by the workspace into the same directory as the controller binary.
fn agent_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_volant")).with_file_name("volant-agent")
}

fn defaults() -> ConnectionDefaults {
    ConnectionDefaults {
        remote_user: None,
        connection: None,
        private_key: None,
        host_key_checking: true,
        remote_tmp: "~/.ansible/tmp".to_string(),
        connect_timeout: Duration::from_secs(10),
        r#become: false,
        become_user: "root".to_string(),
        become_method: "sudo".to_string(),
        become_allow_same_user: false,
        become_exe: None,
        become_flags: None,
        become_password: None,
        ssh_common_args: Vec::new(),
        ssh_extra_args: Vec::new(),
        ssh_use_tty: true,
        names: volant::transport::ConnectionNames::default(),
        plugins: volant::transport::PluginSettings::default(),
    }
}

/// An `AgentSource` whose only directory is the one the workspace built the agent into, so
/// these tests do not depend on the environment of whoever runs them.
fn agents() -> AgentSource {
    let dir = agent_path().parent().unwrap().to_path_buf();
    let mut source = None;
    temp_env(&[("VOLANT_AGENT_DIR", Some(dir.to_str().unwrap()))], || {
        source = Some(AgentSource::discover());
    });
    source.unwrap()
}

fn local_host() -> Host {
    let mut vars = volant::value::Map::new();
    vars.insert("ansible_connection".to_string(), "local".into());
    Host {
        name: "localhost".to_string(),
        vars: vars.into(),
    }
}

#[tokio::test]
async fn runs_a_batch_through_the_local_transport() {
    let transport = Transport::for_host(&local_host(), &defaults()).unwrap();
    let mut link = transport.connect(&agents(), None).await.unwrap();
    link.handshake().await.unwrap();
    link.send(&ToAgent::RunBatch {
        id: 1,
        tasks: vec![Task {
            only_if: None,
            module: "command".into(),
            args: json!({"_raw_params": "echo via-local"})
                .as_object()
                .unwrap()
                .clone(),
            ignore_errors: false,
            timeout: None,
            environment: BTreeMap::default(),
            payload: None,
            files: Vec::new(),
            force_python: false,
            job: None,
        }],
    })
    .await
    .unwrap();
    match link.recv().await.unwrap() {
        Some(FromAgent::TaskResult {
            index: 0, result, ..
        }) => assert_eq!(result.0["stdout"], "via-local"),
        other => panic!("expected a result, got {other:?}"),
    }
    assert_eq!(
        link.recv().await.unwrap(),
        Some(FromAgent::BatchDone {
            batch: 1,
            outcome: BatchOutcome::Completed
        })
    );
}

/// A `sleep` duration that doubles as a `pgrep -f` marker: GNU `sleep` rejects a second,
/// non-numeric argument outright, so the marker has to live inside the number itself. The
/// fractional part carries this test binary's pid so two runs never search for each other's
/// grandchild, and `whole_seconds` keeps a run that outlives its own test bounded rather than
/// orphaned forever if the kill it is checking for turns out not to happen.
fn unique_sleep_marker(whole_seconds: u32) -> String {
    format!("{whole_seconds}.{}", std::process::id())
}

#[tokio::test]
async fn cancel_stops_the_running_task_and_its_children() {
    let marker = unique_sleep_marker(40);
    let transport = Transport::for_host(&local_host(), &defaults()).unwrap();
    let mut link = transport.connect(&agents(), None).await.unwrap();
    link.handshake().await.unwrap();
    link.send(&ToAgent::RunBatch {
        id: 9,
        tasks: vec![Task {
            only_if: None,
            module: "shell".into(),
            // `sleep ... & wait` forces the shell to fork the sleep as a grandchild and stay
            // around itself (a lone trailing simple command would instead be exec'd, replacing
            // the shell and leaving no grandchild to kill).
            args: json!({"_raw_params": format!("sleep {marker} & wait")})
                .as_object()
                .unwrap()
                .clone(),
            ignore_errors: false,
            timeout: None,
            environment: BTreeMap::default(),
            payload: None,
            files: Vec::new(),
            force_python: false,
            job: None,
        }],
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = std::time::Instant::now();
    assert!(
        link.cancel(9, Duration::from_secs(5)).await,
        "agent must confirm the cancel"
    );
    assert!(started.elapsed().as_secs() < 5);
    link.shutdown().await;
    let survivors = std::process::Command::new("pgrep")
        .args(["-f", &marker])
        .output()
        .unwrap();
    assert!(
        survivors.stdout.is_empty(),
        "grandchild survived: {}",
        String::from_utf8_lossy(&survivors.stdout)
    );
}

#[tokio::test]
async fn dropping_the_link_lets_the_agent_stop_its_task() {
    let marker = unique_sleep_marker(45);
    let transport = Transport::for_host(&local_host(), &defaults()).unwrap();
    let mut link = transport.connect(&agents(), None).await.unwrap();
    link.handshake().await.unwrap();
    link.send(&ToAgent::RunBatch {
        id: 10,
        tasks: vec![Task {
            only_if: None,
            module: "shell".into(),
            args: json!({"_raw_params": format!("sleep {marker} & wait")})
                .as_object()
                .unwrap()
                .clone(),
            ignore_errors: false,
            timeout: None,
            environment: BTreeMap::default(),
            payload: None,
            files: Vec::new(),
            force_python: false,
            job: None,
        }],
    })
    .await
    .unwrap();
    // The task has started once its `sleep` exists; dropping earlier would stop nothing.
    assert!(
        wait_until(|| marker_is_running(&marker)).await,
        "the task never started"
    );
    drop(link);
    // The drop returns once the agent has exited, and the agent kills the group before it
    // does; the poll only absorbs the kernel reaping the killed processes.
    assert!(
        wait_until(|| !marker_is_running(&marker)).await,
        "the agent was killed before it could stop its task"
    );
}

fn marker_is_running(marker: &str) -> bool {
    let found = std::process::Command::new("pgrep")
        .args(["-f", marker])
        .output()
        .unwrap();
    !found.stdout.is_empty()
}

/// Whether `condition` came true within five seconds, polled every 20 ms.
async fn wait_until(condition: impl Fn() -> bool) -> bool {
    for _ in 0..250 {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// One task in a batch of its own, and its result.
async fn run_one(link: &mut AgentLink, id: u64, task: Task) -> volant::value::TaskResult {
    link.send(&ToAgent::RunBatch {
        id,
        tasks: vec![task],
    })
    .await
    .unwrap();
    let result = match link.recv().await.unwrap() {
        Some(FromAgent::TaskResult { result, .. }) => result,
        other => panic!("expected a result, got {other:?}"),
    };
    assert!(matches!(
        link.recv().await.unwrap(),
        Some(FromAgent::BatchDone { .. })
    ));
    result
}

/// A job started over one link finishes with that link gone, and a new link reads its result.
#[tokio::test]
async fn an_async_job_outlives_the_link_that_started_it() {
    let jobs = tempfile::tempdir().unwrap();
    let dir = jobs.path().to_str().unwrap().to_string();
    let transport = Transport::for_host(&local_host(), &defaults()).unwrap();
    let mut first = transport.connect(&agents(), None).await.unwrap();
    first.handshake().await.unwrap();
    let started = run_one(
        &mut first,
        1,
        Task {
            module: "shell".into(),
            args: json!({"_raw_params": "sleep 1; echo done"})
                .as_object()
                .unwrap()
                .clone(),
            job: Some(volant_protocol::AsyncJob {
                limit: 60,
                dir: dir.clone(),
                check_mode: false,
            }),
            ..Task::default()
        },
    )
    .await;
    assert_eq!(started.0["started"], json!(true), "{started:?}");
    let jid = started.0["ansible_job_id"].as_str().unwrap().to_string();
    drop(first);
    let mut second = transport.connect(&agents(), None).await.unwrap();
    second.handshake().await.unwrap();
    let status = Task {
        module: "async_status".into(),
        args: json!({"jid": jid, "_async_dir": dir})
            .as_object()
            .unwrap()
            .clone(),
        ..Task::default()
    };
    // Asked until it says it finished, a bounded number of times rather than for a duration.
    let mut finished = None;
    for id in 2..200 {
        let result = run_one(&mut second, id, status.clone()).await;
        if result.0["finished"] == json!(true) {
            finished = Some(result);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let finished = finished.expect("the job never finished");
    assert_eq!(finished.0["rc"], json!(0), "{finished:?}");
    assert_eq!(finished.0["stdout"], json!("done"));
    second.shutdown().await;
}

#[tokio::test]
async fn a_silent_agent_fails_the_handshake_within_the_timeout() {
    // A program that never answers stands in for a hung agent.
    let transport = Transport::for_host(&local_host(), &defaults()).unwrap();
    let mut link = transport
        .connect(&sleep_as_agent(), None)
        .await
        .expect("the stand-in agent must spawn");
    let started = std::time::Instant::now();
    // `/bin/sleep` with no argument prints its usage and leaves, so the handshake either
    // times out or fails on the closed pipe; both mean the caller is not left waiting.
    let outcome = tokio::time::timeout(Duration::from_secs(1), link.handshake()).await;
    assert!(
        outcome.is_err() || outcome.unwrap().is_err(),
        "a silent agent must not look like a successful handshake"
    );
    assert!(started.elapsed().as_secs() < 3);
}

/// Spawns a process piping `script` to `sh -c`, wired up the same way `Transport::Local`
/// wires up the real agent, so it can stand in for one in `AgentLink` tests.
fn spawn_shell(script: &str) -> AgentLink {
    let child = Command::new("sh")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    AgentLink::new(child).unwrap()
}

/// Renders `bytes` as a `sh`/`printf` octal escape sequence, so arbitrary bytes (including
/// NUL, which cannot travel through a process argument) can be written by a shell script.
fn octal_escape(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "\\{b:03o}");
        out
    })
}

#[tokio::test]
async fn a_length_prefix_cut_short_is_an_error_not_a_clean_end() {
    // Two bytes of a four byte length prefix, then the stream closes: the genuine "closed
    // before any byte arrived" case and this one must not collapse into the same `Ok(None)`.
    let mut link = spawn_shell(&format!("printf '{}'", octal_escape(&[0, 0])));
    let err = link.recv().await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn a_clean_end_of_stream_is_ok_none() {
    let mut link = spawn_shell("true");
    assert_eq!(link.recv().await.unwrap(), None);
}

#[tokio::test]
async fn dropping_a_racing_recv_does_not_desync_the_next_one() {
    let msg = FromAgent::Log {
        level: LogLevel::Info,
        message: "still readable after the race".to_string(),
    };
    let payload = serde_json::to_vec(&msg).unwrap();
    let len = u32::try_from(payload.len()).unwrap().to_be_bytes();
    // The header arrives immediately; the payload is held back long enough that a recv
    // racing an already-elapsed timeout is guaranteed to still be waiting on it, so the
    // timeout wins and the recv future is dropped between the two reads.
    let script = format!(
        "printf '{}'; sleep 0.5; printf '{}'",
        octal_escape(&len),
        octal_escape(&payload)
    );
    let mut link = spawn_shell(&script);
    // Give the header time to actually land in the pipe, so the raced recv below consumes
    // it and blocks on the payload rather than racing an entirely empty stream.
    tokio::time::sleep(Duration::from_millis(100)).await;

    tokio::select! {
        () = tokio::time::sleep(Duration::ZERO) => {}
        result = link.recv() => panic!("recv should not resolve before the payload arrives: {result:?}"),
    }

    assert_eq!(link.recv().await.unwrap(), Some(msg));
}

#[test]
fn the_agent_is_found_in_a_directory_named_by_the_environment() {
    let dir = agent_path().parent().unwrap().to_path_buf();
    temp_env(&[("VOLANT_AGENT_DIR", Some(dir.to_str().unwrap()))], || {
        assert_eq!(AgentSource::discover().local().unwrap(), agent_path());
    });
}

#[test]
fn a_missing_agent_names_the_directories_it_looked_in() {
    temp_env(&[("VOLANT_AGENT_DIR", Some("/nonexistent/agents"))], || {
        let err = format!("{:#}", AgentSource::discover().local().unwrap_err());
        assert!(err.contains("/nonexistent/agents"), "{err}");
    });
}

#[test]
fn a_cross_built_agent_is_found_by_its_target_triple() {
    let dir = tempdir("triples");
    let built = dir.join("volant-agent-x86_64-unknown-linux-musl");
    std::fs::write(&built, b"x").unwrap();
    set_executable(&built);
    // Same name, no execute bit: a stray artifact, not something to upload and run.
    std::fs::write(dir.join("volant-agent-aarch64-unknown-linux-musl"), b"x").unwrap();
    temp_env(&[("VOLANT_AGENT_DIR", Some(dir.to_str().unwrap()))], || {
        let source = AgentSource::discover();
        assert_eq!(
            source.for_target("x86_64-unknown-linux-musl").ok(),
            Some(built)
        );
        assert_eq!(
            source.for_target("aarch64-unknown-linux-musl").ok(),
            None,
            "a file with no execute bit is not an agent"
        );
        assert_eq!(source.for_target("riscv64gc-unknown-linux-musl").ok(), None);
    });
}

fn set_executable(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("volant-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A directory whose `volant-agent` is `/bin/sleep`, so a transport that only knows how to
/// look an agent up can still be pointed at a program that never answers.
fn sleep_as_agent() -> AgentSource {
    let dir = tempdir("silent-agent");
    let link = dir.join("volant-agent");
    let _ = std::fs::remove_file(&link);
    std::fs::copy("/bin/sleep", &link).unwrap();
    let mut source = None;
    temp_env(&[("VOLANT_AGENT_DIR", Some(dir.to_str().unwrap()))], || {
        source = Some(AgentSource::discover());
    });
    source.unwrap()
}

fn temp_env(vars: &[(&str, Option<&str>)], f: impl FnOnce()) {
    let saved: Vec<_> = vars
        .iter()
        .map(|(k, _)| (k.to_string(), std::env::var(k).ok()))
        .collect();
    for (k, v) in vars {
        match v {
            Some(v) => unsafe { std::env::set_var(k, v) },
            None => unsafe { std::env::remove_var(k) },
        }
    }
    f();
    for (k, v) in saved {
        match v {
            Some(v) => unsafe { std::env::set_var(&k, v) },
            None => unsafe { std::env::remove_var(&k) },
        }
    }
}
