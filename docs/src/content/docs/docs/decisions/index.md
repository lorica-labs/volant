---
title: Decision records
description: The decisions that shape what Volant users see, and why they were taken.
sidebar:
  label: About decision records
  order: 0
---

A decision record explains one choice that affects Volant's users: what the situation was, what was decided, and what follows from it. The records use the [MADR](https://adr.github.io/madr/) format and are numbered in the order they were taken.

A record is not rewritten once it is accepted. When a later decision changes it, the status line says so and links to the new record. Measurements taken after the decision are added as dated sections at the end.

| Record | Decision |
|---|---|
| [0001](/docs/decisions/0001-gpl-3-0-or-later-license/) | License the repository under GPL-3.0-or-later. Interface crates are the exception, see 0009. |
| [0002](/docs/decisions/0002-ansible-core-2-19-as-reference/) | Reproduce ansible-core 2.19, and treat any difference as a bug. Replaced by 0013. |
| [0003](/docs/decisions/0003-ansible-version-reports-the-reference-release/) | `ansible_version` reports the reference release; `volant_version` reports Volant's. |
| [0004](/docs/decisions/0004-become-runs-a-second-agent-under-sudo/) | `become` starts a second agent under `sudo`. |
| [0005](/docs/decisions/0005-fork-permits-span-host-local-batches/) | A host keeps its fork permit across host-local steps, behind the `batching` option. |
| [0006](/docs/decisions/0006-warm-python-path/) | Send one union blob of Python modules per run, and fork them from a warm server. |
| [0007](/docs/decisions/0007-action-plugins/) | Run action plugins as a sequence of sub-tasks driven by the controller. |
| [0008](/docs/decisions/0008-native-modules-and-speed/) | Answer common modules natively in the agent, hand the rest to Python, and share one ssh connection per host. |
| [0009](/docs/decisions/0009-interface-crates-mit-or-apache/) | Keep the engine under GPL-3.0-or-later, and license crates that describe a public interface MIT OR Apache-2.0. |
| [0010](/docs/decisions/0010-core-version-profiles/) | Let a project choose the ansible-core release Volant reproduces (`2.19` or `latest`), keep what Ansible removed with a warning, and list what an upgrade changes (`volant upgrade-plan`). |
| [0011](/docs/decisions/0011-extensions-and-eject/) | Extend Ansible only through keys a command can lower back to plain Ansible (`volant eject`, `volant check --portable`). |
| [0012](/docs/decisions/0012-galaxy-http-and-archives/) | `volant galaxy` fetches over HTTP in process (`ureq`, `rustls`, the system CA store) and unpacks with the `tar` and `flate2` crates; `git` and `gpg` stay external. |
| [0013](/docs/decisions/0013-ansible-core-2-22-as-reference/) | Reproduce ansible-core 2.22.1, one reference release at a time. |
