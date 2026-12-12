---
title: Volant vs Mitogen for Ansible
description: Mitogen speeds up Ansible as a strategy plugin inside ansible-playbook; Volant replaces the engine. How they differ, and what a Mitogen user changes to try Volant.
---

Mitogen and Volant attack the same cost: `ansible-playbook` starts a Python interpreter and re-imports a module's code on the host for every task. They do it from opposite sides.

[Mitogen for Ansible](https://mitogen.networkgenomics.com/ansible_detailed.html) is a strategy plugin. You keep `ansible-playbook` and point `ansible.cfg` at Mitogen's `mitogen_linear`, `mitogen_free` or `mitogen_host_pinned` strategy. It replaces Ansible's connection layer and module runtime with persistent Python interpreters on the hosts, reached through remote procedure calls over one SSH connection per host. Its documentation expects a 1.25 to 7 times speedup, depending on the network, the modules and the work the hosts do.

Volant replaces `ansible-playbook` itself. The engine, the templating, the variable precedence and the scheduling are written in Rust. On each host a small agent answers common modules in Rust and runs every other module by forking a Python process that already has its imports loaded.

## At a glance

| | Mitogen | Volant |
|---|---|---|
| What it is | A strategy plugin for `ansible-playbook` | An engine that replaces `ansible-playbook` |
| Controller | ansible-core plus Mitogen, in Python | One static binary; ansible-core only when a Python module needs it, downloaded and kept apart |
| Engine (templating, variables, scheduling) | ansible-core's own | Volant's, in Rust, checked against ansible-core 2.19.12 |
| Python modules on the host | Run in a persistent Python interpreter | Run in a child forked from a Python server with its imports loaded |
| Common modules | Python, as in Ansible | `apt`, `systemd`, `file`, `lineinfile`, `stat`, `copy`, facts and others answered in Rust when the arguments allow it |
| Ansible versions | A range of Ansible releases, listed in its documentation | Behaves as ansible-core 2.19.12 |
| Windows hosts | Not covered | Planned |

## Moving from Mitogen to Volant

Volant does not run Mitogen's strategies. A play, an `ansible.cfg` or an `ANSIBLE_STRATEGY` that names `mitogen_linear` or its siblings makes Volant stop before the first connection, with exit code 4, after ansible-core's deprecation notice for strategy plugins outside `ansible.builtin`:

```text
[ERROR]: play 1: strategy 'mitogen_linear' is not supported yet
```

Remove the `strategy` setting, or set it back to `linear`, `free` or `host_pinned`, which Volant runs. Your playbooks need no other change, and they keep working with Mitogen if you go back.

`volant check` lists every playbook of a repository Volant can run, without contacting a host, so you can see the effect before you change anything.

## Speed

Mitogen's figures come from its own documentation and user reports. Volant's come from two workloads measured against ansible-core 2.19.12 with pipelining: 57 times faster on four converged Galaxy roles, 2.2 times on k3s-ansible. The two have not been measured on the same machines yet; a benchmark that runs ansible-core, Mitogen and Volant on the same workloads is in progress, and its figures will be published on the [performance page](/docs/project/performance/).
