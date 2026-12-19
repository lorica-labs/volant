---
title: How we test that Volant behaves like ansible-core
description: The recordings, the support matrix, the YAML corpus and ansible-core's own integration targets, and what each of them misses.
date: 2026-12-03
---

Volant claims to run existing playbooks the way `ansible-playbook` runs them. A claim like that is cheap to make, so this post describes how it is checked, with the numbers as of 0.1.0-alpha.14, and where the checks stop.

_Since 0.1.0-beta.5, the reference is ansible-core 2.22.1. The text below describes the checks as they were on 3 December 2026._

The reference is ansible-core 2.19.12. Nothing in the test suite says what Volant should print: ansible-core ran the input once, its answer was saved in the repository, and the test runs Volant on the same input and compares. Nobody edits a recording by hand. To change one, you change the input and record again with ansible-core installed.

## Recorded runs

The largest set is 490 scenarios. Each one is a directory with a playbook, an inventory and a `case.yml` naming the command-line arguments. The test compares the exit code and the whole standard output, byte for byte, with timings masked. A scenario can ask to be replayed under `--check`, `--diff` or both, and each mode is recorded separately.

Comparing the full output catches small things. A warning worded differently, a task name rendered one step too early, or a `changed` count off by one on a single host all fail the test.

Beside the scenarios sit about two thousand template expressions, rendered by both engines and compared value by value, inventory recordings (hosts, groups, variables and what each host pattern selects), 67 `ansible-galaxy` commands run against a local fake Galaxy server, and the answers of the native modules on a real machine.

One CI job runs a `debian:stable-slim` container with no Python and no ansible. It links the `ansible-*` command names to the static `volant` binary and runs shell scripts that call `ansible-playbook`, `ansible-vault`, `ansible-inventory` and the rest, written the way a user would write them. Their output is compared with what ansible-core printed.

## The support matrix

The second check covers names. A test lists every keyword, command-line option, module, filter, test, lookup and plugin that ansible-core 2.19.12 ships, plus everything in the collections of the `ansible` 12.3.0 package, and asks the engine what it does with each one. Today 551 ansible-core rows run and 5 are marked `later` (Windows parts, other connection types and other callbacks). On the collection side, 11,634 rows run and 243 are `later`.

A row marked `runs` means the engine knows the name. It does not mean every argument of that module works, which is why the compatibility page keeps a separate list of known gaps, each with an issue.

## The YAML corpus

Playbooks are YAML, and YAML loaders disagree on more than you would expect. A weekly job loads about eleven thousand files with Volant's loader and with ansible-core's and compares the values. The files come from the collections in the `ansible` package, ansible-core's own test tree, and pinned commits of kubespray, debops, ceph-ansible, openstack-ansible and others. The list of known differences is empty.

## ansible-core's integration targets

ansible-core ships its own integration tests: playbooks and scripts full of `assert`, written by its maintainers to pin down its behaviour. A weekly job runs them under ansible-core and under Volant. A target that passes under ansible-core and fails under Volant is a difference, even when there is no output to compare.

The last run covered 320 targets. 208 passed under both engines and 10 differed. The other 102 fail under ansible-core itself in that environment, so they say nothing about Volant either way. Six of the ten differences have an open issue each. The other four are new since mid-November, and the job fails until each one is fixed or filed.

## Real projects

The recordings are small playbooks written to isolate one behaviour. Real projects check what the small cases missed. `volant check` gives a verdict for every playbook of a repository without connecting to a host, and it was tried on k3s-ansible, kubespray and two ansible-lockdown benchmarks. The Molecule test of `geerlingguy.nginx` ran five times under both engines with identical recaps on every pass. For your own playbooks, the record callback saves real `ansible-playbook` runs and `volant shadow replay` runs Volant against them without touching a host, then reports any task whose result differs.

## What none of this catches

Every comparison above checks something someone thought to record. A module argument nobody exercised, a filter called with an unusual type, or an interaction between two features that no scenario combines can still differ. Windows hosts, network devices and the remaining connection types are not covered at all yet.

That is the reason for `volant check` and shadow replays: they move the test to your playbooks. If one of yours gives a different result, open an issue with the playbook and both outputs. It becomes a scenario, and the difference cannot come back without a test failing.
