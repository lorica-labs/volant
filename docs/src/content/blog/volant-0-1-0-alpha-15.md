---
title: Volant 0.1.0-alpha.15
description: volant check, volant galaxy without Python, network devices through ansible.netcommon, more output callbacks, and close to two hundred fixes toward ansible-core's behaviour.
date: 2026-12-11
draft: true
---

Volant 0.1.0-alpha.15 is out. Install it, or update an existing install, with the usual command:

```sh
curl -fsSL https://volant.sh/install.sh | sh
```

This post covers two releases. The 0.1.0-alpha.14 tag went out on 2026-12-03, but GitHub retired the macOS runner its arm64 build asked for, so its release never got its archives and the install script stayed on 0.1.0-alpha.13. 0.1.0-alpha.15 builds on the newer runner and carries everything below.

## Check a project before you run it

`volant check` gives a verdict for every playbook of a repository without contacting a host: `ready`, `refused` or `unknown`, with the file, the line and the reason ([#1426](https://github.com/lorica-labs/volant/pull/1426)). It follows plain includes, so a playbook split across files gets one verdict ([#1429](https://github.com/lorica-labs/volant/pull/1429)).

## volant galaxy without Python

`volant galaxy` now installs collections from Galaxy with their dependencies and version ranges, from a tarball, a directory or a git repository, and downloads them for an offline install. It builds, lists and verifies collections, and installs, lists and removes roles. It reads requirements files, Galaxy servers, tokens, proxies and the cache settings from `ansible.cfg`. None of this needs Python. `volant.lock` records the collections and roles a project installed ([#1138](https://github.com/lorica-labs/volant/pull/1138)).

## More hosts and more output

- Network devices run through ansible.netcommon's persistent connections ([#1141](https://github.com/lorica-labs/volant/pull/1141), [#1137](https://github.com/lorica-labs/volant/pull/1137)), and `paramiko_ssh` runs on the SSH transport ([#1053](https://github.com/lorica-labs/volant/pull/1053)).
- The `minimal`, `oneline`, `json`, `tree`, `timer` and `profile_tasks` callbacks print as ansible-core prints them, and Python callback plugins run through ansible-core ([#1076](https://github.com/lorica-labs/volant/pull/1076), [#1107](https://github.com/lorica-labs/volant/pull/1107), [#1144](https://github.com/lorica-labs/volant/pull/1144)).
- `log_path` gets the run's lines ([#1202](https://github.com/lorica-labs/volant/pull/1202)).
- Vars plugins, inventory plugins next to a playbook and action plugins from adjacent `action_plugins` directories are loaded ([#1438](https://github.com/lorica-labs/volant/pull/1438), [#1204](https://github.com/lorica-labs/volant/pull/1204), [#1179](https://github.com/lorica-labs/volant/pull/1179)).
- Files of any size move to and from hosts in pieces ([#1142](https://github.com/lorica-labs/volant/pull/1142)).

## Closer to ansible-core

0.1.0-alpha.14 lists 175 fixes and 0.1.0-alpha.15 five more. Almost all of them make Volant give the result, the message or the exit code ansible-core gives: variable precedence, role dependencies, handlers, loops, templating corner cases, YAML loading, inventory values and error wording. They were found by the recorded scenarios, ansible-core's own integration targets and real projects; [how we test parity](https://volant.sh/blog/how-we-test-parity/) describes those checks.

0.1.0-alpha.15 also reworks how templates and variables are held in memory: each template text is compiled once, variable layers are shared until written, and freed memory goes back to the system ([#1504](https://github.com/lorica-labs/volant/pull/1504), [#1485](https://github.com/lorica-labs/volant/pull/1485), [#1516](https://github.com/lorica-labs/volant/pull/1516)).

The full list is in the [changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md). If a playbook behaves differently under Volant and `ansible-playbook`, [open a compatibility report](https://github.com/lorica-labs/volant/issues/new?template=compat.yml).
