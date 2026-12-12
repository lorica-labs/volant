// SPDX-License-Identifier: GPL-3.0-or-later
use std::os::windows::io::AsRawHandle as _;
use std::os::windows::process::CommandExt as _;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, GetConsoleMode, GetConsoleScreenBufferInfo, INPUT_RECORD,
    KEY_EVENT, ReadConsoleOutputCharacterW, STD_INPUT_HANDLE, SetStdHandle, WriteConsoleInputW,
};

use super::hidden_line;

const CHILD: &str = "VOLANT_TEST_HIDDEN_CONSOLE";

/// Typed into a console of its own, a password is read whole, never shows on the screen, and the
/// console's mode is what it was; a Ctrl-C ends the read with the mode put back too.
#[test]
fn a_hidden_line_never_shows_on_the_console() {
    if std::env::var_os(CHILD).is_some() {
        in_own_console();
        return;
    }
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "prompt::windows::tests::a_hidden_line_never_shows_on_the_console",
        ])
        .arg("--nocapture")
        .env(CHILD, "1")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

fn in_own_console() {
    let input = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONIN$")
        .unwrap();
    let screen = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
        .unwrap();
    let handle = input.as_raw_handle();
    let mut before = 0;
    // SAFETY: the handles are the open console's; `before` outlives the calls.
    unsafe {
        assert_ne!(SetStdHandle(STD_INPUT_HANDLE, handle), 0);
        assert_ne!(GetConsoleMode(handle, &mut before), 0);
    }
    let mode = || {
        let mut now = 0;
        // SAFETY: as above.
        unsafe { GetConsoleMode(handle, &mut now) };
        now
    };

    type_keys(handle, "s3cr\u{e9}tx\u{8}\r");
    assert_eq!(
        hidden_line("Password: ").unwrap(),
        Some("s3cr\u{e9}t".as_bytes().to_vec())
    );
    assert_eq!(mode(), before);
    let shown = screen_text(screen.as_raw_handle());
    assert!(shown.contains("Password: "), "{shown}");
    assert!(!shown.contains("s3cr"), "{shown}");

    type_keys(handle, "ab\u{3}");
    let err = hidden_line("Again: ").unwrap_err().to_string();
    assert!(err.contains("interrupted"), "{err}");
    assert_eq!(mode(), before);
    assert!(!screen_text(screen.as_raw_handle()).contains("ab"));
}

/// `text` put in the console's input as key presses.
fn type_keys(handle: std::os::windows::io::RawHandle, text: &str) {
    let records: Vec<INPUT_RECORD> = text
        .encode_utf16()
        .map(|unit| {
            // SAFETY: an all-zero record is valid; the key fields are set below.
            let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
            record.EventType = KEY_EVENT as u16;
            record.Event.KeyEvent.bKeyDown = 1;
            record.Event.KeyEvent.wRepeatCount = 1;
            record.Event.KeyEvent.uChar.UnicodeChar = unit;
            record
        })
        .collect();
    let mut written = 0;
    // SAFETY: `records` and `written` outlive the call.
    let ok =
        unsafe { WriteConsoleInputW(handle, records.as_ptr(), records.len() as u32, &mut written) };
    assert!(ok != 0 && written as usize == records.len());
}

/// What the console's screen shows, row after row.
fn screen_text(handle: std::os::windows::io::RawHandle) -> String {
    // SAFETY: an all-zero info is valid and is filled by the call; `cells` outlives the read.
    unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        assert_ne!(GetConsoleScreenBufferInfo(handle, &mut info), 0);
        let size = (info.dwSize.X as u32) * (info.dwCursorPosition.Y as u32 + 1);
        let mut cells = vec![0u16; size as usize];
        let mut read = 0;
        let origin = windows_sys::Win32::System::Console::COORD { X: 0, Y: 0 };
        ReadConsoleOutputCharacterW(handle, cells.as_mut_ptr(), size, origin, &mut read);
        String::from_utf16_lossy(&cells[..read as usize])
    }
}
