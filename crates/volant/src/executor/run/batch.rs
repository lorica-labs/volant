// SPDX-License-Identifier: GPL-3.0-or-later

use crate::value::Value;
use crate::value::{FromAgent, TaskResult};
use tokio::sync::watch;
use volant_protocol::{BatchOutcome, Task, ToAgent};

use crate::executor::CANCEL_GRACE;
use crate::python::Union;

use super::blob::{blob_failure, blob_preflight};
use super::channel::AgentChannel;
use super::output::{
    TTY_KEY, add_output_lines, drop_internal_keys, give_terminals, summarise_exception,
};

/// Sends one batch to the agent and collects what comes back, by position in `tasks`.
///
/// Anything the agent asked to show on the way lands in `logs`, already prefixed with the host,
/// for the caller to put on the coordinator's queue under this batch's `no_log`.
#[expect(
    clippy::too_many_arguments,
    reason = "the batch, the link it goes over and the blob it needs there first"
)]
pub(in crate::executor) async fn run_agent_batch<C: AgentChannel>(
    link: &mut C,
    host: &str,
    id: u64,
    tasks: Vec<Task>,
    blob: Option<&Union>,
    files: &[(String, crate::action_plugins::FileBlob)],
    stop: &mut watch::Receiver<bool>,
    stop_broken: &mut bool,
    logs: &mut Vec<String>,
) -> (Vec<Option<TaskResult>>, Result<BatchOutcome, String>) {
    let started = std::time::Instant::now();
    let placed = blob_preflight(link, host, &tasks, blob, files, logs).await;
    if let Some(ledger) = link.timings() {
        ledger.blob_micros += crate::profile::micros(started);
    }
    if let Err(err) = placed {
        return blob_failure(err, tasks.len());
    }
    send_batch(link, host, id, tasks, stop, stop_broken, logs).await
}

/// [`run_agent_batch`] from the point where what the batch needs is on the host.
///
/// A batch with no task in it is not sent: every step of it may have failed on its interpreter
/// already, and an agent answers an empty batch `Completed` with nothing else.
pub(super) async fn send_batch<C: AgentChannel>(
    link: &mut C,
    host: &str,
    id: u64,
    mut tasks: Vec<Task>,
    stop: &mut watch::Receiver<bool>,
    stop_broken: &mut bool,
    logs: &mut Vec<String>,
) -> (Vec<Option<TaskResult>>, Result<BatchOutcome, String>) {
    // A Python module registers the run's secrets its arguments hold before it runs, through
    // `run_module(secrets=)`, as `module_common` finds them in the arguments' JSON.
    if crate::secrets::any() {
        for task in &mut tasks {
            if let Some(payload) = &mut task.payload {
                let args = serde_json::to_string(&task.args).unwrap_or_default();
                payload.secrets = crate::secrets::in_json(&args);
            }
        }
    }
    // Asked for only when a task wants a terminal: working the line out can cost an `ssh -G`.
    let wants =
        |t: &Task| t.args.get(TTY_KEY) == Some(&serde_json::Value::from(&Value::Bool(true)));
    let close = if tasks.iter().any(wants) {
        link.tty_close().await
    } else {
        None
    };
    give_terminals(&mut tasks, close);
    let mut received: Vec<Option<TaskResult>> = vec![None; tasks.len()];
    if tasks.is_empty() {
        return (received, Ok(BatchOutcome::Completed));
    }
    let started = std::time::Instant::now();
    let modules: Vec<String> = tasks.iter().map(|t| t.module.clone()).collect();
    // The agent's own time, taken off the round trip so what is left is the wire's.
    let mut agent: u64 = 0;
    if let Err(err) = link.ask(&ToAgent::RunBatch { id, tasks }).await {
        return (received, Err(format!("sending batch: {err}")));
    }
    let ended = loop {
        let msg = tokio::select! {
            msg = link.answer() => msg,
            res = stop.changed(), if !*stop_broken => {
                if res.is_err() {
                    *stop_broken = true;
                    continue;
                }
                link.stop_batch(id, CANCEL_GRACE).await;
                break Ok(BatchOutcome::Cancelled { at: 0 });
            }
        };
        match msg {
            // A frame of another batch is a late answer to one this link gave up on, and
            // belongs to nothing awaited here.
            Ok(Some(FromAgent::TaskResult { batch, .. } | FromAgent::BatchDone { batch, .. }))
                if batch != id => {}
            Ok(Some(FromAgent::TaskResult {
                index,
                mut result,
                ran,
                ..
            })) => {
                if let Some(ledger) = link.timings() {
                    // The host's own figure, so added without trusting it to fit.
                    agent = agent.saturating_add(ran.as_ref().map_or(0, |r| r.micros));
                    let module = modules.get(index).cloned().unwrap_or_default();
                    ledger.ran.push((index, module, ran));
                }
                if let Some(slot) = received.get_mut(index) {
                    received_result(&mut result, modules.get(index).map_or("", String::as_str));
                    *slot = Some(result);
                }
            }
            // Only `stop_batch` above asks for a cancel, and it consumes the answer. One that
            // arrives here was never asked for: an agent whose stdin reader died reads its own
            // end of input as a cancel.
            Ok(Some(FromAgent::BatchDone {
                outcome: BatchOutcome::Cancelled { .. },
                ..
            })) => break Err("the agent cancelled a batch nobody cancelled".to_string()),
            Ok(Some(FromAgent::BatchDone { outcome, .. })) => break Ok(outcome),
            // Collected rather than printed: a line the agent asked to show belongs on the
            // coordinator's queue with everything else this batch shows, which is the only
            // place the `no_log` policy can see it. `FromAgent::Log` carries no task index, so
            // the caller decides for the whole batch.
            Ok(Some(FromAgent::Log { message, .. })) => logs.push(format!("[{host}] {message}")),
            Ok(Some(
                FromAgent::Ready { .. }
                | FromAgent::BlobState { .. }
                | FromAgent::PutFileDone { .. }
                | FromAgent::FileBytes { .. },
            )) => {}
            Ok(None) => {
                if died(link, &mut received).await {
                    break Ok(BatchOutcome::Completed);
                }
                break Err(format!(
                    "agent stopped before the batch finished{}",
                    link.stderr_note()
                ));
            }
            Err(err) => {
                if died(link, &mut received).await {
                    break Ok(BatchOutcome::Completed);
                }
                break Err(format!("reading from the agent: {err}"));
            }
        }
    };
    if let Some(ledger) = link.timings() {
        ledger.wire_micros += crate::profile::micros(started).saturating_sub(agent);
    }
    (received, ended)
}

/// Whether the agent stopped mid-batch the way a module that dies does in the reference: the
/// process behind the link ended on its own, and not by `ssh` losing the connection. The first
/// task with no answer then fails with the reference's result for a module that printed no
/// result, measured on ansible-core 2.19.12 with `kill $PPID` from `shell`: `rc` 143,
/// `module_stderr` `Terminated` (the shell's report), `module_stdout` what came after the last
/// frame. The tasks after it never ran and are not reported.
async fn died<C: AgentChannel>(link: &mut C, received: &mut [Option<TaskResult>]) -> bool {
    let Some((rc, stdout)) = link.ended().await else {
        return false;
    };
    if let Some(slot) = received.iter_mut().find(|r| r.is_none()) {
        let stderr = match rc {
            137 => "Killed\n",
            143 => "Terminated\n",
            _ => "",
        };
        let mut result = TaskResult(
            crate::value::json!({
                "changed": false,
                "failed": true,
                "module_stderr": stderr,
                "module_stdout": stdout,
                "msg": "Module result deserialization failed: No start of json char found",
                "rc": rc,
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        );
        summarise_exception(&mut result);
        *slot = Some(result);
    }
    true
}

/// Where one host's batch ids start for one play: a range 2^32 wide, handed out once per
/// process, so no id is used twice on a link. Links outlive the play that opened them and are
/// shared by every driver that reaches the host, and a batch reads only the frames of its own id:
/// an id seen again would take a late frame left on the link for its own.
pub(in crate::executor) fn first_batch_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1 << 32, std::sync::atomic::Ordering::Relaxed)
}

/// A result as the agent sent it, made into the one the run reads.
fn received_result(result: &mut TaskResult, module: &str) {
    if let Some(refused) = super::raise::refused_text(result) {
        *result = refused;
        return;
    }
    drop_internal_keys(result);
    super::exported::mark_parsed(result, module);
    add_output_lines(result);
    summarise_exception(result);
    super::deprecation::register_deprecations(result);
    crate::python::add_registered(result, module);
    super::deprecation::keep_value_tags(result);
}
