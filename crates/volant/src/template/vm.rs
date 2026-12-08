// SPDX-License-Identifier: GPL-3.0-or-later
//! Running compiled templates: the bytecode rewrite, one-expression detection and the
//! conversion of minijinja's errors into [`TemplateError`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use minijinja::machinery::{
    CodeGenerator, CompiledTemplate, Instruction, Instructions, TemplateConfig, eval,
    make_string_output, parse_expr,
};
use minijinja::syntax::SyntaxConfig;
use minijinja::{AutoEscape, ErrorKind};
use serde_json::Value;

mod closure;
mod embedded;
mod expression;
mod literals;
mod syntax;
mod unary;
pub(super) use syntax::{as_expression, as_template, jinja as jinja_syntax};

pub(super) use embedded::inline_conditional;
pub(crate) use embedded::{HELP as EMBEDDED_HELP, WARNING as EMBEDDED_WARNING, embeds};
pub(super) use expression::single_expression;

use super::bridged;
use super::env::{container_repr, holds_undefined};
use super::pymethods::format::{holds_tuple, repr, to_str};
use super::templar::Templar;
use super::{NO_FILTER, TemplateError, UNDEFINED};

mod rewrite;

use rewrite::mutates;
pub(super) use rewrite::route_calls;

/// Whether a part of `value` is a string `tree` trusts as a template and that holds one: what a
/// read renders. With no tree there is nothing to trust.
pub(crate) fn holds_trusted_template(value: &Value, tree: Option<&crate::tags::TagTree>) -> bool {
    let Some(tree) = tree else {
        return false;
    };
    match value {
        Value::String(_) => crate::tags::is_trusted(tree.own()) && holds_template(value),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .any(|(i, item)| holds_trusted_template(item, tree.index(i))),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| holds_trusted_template(item, tree.at(key))),
        _ => false,
    }
}

/// Whether any string inside a value still carries a template marker. A `!!binary` wrapper is
/// data: a read turns it into bytes, where a render would make it text.
pub(crate) fn holds_template(value: &Value) -> bool {
    match value {
        Value::String(s) => Templar::is_stored_template(s) && crate::yaml::binary_text(s).is_none(),
        Value::Array(items) => items.iter().any(holds_template),
        Value::Object(map) => map.values().any(holds_template),
        _ => false,
    }
}

/// What a template reads: the names it looks up, and whether it calls something that looks a
/// name up by text (`lookup`, `query`, `q`).
#[derive(Debug, Default)]
pub(super) struct TemplateReads {
    pub(super) names: BTreeSet<String>,
    pub(super) dynamic: bool,
    /// Whether the code calls nothing that could answer differently over the same values: no
    /// function but `range` and `dict`, no method, filter or test outside the pure ones, no
    /// macro, include or block. What decides a render kept by `resolve_vars`.
    pub(super) pure: bool,
}

/// Filters that answer the same for the same input, by their short name.
const PURE_FILTERS: &[&str] = &[
    "abs",
    "b64decode",
    "b64encode",
    "basename",
    "bool",
    "capitalize",
    "center",
    "combine",
    "count",
    "d",
    "default",
    "dict2items",
    "difference",
    "dirname",
    "first",
    "flatten",
    "float",
    "from_json",
    "from_yaml",
    "int",
    "intersect",
    "items2dict",
    "join",
    "last",
    "length",
    "list",
    "lower",
    "mandatory",
    "max",
    "min",
    "quote",
    "regex_escape",
    "regex_findall",
    "regex_replace",
    "regex_search",
    "replace",
    "reverse",
    "round",
    "sort",
    "split",
    "splitext",
    "string",
    "sum",
    "symmetric_difference",
    "ternary",
    "title",
    "to_json",
    "to_nice_json",
    "to_nice_yaml",
    "to_yaml",
    "trim",
    "union",
    "unique",
    "upper",
    "zip",
];

/// Tests that answer the same for the same input, by their short name.
const PURE_TESTS: &[&str] = &[
    "boolean",
    "contains",
    "defined",
    "divisibleby",
    "eq",
    "equalto",
    "even",
    "falsy",
    "float",
    "ge",
    "gt",
    "in",
    "integer",
    "iterable",
    "le",
    "lower",
    "lt",
    "mapping",
    "match",
    "ne",
    "none",
    "number",
    "odd",
    "regex",
    "sameas",
    "search",
    "sequence",
    "string",
    "truthy",
    "undefined",
    "upper",
    "version",
    "version_compare",
];

fn short(name: &str) -> &str {
    name.strip_prefix("ansible.builtin.").unwrap_or(name)
}

/// The names `source` looks up, read off the compiled code. `None` when it does not compile.
/// Names a `set` or a loop binds inside the template are listed too, which only makes the
/// answer more careful.
pub(super) fn template_reads(source: &str) -> Option<TemplateReads> {
    let config = TemplateConfig {
        syntax_config: SyntaxConfig::default(),
        default_auto_escape: Arc::new(|_| AutoEscape::None),
    };
    let compiled = no_panic(|| CompiledTemplate::new("<reads>", source, &config)).ok()?;
    let mut reads = TemplateReads {
        pure: true,
        ..TemplateReads::default()
    };
    for instructions in std::iter::once(&compiled.instructions).chain(compiled.blocks.values()) {
        let mut idx = 0;
        while let Some(op) = instructions.get(idx) {
            match op {
                // The function read as a value, then called under another name, is a lookup by
                // text just the same.
                Instruction::Lookup(name) if matches!(*name, "lookup" | "query" | "q") => {
                    reads.dynamic = true;
                }
                Instruction::Lookup(name) => {
                    reads.names.insert((*name).to_string());
                }
                Instruction::CallFunction(name, _) if matches!(*name, "lookup" | "query" | "q") => {
                    reads.dynamic = true;
                }
                Instruction::CallFunction(name, _) if !matches!(*name, "range" | "dict") => {
                    reads.pure = false;
                }
                Instruction::ApplyFilter(name, ..) if !PURE_FILTERS.contains(&short(name)) => {
                    reads.pure = false;
                }
                Instruction::PerformTest(name, ..) if !PURE_TESTS.contains(&short(name)) => {
                    reads.pure = false;
                }
                Instruction::CallMethod(..)
                | Instruction::CallObject(..)
                | Instruction::SetAttr(..)
                | Instruction::CallBlock(..)
                | Instruction::Include(..)
                | Instruction::BuildMacro(..)
                | Instruction::FastSuper
                | Instruction::FastRecurse
                | Instruction::LoadBlocks
                | Instruction::ExportLocals => {
                    reads.pure = false;
                }
                _ => {}
            }
            idx += 1;
        }
    }
    Some(reads)
}

/// `a ~ b`. minijinja's own `~` only refuses an operand that is undefined itself and prints a
/// list or mapping holding one as `[1, undefined]`; measured on ansible-core 2.19.12,
/// `'x' ~ [1, nope]` and `'x' ~ {'k': nope}` are undefined reads, like `'x' ~ nope`.
pub(super) fn concat(
    left: minijinja::Value,
    right: minijinja::Value,
) -> Result<minijinja::Value, minijinja::Error> {
    if holds_undefined(&left) || holds_undefined(&right) {
        return Err(minijinja::Error::from(ErrorKind::UndefinedError));
    }
    let shown = |v: &minijinja::Value| {
        if holds_tuple(v) {
            return repr(v);
        }
        // Python's `str` of a float: `nan`, `1e+16`.
        if v.kind() == minijinja::value::ValueKind::Number && !v.is_integer() {
            return to_str(v);
        }
        container_repr(v).unwrap_or_else(|| v.to_string())
    };
    Ok(minijinja::Value::from(format!(
        "{}{}",
        shown(&left),
        shown(&right)
    )))
}

/// What a render wrote through `{{ }}`, which is all a string render needs to know to tell whether
/// the template made one output node: the number of expressions printed and the first one, as a
/// value. Text between the tags is the other kind of node, and the text of the whole render
/// tells those apart (see [`Emitted::single`]).
#[derive(Default)]
pub(super) struct Emitted {
    count: u32,
    first: Option<minijinja::Value>,
    /// Where the render's own output lives. A macro prints into an output of its own.
    top: usize,
    /// The code holds a capture, which prints into the same output through a buffer: the count
    /// is not the number of nodes then.
    captures: bool,
    /// An expression printed `none`, which is no node and so can leave one node of the rest.
    none: bool,
}

/// What a template that makes no more than one node is worth, once it has rendered to `text`.
pub(super) enum Node {
    /// No node at all: the reference's result is `None`.
    None,
    /// Exactly one expression and no text: the reference keeps its type.
    Value(minijinja::Value),
    /// Text, or several nodes: a string.
    Text,
}

impl Emitted {
    /// Whether an expression printed `none`.
    pub(super) fn printed_none(&self) -> bool {
        self.none
    }

    /// The reference joins the nodes of a template into one string, except when there is one node
    /// (its value, as it is) or none (`None`). `text` is what the whole render wrote. An
    /// expression that is the only thing written has written exactly its own text; any more text
    /// means a text node beside it. A capture prints through a buffer into the same output, so
    /// with one in the code the count says nothing: the result is a string, or `None` when nothing
    /// was printed at all.
    pub(super) fn single(self, text: &str) -> Node {
        if self.captures {
            return if text.is_empty() && self.count == 0 {
                Node::None
            } else {
                Node::Text
            };
        }
        match (self.count, self.first) {
            (0, _) if text.is_empty() => Node::None,
            (1, Some(value)) => {
                let shown = container_repr(&value).unwrap_or_else(|| value.to_string());
                if shown == text {
                    Node::Value(value)
                } else {
                    Node::Text
                }
            }
            _ => Node::Text,
        }
    }
}

/// Where `out` lives, to tell the render's own output from the one of a macro it calls.
fn address(out: &minijinja::Output<'_>) -> usize {
    std::ptr::from_ref(out) as usize
}

thread_local! {
    /// The expressions the render running on this thread has printed. A render inside a render, a
    /// lookup that renders a file, saves the outer one's and puts it back: see [`render_counted`].
    static EMITTED: RefCell<Emitted> = RefCell::new(Emitted::default());
}

/// Notes one `{{ }}` the VM is about to print into `out`. Called by the formatter of the
/// environment. A `none` is no node: the reference leaves it out of the result.
pub(super) fn note_emit(out: &minijinja::Output<'_>, value: &minijinja::Value) {
    super::macros::note(value);
    EMITTED.with_borrow_mut(|e| {
        if address(out) != e.top {
            return;
        }
        if value.is_none() {
            e.none = true;
            return;
        }
        if e.count == 0 {
            e.first = Some(value.clone());
        }
        e.count = e.count.saturating_add(1);
    });
}

/// `env.render_named_str`, with `~` routed through [`concat()`]. Compiled once per call, as
/// `render_named_str` does, with the syntax settings given (whitespace included). The only place that
/// decides auto-escape. The environment is the templar's, with the filters and tests the
/// compiled code calls that only the Python helper has ([`Templar::env_for`]). Answers the text,
/// and what the render printed through `{{ }}`.
pub(super) fn render_counted(
    templar: &Templar,
    name: &str,
    source: &str,
    ctx: &minijinja::Value,
    syntax_config: SyntaxConfig,
) -> Result<(String, Emitted), minijinja::Error> {
    let inlined = embedded::inline_lookup_terms(source, false, syntax_config.clone());
    let signed = unary::without_unary_plus(&inlined, false, syntax_config.clone());
    let enclosed = closure::with_includes_enclosed(&signed, syntax_config.clone());
    let unfolded = literals::unfold_comparisons(&enclosed, false, syntax_config.clone());
    let config = TemplateConfig {
        syntax_config,
        // Never by file name: measured on ansible-core 2.19.12, `index.html.j2` holding
        // `{{ "<b>" }}` writes `<b>`.
        default_auto_escape: Arc::new(|_| AutoEscape::None),
    };
    let mut compiled = no_panic(|| CompiledTemplate::new(name, &unfolded, &config))?;
    internal_filter(
        std::iter::once(&compiled.instructions).chain(compiled.blocks.values()),
        Some(source),
    )?;
    let mutating = mutates(&compiled.instructions) || compiled.blocks.values().any(mutates);
    let mut captures = route_calls(&mut compiled.instructions, mutating);
    for block in compiled.blocks.values_mut() {
        captures |= route_calls(block, mutating);
    }
    let env =
        templar.env_for(std::iter::once(&compiled.instructions).chain(compiled.blocks.values()));
    let mut out = String::with_capacity(compiled.buffer_size_hint);
    let mut output = make_string_output(&mut out);
    let outer = EMITTED.replace(Emitted {
        top: address(&output),
        captures,
        ..Emitted::default()
    });
    let run = eval(
        &env,
        &compiled.instructions,
        ctx.clone(),
        &compiled.blocks,
        &mut output,
        compiled.initial_auto_escape,
    );
    let emitted = EMITTED.replace(outer);
    run?;
    Ok((out, emitted))
}

/// The filters the loader writes into the text of `!vault` and `!!binary` values. A template that
/// calls one is refused the way the reference refuses an unknown filter, unless `source` is
/// exactly the loader's wrapper. A playbook can still spell the wrapper itself; that is the
/// ceiling of a name check on text.
fn internal_filter<'a, 's: 'a>(
    code: impl IntoIterator<Item = &'a Instructions<'s>>,
    source: Option<&str>,
) -> Result<(), minijinja::Error> {
    let wrapper = source.is_some_and(|s| {
        crate::yaml::vault_text(s)
            .or_else(|| crate::yaml::binary_text(s))
            .is_some()
    });
    if wrapper {
        return Ok(());
    }
    for instructions in code {
        let mut idx = 0;
        while let Some(op) = instructions.get(idx) {
            if let Instruction::ApplyFilter(name, ..) = op
                && matches!(*name, "volant_unsafe" | "volant_vault" | "volant_binary")
            {
                return Err(bridged::raise(format!("{NO_FILTER}'{name}'.")));
            }
            idx += 1;
        }
    }
    Ok(())
}

/// What a render says when the lexer of minijinja failed on a line it cannot report on.
pub(super) const LONG_LINE: &str =
    "the template has a syntax error on a line too long to be reported";

thread_local! {
    /// Set while [`no_panic`] runs the compiler on this thread, whose panics it reports itself.
    static COMPILING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs the lexer and the parser of minijinja, and turns a panic of theirs into an error, with
/// nothing printed on stderr. Text from a playbook must not be able to stop the run. One input is
/// known to panic there: a syntax error 65,535 characters into a line overflows the sixteen-bit
/// column counter of a debug build.
fn no_panic<T>(
    compile: impl FnOnce() -> Result<T, minijinja::Error>,
) -> Result<T, minijinja::Error> {
    static QUIET: std::sync::Once = std::sync::Once::new();
    QUIET.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !COMPILING.get() {
                previous(info);
            }
        }));
    });
    let outer = COMPILING.replace(true);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(compile));
    COMPILING.set(outer);
    outcome.unwrap_or_else(|_| Err(minijinja::Error::new(ErrorKind::SyntaxError, LONG_LINE)))
}

/// `env.compile_expression(expr)?.eval(ctx)`, with `~` routed through [`concat()`].
pub(super) fn eval_expr(
    templar: &Templar,
    expr: &str,
    ctx: &minijinja::Value,
) -> Result<minijinja::Value, minijinja::Error> {
    crate::profile::count(crate::profile::Counter::Compile, 1);
    let inlined = embedded::inline_lookup_terms(expr, true, SyntaxConfig::default());
    let signed = unary::without_unary_plus(&inlined, true, SyntaxConfig::default());
    let unfolded = literals::unfold_comparisons(&signed, true, SyntaxConfig::default());
    let ast = no_panic(|| parse_expr(&unfolded))?;
    let mut codegen = CodeGenerator::new("<expression>", &unfolded);
    codegen.compile_expr(&ast);
    let (mut instructions, _) = codegen.finish();
    // A one-expression template reaches here without its braces.
    internal_filter([&instructions], Some(&format!("{{{{ {} }}}}", expr.trim())))?;
    let mutating = mutates(&instructions);
    let _ = route_calls(&mut instructions, mutating);
    let env = templar.env_for([&instructions]);
    let mut out = String::new();
    let (value, _) = eval(
        &env,
        &instructions,
        ctx.clone(),
        &BTreeMap::new(),
        &mut make_string_output(&mut out),
        AutoEscape::None,
    )?;
    Ok(value.unwrap_or_default())
}

pub(super) fn convert_error(err: minijinja::Error) -> TemplateError {
    // An operator given an undefined operand is an undefined read (`nope | int + 1` fails
    // `'nope' is undefined`, measured on ansible-core 2.19.12), worded as any other; minijinja
    // names the operand's kind in its message and has no other way to tell it.
    let undefined_operand = err.kind() == ErrorKind::InvalidOperation
        && err.detail().is_some_and(|d| {
            d.starts_with("tried to use ")
                && (d.contains(" unsupported types undefined and ")
                    || d.ends_with(" and undefined"))
        });
    if undefined_operand {
        return convert_error(minijinja::Error::from(ErrorKind::UndefinedError));
    }
    if let Some(python) = zero_division(&err) {
        return TemplateError(format!("Error rendering template: {python}"));
    }
    // Python's `TypeError` for an ordering, worded by `order::compare` in its words already.
    if err.kind() == ErrorKind::InvalidOperation
        && let Some(python) = err
            .detail()
            .filter(|d| d.contains(" not supported between instances of "))
    {
        return TemplateError(format!("Error rendering template: {python}"));
    }
    if err.kind() == ErrorKind::TemplateNotFound
        && let Some(said) = super::include::take_missed()
    {
        return TemplateError(format!("Error rendering template: {said}"));
    }
    // A bridged call's failure is worded in full where it is raised, as the reference words it.
    if let Some(said) = bridged::said(&err) {
        return TemplateError(said.to_string());
    }
    let text = err.to_string() + super::bigint::refusal_note(&err);
    if err.kind() == ErrorKind::UndefinedError {
        return TemplateError(format!("{UNDEFINED} The error was: {text}"));
    }
    TemplateError(text)
}

/// Python's `ZeroDivisionError` for a `/` or a `//` minijinja could not calculate, which it can
/// only refuse for a zero divisor: `division by zero` between integers, `float division by zero`
/// with a float, and the floor division's own two sentences.
fn zero_division(err: &minijinja::Error) -> Option<&'static str> {
    if err.kind() != ErrorKind::InvalidOperation {
        return None;
    }
    let rest = err.detail()?.strip_prefix("unable to calculate ")?;
    let (floor, (lhs, rhs)) = match rest.split_once(" // ") {
        Some(sides) => (true, sides),
        None => (false, rest.split_once(" / ")?),
    };
    let float = [lhs, rhs]
        .iter()
        .any(|side| side.contains(['.', 'e', 'E']) || side.contains("inf"));
    Some(match (floor, float) {
        (false, false) => "division by zero",
        (false, true) => "float division by zero",
        (true, false) => "integer division or modulo by zero",
        (true, true) => "float floor division by zero",
    })
}
