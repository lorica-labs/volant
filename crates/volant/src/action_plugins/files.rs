// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a task's controller file is found, and how its bytes travel to the host.

use std::path::{Component, Path, PathBuf};

use crate::value::TaskResult;
use crate::value::Value;
use volant_protocol::encoding::{sha1_hex, sha1_hex_of};

use std::collections::BTreeSet;

use std::sync::Arc;

use super::copy::CopyOf;
use super::{BlobBody, FileBlob};
use crate::compile::Origin;
use crate::config::HostNamedPaths;
use crate::executor::as_bool_value;

/// Where the reference looks for a task's local file, in its order.
///
/// Measured on ansible-core 2.19.12 from its "Searched in" list: `<role>/<subdir>/`, `<role>/`,
/// `<parent role>/<subdir>/`, `<parent role>/` for each role the role is a dependency of,
/// `<role>/tasks/<subdir>/`, `<role>/tasks/`, `<playbook>/<subdir>/`, `<playbook>/`. The task's
/// own directory stands where `<role>/tasks/` is, so a task outside a role searches its own
/// directory and the playbook's, which for a task written in the playbook is the same one twice,
/// as the reference lists it. A name that already starts with `<subdir>/` is not looked for
/// under `<subdir>/` again, and an absolute one is taken as it is.
pub(crate) fn search_paths(
    origin: &Origin,
    playbook_dir: &Path,
    subdir: &str,
    name: &str,
) -> Vec<PathBuf> {
    let named = Path::new(name);
    if crate::dirs::is_absolute(named) {
        return vec![named.to_path_buf()];
    }
    let under = name.split('/').next() != Some(subdir);
    let mut out = Vec::new();
    for base in origin.search_dirs().chain([playbook_dir]) {
        if under {
            out.push(base.join(subdir).join(name));
        }
        out.push(base.join(name));
    }
    out
}

/// The reference's refusal when none of the [`search_paths`] is there (`AnsibleFileNotFound`). An
/// absolute name is not searched for, so the list is left out. Since ansible-core 2.22 the hint
/// about `remote_src` is the error's help, [`NOT_FOUND_HELP`], not part of its message.
pub(crate) fn not_found(name: &str, searched: &[PathBuf]) -> String {
    if crate::dirs::is_absolute(Path::new(name)) {
        return format!("Could not find or access '{name}' on the Ansible Controller.");
    }
    let searched: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
    format!(
        "Could not find or access '{name}'\nSearched in:\n\t{} on the Ansible Controller.",
        searched.join("\n\t")
    )
}

/// The help the reference prints under a [`not_found`] error, when it shows its chain.
pub(crate) const NOT_FOUND_HELP: &str = crate::playbook::REMOTE_SRC_HELP;

/// What `host_named_paths` says about a controller source `name` that `untrusted` lists `arg`
/// as named by a managed host, made before the file is read. Where the text of the name decides,
/// nothing is looked up: an answer of "not found" would tell a host which paths exist.
///
/// Measured on ansible-core 2.19.12, the reference sends whatever controller file a registered
/// value or a gathered fact names, `~/.ssh` included, so a host that controls a command's output
/// can have any file the operator can read sent to it. `Allow` does the same. `Refuse` refuses
/// every such name. `Contained` accepts a name that stays inside the `files` or `templates`
/// directory of the role, the roles it is a dependency of, the task's own directory or the
/// playbook, which are the directories [`search_paths`] looks in, and nothing else in those
/// trees:
///
/// - A name that starts with `~` is refused. The reference's own plugins expand `~` and `~user`
///   to a home directory before they look, so the text would not mean what it says.
/// - A name with a `..` component is refused, even one that folds back inside: the file system
///   follows a link before it folds, so the folded path is not the one that is opened.
/// - An absolute name must lie under one of those directories, and may not hold a `$`, which the
///   reference expands in an absolute name.
/// - A relative name is joined to the search directories. The first file that exists is the one
///   read, and it must lie under one of those directories: `secret.yml` beside the playbook is
///   outside `files`, so it is refused when it exists there.
///
/// The check reads the text of the path. A link that the author put inside those directories is
/// the author's own file and is followed.
pub(crate) fn check_host_named(
    mode: HostNamedPaths,
    untrusted: &BTreeSet<String>,
    arg: &str,
    name: &str,
    subdir: &str,
    origin: &Origin,
    playbook_dir: &Path,
) -> Result<(), String> {
    if !untrusted.contains(arg) {
        return Ok(());
    }
    match mode {
        HostNamedPaths::Allow => Ok(()),
        HostNamedPaths::Refuse => Err(format!(
            "the '{arg}' of this task was named by a managed host, and a controller file a host chose is never sent"
        )),
        HostNamedPaths::Contained => {
            if inside_task_directories(origin, playbook_dir, subdir, name) {
                Ok(())
            } else {
                Err(contained_refusal(arg, name))
            }
        }
    }
}

/// The refusal of the `contained` mode for the argument `arg` named `name`.
pub(crate) fn contained_refusal(arg: &str, name: &str) -> String {
    format!(
        "the '{arg}' of this task was named by a managed host, and '{name}' is not inside the files or templates directories of the playbook or the role (host_named_paths = contained)"
    )
}

/// A value as ansible-core's `boolean(value, strict=False)` reads it: `y`, `yes`, `on`, `1`,
/// `true` and `t` in any case and with spaces around, the numbers 1 and 1.0, and `true` are
/// true; everything else, `no`, `n`, `0`, `1.0` as text and `2` included, is false.
pub(crate) fn ansible_bool(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::String(text) => matches!(
            text.trim().to_lowercase().as_str(),
            "y" | "yes" | "on" | "1" | "true" | "t"
        ),
        Value::Number(number) => number.as_f64() == Some(1.0),
        _ => false,
    }
}

/// Whether the file `name` stands for lies under the `files` or `templates` directory of a
/// directory [`search_paths`] looks in.
fn inside_task_directories(origin: &Origin, playbook_dir: &Path, subdir: &str, name: &str) -> bool {
    let named = Path::new(name);
    if name.starts_with('~') || named.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    let roots: Vec<PathBuf> = origin
        .search_dirs()
        .chain([playbook_dir])
        .flat_map(|base| [base.join("files"), base.join("templates")])
        .collect();
    let under = |path: &Path| roots.iter().any(|root| path.starts_with(root));
    if crate::dirs::is_absolute(named) {
        return !name.contains('$') && under(named);
    }
    search_paths(origin, playbook_dir, subdir, name)
        .iter()
        .find(|path| path.exists())
        .is_none_or(|path| under(path))
}

/// Past this many bytes a controller file stays on disk: hashed and sent a piece at a time
/// rather than read whole, so the memory of a transfer does not grow with the file.
pub(crate) const ON_DISK_LEN: u64 = 16 * 1024 * 1024;

/// What a task sends to the host: bytes in hand, or a controller file read as it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Payload {
    Bytes(Vec<u8>),
    Disk(PathBuf),
}

impl Payload {
    /// The controller file at `path`, read whole up to [`ON_DISK_LEN`] and left on disk past it.
    /// A vaulted file is read whole whatever its length, for its caller to decrypt.
    pub(crate) fn read(path: &Path) -> std::io::Result<Payload> {
        use std::io::Read;
        let len = std::fs::metadata(path)?.len();
        if len > ON_DISK_LEN {
            let mut head = Vec::new();
            std::fs::File::open(path)?.take(64).read_to_end(&mut head)?;
            if !crate::vault::is_encrypted(&head) {
                return Ok(Payload::Disk(path.to_path_buf()));
            }
        }
        std::fs::read(path).map(Payload::Bytes)
    }

    /// The SHA-1 of the bytes, the sum the host's `stat` reports.
    pub(crate) fn sha1(&self) -> std::io::Result<String> {
        match self {
            Payload::Bytes(bytes) => Ok(sha1_hex(bytes)),
            Payload::Disk(path) => sha1_hex_of(std::fs::File::open(path)?),
        }
    }

    /// The bytes as a blob, named by their blake3 as the union is: the agent refuses a blob
    /// whose bytes hash to anything else, a file that changed after it was hashed included.
    pub(crate) fn blob(self) -> std::io::Result<FileBlob> {
        Ok(match self {
            Payload::Bytes(bytes) => FileBlob {
                hash: blake3::hash(&bytes).to_hex().to_string(),
                body: BlobBody::Bytes(Arc::new(bytes)),
            },
            Payload::Disk(path) => {
                let mut hasher = blake3::Hasher::new();
                hasher.update_reader(std::fs::File::open(&path)?)?;
                FileBlob {
                    hash: hasher.finalize().to_hex().to_string(),
                    body: BlobBody::Disk(path),
                }
            }
        })
    }
}

/// `mode: preserve` read off a controller file, as the reference writes it: `0%03o`.
#[cfg(unix)]
pub(crate) fn local_mode(path: &Path) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .map_err(|err| format!("could not read the mode of {}: {err}", path.display()))?
        .permissions()
        .mode();
    Ok(format!("0{:03o}", mode & 0o7777))
}

#[cfg(not(unix))]
pub(crate) fn local_mode(path: &Path) -> Result<String, String> {
    Err(format!(
        "mode: preserve reads a unix mode, and {} has none on this controller",
        path.display()
    ))
}

#[cfg(test)]
mod tests;

/// Decrypts the controller source `found` in place. The failure is the one ansible-core 2.22.1
/// gives `action` for a file no vault secret opens.
pub(crate) fn open_vaulted(
    bytes: &mut Vec<u8>,
    found: &Path,
    action: &str,
) -> Result<(), TaskResult> {
    let secrets = crate::vault::run_secrets();
    let err = match crate::vault::decrypt(bytes, &secrets) {
        Ok(plain) => {
            *bytes = plain;
            return Ok(());
        }
        Err(err) => err,
    };
    // With no secret at all the loader says so itself, with the file and no cause.
    let unasked = secrets.is_empty();
    let why = if unasked {
        format!(
            "A vault password or secret must be specified to decrypt {}",
            found.display()
        )
    } else {
        crate::vault::sentence(&err.0)
    };
    // `script` hands the sentence back as its own, with no place for its cause.
    let script = action == "script";
    let mut failed = TaskResult::failed_with(if script {
        why.clone()
    } else {
        format!("Task failed: {why}")
    });
    failed.0.insert("changed".into(), Value::Bool(false));
    failed
        .0
        .insert(crate::executor::RAISED_KEY.into(), Value::Bool(true));
    // Without this a `msg` that says no `Task failed: ` is shown as a returned one.
    if script {
        let shown = Value::from(format!("Task failed: {why}"));
        failed.0.insert(crate::render::ERROR_KEY.into(), shown);
    }
    if script || !unasked {
        let at = crate::playbook::Origin {
            path: found.display().to_string().into(),
            line: 0,
            col: 0,
        };
        let cause = crate::render::cause(&why, (!script).then_some(&at), None);
        failed.0.insert(
            crate::render::CHAIN_KEY.into(),
            crate::value::json!([cause]),
        );
    }
    Err(failed)
}

/// [`open_vaulted`] of the source `copy` read, sent as plain text unless `decrypt: false` asks
/// for it as it is. A `content` names no `src` and stays as written.
pub(super) fn open_source(of: &mut CopyOf) -> Result<(), TaskResult> {
    let src = of.args.get("src").and_then(Value::as_str);
    let decrypt = of.args.get("decrypt").and_then(as_bool_value);
    if let (Some(found), Payload::Bytes(bytes)) = (src, &mut of.payload)
        && decrypt.unwrap_or(true)
        && crate::vault::is_encrypted(bytes)
    {
        open_vaulted(bytes, Path::new(found), "copy")?;
    }
    Ok(())
}

/// `.source` and the extension of `dest_file` as Python's `os.path.splitext` reads it, which the
/// reference names its temporary source with: leading dots begin no extension.
pub(super) fn source_name(dest_file: &str) -> String {
    let name = dest_file.rsplit('/').next().unwrap_or_default();
    let stem = name.trim_start_matches('.');
    let extension = stem.rfind('.').map_or("", |dot| &stem[dot..]);
    format!(".source{extension}")
}

pub(super) fn inside(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// How the reference's loader words a source file it cannot read.
const UNREADABLE: &str = "an error occurred while trying to read the file ";

/// Why the controller file `found` could not be read: the loader's sentence with Python's
/// `OSError` behind it, measured on ansible-core 2.22.1: the path is a text string there.
pub(super) fn unreadable(found: &Path, err: &std::io::Error) -> String {
    match err.raw_os_error() {
        Some(errno) => {
            let shown = found.display();
            let text = err.to_string();
            let reason = text.split(" (os error").next().unwrap_or(&text);
            format!("{UNREADABLE}'{shown}': [Errno {errno}] {reason}: '{shown}'")
        }
        None => format!("could not read src={}: {err}", found.display()),
    }
}

/// The failure of a source [`unreadable`] worded: raised by the plugin, so `Task failed: ` and
/// the sentence, `changed: false`, and no interpreter discovered.
pub(super) fn unreadable_failure(msg: &str) -> Option<TaskResult> {
    msg.starts_with(UNREADABLE).then(|| {
        let mut failed = TaskResult::failed_with(format!("Task failed: {msg}"));
        failed.0.insert("changed".into(), Value::Bool(false));
        failed
            .0
            .insert(crate::executor::RAISED_KEY.into(), Value::Bool(true));
        failed
    })
}
