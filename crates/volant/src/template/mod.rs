// SPDX-License-Identifier: GPL-3.0-or-later
//! Jinja2 templating the way ansible-core 2.19 does it: strict about undefined variables, and a
//! template that is one expression yields that expression's value, not its text.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

mod audit;
mod bigint;
mod bridged;
mod clock;
mod context;
mod env;
mod file;
mod file_vars;
mod filters;
pub(crate) mod typed_keys;
pub(crate) use bigint::{
    dates_as_text, json_non_finite, json_text, to_template as json_to_template,
};
pub(crate) use clock::{date_repr, local_now, local_now_zoned, time_in, utc_now};
pub(crate) use file_vars::{file_vars, node_name};
pub(crate) use filters::python_json;
pub(crate) use filters::surrogates::warn_replaced;
pub(crate) use include::{asked_in, is_not_found, widened};
pub(crate) use lookups::InAction;
mod globals;
mod include;
mod keys;
mod lipsum;
mod lookups;
mod macros;
mod markup;
mod missing;
mod omit;
mod once;
mod one_pass;
mod order;
mod protomatter;
mod sayings;
pub(crate) use markup::{MARKUP_STORED, take as take_markup, take_keys as take_markup_keys};
mod pymethods;
mod reads;
pub(crate) use pymethods::bytes::{
    keeping as keeping_bytes, keeping_dates, kept_repr, kept_text, unstored,
};
mod register;
mod render_map;
mod resolve;
mod tagged;
mod templar;
mod test_plugins;
pub(crate) mod unknown;
mod version;
mod vm;
mod written;
pub(crate) use audit::{placed, resolving as placing};
pub(crate) use written::{
    forget_path, inner_origin, nested_path, note as note_written, written_at,
};
mod yaml_dump;
pub(crate) use pymethods::format::float::repr as python_float_repr;
pub(crate) use yaml_dump::{
    callback_yaml, inventory_yaml, mapping as yaml_mapping, node as yaml_node,
};

pub use context::{ALLITEMS_KEY, Vars, complete_loop, with_allitems};
use context::{Context, context_of, take_failure};
pub(crate) use env::{
    add_filter, add_test, add_text_filter, holds_undefined, truthy, type_name, undefined_through,
};
use env::{any_undefined, environment};
pub use reads::{Reads, set_facts_deprecated, watch_reads};
pub use render_map::RenderedArgs;
pub use templar::Templar;
pub(crate) use vm::{
    EMBEDDED_HELP, EMBEDDED_WARNING, embeds, holds_template, holds_trusted_template,
};
use vm::{as_expression, as_template, convert_error, inline_conditional, jinja_syntax};

pub(crate) use bridged::{UNRENDERED, is_plugin_failure};
pub use bridged::{bridged_name, not_sent_reason};
pub(crate) use file::failed_line;
pub use file::{FileRender, Syntax};
pub use lookups::supported as lookup_supported;

/// Prefix of every error raised because a variable had no value, the one template failure
/// Ansible treats as recoverable in places such as `vars_files`.
pub(crate) const UNDEFINED: &str = "The task includes an option with an undefined variable.";

/// What the reference says when a variable's value is a template that reads the variable again,
/// directly or through others.
pub(crate) const RECURSION: &str =
    "Recursive loop detected in template: maximum recursion depth exceeded";

/// How the reference words a call to a filter it does not have; the filter's name in quotes follows.
pub(crate) const NO_FILTER: &str = "Syntax error in template: No filter named ";

/// What [`Templar::render_map_tainted`] puts before a plugin's failure, then the key in quotes.
pub(crate) const RESOLVING: &str = "Error while resolving value for ";

/// The variable that holds what an expression reads of the task that runs.
pub(crate) const TASK_KEY: &str = "_task";

/// The key of the value under [`TASK_KEY`] that says why it holds no `loop_result`, for a loop.
pub(crate) const TASK_UNAVAILABLE: &str = "__volant_unavailable";

/// The key of the value under [`TASK_KEY`] that keeps the results of the items before.
pub(crate) const TASK_BEFORE: &str = "__volant_before";

/// The reference's refusal of an expression that came from untrusted data, and the help its error
/// block gives under it.
pub const UNTRUSTED: &str = "Encountered untrusted template or expression.";
pub const UNTRUSTED_HELP: &str = "Templates and expressions must be defined by trusted sources such as playbooks or roles, not untrusted sources such as module results.";

/// How the sentence of a condition whose result is no boolean starts.
pub(crate) const NOT_BOOLEAN: &str = "Conditional result (";

/// The reference's help under the cause of such a condition, none for any other sentence.
pub(crate) fn broken_help(sentence: &str) -> Option<&'static str> {
    sentence.starts_with(NOT_BOOLEAN).then_some(
        "Broken conditionals can be temporarily allowed with the `ALLOW_BROKEN_CONDITIONALS` configuration option.",
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError(pub String);

impl TemplateError {
    /// Whether the render failed on a variable that had no value, as opposed to a syntax error,
    /// an unknown filter or an illegal operation.
    pub fn is_undefined(&self) -> bool {
        self.0.starts_with(UNDEFINED) || self.names_missing()
    }

    /// Whether the message is one of the sentences that name what a read did not find: a
    /// variable (`'x' is undefined`), an attribute (`object of type 'dict' has no attribute 'x'`),
    /// an index (`object of type 'list' has no attribute 3`, `... object has no element 0`), or an
    /// environment variable `lookup('env')` was given an undefined default for.
    fn names_missing(&self) -> bool {
        let index = self.0.rsplit_once(' ').is_some_and(|(head, n)| {
            n.parse::<i64>().is_ok()
                && (head.ends_with("' has no attribute")
                    || head.ends_with(" object has no element"))
        });
        self.0.ends_with("' is undefined")
            || sayings::was_said(&self.0)
            || index
            || (self.0.starts_with("The environment variable '")
                && self.0.ends_with("' is not set."))
            || (self.0.contains("object of type '")
                && self.0.ends_with('\'')
                && self.0.contains("' has no attribute '"))
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TemplateError {}

/// Set while a render reads what came from outside the playbook: a value a managed host sent, or
/// a file or a command read at run time. A result built from one is what `host_named_paths` judges.
pub(crate) type Tainted = Arc<AtomicBool>;

static ALLOW_BROKEN_CONDITIONALS: AtomicBool = AtomicBool::new(false);

/// Lets a condition whose result is not a boolean go by its truth, from
/// `allow_broken_conditionals`.
pub(crate) fn set_allow_broken_conditionals(on: bool) {
    ALLOW_BROKEN_CONDITIONALS.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn allow_broken_conditionals() -> bool {
    ALLOW_BROKEN_CONDITIONALS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Among a render's `data_lists` when a host name came from a managed host: listing the hosts of
/// `hostvars` then counts as a read of what that host sent. Two colons cannot appear in a Jinja
/// identifier, so no playbook can write it as a variable or shadow it.
pub(crate) const HOSTVARS_KEYS: &str = "volant::hostvars_keys";

/// A task variable listing the names the engine set on the task that the reference's `vars` does
/// not hold: it sets them after it copies `vars`. They read as variables and `vars` leaves them
/// out.
pub(crate) const NOT_IN_VARS: &str = "__volant_not_in_vars";

/// A task variable listing the connection variables the engine added for the task's templates
/// alone, from `PlayContext.update_vars`: the reference adds them to the copy of the variables it
/// renders the task with, not to those it configures the connection from, so a host setting read
/// for the connection does not see them.
pub(crate) const TEMPLATES_ONLY: &str = "__volant_templates_only";

/// The name `Context` answers with itself, for `lookup('template')`, which renders a file
/// against the same variables and the same trust as the render that called it. Unreachable from
/// a playbook for the same reason as `HOSTVARS_KEYS`; through `lookup('vars', ...)` it hands back
/// the root context, whose every read goes through `get_value` and taints as a bare read does.
pub(crate) const CONTEXT_KEY: &str = "volant::context";

/// The global every `~` is compiled to call, see [`vm::route_calls`]. Unwritable in Jinja for the
/// same reason as `HOSTVARS_KEYS`, and `Context` answers nothing for it, so no variable shadows it.
const CONCAT_KEY: &str = "volant::concat";
const ITEM_KEY: &str = "volant::item";
/// Prefix of the name an attribute lookup is routed through; the context answers it with a
/// function that reads that attribute.
const ATTR_KEY: &str = "volant::attr:";
/// `ATTR_KEY` for a template that changes a list or mapping in place: what it reads is the
/// mutable form of the value, see [`pymethods::mutable`].
const MATTR_KEY: &str = "volant::mattr:";
/// The globals `%` is compiled to call: the second when the right side was written as a tuple,
/// see [`vm::route_calls`].
const REM_KEY: &str = "volant::rem";
const REMT_KEY: &str = "volant::remt";
/// The name `*` is compiled to call, see [`pymethods::numbers::mul`].
const MUL_KEY: &str = "volant::mul";
/// The names `+` and `-` are routed through in a template that calls `now()`.
const ADD_KEY: &str = "volant::add";
const SUB_KEY: &str = "volant::sub";
/// The names `+` and a slice are routed through in a template that calls `encode`.
const BYTES_ADD_KEY: &str = "volant::bytes_add";
const SLICE_KEY: &str = "volant::slice";
/// Prefix of the name a list or mapping literal is routed through in such a template, then the
/// literal as JSON: minijinja folds a literal of constants into one shared value, and a template
/// that changes a list needs a new one each time the literal runs.
const CONST_KEY: &str = "volant::const:";
/// Prefix of the name a call of a macro the template defines is routed through, see [`macros`].
const MACRO_KEY: &str = "volant::macro:";
/// Prefix of the name a variable read is routed through in such a template.
const VAR_KEY: &str = "volant::var:";
/// `ITEM_KEY` for such a template.
const MITEM_KEY: &str = "volant::mitem";
/// What a list or mapping written out in such a template is built by, so that it can change.
const MKLIST_KEY: &str = "volant::mklist";
const MKMAP_KEY: &str = "volant::mkmap";

/// The global a call to `query` or `q` is compiled to call, see [`vm::route_calls`]. Not a global of
/// either name: measured on ansible-core 2.19.12, `q is defined` is false on a host with no
/// variable `q`.
pub(crate) const QUERY_KEY: &str = "volant::query";

/// The global that code holding `ansible._protomatter.dump_object` or `true_type` calls first, see
/// [`vm::route_calls`]: from then on a plugin's error is a marker those filters read.
const CAPTURE_KEY: &str = "volant::capture";

#[cfg(test)]
mod tests;
