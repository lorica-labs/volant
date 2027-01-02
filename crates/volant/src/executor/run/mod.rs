// SPDX-License-Identifier: GPL-3.0-or-later
//! Running one task and judging its result, on the controller as well as on the agent.

mod argspec;
mod async_job;
mod batch;
mod blob;
mod channel;
mod conditions;
mod controller;
mod deprecation;
pub(crate) use deprecation::deprecated_read;
mod exported;
mod failed;
mod host_variables;
mod include_vars;
mod interpreter;
mod judge;
mod links;
mod local;
mod marked;
mod noted;
mod output;
pub(crate) use output::splitlines;
mod plugin;
mod projections;
mod protomatter;
mod raise;
mod record;
mod register;
pub(super) mod replayed;
mod retry;
mod transfer;
mod typed;

pub(super) use argspec::refusal;
pub(super) use async_job::{AgentLook, Polled, SHOWN, announce_retry, poll_job, polls, shown};
pub(super) use batch::{first_batch_id, run_agent_batch};

pub(super) use channel::Relinker;
pub(super) use conditions::holds;
pub(crate) use controller::utc_timestamp;
pub(super) use controller::{interrupted, pause_lines};
pub(in crate::executor) use exported::export_order;
pub(crate) use exported::{PARSED_KEY, WARNINGS_KEY};
pub(super) use failed::{FailedView, failed_result_value, failed_task_value};
pub(crate) use host_variables::HOST_VARIABLES_KEY;
pub(super) use host_variables::{lay_given, record_host_variables};
pub(super) use interpreter::{
    Asked, DISCOVERED_INTERPRETER, Fallback, Found, action_fqcn, asked_interpreter,
    discovers_interpreter, discovery_due, fallback, python_for, running_host_vars,
    silent_discovery, stamp_discovery, step_task, step_tasks, unsent,
};
pub(super) use judge::{break_after, broke_before, empty_loop_result, finish, loops, task_fails};
pub use links::LocalPool;
pub(super) use links::{item_link, link_for, release_at_barrier, reset_host};
pub(super) use local::{run_local, set_fact_names};
pub(super) use noted::{note_ahead, register_noted};
pub(super) use output::asks_to_be_hidden;
pub(in crate::executor) use output::display_line;
pub(crate) use output::{DEPRECATION_TEXT, RAISED_FAIL, RAISED_SKIP, drop_internal_keys};
pub(super) use output::{classify, classify_as};
#[cfg(test)]
pub(super) use plugin::protocol_task;
pub(super) use plugin::{PluginStart, run_plugin_attempts, run_plugin_group, wait_or_stop};
pub(crate) use plugin::{configured_pipelining, pipelining_configured};
pub(super) use projections::{lay_previous, lay_registered, settle, settle_over};
pub(super) use protomatter::DEBUG as PROTOMATTER_DEBUG;
pub(super) use record::{
    FACT_HOST_KEY, fact_targets, record_facts, record_inventory_results, record_local_facts,
    record_registered, record_unrun,
};
pub(super) use register::{
    handler_names, keep_item_tags, notified_handlers, registered_item, registered_summary,
    registered_value, take_warnings,
};
pub(super) use replayed::Replayed;
pub(crate) use retry::RAISED_KEY;
pub(super) use retry::{
    Attempt, ItemRetry, RetryLine, item_by_item, judge_attempt, local_timed_out, retry_plans,
};
pub(super) use typed::restore as restore_dates;

#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
