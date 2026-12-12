---
title: Ansible vs Salt, Puppet and Chef
description: How Ansible differs from Salt, Puppet and Chef on agents, languages and push or pull, the state of each open source project, and where Volant fits if you choose Ansible.
---

Ansible, Salt, Puppet and Chef all describe how machines should be configured and bring them to that state. They differ in how they reach the machines, in the language you write, and in who maintains the open source project today. Volant is not a fifth option: it runs Ansible playbooks. It matters only once you have chosen Ansible, and then it changes how long a run takes.

## At a glance

| | Ansible | Salt | Puppet | Chef |
|---|---|---|---|---|
| Written in | Python | Python | Ruby (server partly Clojure) | Ruby |
| You write | YAML playbooks with Jinja2 templates | YAML states with Jinja2 templates | Puppet's declarative language | Ruby recipes and cookbooks |
| On the managed hosts | Nothing permanent: SSH and Python | A `salt-minion` agent, or nothing with `salt-ssh` | A `puppet agent` | A Chef Infra Client |
| How a run starts | Pushed from a controller when you run it | Pushed by the master to its minions, or through `salt-ssh` | Pulled by each agent from the server, every 30 minutes by default | Pulled by each client from the Chef Infra Server, or run alone in local mode |
| Licence of the code | GPL-3.0-or-later | Apache-2.0 | Apache-2.0 | Apache-2.0 |
| Owned by | Red Hat | Broadcom, through VMware | Perforce | Progress |

## Agents or not

Ansible needs no agent: a run opens SSH connections from the controller, does its work and leaves. That makes it quick to start with and suits machines you do not want to install anything on, at the cost of doing the connection work on every run.

Puppet and Chef install an agent that wakes up on a schedule, asks a server what the machine should look like, and corrects any drift on its own. That suits large fleets that must stay converged without anyone starting a run. Salt keeps a persistent connection between its master and the minions, which lets it send commands to many machines at once, and `salt-ssh` gives an agentless mode closer to Ansible's.

## Language

Ansible and Salt both describe the desired state in YAML with Jinja2, which reads easily and needs no programming. Puppet has a language of its own, declarative and strongly structured. Chef recipes are Ruby code, which gives the most freedom and asks the most of the people who write them.

## The open source projects today

The four projects have each changed owner at least once, and the last two years changed what is free to download:

- Puppet's owner, Perforce, moved new Puppet builds to a private location from early 2025. The community answered with [OpenVox](https://github.com/openvoxproject), a fork meant as a drop-in replacement.
- Progress, which owns Chef, [ended the open source Chef Infra Server](https://www.chef.io/blog/chef-infra-server-transitions-to-chef-360-platform) in November 2026, in favour of its Chef 360 platform, and has started to require a licence key for its builds. [Cinc](https://cinc.sh/) publishes free builds of the same open source code.
- Salt is maintained by engineers at Broadcom, which [said in January 2025](https://saltproject.io/blog/2025-01-24-idem-pop-projects-archived/) that it was focusing on Salt's core and archiving side projects.
- Ansible's engine, ansible-core, is developed in the open by Red Hat and the community, and released twice a year.

## Where Volant fits

Ansible's weak point is the time a run takes, because every task on every host starts a Python interpreter and imports the module's code again. Volant is an engine for the same playbooks, written in Rust, that keeps one connection and one agent per host for the whole run. On four Galaxy roles applied to converged hosts it finished in 0.481 s where ansible-core took 27.647 s; on k3s-ansible, where the hosts do real work, in 23.979 s against 52.736 s. [Volant vs ansible-playbook](/docs/compare/ansible-playbook/) goes through what is the same and what is not supported yet.
