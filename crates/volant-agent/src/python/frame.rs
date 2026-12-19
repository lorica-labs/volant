// SPDX-License-Identifier: GPL-3.0-or-later
//! What the parent's frames say, and the task results made from them.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::Ordering;

use serde_json::value::RawValue;
use serde_json::{Map, Value};
use volant_protocol::frame::MAX_FRAME_LEN;
use volant_protocol::{FromAgent, TaskResult, surrogates};

use super::Timing;
/// What an operator is shown of a module's own output when it is not a result.
const EXCERPT: usize = 2048;

/// The key under which a large result carries the module's own JSON, unparsed: parsed, it takes
/// several times its length, only to be written out again. Beside it are the keys the agent reads
/// (`failed`, `rc`). No module can set it: [`crate::modules::module_result`] drops it.
pub(crate) const AS_TEXT: &str = "\u{0}text";

/// Past this many bytes a result goes through as [`AS_TEXT`].
const AS_TEXT_PAST: usize = 64 * 1024;

/// `stdout` as a result that is never parsed whole, when it is a large JSON object and nothing
/// else. A `\ud` escape may be half a surrogate pair, which only a full parse refuses.
fn as_text(stdout: &mut String) -> Option<TaskResult> {
    if stdout.len() <= AS_TEXT_PAST
        || crate::modules::AS_WRITTEN.load(Ordering::Relaxed)
        || stdout.contains("\\ud")
    {
        return None;
    }
    let top: BTreeMap<String, &RawValue> = serde_json::from_str(stdout).ok()?;
    if top.is_empty() {
        return None;
    }
    let mut head = Map::new();
    for key in ["failed", "rc"] {
        if let Some(value) = top.get(key) {
            head.insert(key.to_string(), serde_json::from_str(value.get()).ok()?);
        }
    }
    let unchanged = !top.contains_key("changed");
    drop(top);
    let mut text = std::mem::take(stdout);
    text.truncate(text.trim_end().len());
    if unchanged {
        text.pop();
        text.push_str(",\"");
        text.push_str(volant_protocol::MODULE_END);
        text.push_str("\":true,\"changed\":false}");
    }
    head.insert(AS_TEXT.to_string(), Value::String(text));
    Some(TaskResult(head))
}

/// `result`, or what fails its task when it is past what one frame to the controller carries: the
/// controller refuses such a frame and could only show its first bytes.
pub(crate) fn bounded(result: TaskResult) -> TaskResult {
    /// The rest of the message around a result.
    const AROUND: usize = 1024;
    /// Counts what is written to it.
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let size = if let Some(Value::String(text)) = result.0.get(AS_TEXT) {
        text.len()
    } else {
        let mut count = Count(0);
        // Counting cannot fail, and a map of JSON values always serializes.
        let _ = serde_json::to_writer(&mut count, &result);
        count.0
    };
    if size + AROUND <= MAX_FRAME_LEN {
        return result;
    }
    TaskResult::failed_with(format!(
        "the result is {size} bytes, over the limit of {MAX_FRAME_LEN} bytes for one result"
    ))
}

/// The bytes of one message to the controller, a result's [`AS_TEXT`] written in place of the
/// result itself.
pub(crate) fn encoded(msg: &FromAgent) -> serde_json::Result<Vec<u8>> {
    let FromAgent::TaskResult {
        batch,
        index,
        result,
        ran,
    } = msg
    else {
        return serde_json::to_vec(msg);
    };
    let Some(Value::String(text)) = result.0.get(AS_TEXT) else {
        return serde_json::to_vec(msg);
    };
    let around = serde_json::to_vec(&FromAgent::TaskResult {
        batch: *batch,
        index: *index,
        result: TaskResult::default(),
        ran: ran.clone(),
    })?;
    let slot: &[u8] = b"\"result\":{}";
    let at = around
        .windows(slot.len())
        .position(|window| window == slot)
        .map(|at| at + slot.len() - 2)
        .ok_or_else(|| serde_json::Error::io(io::Error::other("no place for the result")))?;
    let mut bytes = Vec::with_capacity(around.len() + text.len());
    bytes.extend_from_slice(&around[..at]);
    bytes.extend_from_slice(text.as_bytes());
    bytes.extend_from_slice(&around[at + 2..]);
    Ok(bytes)
}

/// Whether a frame is the parent saying it has imported the module_utils and is waiting.
pub(super) fn ready(frame: &[u8]) -> bool {
    serde_json::from_slice::<Value>(frame)
        .is_ok_and(|value| value.get("ready").and_then(Value::as_bool) == Some(true))
}

/// Whether the parent is saying that a package has moved under it since it started, and that it
/// has ended rather than run the request.
pub(super) fn stale(frame: &[u8]) -> bool {
    serde_json::from_slice::<Value>(frame)
        .is_ok_and(|value| value.get("stale").and_then(Value::as_bool) == Some(true))
}

/// The pid of the child the parent has just forked.
pub(super) fn started(frame: &[u8]) -> io::Result<u32> {
    serde_json::from_slice::<Value>(frame)
        .ok()
        .and_then(|value| value.get("started").and_then(Value::as_u64))
        .and_then(|pid| u32::try_from(pid).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the python server did not say which process it started",
            )
        })
}

/// A task's last frame, as the server's `write_result` lays it out: the JSON saying how the child
/// ended, a NUL, and the module's standard output, which becomes the `stdout` of that JSON
/// without being copied or escaped on the way.
pub(super) fn reply(mut bytes: Vec<u8>) -> io::Result<Value> {
    let Some(end) = bytes.iter().position(|byte| *byte == 0) else {
        return Ok(serde_json::from_slice(&bytes)?);
    };
    let mut frame: Value = serde_json::from_slice(&bytes[..end])?;
    bytes.drain(..=end);
    let stdout = surrogates::escaped(bytes);
    if let Some(frame) = frame.as_object_mut() {
        frame.insert("stdout".into(), Value::String(stdout));
    }
    Ok(frame)
}

/// The server's own measure of the task, in microseconds. A frame from a server that measured
/// nothing, or a value that is not a count, reads as unmeasured rather than as zero.
pub(super) fn timing(frame: &Value) -> Timing {
    let field = |name: &str| {
        frame
            .get("timing")
            .and_then(|timing| timing.get(name))
            .and_then(Value::as_u64)
    };
    Timing {
        fork: field("fork_us"),
        import: field("import_us"),
        module: field("module_us"),
    }
}

/// What the module did, as the task's result.
///
/// The module's own JSON is the truth whenever `stdout` is one object and nothing else, exit
/// status included: a module that says `failed: true` and exits non-zero is reporting its own
/// failure, which `TaskResult::failed` already reads. Everything else is a failure of this
/// engine's making and says so in words an operator can act on.
pub(super) fn result(frame: &mut Value) -> TaskResult {
    let mut stdout = match frame.get_mut("stdout").map(Value::take) {
        Some(Value::String(stdout)) => stdout,
        _ => String::new(),
    };
    let stderr = frame.get("stderr").and_then(Value::as_str).unwrap_or("");
    let said = if stderr.trim().is_empty() {
        None
    } else {
        Some(excerpt(stderr.trim()))
    };
    // A signal is never a result, whatever the module had printed by then: it did not finish, and
    // the commonest reason - the out-of-memory killer - leaves a perfectly parseable half.
    if let Some(signal) = frame.get("signal").and_then(Value::as_i64) {
        return fail(format!("the module was killed by signal {signal}"), said);
    }
    let code = frame.get("exit").and_then(Value::as_i64).unwrap_or(-1);
    // A result too large to carry is the module's own failure, said in the module's terms. The
    // parent read both pipes to the end either way, so the child is not left blocked on a full
    // one; what it did not keep is what would have made a frame the agent refuses, and a refused
    // frame reads as a dead server and poisons the rest of the batch.
    // The bound is one of the server's limits, sent in the frame by the side that enforces it.
    if frame.get("truncated").and_then(Value::as_bool) == Some(true) {
        let number = |key: &str| frame.get(key).and_then(Value::as_u64).unwrap_or(0);
        return fail(
            format!(
                "the module wrote {} bytes, more than the {} a result can carry (exit status {code})",
                number("size"),
                number("limit")
            ),
            said,
        );
    }
    if stdout.trim().is_empty() {
        return fail(
            format!("the module wrote no result (exit status {code})"),
            said,
        );
    }
    if let Some(result) = as_text(&mut stdout) {
        return result;
    }
    let (text, lone) = surrogates::stand_in(&stdout);
    let mut parsed = match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(result)) => Some(result),
        _ => json_lines(&text),
    };
    if lone && let Some(result) = &mut parsed {
        let mut whole = Value::Object(std::mem::take(result));
        let refusal = surrogates::settle(&mut whole);
        if let Value::Object(settled) = whole {
            *result = settled;
        }
        result.extend(refusal.map(|why| (surrogates::NOT_UTF8.into(), Value::String(why))));
    }
    match parsed {
        Some(mut result) => {
            // The reference's async wrapper keeps what the module wrote to stderr, over any
            // `stderr` of its own: measured on ansible-core 2.19.12.
            if !stderr.is_empty() && crate::modules::AS_WRITTEN.load(Ordering::Relaxed) {
                result.insert("stderr".into(), Value::String(stderr.to_string()));
            }
            crate::modules::module_result(result)
        }
        None => fail(
            format!(
                "the module wrote something that is not a result (exit status {code}): {}",
                excerpt(stdout.trim())
            ),
            said,
        ),
    }
}

/// The object a module printed among other lines, as ansible-core's `_filter_non_json_lines`
/// finds it: from the first line that starts with `{` to the last that ends with `}`. What came
/// before is dropped, and what came after is a warning, measured on ansible-core 2.19.12.
fn json_lines(stdout: &str) -> Option<Map<String, Value>> {
    let lines: Vec<&str> = stdout.lines().collect();
    let start = lines.iter().position(|l| l.trim().starts_with('{'))?;
    let end = lines.iter().rposition(|l| l.trim().ends_with('}'))?;
    if end < start {
        return None;
    }
    let Ok(Value::Object(mut result)) = serde_json::from_str(&lines[start..=end].join("\n")) else {
        return None;
    };
    let junk = &lines[end + 1..];
    if junk.iter().any(|l| !l.trim().is_empty()) {
        let warning = format!(
            "Module invocation had junk after the JSON data: {}",
            junk.join("\n")
        );
        match result.get_mut("warnings") {
            Some(Value::Array(warnings)) => warnings.push(Value::String(warning)),
            _ => {
                result.insert(
                    "warnings".into(),
                    Value::Array(vec![Value::String(warning)]),
                );
            }
        }
    }
    Some(result)
}

/// A failed task in Ansible's shape, with what the module wrote to stderr behind the sentence
/// when it wrote anything: a traceback is the one thing an operator needs and the one thing a
/// result object cannot carry.
pub(super) fn fail(msg: impl Into<String>, stderr: Option<String>) -> TaskResult {
    let msg = match stderr {
        Some(said) => format!("{}: {said}", msg.into()),
        None => msg.into(),
    };
    TaskResult::failed_with(msg)
}

/// The first [`EXCERPT`] bytes of `text`, cut on a character boundary.
pub(super) fn excerpt(text: &str) -> String {
    if text.len() <= EXCERPT {
        return text.to_string();
    }
    let mut end = EXCERPT;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}
