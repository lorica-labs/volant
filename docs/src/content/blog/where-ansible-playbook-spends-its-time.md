---
title: Where ansible-playbook spends its time
description: Why a playbook that changes nothing still takes half a second per task, what pipelining saves, and what is left once the per-task overhead is gone.
date: 2026-12-12
---

Run a playbook twice against the same hosts. The second run changes nothing, and it still takes almost as long as the first. On four Galaxy roles (`geerlingguy.security`, `nginx`, `git` and `pip`) applied to two Ubuntu 24.04 hosts that had already converged, ansible-core 2.19.12 with `pipelining = True` took 27.647 seconds for 56 tasks per host, about half a second per task, to report `changed=0`.

Almost none of that half second is the module's work. This post goes through where it goes, with the measurements from Volant's documentation.

## What a task costs

For every task on every host, `ansible-playbook` builds the module's payload on the controller, sends it over SSH, starts a Python interpreter on the host, imports the module and the `module_utils` files it needs, and only then runs the module. The next task starts over.

Measured on an Ubuntu 24.04 host with Python 3.12, over SSH, the median cost of running one module was:

| How the module runs | Time per module |
|---|---|
| ansible-core, default settings | 765 ms |
| ansible-core, `pipelining = True` | 469 ms |
| The same payload started as a plain process | 340 ms |
| A fork from a Python process that has loaded nothing | 266 ms |
| A fork from a Python process that has `module_utils` loaded | 12.8 ms |

Pipelining is the one setting worth turning on today if you have not: it sends the module through the SSH session's input instead of copying a file to the host first, and it cut the cost per module by nearly 40 percent here. What it cannot remove is the interpreter start and the imports, and those are most of what is left.

The 469 ms per module lines up with the converged roles: 27.647 seconds over 56 tasks per host is about 490 ms per task. On a host with nothing to do, the run time is the number of tasks times the overhead of one.

## The module itself

The module's own run is not free either. On the converged hosts, eight `apt` tasks found every package installed. Profiled in September, when Volant still ran ansible-core's Python `apt` module on its warm path, each call took 140 ms to import the module and 606 ms to run it, so the eight tasks cost 5.5 seconds per host to install nothing. That cost is inside the module, and every engine that runs it pays it.

## When the playbook does real work

On a playbook that does work on every pass, the picture changes. The official k3s-ansible `site.yml`, run against an installed cluster, restarts the k3s service and runs its install script each time. Those steps take as long under any engine, because they are processes running on the host. There, ansible-core took 52.736 seconds and Volant 23.979, a ratio of 2.2 rather than 57, because only the overhead around each task goes away.

## What Volant does instead

Volant keeps one SSH connection per host for the whole run and uploads a small agent once. For a module written in Python, the agent keeps a Python server with the modules and their `module_utils` already imported and forks a child for each task, which is the 12.8 ms row of the table. For the most common modules (`apt`, `systemd`, `file`, `lineinfile`, `stat`, fact gathering and a few others) the agent answers in Rust when the task's arguments allow it, and hands the task back to the Python module when they do not.

On the four converged roles the whole run took 0.481 seconds, with the same recap as ansible-core on every pass. In the profiled pass every module task was answered natively, so no Python started on either host.

The full method, the hardware and the commands that reproduce both workloads are on the [performance page](/docs/project/performance/). [How Volant runs Python modules](/docs/internals/python/) has the details of the warm path, and [decision record 0008](/docs/decisions/0008-native-modules-and-speed/) the profile that led to the native modules.
