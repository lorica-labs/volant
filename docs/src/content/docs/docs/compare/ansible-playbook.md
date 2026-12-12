---
title: Volant vs ansible-playbook
description: How Volant compares with ansible-playbook. The same playbooks, inventories and options, runs 2 to 57 times faster on the measured workloads, and what Volant does not support yet.
---

Volant is not a new automation language. It runs the playbooks, roles, inventories and `ansible.cfg` you already have, and takes the options of `ansible-playbook`. The difference is the engine underneath: Volant is written in Rust and keeps one connection and one agent per host for the whole run, where `ansible-playbook` starts a Python interpreter on the host for every task.

## At a glance

| | ansible-playbook | Volant |
|---|---|---|
| Playbook format | YAML playbooks, roles, collections | The same files, read as they are |
| Command line | `ansible-playbook` | `volant playbook`, with the same options, or `ansible-playbook` through [Ansible command names](/docs/start/ansible-command-names/) |
| Controller | Python with ansible-core installed | One static binary; Python and ansible-core are downloaded on first use, only when a playbook needs a Python module |
| Per task on a host | Build the payload, send it, start Python, import, run | Send the task over the open link; answer it in Rust or fork a Python process that has its imports loaded |
| Managed hosts | Linux, Windows, network devices | Linux over SSH and local connections; network devices through ansible.netcommon; Windows later |
| Reference behaviour | Itself | ansible-core 2.19.12: any difference is a bug |
| Licence | GPL-3.0-or-later | GPL-3.0-or-later |

## Speed

On four Galaxy roles applied to two converged Ubuntu hosts, Volant took 0.481 s where ansible-core 2.19.12 with `pipelining = True` took 27.647 s. On the official k3s-ansible playbook, which restarts services and runs install scripts on every pass, it took 23.979 s against 52.736 s. The gap is largest where `ansible-playbook` spends its time on the machinery around each module, and smallest where the playbook does real work on the host. The [performance page](/docs/project/performance/) has the method and the commands that reproduce both figures.

## Compatibility

Volant's test suite lists every keyword, option and plugin of ansible-core 2.19.12 and checks what Volant does with each. 551 of the 556 run today, and the five others are marked for later, mostly Windows parts. Recorded runs of ansible-core are replayed under Volant and compared byte for byte. The [support matrix](/docs/reference/parity/) has every row.

Most of what Volant does not support is named before it connects to a host, and the run stops with exit code 4 before anything changes. A few gaps are not caught that way; [Will my playbook run?](/docs/start/compatibility/) lists them.

## When to stay on ansible-playbook

- Your hosts are Windows machines, or the play needs a connection or callback the support matrix marks as later.
- Your plays escalate with a `become_method` other than `sudo` and `su`, such as `doas`.
- You need a support contract from a vendor. Volant is pre-alpha and has none.

## Trying it without risk

`volant check` gives a verdict for every playbook of a repository without contacting a host. To go further, record real `ansible-playbook` runs and replay them under Volant without touching a host: [Switch without risk](/docs/start/switch-without-risk/) walks through it. Your files keep working with `ansible-playbook`, so going back is a matter of running the other command.
