---
title: Frequently asked questions
description: Answers about Volant for Ansible users. Whether it is a fork, what it needs on the controller and the hosts, which Ansible it behaves like, how fast it is, and how ready it is.
---

## Is Volant a fork of Ansible?

No. Volant is a new engine, written in Rust, that reads Ansible's formats: playbooks, roles, inventories, `group_vars`, vault and `ansible.cfg`. The templating, the variable precedence and the scheduling are Volant's own, checked against ansible-core. For modules written in Python and for plugins of your own, Volant runs ansible-core's code unchanged.

## Do I have to convert my playbooks?

No. Volant runs the files you have, and they keep working with `ansible-playbook`. There is no import step and no new format.

## Do I need Ansible installed?

No. `volant` is one binary that carries the agents it uploads to your hosts. When a playbook needs a Python module, Volant downloads its own Python and ansible-core, about 155 MB, checks every file against a hash pinned in the release, and keeps them under `~/.local/share/volant`. See [The managed runtime](/docs/reference/runtime/).

## What do my hosts need?

Linux on x86_64 or arm64, an SSH server, and a Python 3 interpreter for the modules that run in Python. The host does not need ansible-core. `become` needs `sudo` or `su`. Volant uploads a small agent with the first task and caches it under `~/.ansible/tmp`. See [Installation](/docs/start/installation/).

## Which Ansible does it behave like?

ansible-core 2.19.12. Volant's tests replay recordings of ansible-core and compare the output byte for byte, so a playbook that behaves differently under Volant is a bug. [Decision record 0002](/docs/decisions/0002-ansible-core-2-19-as-reference/) explains the choice.

## How much faster is it?

It depends on how much of a run is Ansible's own overhead. On four Galaxy roles applied to two converged hosts, Volant took 0.481 s where ansible-core 2.19.12 with pipelining took 27.647 s, 57 times faster. On k3s-ansible, where the hosts restart services and run install scripts, it took 23.979 s against 52.736 s, 2.2 times faster. See [Performance](/docs/project/performance/).

## Will my playbook run?

Run `volant check .` at the root of your repository. It gives every playbook a verdict without contacting a host. Most of what Volant does not support yet stops a run before the first connection, with exit code 4. See [Will my playbook run?](/docs/start/compatibility/).

## Can I keep typing `ansible-playbook`?

Yes. `volant shims install` links the `ansible-*` command names to `volant`, so scripts, CI jobs and tools such as Molecule run Volant without a change. See [Ansible command names](/docs/start/ansible-command-names/).

## Do collections and Galaxy roles work?

Yes, once they are installed. `volant galaxy` installs collections and roles without Python, and `volant runtime install --collections NAME` adds a collection to the managed runtime. Volant does not install anything during a run.

## Does it work with Windows hosts?

Not yet. Linux hosts over SSH and local connections come first, and network devices run through ansible.netcommon's connections. Windows hosts and a Windows controller are on the [roadmap](/docs/project/roadmap/).

## I use Mitogen. Can I use both?

Not in the same run: Volant replaces `ansible-playbook`, and it refuses Mitogen's strategies before connecting. Remove the `strategy` setting to try Volant. See [Volant vs Mitogen](/docs/compare/mitogen/).

## Is it ready for production?

Not yet. Volant is pre-alpha: it runs real playbooks end to end, but not every playbook, and it has no support contract. Try it on hosts you can afford to touch, or replay recorded runs without touching any host, as [Switch without risk](/docs/start/switch-without-risk/) describes. The word `alpha` in version numbers such as `0.1.0-alpha.14` is how semantic versioning marks a pre-release; it does not mean the project has left pre-alpha.

## Does Volant collect telemetry?

No. Volant makes no network call other than the ones your playbook asks for and the download of its runtime.

## What licence is it under?

GPL-3.0-or-later, like Ansible. The crates that only describe a public interface for other programs are MIT OR Apache-2.0. See [decision record 0001](/docs/decisions/0001-gpl-3-0-or-later-license/).
