// SPDX-License-Identifier: GPL-3.0-or-later
//! What crosses between the controller and a helper: the asks, the replies, the kinds of plugin and the errors.

use std::fmt;
use std::path::PathBuf;

use crate::value::{Value, json};

/// What an action plugin asks of the host while it runs, done by the controller over the host's
/// own link.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// Run a module the controller's way. `files` pairs an argument with the controller file it
    /// stages. `job` is the async limit of a module the plugin wraps as a job (`wrap_async`): the
    /// module starts as a job of the host and the reply is its first status.
    Module {
        name: String,
        args: Value,
        files: Vec<(String, PathBuf)>,
        job: Option<u64>,
    },
    /// `Connection.exec_command`: a command line, already wrapped in its shell.
    Command {
        cmd: String,
        stdin: Option<Vec<u8>>,
        sudoable: bool,
    },
    /// `Connection.put_file`: a controller file written at a path of the host.
    PutFile {
        local: PathBuf,
        remote: String,
        mode: Option<u32>,
    },
    /// `Connection.fetch_file`: a file of the host written at a controller path.
    FetchFile { remote: String, local: PathBuf },
    /// The action's temporary directory on the host.
    Tmp(TmpOp),
    /// The variables of another host, which `task_vars` leaves out until a plugin reads them.
    HostVar { host: String },
    /// A vaulted controller file the plugin reads, for which the controller holds the secrets.
    Vaulted { path: PathBuf },
}

/// What happens to an action's temporary directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TmpOp {
    /// Make one, as `remote_user` when the plugin names one; the reply is its path.
    Make {
        remote_user: Option<String>,
    },
    Remove {
        path: String,
    },
}

/// The controller's answer to an [`Ask`]. For a `Command` the value is `{rc, stdout, stderr}`,
/// for a `Module` its result, for `Tmp(Make)` the path, for a `HostVar` `{vars, trusted}` (the
/// variables, and whether the helper may render them) or `null` when there is no such host, and
/// for `Vaulted` the path of a decrypted copy, `null` when the run has no vault secret or `false`
/// when none of them opens the file.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Value(Value),
    Error(String),
}

impl Ask {
    pub(super) fn read(ask: &Value) -> Result<Ask, String> {
        let text = |key: &str| {
            ask.get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("{key} is not text"))
        };
        let maybe_text = |key: &str| match ask.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.to_string())),
            Some(_) => Err(format!("{key} is not text")),
        };
        Ok(match ask.get("op").and_then(Value::as_str) {
            Some("module") => Ask::Module {
                name: text("name")?,
                args: ask
                    .get("args")
                    .filter(|args| args.is_object())
                    .cloned()
                    .ok_or("the module arguments are not a mapping")?,
                files: match ask.get("files") {
                    None => Vec::new(),
                    Some(Value::Array(files)) => files
                        .iter()
                        .map(|pair| match pair.as_array().map(Vec::as_slice) {
                            Some([Value::String(arg), Value::String(path)]) => {
                                Ok((arg.to_string(), PathBuf::from(path.as_str())))
                            }
                            _ => Err("a staged file is not an argument and a path".to_string()),
                        })
                        .collect::<Result<_, _>>()?,
                    Some(_) => return Err("the staged files are not a list".into()),
                },
                job: match ask.get("job") {
                    None | Some(Value::Null) => None,
                    Some(limit) => Some(limit.as_u64().ok_or("the async limit is not a number")?),
                },
            },
            Some("command") => Ask::Command {
                cmd: text("cmd")?,
                stdin: maybe_text("in_data")?.map(String::into_bytes),
                sudoable: ask
                    .get("sudoable")
                    .and_then(Value::as_bool)
                    .ok_or("sudoable is not a boolean")?,
            },
            Some("put_file") => Ask::PutFile {
                local: crate::python::crossing::path_out(&text("local")?),
                remote: text("remote")?,
                mode: match ask.get("mode") {
                    None | Some(Value::Null) => None,
                    Some(mode) => Some(
                        mode.as_u64()
                            .and_then(|mode| u32::try_from(mode).ok())
                            .filter(|mode| *mode <= 0o7777)
                            .ok_or("the mode is not a file mode")?,
                    ),
                },
            },
            Some("fetch_file") => Ask::FetchFile {
                remote: text("remote")?,
                local: crate::python::crossing::path_out(&text("local")?),
            },
            Some("tmp") => Ask::Tmp(match ask.get("action").and_then(Value::as_str) {
                Some("make") => TmpOp::Make {
                    remote_user: maybe_text("remote_user")?,
                },
                Some("remove") => TmpOp::Remove {
                    path: text("path")?,
                },
                other => return Err(format!("the temporary directory action {other:?}")),
            }),
            Some("hostvar") => Ask::HostVar {
                host: text("host")?,
            },
            Some("vaulted") => Ask::Vaulted {
                path: crate::python::crossing::path_out(&text("path")?),
            },
            other => return Err(format!("the operation {other:?}")),
        })
    }
}

impl Reply {
    pub(super) fn to_json(&self) -> Value {
        match self {
            // Not `json!`, which serializes `value` again and refuses a `NaN` in it.
            Reply::Value(value) => Value::from(crate::value::Map::from_iter([(
                "value".to_string(),
                value.clone(),
            )])),
            Reply::Error(text) => json!({ "error": text }),
        }
    }
}

/// What a bridged call runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluginKind {
    Filter,
    Test,
    Lookup,
}

impl PluginKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            PluginKind::Filter => "filter",
            PluginKind::Test => "test",
            PluginKind::Lookup => "lookup",
        }
    }
}

/// Why a bridged call gave no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeError {
    /// The plugin ran and failed; the text is ansible-core's, `The filter plugin 'x' failed: …`.
    Plugin(String),
    /// ansible-core knows no plugin of that name; the text is its sentence.
    NotFound(String),
    /// The helper could not start; the text is why.
    Start(String),
    /// The helper died or broke the protocol.
    Helper(String),
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeError::Start(why) => write!(f, "the Python helper could not start: {why}"),
            BridgeError::Plugin(text) | BridgeError::NotFound(text) | BridgeError::Helper(text) => {
                f.write_str(text)
            }
        }
    }
}

impl std::error::Error for BridgeError {}

/// The blocks ansible-core prints for a plugin failure that has a cause of its own, by the
/// message the helper gave. The message is all a template error carries, and the blocks are
/// what the task's chain needs: the first is the plugin's sentence, the rest are its causes.
static CHAINS: std::sync::Mutex<Vec<(String, Vec<String>)>> = std::sync::Mutex::new(Vec::new());

/// Most failures kept; a run that raises more distinct messages than this forgets the oldest.
const CHAINS_KEPT: usize = 256;

pub(crate) fn remember_chain(message: &str, blocks: Vec<String>) {
    let mut kept = CHAINS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if kept.iter().any(|(text, _)| text == message) {
        return;
    }
    if kept.len() >= CHAINS_KEPT {
        kept.remove(0);
    }
    kept.push((message.to_string(), blocks));
}

/// `text`, a message that ends with the failure of a bridged plugin that has causes of its own, as
/// the sentence of its own block and the messages of the blocks of its causes. Any other text is
/// returned as it is.
pub(crate) fn split_failure(text: &str) -> (String, Vec<String>) {
    let kept = CHAINS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = kept
        .iter()
        .filter(|(message, _)| text.ends_with(message.as_str()))
        .max_by_key(|(message, _)| message.len());
    match found {
        Some((message, blocks)) => {
            let mut blocks = blocks.iter();
            let first = blocks.next().map_or("", String::as_str);
            let start = text.len() - message.len();
            (
                format!("{}{first}", &text[..start]),
                blocks.cloned().collect(),
            )
        }
        None => (text.to_string(), Vec::new()),
    }
}
