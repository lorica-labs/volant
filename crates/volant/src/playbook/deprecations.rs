// SPDX-License-Identifier: GPL-3.0-or-later
//! The deprecations the run prints for what a playbook writes, and the ones a task's templates
//! raised, which the task registers.

use crate::value::Value;

static DEPRECATION_WARNINGS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// Turns every deprecation notice off or on, from `deprecation_warnings`.
pub(crate) fn set_deprecation_warnings(on: bool) {
    DEPRECATION_WARNINGS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A `[DEPRECATION WARNING]:` block on stderr, after the line that says how to silence them,
/// printed once per run; nothing when `deprecation_warnings` is off.
pub(crate) fn print_deprecation(text: &str) {
    if print_deprecation_header() {
        let shown = format!("[DEPRECATION WARNING]: {text}\n\n");
        crate::render::log::say(&shown);
    }
}

/// [`print_deprecation`] for a notice of one line, which the reference ends with no blank line.
pub(crate) fn print_deprecation_line(text: &str) {
    if print_deprecation_header() {
        let shown = format!("[DEPRECATION WARNING]: {text}\n");
        crate::render::log::say(&shown);
    }
}

/// Whether deprecations show at all; the line that says how to silence them goes out first, once.
fn print_deprecation_header() -> bool {
    match deprecation_header() {
        Some(header) => {
            if let Some(header) = header {
                let shown = format!("{header}\n");
                crate::render::log::say(&shown);
            }
            true
        }
        None => false,
    }
}

/// The line that says how to silence deprecations.
const DEPRECATION_HEADER: &str = "[WARNING]: Deprecation warnings can be disabled by setting `deprecation_warnings=False` in ansible.cfg.";

/// Whether the line that says how to silence deprecations went out.
static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Notes that the line that says how to silence deprecations went out without the run printing
/// it: the helper that builds the modules writes its own.
pub(crate) fn note_header_said() {
    SAID.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// `None` when deprecations are off; otherwise the line that says how to silence them, the first
/// time it is asked for in the run, for a caller that prints it in its own order.
pub(crate) fn deprecation_header() -> Option<Option<&'static str>> {
    if !DEPRECATION_WARNINGS.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    Some((!SAID.swap(true, std::sync::atomic::Ordering::Relaxed)).then_some(DEPRECATION_HEADER))
}

/// The deprecation ansible-core 2.22 prints where a value that reads a fact injected at the top
/// level was written, once per place for the whole run.
pub(crate) fn deprecate_injected_fact(origin: Option<&super::Origin>) {
    register(INJECTED_FACT, "2.24");
    let place = origin
        .map(|origin| format!("{}\n\n", crate::render::source_context(origin)))
        .unwrap_or_default();
    deprecate_once(&format!(
        "{INJECTED_FACT} This feature will be removed from ansible-core version 2.24.\n{place}Use `ansible_facts[\"fact_name\"]` (no `ansible_` prefix) instead."
    ));
}

/// The deprecation ansible-core 2.22 prints where a value that reads the `vars` dictionary was
/// written, once per place for the whole run.
pub(crate) fn deprecate_vars(origin: Option<&super::Origin>) {
    register(VARS, "2.24");
    let place = origin
        .map(|origin| format!("{}\n\n", crate::render::source_context(origin)))
        .unwrap_or_default();
    deprecate_once(&format!(
        "{VARS} This feature will be removed from ansible-core version 2.24.\n{place}Use the `vars` and `varnames` lookups instead."
    ));
}

/// The deprecations of what the condition `text` written at `origin` read.
pub(crate) fn deprecate_reads(
    read: crate::template::Reads,
    text: &str,
    origin: Option<&super::Origin>,
) {
    if read.play_hosts() && text.contains("play_hosts") {
        deprecate_play_hosts(origin);
    }
    if read.injected_fact() {
        deprecate_injected_fact(origin);
    }
    if read.vars() {
        deprecate_vars(origin);
    }
}

/// The deprecations of what rendering a task's arguments read, placed at each argument that
/// names it: one read through another variable is not placed, and the task only registers it.
pub(crate) fn deprecate_arg_reads(
    task: &super::PlayTask,
    args: &crate::value::Map<String, Value>,
    read: crate::template::Reads,
) {
    let [mut play_hosts, mut fact, mut vars] =
        [read.play_hosts(), read.injected_fact(), read.vars()];
    for (key, value) in args {
        let Some(text) = value.as_str() else {
            continue;
        };
        let at = || task.value_origins.get(&format!("args.{key}"));
        if read.play_hosts() && text.contains("play_hosts") {
            deprecate_play_hosts(at());
            play_hosts = false;
        }
        // A fact is named by its `ansible_` prefix in nearly every template that reads one.
        if read.injected_fact() && text.contains("ansible_") && text.contains("{{") {
            deprecate_injected_fact(at());
            fact = false;
        }
        if read.vars() && text.contains("vars") && text.contains("{{") {
            deprecate_vars(at());
            vars = false;
        }
    }
    for (unplaced, msg, version) in [
        (play_hosts, PLAY_HOSTS, "2.23"),
        (fact, INJECTED_FACT, "2.24"),
        (vars, VARS, "2.24"),
    ] {
        if unplaced {
            register(msg, version);
        }
    }
}

/// The deprecation the reference prints where a value that reads `play_hosts` was written, once
/// per place for the whole run: its display keeps every deprecation it printed.
pub(crate) fn deprecate_play_hosts(origin: Option<&super::Origin>) {
    register(PLAY_HOSTS, "2.23");
    static SAID: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    let place = origin
        .map(|origin| format!("{}\n\n", crate::render::source_context(origin)))
        .unwrap_or_default();
    let text = format!(
        "{PLAY_HOSTS} This feature will be removed from ansible-core version 2.23.\n{place}Use `ansible_play_batch` instead."
    );
    if SAID.lock().expect("said lock").insert(text.clone()) {
        print_deprecation(&text);
    }
}

thread_local! {
    /// The deprecations printed on this thread, as a registered result holds them: the reference
    /// registers each one in the result of the task it was raised for, however many times it is
    /// printed. [`shown_by`] reads them.
    static SHOWN: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

const INJECTED_FACT: &str = "INJECT_FACTS_AS_VARS default to `True` is deprecated, top-level facts will not be auto injected after the change.";
const VARS: &str = "The internal \"vars\" dictionary is deprecated.";
const PLAY_HOSTS: &str = "The `play_hosts` magic variable is deprecated.";

/// Notes one of ansible-core's own deprecations for [`shown_by`].
fn register(msg: &str, version: &str) {
    SHOWN.with_borrow_mut(|shown| {
        shown.push(crate::value::json!({
            "msg": msg,
            "collection_name": "ansible.builtin",
            "version": version,
            "deprecator": {"resolved_name": "ansible.builtin", "type": null},
        }));
    });
}

/// Runs `run` and gives the deprecations it printed on this thread, for the result to register.
pub(crate) fn shown_by<T>(run: impl FnOnce() -> T) -> (T, Vec<Value>) {
    SHOWN.with_borrow_mut(Vec::clear);
    let out = run();
    (out, SHOWN.with_borrow_mut(std::mem::take))
}

/// Notes one deprecation shown on this thread, in the shape a registered result holds it.
pub(crate) fn note_shown_deprecation(said: Value) {
    SHOWN.with_borrow_mut(|shown| shown.push(said));
}

/// Notes deprecations shown on this thread, in the shape a registered result holds them.
pub(crate) fn note_shown_deprecations(said: Vec<Value>) {
    // The helper printed them, with the line that says how to silence them the first time.
    if !said.is_empty() {
        _ = deprecation_header();
    }
    SHOWN.with_borrow_mut(|shown| shown.extend(said));
}

/// `text`, deprecations the helper wrote out, with the line that says how to silence them only
/// the first time the run shows that line: the helper writes it for each plugin's deprecations.
pub(crate) fn deprecation_header_once(text: &str) -> std::borrow::Cow<'_, str> {
    let line = format!("{DEPRECATION_HEADER}\n");
    match text.find(&line) {
        Some(at) if deprecation_header() == Some(None) => {
            std::borrow::Cow::Owned(format!("{}{}", &text[..at], &text[at + line.len()..]))
        }
        _ => std::borrow::Cow::Borrowed(text),
    }
}

/// The deprecation the reference prints for a condition written as one template that renders
/// to something other than an expression, at where it was written, once per place for the run.
pub(crate) fn deprecate_conditional_template(origin: Option<&super::Origin>) {
    static SAID: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    let place = origin
        .map(|origin| format!("\n{}", crate::render::source_context(origin)))
        .unwrap_or_default();
    let text = format!(
        "Conditionals should not be surrounded by templating delimiters such as {{{{ }}}} or {{% %}}. This feature will be removed from ansible-core version 2.23.{place}"
    );
    register(
        "Conditionals should not be surrounded by templating delimiters such as {{ }} or {% %}.",
        "2.23",
    );
    if SAID.lock().expect("said lock").insert(text.clone()) {
        print_deprecation(&text);
    }
}

/// [`print_deprecation`], once per wording for the run.
pub(crate) fn deprecate_once(text: &str) {
    static SAID: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    if SAID.lock().expect("said lock").insert(text.to_string()) {
        // A notice of several lines ends with a blank one.
        if text.contains('\n') {
            print_deprecation(text);
        } else {
            print_deprecation_line(text);
        }
    }
}

/// The deprecation of an `include_vars` `ignore_files` written as one string, at the value.
pub(crate) fn deprecate_ignore_string(at: Option<&super::Origin>) {
    let place = at
        .map(|at| format!("\n{}", crate::render::source_context(at)))
        .unwrap_or_default();
    deprecate_once(&format!(
        "Specifying 'ignore_files' as a string is deprecated. This feature will be removed from action plugin 'include_vars' in ansible-core version 2.24.{place}\n\nUse a list of strings instead."
    ));
}
