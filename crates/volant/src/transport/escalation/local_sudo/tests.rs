// SPDX-License-Identifier: GPL-3.0-or-later

use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, duplex};

use super::super::super::defaults::{BecomeMethod, Escalation};
use super::{Said, Waited, sudo_argv, sudo_prompt, until_success};

const SUCCESS: &str = "VOLANT-BECOME-SUCCESS-1";
const PROMPT: &str = "[sudo via ansible, key=1] password:";

fn escalation(flags: Option<&[&str]>) -> Escalation {
    Escalation {
        method: BecomeMethod::Sudo,
        user: "deploy".into(),
        password: None,
        exe: Vec::new(),
        flags: flags.map(|flags| flags.iter().map(ToString::to_string).collect()),
        prompt_l10n: Vec::new(),
        chdir: None,
        keep_preamble: false,
        success_timeout: None,
    }
}

#[test]
fn the_command_line_asks_for_a_password_only_with_one_to_give() {
    let words = |flags, prompt| {
        let argv = sudo_argv("/a", &escalation(flags), prompt, None, SUCCESS);
        argv[..argv.len() - 1].join(" ")
    };
    assert_eq!(words(None, None), "sudo -H -S -n -u deploy -- /bin/sh -c");
    assert_eq!(
        words(None, Some(PROMPT)),
        format!("sudo -H -S -p {PROMPT} -u deploy -- /bin/sh -c")
    );
    assert_eq!(
        words(Some(&["-Hn", "-S", "-n"]), Some(PROMPT)),
        format!("sudo -H -S -p {PROMPT} -u deploy -- /bin/sh -c")
    );
    assert_eq!(sudo_prompt(SUCCESS), PROMPT);
    let argv = sudo_argv("/a b", &escalation(None), None, Some(64), SUCCESS);
    assert!(
        argv[argv.len() - 1].ends_with(&format!(
            "ulimit -Sn 64 2>/dev/null; export VOLANT_LOGIN_UID=\"$SUDO_UID\"; echo {SUCCESS}; exec '/a b'"
        )),
        "{argv:?}"
    );
}

#[tokio::test]
async fn a_prompt_is_answered_once_and_only_the_success_line_ends_the_wait() {
    // The prompt comes on stdout with no line end, and only then does anything go on.
    let (mut out_in, out) = duplex(4096);
    let (mut stdin, mut asked) = duplex(4096);
    let mut stdout = BufReader::new(out);
    let mut stderr: &[u8] = b"stderr noise\n";
    let sudo = tokio::spawn(async move {
        out_in.write_all(PROMPT.as_bytes()).await.unwrap();
        let mut answer = [0; 7];
        asked.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"secret\n");
        out_in
            .write_all(format!("\n{SUCCESS}\n\0\0\0\x05frame").as_bytes())
            .await
            .unwrap();
        out_in
    });
    let mut said = Said::default();
    let waited = until_success(
        (&mut stdout, &mut stderr, &mut stdin),
        Some((PROMPT, "secret")),
        SUCCESS,
        &mut said,
    )
    .await;
    assert_eq!(waited, Waited::Success);
    let _open = sudo.await.unwrap();
    assert_eq!(said.stdout, format!("{PROMPT}\n{SUCCESS}\n").into_bytes());
    let mut frame = [0; 9];
    stdout.read_exact(&mut frame).await.unwrap();
    assert_eq!(
        &frame, b"\0\0\0\x05frame",
        "the agent's frames stay on the stream"
    );
}

#[tokio::test]
async fn a_second_prompt_is_the_wrong_password_and_an_end_is_no_success() {
    // Each prompt comes once the one before it was answered, as `sudo` asks again.
    let (mut err_in, mut stderr) = duplex(4096);
    let (mut stdin, mut asked) = duplex(4096);
    let (_out_in, out) = duplex(4096);
    let mut stdout = BufReader::new(out);
    let sudo = tokio::spawn(async move {
        err_in.write_all(PROMPT.as_bytes()).await.unwrap();
        let mut answer = [0; 6];
        asked.read_exact(&mut answer).await.unwrap();
        let again = format!("\nSorry, try again.\n{PROMPT}");
        err_in.write_all(again.as_bytes()).await.unwrap();
        err_in
    });
    let mut said = Said::default();
    let waited = until_success(
        (&mut stdout, &mut stderr, &mut stdin),
        Some((PROMPT, "wrong")),
        SUCCESS,
        &mut said,
    )
    .await;
    let _open = sudo.await.unwrap();
    assert_eq!(waited, Waited::PromptedTwice);
    assert!(
        said.message(
            "Duplicate become password prompt encountered",
            true,
            Some("wrong")
        )
        .starts_with("Duplicate become password prompt encountered waiting for become success.\n")
    );

    let mut stdout: &[u8] = b"no success here\n";
    let mut stderr: &[u8] = b"err";
    let (mut stdin, _asked) = duplex(4096);
    let mut said = Said::default();
    let waited = until_success(
        (&mut stdout, &mut stderr, &mut stdin),
        None,
        SUCCESS,
        &mut said,
    )
    .await;
    assert_eq!(waited, Waited::Ended);
    assert_eq!(
        said.message("Premature end of stream", true, None),
        "Premature end of stream waiting for become success or become password prompt.\n\
         >>> Standard Output\nno success here\n\n>>> Standard Error\nerr"
    );
}

#[test]
fn what_a_stripped_link_keeps_is_what_stderr_said_behind_the_prompt() {
    let said = || Said {
        stdout: format!("stdout noise\n{SUCCESS}\n").into_bytes(),
        stderr: format!("stderr noise\n{PROMPT}\nlater\n").into_bytes(),
        answered: None,
    };
    assert_eq!(
        said().preamble(true, Some(PROMPT)),
        Some((said().stdout, said().stderr))
    );
    assert_eq!(
        said().preamble(false, Some(PROMPT)),
        Some((Vec::new(), b"later\n".to_vec()))
    );
    let quiet = Said {
        stderr: format!("stderr noise\n{PROMPT}\n").into_bytes(),
        ..Said::default()
    };
    assert_eq!(quiet.preamble(false, Some(PROMPT)), None);
    let unprompted = Said {
        stderr: b"stderr noise\n".to_vec(),
        ..Said::default()
    };
    assert_eq!(
        unprompted.preamble(false, None),
        Some((Vec::new(), b"stderr noise\n".to_vec()))
    );
}
