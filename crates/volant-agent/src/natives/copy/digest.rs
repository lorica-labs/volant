// SPDX-License-Identifier: GPL-3.0-or-later

//! The sums of the source and of `dest`, read in blocks.

use std::fs;
use std::io::Read as _;

pub(super) use volant_protocol::encoding::Md5;

use super::Stop;
use crate::natives::common::check;
use crate::natives::runtime::Clock;

/// `module.sha1(path)` and `module.md5(path)`, read once.
///
/// The deadline and the cancel are looked at every 16 blocks (1 MiB), as the Python module would
/// be killed at the task's `timeout` in the middle of a large file.
pub(super) fn digests(path: &str, clock: Clock) -> Result<(String, String), Stop> {
    let mut md5 = Md5::new();
    let sha1 = read_blocks(path, clock, |block| md5.update(block))?;
    Ok((sha1, md5.hex()))
}

pub(super) fn sha1_of(path: &str, clock: Clock) -> Result<String, Stop> {
    read_blocks(path, clock, |_| {})
}

/// The SHA-1 of the file at `path`, each block also given to `each`.
fn read_blocks(path: &str, clock: Clock, mut each: impl FnMut(&[u8])) -> Result<String, Stop> {
    let mut file = fs::File::open(path).map_err(|err| format!("reading {path}: {err}"))?;
    let mut sha1 = sha1_smol::Sha1::new();
    let mut block = vec![0; 64 * 1024];
    for round in 0_u64.. {
        if round % 16 == 0 {
            check(clock)?;
        }
        match file.read(&mut block) {
            Ok(0) => break,
            Ok(n) => {
                sha1.update(&block[..n]);
                each(&block[..n]);
            }
            Err(err) => return Err(format!("reading {path}: {err}").into()),
        }
    }
    Ok(sha1.digest().to_string())
}
