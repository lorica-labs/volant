---
title: Volant on Windows
description: What a Windows controller runs in WSL, which distribution it picks, and how it tells a script from a data file.
---

A Windows controller reaches Linux hosts over `ssh` on its own. A few things have to run on a Linux machine next to it, and WSL is that machine: the commands a playbook runs on the controller, and the agent behind `connection: local`. A run that needs none of them works without WSL.

## What runs in WSL

- `lookup('pipe', ...)`, as `/bin/sh -c` in the distribution.
- An inventory script, a vault password script, and a `--vault-password-file` or `--connection-password-file` that is a script.
- A local host: `connection: local`, the implicit `localhost` and `delegate_to: localhost`. [`local` on a Windows controller](/docs/hosts/connections/#local-on-a-windows-controller) describes it.
- The Python helper, which builds Python modules and runs the filters, lookups and action plugins only ansible-core has. [Python modules](#python-modules) describes it.
- `volant doc` and `volant config`, which run ansible-core's own programs under the helper's interpreter. An argument that is a Windows path is translated.

Install WSL with `wsl --install`. Without WSL, or with no distribution installed, a task that needs it fails with a message that names what needed WSL and how to install it, and the run ends with exit status 2. A local host is unreachable instead. A run that needs the Python helper stops with that message before its first connection.

## Which distribution

`VOLANT_WSL_DISTRO` names the distribution, then `wsl_distro` in the `[volant]` section of `ansible.cfg`. With neither, Volant uses the one WSL marks as default, which `wsl -l -v` shows with a `*`. A name WSL does not know fails with a message that says so.

Volant starts a program with `wsl.exe -d <distro> --cd <dir> -e <program>`. The program runs as the distribution's default user, with no login shell, so your shell profile is not read, and it gets none of the controller's environment variables. A distribution that is not running takes 5 to 6 seconds to start on its first use. Later calls take about a tenth of a second.

## Where to keep your playbooks

With `volant.exe`, keep the playbook, its roles and its inventory on a Windows drive. A tree kept inside the distribution and given as `\\wsl.localhost\<distro>\...` or `\\wsl$\<distro>\...` works, but Windows reads each of its files over the WSL file share, which is slow for many small files. On one machine, a play with four roles took several seconds longer that way than from a Windows drive.

If your playbooks already live inside the distribution, run the Linux build of Volant there and keep the tree on the distribution's own disk. Programs inside WSL read a Windows drive through `/mnt/<drive>`, which is slow for them in the same way. The [Python helper](#python-modules) also reads your project through `/mnt/<drive>`, so keep its interpreter and your collections inside the distribution.

## Scripts and paths

Windows has no execute bit, and WSL shows every file under `/mnt/<drive>` as executable, so neither can tell a script from a data file. On Windows, a password file or an inventory source is run when its first two bytes are `#!`, and read as data otherwise. ansible-core on Linux decides by the execute bit. The script runs in the distribution through its interpreter line.

The working directory and the script's path are translated with the rules of WSL: `C:\Users\me\play` is `/mnt/c/Users/me/play`, and a path under `\\wsl$\<distro>` or `\\wsl.localhost\<distro>` is the Linux path inside it. A path no rule covers is asked of `wslpath`. The script sees its translated path as its own name, its exit status is reported as on Linux, and its standard output and standard error are kept apart.

## Python modules

ansible-core does not run on Windows, so the Python helper runs in the distribution, under a Linux interpreter that has ansible-core 2.19.12. That interpreter is Volant's [managed runtime](#the-managed-runtime-in-wsl), installed in the distribution on first need or by `volant runtime install`, as on Linux. `VOLANT_PYTHON` names another one by its Linux path, such as `/home/me/venv/bin/python3`, or as `wsl:<distro>:<path>` for an interpreter in another distribution. After the runtime, Volant tries the `python3` of the distribution. A `python3` on the Windows `PATH` is never used. The Python of Ubuntu 22.04 is 3.10, older than the 3.11 that ansible-core 2.19 needs, which is why the runtime brings its own.

The interpreter reads the helper's source from a pipe: Windows limits a command line to 32,767 characters, and the source is larger. The paths the helper reads are translated by the rules above: the playbook and role directories with their `library/` and `module_utils/`, `ANSIBLE_CONFIG`, `ANSIBLE_COLLECTIONS_PATH` and any other `ANSIBLE_*` variable made of Windows paths (a list entry by entry, joined with `:`), the play variables that hold a controller path such as `playbook_dir` and `role_path`, and the `src` of an action plugin. Your `ANSIBLE_*` variables reach the helper, and no other variable of the controller does. A file the helper hands back for upload is read through `\\wsl.localhost\<distro>`.

The helper reads your project through `/mnt/<drive>`, which is slower than the distribution's own disk: on one machine, reading 1,500 small files that way took 68 times as long as reading them from Windows. Keep the interpreter and your collections inside the distribution. With the distribution already running, the helper started and built `ping` in 0.4 to 0.5 seconds on that machine. A later run checks the files a [kept union](/docs/internals/python/#the-union-cache) was built from inside the distribution, in one call. The same call checks what Volant learned about the runtime on an earlier run, which it keeps in `%LOCALAPPDATA%\volant\cache\wsl-runtime.json`. A run whose union is kept starts `wsl.exe` once before its first task, and a run that builds its union starts it twice, once for the helper. If the runtime changed or was removed since, Volant asks the distribution again.

## The managed runtime in WSL

`volant runtime` acts on the runtime inside the distribution. It lives in `~/.local/share/volant/runtime` there, or `$XDG_DATA_HOME/volant/runtime` when the distribution sets it, and takes about 155 MB of the distribution's disk. The downloads, the hash checks, the unpacking, the pip install and the install lock all run in the distribution, with its `curl` or `wget`, `tar` and `sha256sum`: Windows downloads nothing. The build matches the distribution's C library, glibc or musl, and its architecture, with the same pins as on Linux. On one machine, with the distribution running, a fresh install took 5.4 seconds.

`volant runtime pack` writes the archive at the Windows path you give, and `volant runtime install --from` reads one from a Windows path. `volant runtime status` names the distribution and shows the paths inside it. `--extras` installs its wheel sets into the runtime in the distribution, so a WinRM or PSRP host needs `volant runtime install --extras windows` there too. `--collections` installs into the runtime's `collections` directory in the distribution: Volant reads it through `\\wsl.localhost\<distro>` and the helper reads it in place. On Windows, a link in a collection's archive is installed as a copy of the file it points to, and a link to a directory is left out.

A distribution without `curl` or `wget`, without `tar`, with a home it cannot write or a full disk fails with the message of the program that failed and the name of the distribution. To remove the runtime, run `volant runtime remove --all`, or delete `~/.local/share/volant/runtime` inside the distribution.
