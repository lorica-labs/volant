// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

fn words(command: &Command) -> Vec<String> {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|word| word.to_string_lossy().into_owned())
        .collect()
}

fn env(command: &Command) -> Vec<(String, String)> {
    command
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.map_or_else(String::new, |v| v.to_string_lossy().into_owned()),
            )
        })
        .collect()
}

#[test]
fn a_command_names_its_distribution_directory_and_variables() {
    let command = command(
        Some("Ubuntu-22.04"),
        Some(Path::new(r"C:\Users\me\play book")),
        "/bin/sh",
        &["-c", "echo $GREETING"],
        &[("GREETING", "hi")],
    );
    assert_eq!(
        words(&command),
        [
            "wsl.exe",
            "-d",
            "Ubuntu-22.04",
            "--cd",
            "/mnt/c/Users/me/play book",
            "-e",
            "/bin/sh",
            "-c",
            "echo $GREETING"
        ]
    );
    let env = env(&command);
    assert!(
        env.contains(&("WSLENV".into(), "GREETING".into())),
        "{env:?}"
    );
    assert!(env.contains(&("GREETING".into(), "hi".into())), "{env:?}");
    assert!(env.contains(&("WSL_UTF8".into(), "1".into())), "{env:?}");
}

#[test]
fn with_no_distribution_named_wsl_picks_its_default() {
    assert_eq!(exec_prefix(None, None), ["wsl.exe", "-e"]);
    let command = command(None, None, "true", &[], &[]);
    assert_eq!(words(&command), ["wsl.exe", "-e", "true"]);
    assert!(env(&command).contains(&("WSLENV".into(), String::new())));
}

#[test]
fn windows_paths_translate_by_the_rules_of_wsl() {
    for (windows, linux) in [
        (r"C:\Users\me\play", "/mnt/c/Users/me/play"),
        (r"D:\", "/mnt/d/"),
        ("E:", "/mnt/e"),
        (
            r"C:\Program Files\é ü\x.yml",
            "/mnt/c/Program Files/é ü/x.yml",
        ),
        (r"\\?\C:\work", "/mnt/c/work"),
        (r"\\wsl$\Ubuntu\home\me\x", "/home/me/x"),
        (r"\\wsl.localhost\Debian\etc", "/etc"),
        (r"\\?\UNC\wsl.localhost\Debian\tmp\a b", "/tmp/a b"),
        ("/home/me/already", "/home/me/already"),
    ] {
        assert_eq!(linux_path(windows).as_deref(), Some(linux), "{windows}");
    }
    for no_rule in [r"\\server\share\x", "relative\\x", "C:relative", r"\\wsl$\"] {
        assert_eq!(linux_path(no_rule), None, "{no_rule}");
    }
}

#[test]
fn linux_paths_are_written_the_windows_way_for_display() {
    assert_eq!(windows_path("/mnt/c/Users/me", None), r"C:\Users\me");
    assert_eq!(windows_path("/mnt/d", None), r"D:\");
    assert_eq!(
        windows_path("/home/me/x y", Some("Ubuntu")),
        r"\\wsl.localhost\Ubuntu\home\me\x y"
    );
    assert_eq!(windows_path("/home/me", None), "/home/me");
    assert_eq!(windows_path("/mnt/data/x", None), "/mnt/data/x");
}

#[test]
fn a_file_is_a_program_when_it_starts_with_an_interpreter_line() {
    let dir = crate::testing::scratch();
    let script = dir.path().join("pass.sh");
    let data = dir.path().join("pass.txt");
    let empty = dir.path().join("empty");
    std::fs::write(&script, "#!/bin/sh\necho secret\n").unwrap();
    std::fs::write(&data, "secret\n").unwrap();
    std::fs::write(&empty, "#").unwrap();
    assert!(starts_with_interpreter(&script));
    assert!(!starts_with_interpreter(&data));
    assert!(!starts_with_interpreter(&empty));
    assert!(!starts_with_interpreter(&dir.path().join("missing")));
}

#[test]
fn wsl_refusals_say_how_to_fix_them_in_any_language() {
    let none = refusal(
        "Windows Subsystem for Linux has no installed distributions.\nError code: Wsl/WSL_E_DEFAULT_DISTRO_NOT_FOUND\n",
    )
    .unwrap();
    assert!(none.contains("wsl --install"), "{none}");
    let named = refusal(
        "Il n\u{2019}existe aucune distribution avec le nom fourni.\r\nCode d'erreur : Wsl/Service/WSL_E_DISTRO_NOT_FOUND\r\n",
    )
    .unwrap();
    assert!(named.contains("VOLANT_WSL_DISTRO"), "{named}");
    let other = refusal("Something failed.\nError code: Wsl/Service/E_FAIL\n").unwrap();
    assert!(
        other.ends_with("Something failed. Error code: Wsl/Service/E_FAIL"),
        "{other}"
    );
    assert_eq!(refusal("cat: x: No such file or directory\n"), None);
}

/// 64 MiB through `cat` in the distribution come back byte for byte, every byte value included.
#[cfg(windows)]
#[test]
#[ignore = "needs WSL with a distribution"]
fn sixty_four_mebibytes_round_trip_through_wsl() {
    use std::io::Write as _;
    let sent: Vec<u8> = (0..64 * 1024 * 1024)
        .map(|i: u32| (i % 256) as u8)
        .collect();
    let mut child = shell("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let feeder = {
        let sent = sent.clone();
        std::thread::spawn(move || stdin.write_all(&sent))
    };
    let out = child.wait_with_output().unwrap();
    feeder.join().unwrap().unwrap();
    assert!(out.status.success());
    assert!(out.stdout == sent, "{} bytes came back", out.stdout.len());
}
