---
title: "Move the compatibility reference to ansible-core 2.22"
description: "Why Volant reproduces ansible-core 2.22.1, and one release at a time. Decision record 0013."
sidebar:
  label: "0013 · Reference 2.22"
  order: 13
---

| Status | Date |
|---|---|
| accepted | 2026-12-16 |

## Context

[Decision 0002](/docs/decisions/0002-ansible-core-2-19-as-reference/) made ansible-core 2.19 the reference and left the move to a newer core to a later decision. ansible-core 2.22.1 is now the latest release. On 2026-12-13 every recording was made again with it: 196 of them changed, and 234 of the 741 reference tests failed against it.

[Decision 0010](/docs/decisions/0010-core-version-profiles/) plans a choice of releases per project. That choice has not been built, and keeping two references up to date costs a second set of recordings and a switch for each difference.

## Decision

Volant reproduces the behavior of ansible-core 2.22.1. A difference from it is a bug. The recordings, the parity page and the managed runtime all use that release.

There is one reference at a time. When a new minor release of ansible-core comes out, about every six months, the reference moves to it, and the notes of that Volant release say so and list what changed for users.

Profiles stay a plan ([#928](https://github.com/lorica-labs/volant/issues/928)). Until they exist, `core_version` in `volant.lock` is `2.22`.

## Consequences

- An interpreter named by `VOLANT_PYTHON` needs ansible-core 2.22, and so Python 3.13. The managed runtime has both.
- A playbook that relies on what 2.20, 2.21 or 2.22 changed behaves under Volant as it does under ansible-core 2.22. The [appendix of decision 0010](/docs/decisions/0010-core-version-profiles/#appendix-corpus-diff-2026-10-25) lists those changes.
- A `volant.lock` written for 2.19 is reported as different until it is written again, and a recording of ansible-core 2.19 replays with a warning that it is out of profile.
- The figures on the [performance page](/docs/project/performance/) were measured against ansible-core 2.19.12 and say so.
