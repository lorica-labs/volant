---
title: Roadmap
description: What Volant is working toward, release by release, and where to pick up work.
---

Volant is in pre-alpha. The [Volant roadmap board](https://github.com/orgs/lorica-labs/projects/1) holds the plan as GitHub issues, grouped by milestone. Each issue says what to build, how ansible-core 2.19.12 behaves, how to check the result, and where to start in the code, so anyone can take one. The [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) records what actually shipped.

## What comes next

| Milestone | What it brings |
|---|---|
| [Internal work](https://github.com/lorica-labs/volant/milestone/9) | Shorter executor functions, declarative tables, memory use |
| [Network devices](https://github.com/lorica-labs/volant/milestone/8) | network_cli, netconf and httpapi, paramiko_ssh and the other stdout callbacks |
| [Windows controller](https://github.com/lorica-labs/volant/milestone/6) | `volant.exe`, the engine running on Windows |
| [Windows hosts](https://github.com/lorica-labs/volant/milestone/7) | winrm, psrp, runas and the PowerShell modules |
| [Beyond ansible-playbook](https://github.com/lorica-labs/volant/milestone/13) | Opt-in features ansible-playbook does not have: plan and apply, resume, runs that survive a lost link, a documented event stream |

Already shipped: the command suite (`volant adhoc`, `vault`, `inventory` and the `ansible-*` command names), the safe switch (record, replay and `volant.lock`), container connections, and `volant galaxy`, `volant pull` and `volant console` in Rust. The [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) says which release brought each.

[Parity gaps](https://github.com/lorica-labs/volant/milestone/12) lists the differences from ansible-core found so far. They are not tied to a release, and any of them can be fixed at any time. [Parity gaps, third pass](https://github.com/lorica-labs/volant/milestone/14) holds the ones measured in October 2026: a playbook that gives another result, exit code or output under Volant.

## Taking an issue

Comment on the issue before you start, so two people do not do the same work. `size/S` is about a day, `size/M` a few days, `size/L` a week or more, and `good first issue` marks a gentle start. [CONTRIBUTING.md](https://github.com/lorica-labs/volant/blob/main/CONTRIBUTING.md) covers the setup and the checks.

Something missing that blocks you? [Open a feature request](https://github.com/lorica-labs/volant/issues/new?template=feature.yml) or start a thread in [Discussions](https://github.com/lorica-labs/volant/discussions).
