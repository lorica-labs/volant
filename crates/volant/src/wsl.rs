// SPDX-License-Identifier: GPL-3.0-or-later
//! The launcher of the Linux programs a Windows controller needs. ansible-core has no Windows
//! controller, so what a playbook runs on the controller (`lookup('pipe')`, an inventory script,
//! a password script) and the agent behind `connection: local` run in a WSL distribution. This
//! module is the one place that starts `wsl.exe`; on Unix the same calls run the program here.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Mutex;

/// `wsl_distro` in the `[volant]` section of `ansible.cfg`, kept when the configuration loads.
static CONFIGURED: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn set_configured_distro(distro: Option<String>) {
    *CONFIGURED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = distro;
}

/// The distribution the controller's Linux programs run in: `VOLANT_WSL_DISTRO`, then
/// `wsl_distro` in `[volant]`, else none named, which is the one WSL marks as default.
pub fn distro() -> Option<String> {
    std::env::var("VOLANT_WSL_DISTRO")
        .ok()
        .filter(|d| !d.is_empty())
        .or_else(|| {
            CONFIGURED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        })
}

/// The command line that runs a program in the distribution, up to the program:
/// `wsl.exe -d <distro> --cd <dir> -e`. `-e` runs the program itself, with no login shell.
pub fn exec_prefix(distro: Option<&str>, dir: Option<&str>) -> Vec<String> {
    let mut argv = vec!["wsl.exe".to_string()];
    if let Some(distro) = distro {
        argv.extend(["-d".to_string(), distro.to_string()]);
    }
    if let Some(dir) = dir {
        argv.extend(["--cd".to_string(), dir.to_string()]);
    }
    argv.push("-e".to_string());
    argv
}

/// The environment `wsl.exe` itself is given: its own messages in UTF-8 rather than UTF-16, and
/// `WSLENV` naming exactly the variables that reach the program, so nothing else does.
pub fn launcher_env(names: &[&str]) -> Vec<(String, String)> {
    vec![
        ("WSL_UTF8".to_string(), "1".to_string()),
        ("WSLENV".to_string(), names.join(":")),
    ]
}

#[cfg(test)]
thread_local! {
    /// The commands [`command`] built on this thread: each is one start of `wsl.exe`.
    pub(crate) static STARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `program args` in the distribution, in `dir` (a Windows path, translated), with `env` set
/// for the program and nothing else of the controller's environment.
pub fn command(
    distro: Option<&str>,
    dir: Option<&Path>,
    program: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> Command {
    let dir = dir.and_then(|dir| linux_path(&dir.to_string_lossy()));
    let argv = exec_prefix(distro, dir.as_deref());
    let names: Vec<&str> = env.iter().map(|(name, _)| *name).collect();
    #[cfg(test)]
    STARTS.with(|starts| starts.set(starts.get() + 1));
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .arg(program)
        .args(args)
        .envs(launcher_env(&names))
        .envs(env.iter().copied());
    command
}

/// `sh -c script`: here on Unix, in the distribution on Windows, from the current directory.
pub fn shell(script: &str) -> Command {
    if cfg!(windows) {
        let dir = std::env::current_dir().ok();
        command(
            distro().as_deref(),
            dir.as_deref(),
            "/bin/sh",
            &["-c", script],
            &[],
        )
    } else {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }
}

/// The file at `path` run as a program: directly on Unix; on Windows in the distribution by its
/// translated path, so the script sees that path as its own and the kernel there reads its `#!`
/// line.
pub fn program(path: &Path, args: &[&str]) -> Command {
    if cfg!(windows) {
        let dir = std::env::current_dir().ok();
        let linux = translate(path).unwrap_or_else(|| path.to_string_lossy().into_owned());
        command(distro().as_deref(), dir.as_deref(), &linux, args, &[])
    } else {
        let mut command = Command::new(path);
        command.args(args);
        command
    }
}

/// Whether a file on Windows is a program rather than data. No mode bit says so there, and WSL
/// shows every file under `/mnt/<drive>` as executable, so a file is run when it starts with an
/// interpreter line (`#!`) and read otherwise.
pub fn starts_with_interpreter(path: &Path) -> bool {
    use std::io::Read as _;
    let mut start = [0u8; 2];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut start))
        .is_ok_and(|()| &start == b"#!")
}

/// `command`'s output. On Windows a missing WSL, a missing distribution or one that cannot start
/// is an error that says so, names `feature` as what needed it, and says how to fix it.
pub fn output(command: &mut Command, feature: &str) -> std::io::Result<Output> {
    let out = command.output();
    if !cfg!(windows) {
        return out;
    }
    match out {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(unavailable(
            feature,
            "WSL is not installed. Install it with `wsl --install`",
        )),
        Ok(out) if !out.status.success() => {
            let said = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            match refusal(&said) {
                Some(why) => Err(unavailable(feature, &why)),
                None => Ok(out),
            }
        }
        other => other,
    }
}

fn unavailable(feature: &str, why: &str) -> std::io::Error {
    std::io::Error::other(format!(
        "{feature} runs in WSL on a Windows controller: {why}"
    ))
}

/// What `wsl.exe` itself said when it could not start a program, in words with a fix; `None`
/// when the words are the program's own. `wsl.exe` writes its messages in the language of
/// Windows, so they are told apart by the error code it prints under them.
pub fn refusal(said: &str) -> Option<String> {
    if said.contains("WSL_E_DEFAULT_DISTRO_NOT_FOUND") {
        return Some("WSL has no Linux distribution. Install one with `wsl --install`".to_string());
    }
    if said.contains("WSL_E_DISTRO_NOT_FOUND") {
        return Some(format!(
            "WSL has no distribution named '{}'. List them with `wsl -l -v`, and set \
             VOLANT_WSL_DISTRO or `wsl_distro` in the [volant] section of ansible.cfg to one",
            distro().unwrap_or_default()
        ));
    }
    if said.contains("Wsl/") {
        let lines: Vec<&str> = said
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        return Some(format!(
            "the WSL distribution could not start: {}",
            lines.join(" ")
        ));
    }
    None
}

/// `path` as the distribution sees it, by WSL's rules: `C:\Users\me` is `/mnt/c/Users/me`, a
/// path under `\\wsl$\<distro>` or `\\wsl.localhost\<distro>` is the Linux path inside, and a
/// path already in Linux form stays as it is. `None` when no rule applies.
pub fn linux_path(path: &str) -> Option<String> {
    let path = path.strip_prefix(r"\\?\UNC\").map_or_else(
        || path.strip_prefix(r"\\?\").unwrap_or(path).to_string(),
        |rest| format!(r"\\{rest}"),
    );
    if path.starts_with('/') {
        return Some(path);
    }
    let slashed = |rest: &str| rest.replace('\\', "/");
    if let Some(unc) = path.strip_prefix(r"\\").or_else(|| path.strip_prefix("//")) {
        let mut parts = unc.splitn(3, ['\\', '/']);
        let server = parts.next()?;
        if !server.eq_ignore_ascii_case("wsl$") && !server.eq_ignore_ascii_case("wsl.localhost") {
            return None;
        }
        let _distro = parts.next().filter(|d| !d.is_empty())?;
        return Some(format!("/{}", slashed(parts.next().unwrap_or(""))));
    }
    let mut chars = path.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str().strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(['\\', '/'])) {
        return None;
    }
    Some(format!(
        "/mnt/{}{}",
        drive.to_ascii_lowercase(),
        slashed(rest)
    ))
}

/// [`linux_path`], else what `wslpath -u` answers for the path, asked once.
pub fn translate(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    linux_path(&text).or_else(|| {
        let out = command(distro().as_deref(), None, "wslpath", &["-u", &text], &[])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())?;
        let answer = String::from_utf8(out.stdout).ok()?;
        Some(answer.trim_end_matches(['\r', '\n']).to_string()).filter(|a| !a.is_empty())
    })
}

/// A Linux path of the distribution written the Windows way, for display: `/mnt/c/work` is
/// `C:\work`, and a path in the distribution's own file system is under
/// `\\wsl.localhost\<distro>`. A path stays in Linux form when no distribution is named.
pub fn windows_path(linux: &str, distro: Option<&str>) -> String {
    let backslashed = |rest: &str| rest.replace('/', "\\");
    if let Some(rest) = linux.strip_prefix("/mnt/") {
        let mut chars = rest.chars();
        if let Some(drive) = chars.next().filter(char::is_ascii_alphabetic)
            && (chars.as_str().is_empty() || chars.as_str().starts_with('/'))
        {
            let rest = backslashed(chars.as_str());
            let rest = if rest.is_empty() {
                "\\".to_string()
            } else {
                rest
            };
            return format!("{}:{rest}", drive.to_ascii_uppercase());
        }
    }
    match (distro, linux.strip_prefix('/')) {
        (Some(distro), Some(rest)) => {
            format!(r"\\wsl.localhost\{distro}\{}", backslashed(rest))
        }
        _ => linux.to_string(),
    }
}

#[cfg(test)]
mod tests;
