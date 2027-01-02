// SPDX-License-Identifier: GPL-3.0-or-later
//! The `[ERROR]:` and `fatal:` blocks: the error's cause chain, its message and the source excerpt.

use std::io::Write;
use std::sync::Arc;

use crate::value::TaskResult;

use super::{CENSORED, FAILED, Renderer, UNREACHABLE};

use super::recap_json::ansible_json;

pub(crate) use super::excerpt::source_context;

/// What the reference's callback prints in front of a failure's line: `[ERROR]: ` and the
/// failure's message, then, when the task's file is known, `Origin: <file>:<line>:<col>` and the
/// task's lines with a column marker (`_error_utils.SourceContext`, ansible-core 2.19.12).
///
/// A failure with causes prints them as the reference chains them: the message, a blank line,
/// `Task failed.` with the task's origin, then each cause behind `<<< caused by >>>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorBlock {
    pub message: String,
    pub origin: Option<crate::playbook::Origin>,
    /// What the reference shows under `Origin: <unknown>` for a task no file holds: its data,
    /// shortened (`textwrap.shorten(str(value), 120)`).
    pub unknown: Option<String>,
    pub causes: Vec<Cause>,
    /// What the first segment says in place of `Task failed.`, when the first link of the chain
    /// carries more: a module's own message, behind `Task failed: Module failed: `.
    pub lead: Option<String>,
    /// The help the reference prints under a block with no chain, after the source excerpt:
    /// `Provide a list of items/templates, ...` under a `loop` that is no list.
    pub help: Option<String>,
    /// Written on stderr: what the reference's `Display.error` prints from outside the callback,
    /// such as a file an include could not load.
    pub on_stderr: bool,
}

/// One link of a failure's chain: its own message, where the value it is about was written, and
/// the help the reference adds to some.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    pub msg: String,
    pub origin: Option<crate::playbook::Origin>,
    pub help: Option<String>,
}

/// The first link of [`CHAIN_KEY`] when it replaces the `Task failed.` that opens the block.
pub fn lead(msg: &str) -> crate::value::Value {
    let mut c = crate::value::Map::new();
    c.insert("msg".into(), msg.into());
    c.insert("lead".into(), true.into());
    crate::value::Value::from(c)
}

/// The key the executor leaves a failure's causes under, as `[{"msg", "path", "line", "col",
/// "help"}]`. Taken off with [`ERROR_KEY`].
pub const CHAIN_KEY: &str = "_volant_chain";

/// The key the executor leaves on a failure the reference prints no error block for: an item
/// failed by its `loop_control.label`, which carries no exception. Taken off with [`ERROR_KEY`].
pub const NO_BLOCK_KEY: &str = "_volant_no_block";

/// The key the executor leaves the whole text of a block under, for a failure that prints no
/// place: a `register` expression that failed. Its first sentence is all a `no_log` task shows.
/// Taken off with [`ERROR_KEY`].
pub const WHOLE_KEY: &str = "_volant_whole";

/// The key the executor leaves what the reference shows under `Origin: <unknown>` under, for a
/// failure that has no place in a file: a `with_` lookup that failed is shown as the expression
/// `invoke_lookup()`, not at the task. Taken off with [`ERROR_KEY`].
pub const UNKNOWN_KEY: &str = "_volant_unknown";

/// The key the executor leaves the place an error points at under, when it is not the task's:
/// one [`cause`], whose message is not read. Taken off with [`ERROR_KEY`].
pub const AT_KEY: &str = "_volant_at";
/// The key of an [`AT_KEY`] whose error points at no place, not even the task's.
pub const NOWHERE: &str = "nowhere";

/// The key the executor leaves on a failure whose message holds only a word the playbook wrote,
/// which the reference shows with its chain under `no_log` too: a boolean keyword's word that
/// does not convert. Taken off with [`ERROR_KEY`].
pub const SHOWN_KEY: &str = "_volant_shown";

/// The key the result of an include that could not be loaded carries, with the help the `[ERROR]`
/// line ends with. Taken off before anything shows the result.
pub const UNLOADED_KEY: &str = "_volant_unloaded";

/// One cause as [`CHAIN_KEY`] holds it.
pub fn cause(
    msg: &str,
    origin: Option<&crate::playbook::Origin>,
    help: Option<&str>,
) -> crate::value::Value {
    let mut c = crate::value::Map::new();
    c.insert("msg".into(), msg.into());
    if let Some(o) = origin {
        c.insert("path".into(), o.path.to_string().into());
        c.insert("line".into(), o.line.into());
        c.insert("col".into(), o.col.into());
    }
    if let Some(help) = help {
        c.insert("help".into(), help.into());
    }
    crate::value::Value::from(c)
}

pub(super) fn causes_of(result: &TaskResult) -> Vec<Cause> {
    let Some(crate::value::Value::Array(list)) = result.0.get(CHAIN_KEY) else {
        return Vec::new();
    };
    let text = |c: &crate::value::Value, key: &str| {
        c.get(key)
            .and_then(crate::value::Value::as_str)
            .map(str::to_string)
    };
    list.iter()
        .filter(|c| c.get("lead").is_none())
        .map(|c| Cause {
            msg: text(c, "msg").unwrap_or_default(),
            origin: origin_of(c),
            help: text(c, "help"),
        })
        .collect()
}

/// The place a [`cause`] value carries, if it carries one.
fn origin_of(c: &crate::value::Value) -> Option<crate::playbook::Origin> {
    let number = |key: &str| {
        c.get(key)
            .and_then(crate::value::Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
    };
    Some(crate::playbook::Origin {
        path: c.get("path")?.as_str()?.into(),
        line: number("line")?,
        col: number("col")?,
    })
}

/// The text [`lead`] put first in the failure's chain, when there is one.
fn lead_of(result: &TaskResult) -> Option<String> {
    let crate::value::Value::Array(list) = result.0.get(CHAIN_KEY)? else {
        return None;
    };
    let first = list.first().filter(|c| c.get("lead").is_some())?;
    first.get("msg")?.as_str().map(str::to_string)
}

fn at_nowhere(result: &TaskResult) -> bool {
    result
        .0
        .get(AT_KEY)
        .is_some_and(|at| at.get(NOWHERE).is_some())
}

impl ErrorBlock {
    /// The block of a failed result: the message the executor settled on, or `Task failed: ` and
    /// the result's `msg` for a failure that never went through it.
    pub fn of(
        result: &TaskResult,
        origin: Option<&crate::playbook::Origin>,
        censored: bool,
    ) -> Self {
        if let Some(whole) = result.0.get(WHOLE_KEY).and_then(|text| text.as_str()) {
            let shown = match whole.split_once(')') {
                Some((first, _)) if censored => format!("{first})"),
                _ => whole.to_string(),
            };
            return Self {
                message: shown,
                origin: None,
                unknown: None,
                causes: Vec::new(),
                lead: None,
                help: None,
                on_stderr: false,
            };
        }
        let message = result
            .0
            .get(ERROR_KEY)
            .and_then(crate::value::Value::as_str)
            .map_or_else(|| task_failed(&message_of(result)), str::to_string);
        let censored = censored && !result.0.contains_key(SHOWN_KEY);
        let unknown = result
            .0
            .get(UNKNOWN_KEY)
            .and_then(crate::value::Value::as_str)
            .map(str::to_string);
        Self {
            message: if censored { censor(&message) } else { message },
            origin: if unknown.is_some() || at_nowhere(result) {
                None
            } else {
                result.0.get(AT_KEY).and_then(origin_of).or(origin.cloned())
            },
            unknown,
            // A `no_log` task's causes would repeat what its censored message no longer says.
            causes: if censored {
                Vec::new()
            } else {
                causes_of(result)
            },
            lead: if censored { None } else { lead_of(result) },
            help: result
                .0
                .get(AT_KEY)
                .and_then(|at| at.get("help")?.as_str())
                .map(str::to_string),
            on_stderr: false,
        }
    }

    /// The block of a host the task could not reach: its message is the reason, which the
    /// reference words `Task failed: ...` too.
    /// `causes` follow the task's own `Task failed.` behind `<<< caused by >>>`.
    pub fn unreachable(
        msg: &str,
        origin: Option<&crate::playbook::Origin>,
        censored: bool,
        causes: &[&str],
    ) -> Self {
        let message = task_failed(msg);
        Self {
            message: if censored { censor(&message) } else { message },
            origin: origin.cloned(),
            unknown: None,
            causes: if censored {
                Vec::new()
            } else {
                causes
                    .iter()
                    .map(|msg| Cause {
                        msg: (*msg).to_string(),
                        origin: None,
                        help: None,
                    })
                    .collect()
            },
            lead: None,
            help: None,
            on_stderr: false,
        }
    }
}

/// What the reference writes in place of a `no_log` task's error detail, measured on an
/// unreachable host: `Failed to connect to the host via ssh: <error censored due to no log>`.
pub const CENSORED_ERROR: &str = "<error censored due to no log>";

/// A `no_log` task's error message with everything but its fixed prefixes replaced by
/// `CENSORED_ERROR`. The reference censors only an unreachable host's detail and prints a
/// failed task's message as it is, the secret a `fail: msg=` carries included (ansible-core
/// 2.19.12); Volant censors both.
pub(crate) fn censor(message: &str) -> String {
    const PREFIXES: [&str; 5] = [
        "Task failed: ",
        "Module failed: ",
        "Action failed: ",
        "timed out waiting for ping module test: ",
        "Failed to connect to the host via ssh: ",
    ];
    let mut kept = String::new();
    let mut rest = message;
    while let Some(prefix) = PREFIXES.iter().find(|p| rest.starts_with(**p)) {
        kept.push_str(prefix);
        rest = &rest[prefix.len()..];
    }
    format!("{kept}{CENSORED_ERROR}")
}

/// The key the executor leaves the error block's message under on a failed result. Taken off
/// before the result is shown, registered or handed to a `rescue`.
pub const ERROR_KEY: &str = "_volant_error";

pub(super) fn message_of(result: &TaskResult) -> String {
    match result.0.get("msg") {
        Some(crate::value::Value::String(s)) if !s.is_empty() => s.to_string(),
        Some(crate::value::Value::String(_)) | None => "Unknown error.".to_string(),
        Some(other) => ansible_json(other),
    }
}

/// `Task failed: <msg>`, unless `msg` already says it: `_text_utils.concat_message`.
pub fn task_failed(msg: &str) -> String {
    if msg.starts_with("Task failed: ") {
        msg.to_string()
    } else {
        concat_message("Task failed.", msg)
    }
}

/// `left` without its trailing `.` and spaces, `: `, then `right`: `_text_utils.concat_message`.
pub fn concat_message(left: &str, right: &str) -> String {
    format!("{}: {right}", left.trim_end_matches(['.', ' ']))
}

/// A warning block written in full, `[WARNING]: ` and all, on stderr while a task runs, before
/// its result. The reference's display drops a text it has shown already, for the whole run.
pub(crate) fn warn_once(text: &str) {
    static SAID: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    // Held while the text is written: a host that finds it said may warn of something else next,
    // and that has to come behind it.
    let mut said = SAID.lock().expect("said lock");
    if said.insert(text.to_string()) {
        super::log::say(text);
    }
}

impl Renderer {
    /// The block a failure's line is preceded by. Censored lines have none: a censored result
    /// carries no `exception` for the reference's callback to show.
    ///
    /// A block already written is not written again, for the whole run: `Display.error` keeps
    /// every one in `_errors`, as `_warning` does. Measured on ansible-core 2.19.12: two hosts, or
    /// two items, failing one task with one message print one block and two `fatal:` lines.
    pub fn error(&mut self, block: &ErrorBlock) {
        // The `oneline` callback prints no block: it has no `_handle_warnings_and_exception`.
        if self.oneline {
            return;
        }
        self.flush_banner();
        // `Display.display` turns Windows line endings into Unix ones.
        let mut text = block_text(block).replace("\r\n", "\n");
        if !self.errored.insert(text.clone()) {
            return;
        }
        // `format_event`: a message of several lines ends with a blank one.
        if text.contains('\n') {
            text.push('\n');
        }
        if block.on_stderr || self.on_failed_stderr() {
            let text = crate::secrets::mask(&text);
            super::log::record(&text);
            let _ = writeln!(anstream::stderr(), "{}", self.paint(FAILED, &text));
        } else {
            let _ = writeln!(self.out, "{}", self.paint(FAILED, &text));
        }
    }
}

/// The text of a block, `[ERROR]: ` first, without the blank line that ends one of several lines.
pub fn block_text(block: &ErrorBlock) -> String {
    // An error raised with `show_content=False` anywhere in the chain hides every excerpt of it:
    // `register_secret` raises its own so, the secret being in the source. A keyword it does not
    // take is Python's error, which hides nothing.
    let redacted = std::iter::once(&block.message)
        .chain(block.causes.iter().map(|c| &c.msg))
        .any(|m| {
            (m.contains("plugin 'ansible.builtin.register_secret' failed")
                && !m.contains("register_secret() got an unexpected keyword"))
                || super::says_redacted(m)
        });
    let source_context = |origin: &crate::playbook::Origin| {
        if redacted {
            super::excerpt::redacted_context(origin)
        } else {
            source_context(origin)
        }
    };
    let mut text = format!("[ERROR]: {}", block.message);
    if block.causes.is_empty() {
        if let Some(origin) = &block.origin {
            text.push('\n');
            text.push_str(&source_context(origin));
            if let Some(help) = &block.help {
                text.push_str("\n\n");
                text.push_str(help);
            }
        } else if let Some(data) = &block.unknown {
            text.push_str("\nOrigin: <unknown>\n\n");
            text.push_str(data);
        }
    } else {
        // `format_event_verbose_message`: the brief message, then one segment per link.
        let mut first = block
            .lead
            .clone()
            .unwrap_or_else(|| "Task failed.".to_string());
        if let Some(origin) = &block.origin {
            first.push('\n');
            first.push_str(&source_context(origin));
        }
        let mut segments = vec![first];
        for cause in &block.causes {
            let mut segment = cause.msg.clone();
            if let Some(origin) = &cause.origin {
                segment.push('\n');
                segment.push_str(&source_context(origin));
            }
            // `_get_message_lines`: a one-line message with no place takes its one-line help on
            // the same line.
            if let Some(help) = &cause.help {
                let one_line = cause.origin.is_none() && !cause.msg.contains('\n');
                segment.push_str(if one_line && !help.contains('\n') {
                    " "
                } else {
                    "\n\n"
                });
                segment.push_str(help);
            }
            segments.push(segment);
        }
        text.push_str("\n\n");
        text.push_str(&segments.join("\n\n<<< caused by >>>\n\n"));
    }
    text
}

impl Renderer {
    /// `censored` is the `no_log` of the task whose batch could not be sent. Measured on
    /// ansible-core 2.19.12: the reference censors this line too, so the reason the host could
    /// not be reached is hidden along with everything else the task would have printed.
    ///
    /// `items` are the loop items it could not be reached for, whose results the line holds
    /// under `results`, each with the exception the reference adds to it.
    pub fn unreachable(
        &mut self,
        host: &str,
        msg: &str,
        items: &[(
            Option<String>,
            crate::value::Map<String, crate::value::Value>,
        )],
        censored: bool,
        delegate: Option<&str>,
    ) {
        if self.json_unreachable(host, msg) {
            return;
        }
        self.flush_banner();
        let results: Vec<crate::value::Value> = items
            .iter()
            .map(|(_, result)| {
                let mut result = result.clone();
                result.insert("exception".into(), "(traceback unavailable)".into());
                crate::value::Value::from(result)
            })
            .collect();
        let body = if censored {
            crate::value::json!({"censored": CENSORED, "changed": false})
        } else if !items.is_empty() {
            crate::value::json!({
                "changed": false,
                "msg": "All items completed",
                "results": results,
                "unreachable": true
            })
        } else {
            crate::value::json!({"changed": false, "msg": msg, "unreachable": true})
        };
        if self.tree.is_some()
            && let crate::value::Value::Object(map) = &body
        {
            self.tree_file(
                host,
                "v2_runner_on_unreachable",
                Arc::unwrap_or_clone(map.clone()),
                false,
            );
        }
        if self.oneline {
            let msg = body.get("msg").and_then(crate::value::Value::as_str);
            let line = format!("{host} | UNREACHABLE!: {}", msg.unwrap_or_default());
            let _ = writeln!(self.out, "{}", self.paint(UNREACHABLE, &line));
            return;
        }
        if self.minimal.is_some() {
            let crate::value::Value::Object(body) = body else {
                return;
            };
            let line = format!(
                "{host} | UNREACHABLE! => {}",
                self.minimal_dump(Arc::unwrap_or_clone(body))
            );
            let _ = writeln!(self.out, "{}", self.paint(UNREACHABLE, &line));
            return;
        }
        // A host delegating to itself shows no arrow, measured.
        let who = match delegate {
            Some(d) if d != host => format!("{host} -> {d}"),
            _ => host.to_string(),
        };
        let json = match body {
            crate::value::Value::Object(body) => {
                self.dump_result(Arc::unwrap_or_clone(body), false, None)
            }
            other => ansible_json(&other),
        };
        let line = format!("fatal: [{who}]: UNREACHABLE! => {json}");
        self.failure_line(&self.paint(UNREACHABLE, &line));
    }
}
