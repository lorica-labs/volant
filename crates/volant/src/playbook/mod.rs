// SPDX-License-Identifier: GPL-3.0-or-later
//! Playbook loading: plays and tasks, with the keywords this release supports.

mod action;
mod argspec;
mod collection;
mod connect;
mod deferred;
mod deprecations;
mod fields;
mod import;
mod include;
mod keywords;
mod load;
mod model;
mod origin;
mod play;
mod register;
mod rendering;
mod splat;
pub(crate) use splat::with_module;
mod task;

pub use argspec::AskedSpec;
pub(crate) use argspec::PlaySpec;
pub(crate) use collection::dirs_beside;
pub use deferred::{BOOLEAN_KEYWORDS, Deferred};
pub(crate) use deprecations::{
    deprecate_arg_reads, deprecate_conditional_template, deprecate_ignore_string,
    deprecate_injected_fact, deprecate_once, deprecate_play_hosts, deprecate_reads, deprecate_vars,
    deprecation_header, deprecation_header_once, note_header_said, note_shown_deprecation,
    note_shown_deprecations, print_deprecation, print_deprecation_line, set_deprecation_warnings,
    shown_by,
};
pub use fields::Debugger;
pub(crate) use fields::{
    MUST_BE_STRINGS, MUST_BE_STRINGS_HELP, NOT_A_CONDITION, broken_condition, invalid_variable_name,
};
pub(crate) use include::{invalid_attribute_failed, set_invalid_attribute_failed};
pub use keywords::{BECOME_METHODS, Flag, META, is_meta};
pub(crate) use keywords::{
    names_no_action, possibly_all_template, python_repr, python_str_repr, stray_raw_params,
};
pub(crate) use load::{
    REMOTE_SRC_HELP, TaskFileRefused, base_dir, imported_refusal, parse_handlers_file,
    parse_tasks_file, refused_in_file, unreadable_file, unreadable_line,
};
pub use load::{load, load_rendering, parse};
pub use model::{Apply, Block, HandlerTask, Play, PlayTask, Playbook, TaskOrBlock, Throttle};
pub(crate) use origin::Located;
pub use origin::Origin;
pub(crate) use play::parse_role_entries;
pub(crate) use register::NAMES_HELP;
pub use register::{Projection, Register};
pub use rendering::Rendering;

#[cfg(test)]
mod tests;
