// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// A reader that panics says so on the channel rather than dropping its sender, which the batch
/// would read as a cancel nobody sent.
#[test]
fn a_panicking_stdin_reader_reports_an_error() {
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || guard_reader(&tx, |_| panic!("reader bug")));
    let _ = reader.join();
    match rx.recv() {
        Ok(Err(err)) => assert_eq!(err.to_string(), "the agent's stdin reader panicked"),
        Ok(Ok(_)) => panic!("a message instead of the error"),
        Err(_) => panic!("the reader ended without a word"),
    }
}

/// Nobody taking the messages stops the reading of the input, so a file's pieces wait in the
/// pipe, not in the agent.
#[test]
fn pieces_nobody_takes_stay_in_the_pipe() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts the bytes taken from the input.
    struct Counting(io::Cursor<Vec<u8>>, Arc<AtomicUsize>);
    impl io::Read for Counting {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n, Ordering::SeqCst);
            Ok(n)
        }
    }

    let piece = vec![7u8; 1 << 20];
    let mut input = Vec::new();
    for n in 0..32 {
        let part = ToAgent::PutBlobPart {
            hash: "h".into(),
            offset: n << 20,
            len: 1 << 20,
            total: 32 << 20,
        };
        write_frame(&mut input, &serde_json::to_vec(&part).unwrap()).unwrap();
        write_frame(&mut input, &piece).unwrap();
    }
    let taken = Arc::new(AtomicUsize::new(0));
    let counting = Counting(io::Cursor::new(input), Arc::clone(&taken));
    let rx = read_ahead(move || Box::new(BufReader::new(counting)));
    thread::sleep(std::time::Duration::from_millis(300));
    let held = taken.load(Ordering::SeqCst);
    assert!(held < 4 << 20, "{held} bytes read with nobody taking them");
    assert_eq!(rx.iter().count(), 32);
}

/// A host without procfs still answers the probe with the hash of the file it was started from,
/// rather than failing it and leaving the host unreachable over an agent that runs.
#[test]
fn without_procfs_the_hash_is_of_the_absolute_path_the_agent_was_started_by() {
    let dir = std::env::temp_dir().join(format!("volant-self-hash-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("volant-agent");
    std::fs::write(&file, b"the agent's own bytes").unwrap();
    let hash = hash_of_self(&dir.join("no-proc-exe"), Some(file.into_os_string()));
    assert_eq!(
        hash.unwrap(),
        blake3::hash(b"the agent's own bytes").to_hex().to_string()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
fn open_file_limit() -> libc::rlimit {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes into the struct it is given, which lives for the call.
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
        0
    );
    limit
}

/// The agent sets the soft limit it is given, never above the hard limit, and leaves it alone
/// for a value that does not parse. Nothing in front of the agent does it, so the agent starts
/// where there is no shell.
#[cfg(unix)]
#[test]
fn the_agent_sets_the_open_file_limit_it_is_given() {
    let before = open_file_limit();
    assert!(
        before.rlim_max > 300,
        "this test needs a hard limit above 300, found {}",
        before.rlim_max
    );
    set_open_file_limit("300");
    assert_eq!(open_file_limit().rlim_cur, 300);
    set_open_file_limit("not a number");
    assert_eq!(open_file_limit().rlim_cur, 300);
    if before.rlim_max != libc::RLIM_INFINITY {
        set_open_file_limit(&(before.rlim_max + 1).to_string());
        assert_eq!(open_file_limit().rlim_cur, before.rlim_max);
    }
    // SAFETY: the struct is only read, and lives for the whole call.
    unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &before) };
}
