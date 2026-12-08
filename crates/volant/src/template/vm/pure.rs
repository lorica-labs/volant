// SPDX-License-Identifier: GPL-3.0-or-later
//! Which steps of compiled code answer the same every time over the same values: what lets
//! `resolve_vars` keep a render for the next host.

use minijinja::machinery::Instruction;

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

/// Whether `op` calls nothing that could answer differently over the same values: no function but
/// `range` and `dict`, no method, filter or test outside the pure ones, no macro, include, block
/// or attribute write.
pub(super) fn allows(op: &Instruction<'_>) -> bool {
    match op {
        Instruction::CallFunction(name, _) => matches!(*name, "range" | "dict"),
        Instruction::ApplyFilter(name, ..) => PURE_FILTERS.contains(&short(name)),
        Instruction::PerformTest(name, ..) => PURE_TESTS.contains(&short(name)),
        Instruction::CallMethod(..)
        | Instruction::CallObject(..)
        | Instruction::SetAttr(..)
        | Instruction::CallBlock(..)
        | Instruction::Include(..)
        | Instruction::BuildMacro(..)
        | Instruction::FastSuper
        | Instruction::FastRecurse
        | Instruction::LoadBlocks
        | Instruction::ExportLocals => false,
        _ => true,
    }
}
