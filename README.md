<p align="center">
  <img src="https://raw.githubusercontent.com/lorica-labs/volant/main/docs/assets/volant-mark.png" width="96" height="96" alt="">
</p>

<h1 align="center">Volant</h1>

<p align="center">
  <strong>Your Ansible playbooks, run by a fast engine written in Rust.</strong>
</p>

<p align="center">
  <a href="https://github.com/lorica-labs/volant/actions/workflows/ci.yml"><img src="https://github.com/lorica-labs/volant/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://codecov.io/gh/lorica-labs/volant"><img src="https://codecov.io/gh/lorica-labs/volant/graph/badge.svg" alt="Coverage"></a>
  <a href="https://crates.io/crates/volant"><img src="https://img.shields.io/crates/v/volant?include_prereleases&label=crates.io" alt="crates.io"></a>
  <a href="https://github.com/lorica-labs/volant/releases"><img src="https://img.shields.io/github/v/release/lorica-labs/volant?include_prereleases&label=release" alt="Latest release"></a>
  <a href="https://volant.sh/docs/"><img src="https://img.shields.io/badge/docs-volant.sh-0d9488" alt="Documentation"></a>
  <a href="https://github.com/lorica-labs/volant/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License"></a>
</p>

<p align="center">
  <a href="https://volant.sh/docs/">Documentation</a> ·
  <a href="https://volant.sh/docs/start/installation/">Installation</a> ·
  <a href="https://volant.sh/docs/start/quickstart/">Quickstart</a> ·
  <a href="https://volant.sh/docs/start/compatibility/">Will my playbook run?</a>
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/lorica-labs/volant/main/docs/assets/demo.gif" alt="The same playbook run at the same time by ansible-playbook and by Volant, each against eight fresh containers: ansible-playbook finishes in 14.5 s, Volant in 2.0 s, with the same recap.">
</p>

<p align="center"><sub>One playbook of six tasks, started at the same moment by both engines against eight new containers each. Recorded with <code>just demo</code>.</sub></p>

Volant reads the playbooks, roles and inventories you already have, in Ansible's own formats and with its variable precedence and templating, and runs them against Linux hosts over SSH. You do not convert anything, and the same files keep working with `ansible-playbook`.

*Volant* is French for steering wheel: the thing you drive with. Here, it is what you drive your infrastructure with.

> [!WARNING]
> Volant is in **pre-alpha**. It runs real playbooks end to end, but not every playbook yet. Most of what it does not support yet is named before it connects to a host. A few gaps are not: see the [known gaps](https://volant.sh/docs/start/compatibility/#known-gaps). The `alpha` in version numbers such as `0.1.0-alpha.14` is how semantic versioning marks a pre-release, not a step past pre-alpha.

## Why it is fast

`ansible-playbook` starts a fresh Python interpreter on the host for every task. Volant uploads a small static agent once and keeps one ssh connection per host for the whole run. The agent answers common modules such as `apt`, `systemd`, `file`, `lineinfile` and fact gathering in Rust when a task's arguments allow it, and runs every other module in a warm Python server that forks a child per task.

On four published Galaxy roles (`geerlingguy.security`, `nginx`, `git` and `pip`) against two converged Ubuntu 24.04 hosts, Volant takes 0.481 s where ansible-core 2.19.12 with `pipelining = True` takes 27.647 s. On the official k3s-ansible playbook it takes 23.979 s against 52.736 s. Both engines end on the same recap. Measured on 2026-12-08 with `just bench` and `just bench-k3s`; the configuration and the method are on the [performance page](https://volant.sh/docs/project/performance/).

## Install

```sh
curl -fsSL https://volant.sh/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://volant.sh/install.ps1 | iex
```

The shell script works on Linux and macOS, x86_64 and arm64. It downloads the newest release, checks its checksum, and installs `volant` under `~/.local`, without root. The binary carries the agents it uploads to your hosts, so `cargo binstall volant` gives the same result. Ansible does not have to be installed. When a playbook needs Python, Volant downloads its own Python and ansible-core on first use, checks every file against a pinned hash, and keeps them under `~/.local/share/volant`; see [the managed runtime](https://volant.sh/docs/reference/runtime/). The managed runtime is untested on macOS. The [installation guide](https://volant.sh/docs/start/installation/) covers its options, what the controller and the hosts need, and the other ways to install.

Each release has one archive per platform. On Linux there is a static build with no libc, which runs from a `FROM scratch` container, and a glibc build. macOS has one build, because it cannot link statically.

| Platform | Archive | Linkage | Minimum | Needs beside it |
|---|---|---|---|---|
| Linux x86_64, static | `volant-x86_64-unknown-linux-musl.tar.xz` | Static. No libc. | Any Linux | `ssh` client, Python for Python modules |
| Linux x86_64, glibc | `volant-x86_64-unknown-linux-gnu.tar.xz` | Dynamic, glibc only | glibc 2.17 | `ssh` client, Python for Python modules |
| Linux arm64, static | `volant-aarch64-unknown-linux-musl.tar.xz` | Static. No libc. | Any Linux | `ssh` client, Python for Python modules |
| Linux arm64, glibc | `volant-aarch64-unknown-linux-gnu.tar.xz` | Dynamic, glibc only | glibc 2.17 | `ssh` client, Python for Python modules |
| macOS, Apple silicon | `volant-aarch64-apple-darwin.tar.xz` | Dynamic, system libraries only | macOS 11 | `ssh` client, Python for Python modules |
| macOS, Intel | `volant-x86_64-apple-darwin.tar.xz` | Dynamic, system libraries only | macOS 10.12 | `ssh` client, Python for Python modules |

## A first run

```sh
cat > inventory.ini <<'EOF'
localhost ansible_connection=local
EOF

cat > site.yml <<'EOF'
- hosts: localhost
  gather_facts: false
  tasks:
    - name: Who am I?
      command: id -un
EOF

volant playbook -i inventory.ini site.yml
```

```text
PLAY [localhost] ***************************************************************

TASK [Who am I?] ***************************************************************
changed: [localhost]

PLAY RECAP *********************************************************************
localhost                  : ok=1    changed=1    unreachable=0    failed=0    skipped=0    rescued=0    ignored=0
```

`volant playbook` takes the same options as `ansible-playbook`, and `volant shims install` links the `ansible-*` program names to `volant` if you want to keep your command lines; see [Ansible command names](https://volant.sh/docs/start/ansible-command-names/). The [quickstart](https://volant.sh/docs/start/quickstart/) continues with a remote host over SSH.

## What works today

| | |
|---|---|
| **Plays** | `pre_tasks`, roles with dependencies and argument specs, `tasks`, `post_tasks`, handlers with `listen` and `flush_handlers`, `serial` |
| **Tasks** | `when`, `loop`, `register`, `until`, `changed_when`, `failed_when`, `ignore_errors`, `no_log`, `environment`, tags, `run_once`, `delegate_to` |
| **Structure** | blocks with `rescue` and `always`, `import_*` and `include_*` for tasks, roles and playbooks |
| **Modules** | `command`, `shell`, `raw`, controller modules such as `debug`, `set_fact` and `assert`, most ansible-core Python modules, native versions of `setup`, `stat`, `file`, `apt`, `systemd`, `lineinfile`, `copy`, `package_facts`, `service_facts`, `user` and `group`, modules from installed collections, and the modules backed by an [action plugin](https://volant.sh/docs/internals/action-plugins/), such as `copy`, `template`, `uri` and `script` |
| **Hosts** | INI, YAML, TOML, script and plugin inventories, `group_vars` and `host_vars`, the full host-pattern grammar, SSH with keys, `become` through `sudo`, Windows hosts over `winrm` and `psrp`, fact gathering with a `jsonfile` cache |
| **Run modes** | `--check` and `--diff`, vault (`!vault`, vaulted files, `--ask-vault-pass`, `--vault-id`), SSH passwords with `-k` or `ansible_password` |
| **Listings** | `--list-tasks`, `--list-tags`, `--list-hosts` and `--syntax-check`, byte for byte like Ansible |
| **Galaxy** | `volant galaxy` installs, builds, downloads, lists and verifies collections, and installs, lists and removes roles, with no Python |

Not there yet: connection plugins other than `ssh`, `local`, `paramiko_ssh`, `winrm`, `psrp` and the network ones, `become` methods other than `sudo`, `su` and `runas`, and a few templating features. See [Will my playbook run?](https://volant.sh/docs/start/compatibility/) and the [roadmap](https://volant.sh/docs/project/roadmap/).

## Promises

- Your files stay yours: no conversion step and no new format.
- Most of what this release does not support yet is named before the first connection. The [known gaps](https://volant.sh/docs/start/compatibility/#known-gaps) are the exceptions: there a run can ignore a setting or give a wrong result without an error.
- Linux over SSH comes first. Network devices run through ansible.netcommon's connections. Windows hosts run over `winrm` and `psrp`.
- Volant collects no telemetry and makes no network call other than the ones your playbook asks for.

## Contributing

Bug reports, fixes and ideas are welcome. Start with [CONTRIBUTING.md](https://github.com/lorica-labs/volant/blob/main/CONTRIBUTING.md). The [roadmap board](https://github.com/orgs/lorica-labs/projects/1) lists the planned work as issues, each with the expected behaviour and where to start in the code. Questions go to [Discussions](https://github.com/lorica-labs/volant/discussions), bugs and feature requests to [Issues](https://github.com/lorica-labs/volant/issues), and security problems to the [security policy](https://github.com/lorica-labs/volant/blob/main/SECURITY.md).

## License

Volant is licensed under [GPL-3.0-or-later](https://github.com/lorica-labs/volant/blob/main/LICENSE), like Ansible itself. [Decision record 0001](https://volant.sh/docs/decisions/0001-gpl-3-0-or-later-license/) explains why. Crates that only describe a public interface for other programs, starting with the planned `volant-events`, are dual-licensed MIT OR Apache-2.0, as [decision record 0009](https://volant.sh/docs/decisions/0009-interface-crates-mit-or-apache/) sets out.

Ansible is a registered trademark of Red Hat, Inc. Volant is not affiliated with or endorsed by Red Hat.
