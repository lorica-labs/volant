---
title: Maintenance and longevity
description: How often Volant ships, which ansible-core it follows, and what happens to your playbooks if you leave or the project stops.
---

This page lists what you can rely on if you run your playbooks with Volant, and what it costs to go back to `ansible-playbook`.

## Who works on it

Volant has one maintainer and a regular outside contributor. Every change, the maintainer's included, goes through a pull request and the full CI before it reaches `main`. Bringing on a second maintainer with merge rights is a goal for 2027.

## How often it ships

Volant is in alpha. Twelve releases shipped between September and December 2026, each one cut by release-plz and built by cargo-dist, with a checksum file and a provenance attestation for every archive. The [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) lists what each release changed.

Before a change merges, CI runs the test suite on Linux and macOS, runs playbooks over SSH against real containers, builds the static musl controller, and compares the engine's output with recordings from ansible-core. [Tests](/docs/project/tests/) describes each of these.

While Volant is in alpha, a command-line option or a `[volant]` setting can still change between releases, and the changelog says so when it happens. A playbook that gives a different result under Volant than under `ansible-playbook` is a bug, whatever the release.

## Which ansible-core it follows

Every behaviour is measured against ansible-core 2.19.12, and the [support matrix](/docs/reference/parity/) shows the result row by row. A later ansible-core release will come as a new profile, picked with `[volant] core_version` (see [decision 0010](/docs/decisions/0010-core-version-profiles/)), so a project keeps the behaviour it was tested with until it asks for the new one. Today 2.19 is the only profile.

## Going back to ansible-playbook

Your playbooks, roles, inventories and `ansible.cfg` stay plain Ansible files. Volant adds no syntax of its own, and ansible-core ignores a `[volant]` section in `ansible.cfg`, so anything that runs under Volant also runs under `ansible-playbook`.

Volant writes files into a project only when you ask it to: `volant.lock` when you run [`volant lock`](/docs/reference/cli/lock/), and run recordings when you turn on the [record callback](/docs/start/switch-without-risk/). Both can be deleted.

If you installed the [`ansible-*` command names](/docs/start/ansible-command-names/), `volant shims remove` takes them away and your scripts reach ansible-core again. Nothing else needs undoing.

## If the project stops

Volant is GPL-3.0-or-later. The source, the published crates on crates.io and the release archives stay available, and anyone may fork the code, build it with `cargo build` and publish their own releases. Since your playbooks never depended on Volant, the worst case is the one above: you run `ansible-playbook` again.

## Security and help

Report a vulnerability as [SECURITY.md](https://github.com/lorica-labs/volant/blob/main/SECURITY.md) explains, not in a public issue. To help, run [`volant check`](/docs/reference/cli/check/) on your own repository and open an issue for any playbook that behaves differently, or take an issue from the [roadmap](/docs/project/roadmap/).
