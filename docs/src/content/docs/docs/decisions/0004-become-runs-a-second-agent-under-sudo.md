---
title: "`become` runs a second agent under `sudo`"
description: "How become works in Volant: a second agent started under sudo for each target user. Decision record 0004."
sidebar:
  label: "0004 · become under sudo"
  order: 4
---

| Status | Date |
|---|---|
| accepted; the bound on live connections is superseded by [ADR 0005](/docs/decisions/0005-fork-permits-span-host-local-batches/) and the method list is extended to `su` (see the update of 2026-10-24) | 2026-09-09 |

## Context

Ansible escalates privileges per task, wrapping each module invocation in `sudo`. Volant runs tasks through a long-lived agent per host, so wrapping each task would mean either an agent that calls `sudo` for every module, or an agent that is itself privileged for the whole play.

## Decision

The controller opens one agent connection per (host, target user). A task with `become` runs through the agent started as `sudo -H <form> -u <user> -- volant-agent`, where `<form>` is `-n` or `-k -S -p ''` as the probe described below decides; tasks without it keep the unprivileged agent. Only `sudo` is supported; other methods are not supported yet and stop the run. The agent itself does not know about escalation.

## Consequences

- A change of target user between two consecutive tasks ends the batch; the common case, a whole play under `become`, keeps one batch.
- The form of the `sudo` invocation is settled by a probe, not by whether a password was supplied. A `sudo` that needs no authentication does not read its standard input, so on a host with a cached authentication or a `NOPASSWD` rule, a password written there is left on the pipe and the *agent* reads it as the header of its first frame. The controller therefore asks `sudo -n` first and only falls back to `sudo -k -S -p ''` once `sudo` has itself rejected the request for want of authentication. Guessing the form from the password alone hangs the link, and only on the second escalated connection inside the timestamp window, which is why the probe is not optional.
- The password, when one is given, is written once to `sudo`'s standard input and never appears in a command line, a log or a result. The two types that carry it have hand-written `Debug` implementations that print `<redacted>`, so a `-vvv` dump cannot leak it, and `sudo`'s own captured standard error is scrubbed of it before it can reach a message.
- A failed escalation is a failed task, not an unreachable host: the connection worked.
- Live agent connections per host are not bounded. `forks` bounds how many hosts run at once, not how many links one host holds, and the map keeps one link per distinct target user until the recap, each of them a separate `ssh` process. An escalated link also costs one extra `ssh` connection for the probe, two when a password is wanted. This decision adds no connection multiplexing: every link is its own `ssh` process, and a wide inventory pays for each of them separately.
- `su`, `doas`, `pbrun` and the rest can be added as other ways to start the agent, without a protocol change.

## Update, 2026-10-24

`su` is supported since 2026-10-16 ([#333](https://github.com/lorica-labs/volant/pull/333)), and over a `local` connection since 2026-10-23 ([#755](https://github.com/lorica-labs/volant/pull/755)). It starts the agent the same way as `sudo`, which is the extension the last consequence above expected, and it needs no protocol change. `doas`, `pbrun` and the other methods are still refused. [Privilege escalation](/docs/hosts/connections/#become) describes both methods.

The bound on live connections changed twice after this record. [ADR 0005](/docs/decisions/0005-fork-permits-span-host-local-batches/) tied them to the fork permit. Since 2026-09-22 ([#178](https://github.com/lorica-labs/volant/pull/178)) a host holds its own link plus at most one escalated link, whatever the number of target users in the play. An escalation to a different user replaces the escalated link in hand.
