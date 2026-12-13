// SPDX-License-Identifier: GPL-3.0-or-later
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// A keeper of its own, on a pipe no other test uses, once it answers.
async fn keeper() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let pipe = format!(r"\\.\pipe\volant-links-test-{}-{nanos}", std::process::id());
    let served = pipe.clone();
    tokio::spawn(async move { serve::serve(&served).await });
    while connect(&pipe, false).await.is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    pipe
}

/// A request for `cmd`, which runs the lines it reads, as a link.
fn request(argv: &[&str]) -> Request {
    Request {
        name: "socket".into(),
        key: "link".into(),
        argv: argv.iter().map(ToString::to_string).collect(),
        env: std::env::vars().collect(),
        cwd: std::env::current_dir().unwrap().display().to_string(),
    }
}

const CMD: &[&str] = &["cmd", "/q", "/k", "prompt"];

/// Has `cmd` work out `6*<n>` and waits for the answer, which the line itself does not hold.
async fn answers(link: &mut Relayed, n: u32) {
    link.stdin
        .write_all(format!("set /a 6*{n}\r\n").as_bytes())
        .await
        .unwrap();
    let want = (6 * n).to_string();
    let mut seen = Vec::new();
    let mut chunk = [0u8; 256];
    while !String::from_utf8_lossy(&seen).contains(&want) {
        let read = tokio::time::timeout(Duration::from_secs(10), link.stdout.read(&mut chunk));
        let n = read.await.expect("cmd answers").unwrap();
        assert_ne!(n, 0, "cmd ended: {}", String::from_utf8_lossy(&seen));
        seen.extend_from_slice(&chunk[..n]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_handed_back_is_lent_again_until_forgotten() {
    let pipe = keeper().await;
    let mut first = lend(&pipe, &request(CMD)).await.unwrap().unwrap();
    assert!(!first.kept);
    answers(&mut first, 7).await;
    first.lent.hand_back(first.stdin).await;

    let mut second = lend(&pipe, &request(CMD)).await.unwrap().unwrap();
    assert!(second.kept, "the link handed back is the one lent");
    answers(&mut second, 8).await;
    second.lent.hand_back(second.stdin).await;

    forget(&pipe, "socket").await;
    let mut third = lend(&pipe, &request(CMD)).await.unwrap().unwrap();
    assert!(!third.kept, "a forgotten link is not lent again");
    answers(&mut third, 9).await;
    // Dropped without being handed back: the keeper stops it.
    drop(third);

    let mut fourth = lend(&pipe, &request(CMD)).await.unwrap().unwrap();
    assert!(!fourth.kept, "a link not handed back is not kept");
    fourth.lent.start_kill();
    assert!(!fourth.lent.wait().await.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_does_not_start_is_said_so() {
    let pipe = keeper().await;
    let failed = lend(&pipe, &request(&["volant-no-such-program"])).await;
    let why = failed.unwrap().err().expect("no link");
    assert!(why.contains("OpenSSH Client"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pipe_is_this_users_alone() {
    let pipe = keeper().await;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe)
        .unwrap();
    crate::owner_only::check_pipe(&file, Path::new(&pipe)).unwrap();
}
