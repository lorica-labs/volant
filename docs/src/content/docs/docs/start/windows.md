---
title: Volant on Windows
description: What a Windows controller runs in WSL, which distribution it picks, and how it tells a script from a data file.
---

A Windows controller reaches Linux hosts over `ssh` on its own. A few things have to run on a Linux machine next to it, and WSL is that machine: the commands a playbook runs on the controller, and the agent behind `connection: local`. A run that needs none of them works without WSL.

## What runs in WSL

- `lookup('pipe', ...)`, as `/bin/sh -c` in the distribution.
- An inventory script, a vault password script, and a `--vault-password-file` or `--connection-password-file` that is a script.
- A local host: `connection: local`, the implicit `localhost` and `delegate_to: localhost`. [`local` on a Windows controller](/docs/hosts/connections/#local-on-a-windows-controller) describes it.

Install WSL with `wsl --install`. Without WSL, or with no distribution installed, a task that needs it fails with a message that names what needed WSL and how to install it, and the run ends with exit status 2. A local host is unreachable instead.

## Which distribution

`VOLANT_WSL_DISTRO` names the distribution, then `wsl_distro` in the `[volant]` section of `ansible.cfg`. With neither, Volant uses the one WSL marks as default, which `wsl -l -v` shows with a `*`. A name WSL does not know fails with a message that says so.

Volant starts a program with `wsl.exe -d <distro> --cd <dir> -e <program>`. The program runs as the distribution's default user, with no login shell, so your shell profile is not read, and it gets none of the controller's environment variables. A distribution that is not running takes 5 to 6 seconds to start on its first use. Later calls take about a tenth of a second.

## Scripts and paths

Windows has no execute bit, and WSL shows every file under `/mnt/<drive>` as executable, so neither can tell a script from a data file. On Windows, a password file or an inventory source is run when its first two bytes are `#!`, and read as data otherwise. ansible-core on Linux decides by the execute bit. The script runs in the distribution through its interpreter line.

The working directory and the script's path are translated with the rules of WSL: `C:\Users\me\play` is `/mnt/c/Users/me/play`, and a path under `\\wsl$\<distro>` or `\\wsl.localhost\<distro>` is the Linux path inside it. A path no rule covers is asked of `wslpath`. The script sees its translated path as its own name, its exit status is reported as on Linux, and its standard output and standard error are kept apart.
