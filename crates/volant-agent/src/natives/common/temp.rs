// SPDX-License-Identifier: GPL-3.0-or-later

//! The temporary files a native makes on its way to a destination.

use std::fs;
use std::io;
use std::os::unix::fs::OpenOptionsExt;

/// A file created as `tempfile.mkstemp` creates one: `0600`, a name nobody else has.
pub(crate) fn mkstemp(dir: &str, prefix: &str, suffix: &str) -> io::Result<(String, fs::File)> {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    for attempt in 0..100_u32 {
        let name = format!(
            "{dir}/{prefix}{:08x}{suffix}",
            seed ^ std::process::id().rotate_left(16) ^ attempt.wrapping_mul(0x9e37_79b9)
        );
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&name)
        {
            Ok(file) => return Ok((name, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// A temporary file of the native's, gone when dropped unless it was moved into place.
pub(crate) struct Temp(pub(crate) String);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
