// SPDX-License-Identifier: GPL-3.0-or-later
//! The hidden prompt on a Windows console.

use anyhow::{anyhow, bail};

use super::visible_line;

/// Reads one line from the console with the echo off, as `getpass` reads it with `getwch`: the
/// prompt and the line break after the answer go to the console, and a standard input that is not
/// a console is read as it comes, the prompt on stderr. The console's mode is put back on every
/// way out: line input and Ctrl-C processing are off while the operator types, so a Ctrl-C comes
/// in as a key, ends the read with an error and leaves no process killed with the echo still off.
pub(crate) fn hidden_line(prompt: &str) -> anyhow::Result<Option<Vec<u8>>> {
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, GetConsoleMode, GetStdHandle,
        ReadConsoleW, STD_INPUT_HANDLE, SetConsoleMode,
    };
    struct Restore(windows_sys::Win32::Foundation::HANDLE, u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the handle is the console input the mode was read from.
            unsafe { SetConsoleMode(self.0, self.1) };
        }
    }
    // SAFETY: `GetStdHandle` only reads; `mode` outlives the call, which fails on a handle that
    // is not a console.
    let (input, mut mode) = (unsafe { GetStdHandle(STD_INPUT_HANDLE) }, 0);
    if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
        eprint!("{prompt}");
        return Ok(visible_line()?.map(String::into_bytes));
    }
    let raw = mode & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
    // SAFETY: as above; the guard puts the mode back.
    if unsafe { SetConsoleMode(input, raw) } == 0 {
        bail!("reading a hidden line: {}", std::io::Error::last_os_error());
    }
    let _restore = Restore(input, mode);
    to_console(prompt);
    let mut typed: Vec<u16> = Vec::new();
    loop {
        let (mut unit, mut read) = (0u16, 0u32);
        // SAFETY: one UTF-16 unit is read into `unit`, which outlives the call.
        let ok = unsafe {
            ReadConsoleW(
                input,
                (&raw mut unit).cast(),
                1,
                &mut read,
                std::ptr::null(),
            )
        };
        if ok == 0 {
            bail!("reading a hidden line: {}", std::io::Error::last_os_error());
        }
        match unit {
            _ if read == 0 => {}
            0x0d | 0x0a => break,
            0x03 => {
                to_console("\r\n");
                bail!("the prompt was interrupted");
            }
            0x1a if typed.is_empty() => {
                to_console("\r\n");
                return Ok(None);
            }
            0x08 => {
                if typed.pop().is_some_and(|u| (0xdc00..0xe000).contains(&u)) {
                    typed.pop();
                }
            }
            _ => typed.push(unit),
        }
    }
    to_console("\r\n");
    String::from_utf16(&typed)
        .map(|line| Some(line.into_bytes()))
        .map_err(|_| anyhow!("the answer is not UTF-16"))
}

/// `text` written to the console window, else to stderr.
fn to_console(text: &str) {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::System::Console::WriteConsoleW;
    let wide: Vec<u16> = text.encode_utf16().collect();
    let written = std::fs::OpenOptions::new()
        .write(true)
        .open("CONOUT$")
        .is_ok_and(|out| {
            let mut done = 0u32;
            // SAFETY: `wide` and `done` outlive the call; the handle is the open `CONOUT$`.
            unsafe {
                WriteConsoleW(
                    out.as_raw_handle(),
                    wide.as_ptr().cast(),
                    u32::try_from(wide.len()).unwrap_or(u32::MAX),
                    &mut done,
                    std::ptr::null(),
                ) != 0
            }
        });
    if !written {
        eprint!("{text}");
    }
}

#[cfg(test)]
mod tests;
