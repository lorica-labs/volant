---
title: Connections and become
description: How Volant reaches a host, the host variables and ansible.cfg settings it reads, and how become works through sudo and su.
---

This page answers how Volant reaches your hosts, which variables control the connection, and how tasks run as another user with `become`.

Volant reaches a managed host, puts a small static agent there (a program that runs your tasks and reports back), and talks to it over the same connection for the rest of the run.

## Connection types

`ansible_connection` picks the transport. A host that sets none takes the `connection` keyword, then `-c`, then `ANSIBLE_TRANSPORT`, then `[defaults] transport`, then `ssh`, as in Ansible.

| Value | What it does |
|---|---|
| `ssh` | Runs the OpenSSH client from your `PATH`. Volant builds the command line itself, without a wrapper and without a Rust SSH library, so your `~/.ssh/config` applies. |
| `local` | Runs the agent as a child process on the controller, with no network. |
| `docker` | Runs the agent in a running container through `docker exec -i`, as `community.docker.docker` does. See [Docker containers](#docker-containers). |
| `podman` | Runs the agent in a running Podman container through `podman exec -i`, rootless or not, as `containers.podman.podman` does. See [Podman containers](#podman-containers). |
| `chroot` | Runs the agent in a directory tree on the controller through `chroot`, as `community.general.chroot` does. See [Chroot directories](#chroot-directories). |
| `buildah` | Runs the agent in a Buildah working container through `buildah run`, as `containers.podman.buildah` does. See [Buildah working containers](#buildah-working-containers). |
| `lxd` | Runs the agent in an LXD instance through `lxc exec`, as `community.general.lxd` does; `community.general.incus` does the same for Incus. See [LXD and Incus instances](#lxd-and-incus-instances). |
| `kubectl` | Runs the agent in a container of a Kubernetes pod through `kubectl exec`, as `kubernetes.core.kubectl` does. See [Kubernetes pods](#kubernetes-pods). |
| `aws_ssm` | Runs the agent on an EC2 instance through an AWS Systems Manager session, as `amazon.aws.aws_ssm` does. See [AWS Systems Manager sessions](#aws-systems-manager-sessions). |
| `paramiko_ssh` | Runs the OpenSSH client in place of ansible-core's deprecated paramiko connection; `paramiko` is the same. See [Paramiko](#paramiko). |

Any other name is resolved by the controller's ansible-core, the way `ansible-playbook` resolves it, once per name and per run. `ansible.builtin.ssh` and `ansible.builtin.local` resolve to the two plugins above and run. A short name that a collection took over from ansible-core is routed to that collection when it is installed:

| Short name | Resolves to | Collection in the `ansible` 12.3.0 package |
|---|---|---|
| `docker` | `community.docker.docker` | community.docker 4.8.5 |
| `podman` | `containers.podman.podman` | containers.podman 1.18.0 |
| `buildah` | `containers.podman.buildah` | containers.podman 1.18.0 |
| `kubectl` | `kubernetes.core.kubectl` | kubernetes.core 6.2.0 |
| `lxd` | `community.general.lxd` | community.general 11.4.2 |
| `chroot` | `community.general.chroot` | community.general 11.4.2 |
| `aws_ssm` | `community.aws.aws_ssm`, which `community.aws` 10.0.0 sends on to `amazon.aws.aws_ssm` | amazon.aws 10.1.2 |
| `incus` | no short name: write `community.general.incus` | community.general 11.4.2 |

With `-vvv`, a routed name prints `redirecting (type: connection) ansible.builtin.chroot to community.general.chroot` under the first task that uses it on a host, one line per hop.

A name that resolves to a plugin Volant does not drive itself, such as `winrm`, `psrp`, `community.general.jail` or a plugin in a `connection_plugins/` directory beside the playbook, takes the second route: see [Connections only ansible-core has](#connections-only-ansible-core-has). Without the controller's ansible-core to ask, such a name makes the host unreachable with `connection '<full name>' is not supported`, and the rest of the run continues. The [support matrix](/docs/reference/parity/#collection-connection) lists every connection plugin of the collections in the package.

A name that resolves to nothing fails the task with `the connection plugin '<name>' was not found`, as Ansible does. That includes a short name routed to a collection that is not installed, such as `docker` without community.docker, after the warning ansible-core prints for it, and `ansible.builtin.paramiko`, which ansible-core 2.19.12 does not carry under that name. That applies whether the value is the host's own connection, a `delegate_to` target's, or that of the host running a `run_once` task.

A password comes from `-k`, from `--connection-password-file` or from the `ansible_password` variable. Volant hands it to `ssh` through `SSH_ASKPASS` and a private temporary file that is removed at the end of the run, which needs OpenSSH 8.4 or later. `ssh` then runs with `BatchMode=no` and `NumberOfPasswordPrompts=1`, so one wrong answer ends the attempt. The password is never on a command line, in the environment of a program or in the output, `-vvvv` included. A vaulted `ansible_password` works like any vaulted variable. Without a password, `ssh` runs with `BatchMode=yes` and never prompts, so a host that would ask for a password or a passphrase is reported unreachable instead of hanging the run.

With `-vvv`, a `local` host's link prints `ESTABLISH LOCAL CONNECTION FOR USER: <user>` and `EXEC <the command line>`. They name the command Volant runs to start the agent, once per link, and `log_verbosity` sends them to the log even when they are not shown.

## `local` on a Windows controller

On Windows, a local host is your WSL distribution. Volant runs its Linux agent there through `wsl.exe -e`, so modules behave as they do on Linux: file modes, owners, `sh`, `/proc`. The distribution is the one `VOLANT_WSL_DISTRO` names, else the one WSL marks as default. The agent is copied into the distribution's own file system, under `~/.cache/volant/agents`, and never runs from `/mnt/c`. It runs as the distribution's default user.

This covers `ansible_connection: local`, the implicit `localhost`, `delegate_to: localhost`, `local_action` and `run_once` on the controller. The facts of such a host describe the Linux distribution. A path the host reads from a task's arguments (`dest`, `creates`, `chdir`, the command of `command`) is a Linux path. A Windows path there is not translated, and the module reports what Linux says about it. A path the controller reads or writes, such as the `src` of `copy` or `template`, is a Windows path, as for any other host. A task starts in the controller's working directory as WSL mounts it: `C:\work` is `/mnt/c/work`.

`become` with `sudo` works, with a password from `-K` or with `NOPASSWD`. `su` is refused. A distribution that is not running takes a few seconds to start. The first link waits up to 60 seconds for it, and `-vvvv` says the distribution is starting. Without WSL, or with no distribution installed, the local host is unreachable and the message says to run `wsl --install`.

## Docker containers

`ansible_connection: docker`, or `community.docker.docker`, runs a play inside a running container, with no sshd in it and no network path to it. Both names need community.docker installed on the controller, as they do for `ansible-playbook`. Volant runs the `docker` program from your `PATH`, so `DOCKER_HOST`, `DOCKER_CONTEXT` and `DOCKER_CONFIG` reach it through the environment.

The agent goes up through `docker exec -i`, so the image needs `/bin/sh` and the usual tools: `uname`, `id`, `ls`, `mkdir`, `df`, `awk`, `head`, `wc`, `chmod`, `mv` and `find`. A minimal Alpine or Debian image has them. An image with no shell, such as distroless, gets the agent through `docker cp` instead: Volant asks `docker inspect` for the image's architecture, copies the agent into the container's `/tmp`, and the agent puts itself in its cache directory under the same checks. The container needs a `/tmp`, `remote_tmp` must be absolute or start with `~` for a user that has a home, and `become` is refused, since there is no shell to run `sudo` from. The copy in `/tmp` stays when the container's user cannot remove it.

| Variable | What it does |
|---|---|
| `ansible_docker_host` | The container's name or id. It beats `ansible_host`, which beats the inventory name. |
| `ansible_docker_user` | The user commands run as, `docker exec -u`. It beats `ansible_user`, the `remote_user` keyword and `-u`. Unset, the container's own user. |
| `ansible_docker_extra_args` | Arguments put after `docker` and before `exec`, split on single spaces rather than as shell words. The default comes from `[docker_connection] extra_cli_args`. |
| `ansible_docker_extra_env` | A mapping of variables set with `docker exec -e`. Every value must be text: an unquoted number or boolean is refused. |
| `ansible_docker_privileged` | `docker exec --privileged`. The default comes from `ANSIBLE_DOCKER_PRIVILEGED` or `[docker_connection] privileged`. |
| `ansible_docker_working_dir` | `docker exec -w`. The default comes from `ANSIBLE_DOCKER_WORKING_DIR` or `[docker_connection] working_dir`. |
| `ansible_docker_timeout` | Seconds `docker` may take to answer the first command. The default comes from `ANSIBLE_DOCKER_TIMEOUT`, then `[docker_connection] timeout`, then the connection timeout. |

`become` with `sudo` works through the container's own `sudo`. `su` is refused, because `docker exec` gives it no terminal. A container that does not exist or is stopped, or a user the image does not have, makes the host unreachable with docker's own message. ansible-core reports all three as `Failed to create temporary directory`, so this message differs on purpose.

With `-vvvv` the lines show `ESTABLISH DOCKER CONNECTION FOR USER: <user>`, then one `EXEC [...]` line per command, which are Volant's own commands. When the play names no user, the user comes from `docker inspect`: `root` when the image names none, `?` when docker cannot say.

## Podman containers

`ansible_connection: podman`, or `containers.podman.podman`, runs a play in a Podman container, rootless or not, with no daemon and no ssh. Both names need containers.podman installed on the controller. The agent goes up as it does for docker: through `podman exec -i` when the image has a shell, through `podman cp` when it has none.

Volant reads the options the way the plugin's source reads them, which differs from its documentation. The container is `ansible_host`, else the inventory name; the documented `ansible_podman_host` is not read. The user is `ansible_user`, the `remote_user` keyword or `-u`, passed as `podman exec --user`.

| Variable | What it does |
|---|---|
| `ansible_podman_executable` | The `podman` program, a name looked up on your `PATH` or a path. The default comes from `ANSIBLE_PODMAN_EXECUTABLE`. |
| `ansible_podman_extra_args` | Arguments put after `podman` and before the subcommand, split the way a shell would split them. The default comes from `ANSIBLE_PODMAN_EXTRA_ARGS` or `[defaults] podman_extra_args`. |

The plugin runs `podman exec` with no `-i`, so it cannot hand a command its stdin. The agent needs one, so Volant runs `podman exec -i`; that is the one word its command lines add. Volant never runs `podman mount`. `become` with `sudo` works through the container's own `sudo`, and `su` is refused. With `-vvvv` each command shows as a `RUN [...]` line, as the plugin prints it, with no `ESTABLISH` line.

## Chroot directories

`ansible_connection: chroot`, or `community.general.chroot`, runs a play inside a directory tree on the controller: an image build, a `debootstrap` tree, a rescue. The inventory name, or `ansible_host`, is the directory. Both names need community.general installed on the controller. The run needs root, because `chroot` does.

| Variable | What it does |
|---|---|
| `ansible_chroot_exe` | The `chroot` program, a name looked up on your `PATH` or an absolute path. The default comes from `ANSIBLE_CHROOT_EXE` or `[chroot_connection] exe`. |
| `ansible_chroot_disable_root_check` | Skip the check that the controller runs as root. The default comes from `ANSIBLE_CHROOT_DISABLE_ROOT_CHECK` or `[chroot_connection] disable_root_check`. |
| `ansible_executable` | The shell commands run under, `/bin/sh` by default. The default comes from `ANSIBLE_EXECUTABLE` or `[defaults] executable`. |

Before anything runs, the task fails, as it does under ansible-core, for a path that is not a directory, for a tree with no `bin/sh`, and for a controller that is not root unless the check is off. The agent goes up through `chroot <dir> /bin/sh`, so the script that writes it runs inside the tree, and no path it writes can leave the tree, whatever symbolic links the tree holds. When `df` cannot say how much room there is, as in a tree with no `/proc` mounted, the space check is left out. `become` works when the tree has `sudo`. With `-vvvv` the lines show `THIS IS A LOCAL CHROOT DIR`, then one `EXEC [...]` line per command.

## Buildah working containers

`ansible_connection: buildah`, or `containers.podman.buildah`, configures the working container `buildah from <image>` makes, so a play can build an image layer by layer, which `buildah commit` then saves. Both names need containers.podman installed on the controller. As for podman, the container is `ansible_host`, else the inventory name, and the user is `ansible_user`, the `remote_user` keyword or `-u`; `root` adds no flag. The program is the `buildah` on your `PATH`, and the `BUILDAH_*` variables reach it through the environment.

The agent starts with `buildah run [--user U] <container> -- <agent>`. Volant never runs `buildah mount`, which needs `buildah unshare` for a rootless user: a working container with no shell gets the agent through `buildah copy`. Rootless buildah prints warnings about capabilities on every command it runs, so the agent's stderr is not shown. With `-vvvv` each command shows as a `RUN [...]` line, with no `ESTABLISH` line.

## LXD and Incus instances

`ansible_connection: lxd`, or `community.general.lxd`, runs a play in an LXD instance, local or on a remote server, through the `lxc` command. `community.general.incus` does the same for Incus with the `incus` command; it has no short name in ansible-core. Both need community.general installed on the controller.

| Variable | What it does |
|---|---|
| `ansible_lxd_host`, `ansible_incus_host` | The instance, up to its first dot: `web.example.com` is `web`. It beats `ansible_host`, which beats the inventory name. |
| `ansible_lxd_remote`, `ansible_incus_remote` | The remote server, `local` by default. |
| `ansible_lxd_project`, `ansible_incus_project` | The project. Incus always passes one, `default` by default. |
| `ansible_lxd_executable`, `ansible_incus_executable` | The shell commands run under. It beats `ansible_executable`; `/bin/sh` by default. |

The user is `ansible_user`, the `remote_user` keyword or `-u`, `root` by default. For any other user, every command goes through the become method, `/bin/su <user> -c` unless `lxd_become_method` or `incus_become_method` names another. An instance with no shell gets the agent through `lxc file push` or `incus file push` when the user is root. A missing instance and a stopped one make the host unreachable with the plugin's words, such as `instance not running: web`; Incus adds the remote and the project. With `-vvvv` the lines show `ESTABLISH LXD CONNECTION FOR USER: <user>` (`Incus` for Incus), the plugin's `INFO:` line for a user other than root, then one `EXEC [...]` line per command.

## Kubernetes pods

`ansible_connection: kubectl`, or `kubernetes.core.kubectl`, runs a play in a container of a pod through `kubectl exec -i`. Both names need kubernetes.core installed on the controller and `kubectl` on your `PATH`.

| Variable | What it does |
|---|---|
| `ansible_kubectl_pod` | The pod. Without it, the pod is `ansible_host`, else the inventory name. |
| `ansible_kubectl_container` | The container, for a pod that has more than one. |
| `ansible_kubectl_namespace` | The namespace. |
| `ansible_kubectl_kubeconfig`, `ansible_kubectl_config` | The kubeconfig file. A kubeconfig given as a mapping goes to a private temporary file, removed at the end of the run. |
| `ansible_kubectl_extra_args` | More arguments for `kubectl`, split on spaces. |
| `ansible_kubectl_local_env_vars` | A mapping of variables set in the environment of every `kubectl` command. |
| `ansible_kubectl_context` | The context in the kubeconfig. |
| `ansible_kubectl_server`, `ansible_kubectl_host` | The API server. |
| `ansible_kubectl_username`, `ansible_kubectl_user`, `ansible_kubectl_password` | A user name and password for the API server. |
| `ansible_kubectl_token`, `ansible_kubectl_api_key` | A bearer token for the API server. |
| `ansible_kubectl_client_cert`, `ansible_kubectl_cert_file`, `ansible_kubectl_client_key`, `ansible_kubectl_key_file` | The client certificate and its key. |
| `ansible_kubectl_ca_cert`, `ansible_kubectl_ssl_ca_cert` | The certificate authority of the API server. |
| `ansible_kubectl_validate_certs`, `ansible_kubectl_verify_ssl` | Given as it is after `--insecure-skip-tls-verify`, as the plugin does: `true` gives `True`, and `false` adds nothing. |

Each option can also come from the `K8S_AUTH_*` environment variable the plugin reads, which a host variable beats. The flags reach `kubectl` in the plugin's order. Commands run as the container's user: the plugin cannot pick one, so `ansible_user` is ignored. A container with no shell cannot take the agent, since `kubectl cp` needs `tar` in it. A missing pod, a missing namespace and a finished pod make the host unreachable with what `kubectl` said. With `-vvvv` the lines show `ESTABLISH kubectl CONNECTION`, then one `EXEC [...]` line per command, with the password and the token shown as `********`.

## AWS Systems Manager sessions

`ansible_connection: amazon.aws.aws_ssm` runs a play on an EC2 instance through AWS Systems Manager Session Manager, with no inbound port, key pair or bastion. The short name `aws_ssm` reaches it through community.aws, so that collection is needed too. The controller needs `session-manager-plugin` and boto3 in its Python, and the instance needs the SSM agent.

| Variable | What it does |
|---|---|
| `ansible_aws_ssm_instance_id` | The instance. Without it, the instance is `ansible_host`, else the inventory name. |
| `ansible_aws_ssm_region` | The region, else `AWS_DEFAULT_REGION` or `AWS_REGION`; `us-east-1` by default. |
| `ansible_aws_ssm_profile` | The AWS profile, else `AWS_PROFILE`. |
| `ansible_aws_ssm_access_key_id`, `ansible_aws_ssm_secret_access_key`, `ansible_aws_ssm_session_token` | The credentials, else the `AWS_*` environment variables of the same names, else what boto3 finds. They are never printed, `-vvvv` included. |
| `ansible_aws_ssm_plugin` | The `session-manager-plugin` program, else `AWS_SESSION_MANAGER_PLUGIN`, `/usr/local/bin/session-manager-plugin` or the one on your `PATH`. |
| `ansible_aws_ssm_document` | The SSM document the session starts; the account's default shell when unset. |
| `ansible_aws_ssm_timeout` | How many seconds the session has to answer each step of the connection; 60 by default. |

Commands run as the session's user, `ssm-user` on Amazon Linux. `become` picks another user, and `ansible_user` is ignored, as with the plugin. Volant sends nothing through S3, so the `ansible_aws_ssm_bucket_*` variables the plugin needs are not read. The session's terminal only hands back valid UTF-8, so the agent talks to the controller in base64 lines, at about 400 KiB/s each way, and the first run on an instance uploads the agent once, in about ten seconds. An instance the SSM agent does not manage, or credentials that are refused, make the host unreachable with boto3's words, where the plugin fails the task. When the run ends, or the controller is killed, the session closes and the agent stops with it. With `-vvvv` the lines show `ESTABLISH SSM CONNECTION TO: <instance>`, then one `EXEC: <command>` line per command.

## Paramiko

`ansible_connection: paramiko_ssh` is ansible-core's connection through the Python paramiko library. ansible-core 2.19.12 marks it deprecated and removes it in 2.21. Volant runs these hosts with the `ssh` program instead, so paramiko does not need to be installed. Each option of the plugin becomes the closest `ssh` option, and the first host to connect prints ansible-core's warning once per run:

```text
[DEPRECATION WARNING]: The paramiko connection plugin is deprecated. This feature will be removed from ansible-core version 2.21.
```

`deprecation_warnings = False` silences it. `paramiko`, `_paramiko_ssh` and `ansible.builtin.paramiko_ssh` are the same plugin.

| Variable | What it does |
|---|---|
| `ansible_paramiko_host` | The address. It beats `ansible_ssh_host`, which beats `ansible_host`, then the inventory name. |
| `ansible_paramiko_port` | `ssh -p`. It beats `ansible_ssh_port` and `ansible_port`, then the `port` keyword, `ANSIBLE_REMOTE_PARAMIKO_PORT`, `ANSIBLE_REMOTE_PORT`, `[paramiko_connection] remote_port` and `[defaults] remote_port`. |
| `ansible_paramiko_user` | `ssh -l`. It beats `ansible_ssh_user` and `ansible_user`, then the `remote_user` keyword, `ANSIBLE_PARAMIKO_REMOTE_USER`, `[paramiko_connection] remote_user` and the usual remote user settings. |
| `ansible_paramiko_private_key_file` | `ssh -i`. It beats `ansible_ssh_private_key_file` and `ansible_private_key_file`, then `ANSIBLE_PARAMIKO_PRIVATE_KEY_FILE`, `[paramiko_connection] private_key_file` and the usual key settings. |
| `ansible_paramiko_password`, `ansible_paramiko_pass` | The password, handed to `ssh` as for an `ssh` host. They beat `ansible_ssh_password`, `ansible_ssh_pass` and `ansible_password`. |
| `ansible_paramiko_timeout` | `ConnectTimeout`. It beats `ansible_ssh_timeout`, then `ANSIBLE_PARAMIKO_TIMEOUT`, `ANSIBLE_SSH_TIMEOUT`, `[paramiko_connection] timeout`, `[ssh_connection] timeout` and the connection timeout. `ansible_timeout` is not read, as with the plugin. |
| `ansible_paramiko_host_key_checking`, `ansible_ssh_host_key_checking`, `ansible_host_key_checking` | Whether the host key is checked, in that order, then `ANSIBLE_PARAMIKO_HOST_KEY_CHECKING`, `ANSIBLE_SSH_HOST_KEY_CHECKING`, `ANSIBLE_HOST_KEY_CHECKING`, `[paramiko_connection] host_key_checking` and `[defaults] host_key_checking`. Off, `ssh` gets `StrictHostKeyChecking=no` and `UserKnownHostsFile=/dev/null`. |
| `ansible_paramiko_use_rsa_sha2_algorithms` | Off, `ssh` gets `HostKeyAlgorithms=+ssh-rsa` and `PubkeyAcceptedAlgorithms=+ssh-rsa`, for a server that knows RSA keys only as `ssh-rsa`. `ssh` still prefers SHA-2 signatures with a server that offers them. Also `ANSIBLE_PARAMIKO_USE_RSA_SHA2_ALGORITHMS` and `[paramiko_connection] use_rsa_sha2_algorithms`. |
| `ansible_paramiko_proxy_command` | `ProxyCommand`, where `ssh` expands `%h`, `%p` and `%r` as paramiko does. Also `ANSIBLE_PARAMIKO_PROXY_COMMAND` and `[paramiko_connection] proxy_command`. |

The options with no variable come from `ANSIBLE_PARAMIKO_<NAME>` or `[paramiko_connection]`:

| Option | What `ssh` gets |
|---|---|
| `host_key_auto_add` | On, with host key checking on: `StrictHostKeyChecking=accept-new`. A new host's key is accepted, a changed key is still refused. |
| `record_host_keys` | Off, with host key checking on: `UserKnownHostsFile=/dev/null ~/.ssh/known_hosts ~/.ssh/known_hosts2`. `ssh` checks against the usual files and writes a new key to the first one, which keeps nothing. |
| `look_for_keys` | Off, with a key file given: `IdentitiesOnly=yes`, so only that key is tried. Without a key file it changes nothing. |
| `pty` | Off: no terminal, as `ansible_ssh_use_tty: false` does for `ssh`. |
| `banner_timeout` | Read and checked, with no effect: `ssh` has no such setting. |

What differs from the plugin:

- `~/.ssh/config` and `/etc/ssh/ssh_config` are not read, as with paramiko: every `ssh` gets `-F /dev/null`. The `ansible_ssh_common_args`, `ansible_ssh_extra_args` and `ansible_ssh_executable` variables are not read either.
- A host key that is not known, with host key checking on and `host_key_auto_add` off, makes the host unreachable with `ssh`'s message. The plugin asks on the terminal.
- The failure messages are `ssh`'s, for an unknown host key as for a refused login, and the host is unreachable in both cases, as with the plugin.
- With `look_for_keys` off and a key file given, the keys of `ssh-agent` are not offered either. Paramiko still offers them.
- The connection to a host is shared between tasks, as for `ssh`.

With `-vvvv` the first line is `ESTABLISH PARAMIKO SSH CONNECTION FOR USER: <user> on PORT <port> TO <address>`, then the `SSH: EXEC` lines of an `ssh` host.

## Connections only ansible-core has

Volant reaches a host one of two ways. For `ssh`, `local` and the connections listed above, it runs its agent on the host and sends it the tasks. For any other connection plugin the controller's ansible-core can load, no agent runs: each task that needs the host goes to Volant's Python helper, which loads the connection plugin, connects, runs the task's action plugin over it as `ansible-playbook` would, and closes the connection once the task is done. The items of a loop share one connection, as they do under `ansible-playbook`. ansible-core reads every option of the plugin from the host's variables, `ansible.cfg` and the environment, as it always does.

Everything else about the run is unchanged: loops, `when`, `register`, `changed_when`, `failed_when`, `until` and `retries`, `ignore_errors`, `no_log`, `serial`, `delegate_to`, handlers, `async` with `poll` or with `poll: 0` and `async_status`, check mode and the recap. A task that runs on the controller, such as `debug` or `set_fact`, runs there as before.

- A plugin that cannot connect makes the host unreachable with the plugin's own message.
- The lines the plugin prints at `-vvv`, such as `<host> ESTABLISH ... CONNECTION`, are printed under the task at the same verbosity.
- `ansible_password`, the plugin's other secret variables and the become password are written `********` in every line the plugin prints and in a result's `msg`. The rest of the registered result is what the plugin returned, as under `ansible-playbook`.
- No more helper processes run at once than `forks` allows.
- `become` takes the escalation method of the task, `sudo`, `su` or, over `winrm` and `psrp`, `runas`, whether the task, its block or its play asks for it. Written as a template such as `become: "{{ item }}"`, it is rendered for each loop item.

Each task pays for starting the plugin's connection, as `ansible-playbook` does, so this route is slower per task than the agent's.

### Windows hosts over WinRM

`ansible_connection: winrm` takes this route with ansible-core's own `ansible.builtin.winrm` plugin, which needs `pywinrm`: install the `windows` set of the [managed runtime](/docs/reference/runtime/) with `volant runtime install --extras windows`, or point `VOLANT_PYTHON` at a Python that has it. `ansible.builtin.winrm`, `-c winrm` and the `connection:` keyword name the same plugin.

```yaml
all:
  hosts:
    win1:
      ansible_connection: winrm
      ansible_user: Administrator
      ansible_password: "{{ lookup('env', 'WIN_PASSWORD') }}"
      ansible_winrm_transport: ntlm
      ansible_winrm_server_cert_validation: ignore
```

The plugin reads its options as `ansible-playbook` does:

| Variable | Default |
|---|---|
| `ansible_host`, `ansible_winrm_host` | the inventory name |
| `ansible_user`, `ansible_winrm_user` | none |
| `ansible_password`, `ansible_winrm_pass`, `ansible_winrm_password` | none |
| `ansible_port`, `ansible_winrm_port` | 5986 |
| `ansible_winrm_scheme` | `http` on port 5985, `https` on any other |
| `ansible_winrm_path` | `/wsman` |
| `ansible_winrm_transport` | `kerberos` for a user written `user@REALM`, else `ssl` over `https` and `plaintext` over `http` |
| `ansible_winrm_connection_timeout` | none |
| `ansible_winrm_kinit_cmd`, `ansible_winrm_kinit_mode`, `ansible_winrm_kinit_args`, `ansible_winrm_kinit_env_vars` | `kinit`, managed when a password is set |

Any other `ansible_winrm_<name>` goes to pywinrm when it takes that argument: `server_cert_validation`, `ca_trust_path`, `cert_pem`, `cert_key_pem`, `read_timeout_sec`, `operation_timeout_sec`, `message_encryption`, `credssp_disable_tlsv1_2`, `kerberos_delegation` and the others. A name it does not take prints ansible-core's warning, `ansible_winrm_<name> unsupported by pywinrm (is an up-to-date version of pywinrm installed?)`.

The transports of a list are tried in order. When none connects, the host is unreachable with their errors joined, such as `ssl: <error>, ntlm: <error>`; a refused password reads `<transport>: the specified credentials were rejected by the server`. A connection that times out fails the task with `the connection attempt timed out` and leaves the host reachable, as it does under `ansible-playbook`. The transports that work from the managed runtime are listed on the [runtime page](/docs/reference/runtime/).

`ansible-playbook` opens a new WinRM shell for each task. Volant keeps a host's connection open for the host's next task when that task connects the same way, with the same plugin, address and options, within five minutes: the task skips the authentication and the new shell. A shell the host dropped in between, after a reboot or a restart of WinRM, is opened again before the task's first command. From `-vvv` up each task connects anew, so the `ESTABLISH WINRM CONNECTION` line appears once per task, as under `ansible-playbook`.

### Windows hosts over PSRP

`ansible_connection: psrp` runs ansible-core's `ansible.builtin.psrp` plugin the same way, with `pypsrp` from the same `windows` set. It reaches the same hosts as `winrm` through a PowerShell runspace pool. Like a `winrm` shell, the pool stays open for the host's next task under the same conditions, and from `-vvv` up each task opens its own, so `ESTABLISH PSRP CONNECTION` appears once per task. In a pool kept this way, the C# a module loads (`Ansible.Basic` and the other C# module utils) is compiled by the first task and reused by the next ones, where ansible-core compiles it again for each task. Its options are the `ansible_psrp_<name>` variables of `ansible-doc -t connection ansible.builtin.psrp`, plus `ansible_host`, `ansible_user`, `ansible_password` and `ansible_port`. With neither `ansible_port` nor `ansible_psrp_protocol` the plugin connects with `https` on 5986; port 5985 alone means `http`; `ansible_psrp_protocol: http` alone means port 5985. `ansible_psrp_auth` defaults to `negotiate`, and `ansible_psrp_cert_validation: ignore` turns certificate validation off.

A refused password makes the host unreachable with `failed to authenticate with the server: <error>`, and a host that cannot be reached with `Failed to connect to the host via PSRP: <error>`. `auth: credssp` without a password fails the task with `For credssp auth, the password must be specified`, and a `ansible_psrp_ca_cert` that does not exist with `Could not find a suitable TLS CA certificate bundle, invalid path: <path>`.

### Modules and facts on Windows hosts

Over `winrm` and `psrp`, a PowerShell module of a Windows collection runs as ansible-core builds it: the helper wraps the module with its `module_utils` and sends it over the connection, so check mode, `diff`, `no_log`, `environment`, `module_defaults`, `async` and `become` behave as under `ansible-playbook`. A module that exists only as PowerShell, such as `ansible.windows.async_status`, is found before the first connection like any other. `gather_facts` runs `ansible.windows.setup`, the module ansible-core picks for a Windows connection, and `setup` and `slurp` written without a collection run the `ansible.windows` modules as well. A Python module such as `ansible.builtin.ping` sent to a Windows host fails as it does under `ansible-playbook`, with `Module result deserialization failed: No start of json char found`.

The action plugins of the Windows collections run in the helper with the host's connection, as `TaskExecutor` runs them: `win_copy` and `win_template` find `src` on the controller and upload it over the connection, `win_powershell` runs its script with its parameters, and `win_reboot` and `win_updates` wait for the host inside the task. `-vvv` shows the connection's `PUT` lines.

### runas on Windows hosts

`become_method: runas` runs a task as another Windows user over `winrm` or `psrp`, through ansible-core's `ansible.builtin.runas` plugin. `become_user`, the become password and `become_flags` (`logon_type` and `logon_flags`) reach the plugin as they do under `ansible-playbook`, and its errors fail the task in its own words, such as `become_flags entry 'X' is in an invalid format, must be a key=value pair`. Over any other connection, `runas` fails the task with `become_method 'runas' runs only over the winrm and psrp connections`. The `powershell` and `cmd` shells, chosen with `ansible_shell_type`, work over these two connections as well.

### A Windows controller managing itself

On a Windows controller, the `winrm` and `psrp` plugins run in the Python helper inside WSL, so the connection starts from WSL. Under WSL 2's default NAT networking, `localhost` there is the Linux distribution and not Windows, and the connection is refused. To manage the controller itself, set `ansible_host` to the address Windows has on WSL's virtual network, which is the distribution's default gateway (`ip route show default` in WSL), and let the Windows firewall accept 5985 or 5986 from that network. Microsoft documents another way: with `networkingMode=mirrored` in `.wslconfig`, on Windows 11 22H2 or later, WSL reaches Windows at `localhost`. Under WSL 1, `localhost` is already Windows, which is why the CI job below runs on WSL 1.

### What CI checks on Windows hosts

A play against GitHub's `windows-latest` runner checks Windows hosts whenever the Python helper, a transport, an action plugin or the runtime changes. `volant.exe` runs it over `winrm` with NTLM on port 5985, over `winrm` with `ssl` on 5986 and over `psrp` with Negotiate, and its output must match what ansible-core 2.19.12 printed for the same play. The play covers the common `ansible.windows` modules, `win_copy` and `win_template`, facts, `async`, `runas`, check mode, `diff`, `no_log` and two hosts that cannot be reached. It leaves out `win_reboot` and `win_updates`, which would restart the runner.

From the managed runtime, `winrm` takes the `basic`, `plaintext`, `ssl`, `certificate` and `ntlm` transports, and `psrp` the `basic`, `certificate`, `ntlm` and `negotiate` authentications. Kerberos and CredSSP need a Python of your own with their system libraries, named by `VOLANT_PYTHON`. See [The managed runtime](/docs/reference/runtime/).

### Connections that keep a process

`network_cli`, `netconf` and `httpapi` keep their connection to the device in a process of its own, as they do under `ansible-playbook`. Before the first task that needs the device, the helper runs ansible-core's `ansible-connection` stub with the helper's Python, plugin paths and verbosity. The stub starts the process, which listens on a socket under `~/.ansible/pc`, set by `ANSIBLE_PERSISTENT_CONTROL_PATH_DIR` or `[persistent_connection] control_path_dir`. The socket's name is a hash of the address, the port, the user and the run, so every later task for the same device reuses the process, from any helper.

- A process that cannot start fails the task with its error, not the host. `-vvv` adds its traceback.
- `meta: reset_connection` ends the host's process, and the end of each play ends every process its tasks started, as `ansible-playbook` does. A process left idle for `persistent_connect_timeout` seconds (30 by default) ends by itself, and one command waits at most `persistent_command_timeout` seconds (30).
- At `-vvvv` the lines ansible-core prints as it starts the process, such as `<address> attempting to start connection` and `<address> local domain socket path is ...`, are printed under the task.
- `persistent_log_messages` logs every exchange with the device, passwords included, and ansible-core warns about it with its own text.

## Network devices

`ansible_connection: network_cli`, `netconf` or `httpapi`, or their full names under `ansible.netcommon`, reach a switch, a router or a firewall through ansible.netcommon's own plugins, which ansible-core loads in Volant's Python helper. The controller needs ansible.netcommon and ansible.utils installed, and the collection of the device's platform, such as `cisco.ios`. `ansible_network_os` names that platform (`cisco.ios.ios`). A `network_cli` host without it is unreachable with `Unable to automatically determine host network os`.

The modules of the network collections, such as `ansible.netcommon.cli_command` or `cisco.ios.ios_config`, run on the controller as they do under `ansible-playbook`, and reach the device through the connection's persistent process. A module that needs another connection than the host's fails with its collection's own message, such as `Connection type local is not valid for this module`.

Each connection needs Python packages ansible-core does not bring: paramiko or ansible-pylibssh for `network_cli`, ncclient for `netconf`. With Volant's managed runtime, `volant runtime install --extras network` installs them, and a run that needs them stops before the first connection while they are missing. With `VOLANT_PYTHON`, install them in that environment.

The plugins read their own options from the host's variables, `ansible.cfg` and the environment, as `ansible-doc -t connection ansible.netcommon.network_cli` lists them.

## Host variables

Volant reads these per host, from the inventory or from any other variable source. A test checks this list against the names the connection code reads, so it stays in sync with the engine.

| Variable | Effect |
| --- | --- |
| `ansible_connection` | `ssh` (default) or `local` |
| `ansible_host`, `ansible_ssh_host` | Address to connect to. Defaults to the inventory name. A value that starts with `-` or holds whitespace or a control character is refused before `ssh` runs. |
| `ansible_port`, `ansible_ssh_port` | `ssh -p`. A quoted number works as well as a bare one. |
| `ansible_user`, `ansible_ssh_user` | `ssh -l` |
| `ansible_password`, `ansible_ssh_pass`, `ansible_ssh_password` | The connection password, offered to `ssh` as described above. |
| `ansible_private_key_file`, `ansible_ssh_private_key_file` | `ssh -i` |
| `ansible_timeout`, `ansible_ssh_timeout` | Seconds `ssh` waits for the connection, `ssh -o ConnectTimeout`. |
| `ansible_ssh_executable` | The `ssh` program to run. Defaults to `ssh` from your `PATH`. |
| `ansible_ssh_common_args` | Extra `ssh` arguments, split the way a shell would split them |
| `ansible_ssh_extra_args` | The same, added after the common ones |
| `ansible_ssh_use_tty` | Run `raw` and `script` commands on a terminal, as `ssh -tt` does. On unless set to false. The default comes from [`usetty`](/docs/reference/configuration/#ssh-connection-usetty). |
| `ansible_remote_tmp` | Directory that holds the agent cache on that host |
| `ansible_become` | Escalate or not, overriding the `become` keyword |
| `ansible_become_user`, `ansible_sudo_user`, `ansible_su_user` | Target user for escalation |
| `ansible_become_method` | `sudo` or `su`; `runas` over `winrm` and `psrp` |
| `ansible_become_password`, `ansible_become_pass`, `ansible_sudo_pass`, `ansible_su_pass` | Escalation password |
| `ansible_become_exe`, `ansible_sudo_exe`, `ansible_su_exe` | The escalation program |
| `ansible_become_flags`, `ansible_sudo_flags`, `ansible_su_flags` | Its flags |
| `ansible_su_prompt_l10n` | A list of prompts that `su` may print, or a string of them separated by commas. It replaces the built-in ones. |
| `ansible_sudo_chdir` | The directory `sudo` is started from. A directory that does not exist fails the task. |

When a host sets a variable and an alias of it, the one Ansible lets win applies. The table lists them from strongest to weakest, with the keyword that sets the same thing:

| Setting | Variables | Keyword |
|---|---|---|
| Address | `ansible_ssh_host`, `ansible_host` | |
| Port | `ansible_ssh_port`, `ansible_port` | `port` |
| User | `ansible_ssh_user`, `ansible_user` | `remote_user` |
| Key file | `ansible_ssh_private_key_file`, `ansible_private_key_file` | |
| Timeout | `ansible_ssh_timeout`, `ansible_timeout` | |
| Password | `ansible_ssh_password`, `ansible_ssh_pass`, `ansible_password` | |
| Connection | `ansible_connection` | `connection` |
| Escalation user, program and flags | `ansible_sudo_*` or `ansible_su_*` (the method's own), then `ansible_become_*` | `become_user`, `become_exe`, `become_flags` |
| Escalation password | `ansible_sudo_pass` or `ansible_su_pass`, then `ansible_become_pass`, then `ansible_become_password` | |

A password variable beats `-k` and `--connection-password-file`, and a variable set to an empty string offers no password at all. A connection variable works at every level that sets variables: inventory, `group_vars`, a play's `vars`, a block, a task's `vars` and `-e`.

The keywords work on a play, a block and a task, and `-c` sets the connection for hosts that name none. The order is the one Ansible uses: a host variable such as `ansible_user` wins, then the task, the block and the play, then the command line and `ansible.cfg`. Facts a host reports about itself never choose its user, port or connection. A keyword written as a template is rendered once per task. These values fail the task: a user name that starts with `-` or holds a space, a quote or a control character, a port outside 1-65535, and a connection name with anything but letters, digits, `_` and `.`. A delegated task uses the task's `remote_user` and `port` unless the delegate sets its own `ansible_user` or `ansible_port`.

An unbalanced quote in `ansible_ssh_common_args` or `ansible_ssh_extra_args` fails the host instead of being dropped. That matters behind a bastion: silently discarding a `ProxyCommand` would connect straight to an address that may belong to a different machine.

The `ansible.cfg` settings that affect connections, such as `timeout`, `remote_user`, `host_key_checking` and `forks`, are listed in [Configuration](/docs/reference/configuration/).

## The agent cache

The agent is a small static program, about 1.2 MB for x86_64 Linux. Volant uploads it once per host and reuses it on every later run, so a host holds only the agent and, when Python modules ran, a payload cache.

It lives at `<remote_tmp>/volant-agent-<version>-<uid>/volant-agent`, so with the default `remote_tmp` it sits under `~/.ansible/tmp/` in a home directory. The version in the path is the controller's own, which is how an upgraded controller avoids running an older agent. A task that escalates runs its own agent as the `become_user`, cached in that user's home, so a host holds one cache per account the run acts as.

When Python modules have run, a second directory, `volant-blobs-<version>-<uid>`, sits beside the agent directory in the same `remote_tmp` and holds the module payloads Volant sent.

How the agent gets there depends on the target. Over `ssh`, and in a container that has a shell, the agent is fed to a shell script on the connection, which checks the directory and writes the file. In a container with no shell, the runtime's own copy command puts the agent in, and the agent places itself under the same checks; docker does this with `docker cp`.

To clear both, remove the two directories. Nothing else is left behind:

```sh
ssh web1 'rm -rf ~/.ansible/tmp/volant-agent-* ~/.ansible/tmp/volant-blobs-*'
```

With `ANSIBLE_KEEP_REMOTE_FILES=1`, or `keep_remote_files` in `ansible.cfg`, a module with no plugin of its own runs the way ansible-core runs it. ansible-core builds its AnsiballZ wrapper, Volant copies it to `<remote_tmp>/ansible-tmp-*/AnsiballZ_<module>.py` and leaves it there, and its `explode` and `execute` commands work. The host needs Python for this and every such task is slower than through the agent. `-vvv` prints each `PUT` and `EXEC`. `copy`, `template` and the other plugins Volant has its own version of leave no wrapper, and a task that escalates to a user other than `root` stays with the agent.

Setting `ansible_pipelining: false` on a host does the same for that host, except that ansible-core removes the wrapper and its directory after each task. Leaving the variable unset keeps the agent, although ansible-core's own default is no pipelining. A value that comes only from `ansible.cfg` or `ANSIBLE_PIPELINING` also keeps the agent.

[The agent on your hosts](/docs/internals/agent/#the-agent-cache) covers the upload, the repair of a broken cache and the permission checks.

## Persistent connections

A host keeps its connection to the agent for the whole run, across plays. Tasks travel over that one connection instead of opening a new one each time. If the connection dies between two plays, Volant reconnects once, and a second failure reports the host unreachable.

Hosts reached over `local` share their agents instead. Each of those agents runs on the controller as the same user, so a host that waits for the others hands its agent to the next host that runs, and the run keeps at most `forks` idle ones. A play on 500 local hosts holds about as many agents as `forks` allows, not 500. An escalated local agent stays with its host.

Some tasks add a connection:

- Escalation. A host that uses `become` holds a second connection, to an agent running as the target user. It is kept until the end of the play, so a play of escalated tasks starts one escalated agent, not one per task. A host holds at most one escalated connection at a time: escalating to a different user replaces it.
- Delegation. A delegated task runs over the delegate's own connection, with the delegate's settings. A host whose play delegates to three other hosts holds those three connections alongside its own.

## One connection per host

All the `ssh` runs Volant makes for one inventory host share a single OpenSSH connection, so only the first run pays for the key exchange and the authentication. The shared connection stays open for 30 seconds after its last session. OpenSSH does the work, so `~/.ssh/config`, `Match`, `Include`, `ProxyJump` and your ssh-agent apply exactly as they do for `ansible-playbook`.

Volant leaves sharing to you when your own `ssh` arguments or configuration already set `ControlMaster`, `ControlPath` or `ControlPersist` for the host. Set `[volant] ssh_control_master = false` or `VOLANT_SSH_CONTROL_MASTER=0` to turn it off, see [Configuration](/docs/reference/configuration/#volant-ssh-control-master).

Each connection costs the controller three file descriptors. A hard limit of 1024 open files stops a run at about 330 connections, or about 169 escalating hosts. [The agent on your hosts](/docs/internals/agent/#one-connection-per-host) has the socket location, the keepalive settings and the check to run before a wide run.

### From a Windows controller

On Windows, Volant runs the OpenSSH client that Windows ships as an optional feature. It takes `ssh.exe` from `PATH`, then `%SystemRoot%\System32\OpenSSH\ssh.exe`, unless `ansible_ssh_executable` names another program. With no client installed, the host is unreachable with `starting ssh: program not found`, followed by the name of the feature to add: OpenSSH Client, in Settings > System > Optional features.

This client cannot share a connection, so every `ssh` call opens its own. Volant puts `-o ControlMaster=no -o ControlPath=none` ahead of your own arguments, so a `~/.ssh/config` written for Linux keeps working. If your `ssh` arguments set `ControlMaster`, `ControlPath` or `ControlPersist`, they stay on the command line and Volant warns once: `ControlMaster is not supported by OpenSSH for Windows`.

Each call costs a full key exchange, so a link checks the cached agent, uploads it when the host lacks it, and starts it in a single `ssh` call. A host reached without `become` or with `sudo` takes that one call. When `sudo` asks for a password, it gets it on that call's standard input once its prompt shows, never on a command line. `su` opens the link the longer way, with separate calls for the probe, the upload and the start.

Between runs, Volant keeps the links itself, as `ControlPersist` does on Linux. The first run starts a background `volant.exe` that runs each link's `ssh.exe` and relays its input and output. When a run ends, that process holds each idle connection for 30 seconds, with the agent still running on the host, and a run started in that time gets it back without a key exchange. The process exits after 30 seconds with nothing to hold. Runs reach it through a named pipe that only your account can open, and they check the pipe's owner and access list before using it. A link that offers a password, to `ssh` or to `sudo`, is not kept. `meta: reset_connection` closes the kept links of the host. The settings that turn sharing off on Linux also turn this off: `ssh_control_master = false`, `VOLANT_SSH_CONTROL_MASTER=0`, or `ControlMaster`, `ControlPath` or `ControlPersist` in your own `ssh` arguments.

Keys can come from the `ssh-agent` service of Windows, which is off by default: start it with `Set-Service ssh-agent -StartupType Automatic` and `Start-Service ssh-agent` in an administrator PowerShell, then add your key with `ssh-add`. A password given with `-k`, `--connection-password-file` or `ansible_password` reaches `ssh.exe` through `SSH_ASKPASS`, as on Linux.

## Become

`become` runs tasks as another user through `sudo` or `su`, or through `runas` on a Windows host.

```yaml
- hosts: web
  become: true
  tasks:
    - name: Install nginx
      apt:
        name: nginx
        state: present

    - name: Check the app as its own user
      command: /opt/app/bin/healthcheck
      become_user: app
```

### How it works

Volant does not wrap each task in `sudo`. It starts a second agent for the target user:

```sh
sudo -H <form> -u <user> -- volant-agent
```

`<form>` is `-n` or `-k -S -p ''`, depending on a probe described below. Volant adds `-H` only when no `become_flags` is set: a flag list replaces it. Tasks that do not escalate keep using the unprivileged agent. The agent itself knows nothing about escalation. [Decision record 0004](/docs/decisions/0004-become-runs-a-second-agent-under-sudo/) explains why.

The escalated agent is kept until the end of the play, so a play of escalated tasks pays for `sudo` once per host.

A task that would become the user the connection already logs in as runs without escalating, as under ansible-core. That user is `ansible_user`, the `remote_user` keyword or `-u` for a remote connection, and the controller's own user over `local`. A connection with no user set still escalates. `become_allow_same_user` escalates in every case.

Over a `local` connection `sudo` runs as ansible-core's local connection runs it. There is no probe: the agent starts behind a shell that first prints a success line, as ansible-core's command prints its `BECOME-SUCCESS-<random>`, so nothing a `become_exe` wrapper prints first is read as the agent's output. With a password, `sudo` gets `-S -p "[sudo via ansible, key=<random>] password:"`, and the password goes out when that prompt shows on stdout or stderr. Without one it gets `-S -n`. `ansible_local_become_success_timeout` limits the wait for the success line, 10 seconds by default. A `raw` task that escalates through that agent shows in its `stderr` what `sudo` printed there after the prompt. With `ansible_local_become_strip_preamble: false` it shows everything both streams said before the agent started, prompt and success line included, and such tasks get an agent of their own.

### Which setting wins

`become`, `become_user` and `become_method` are accepted on a play, a block and a task. Measured against Ansible:

1. A host's `ansible_become` and `ansible_become_user` variables beat both keywords, in either direction.
2. The task keyword beats the play keyword.
3. The `ansible.cfg` defaults and `-b`, `--become-user` and `--become-method` apply last.

`become_method` is `sudo` or `su`, or `runas` on a host reached over `winrm` or `psrp`. Any other method is not supported yet, and so are the fully qualified spellings `ansible.builtin.sudo` and `ansible.builtin.su`. Volant stops before a task runs and names the method, rather than escalating through a mechanism you did not ask for. When a run escalates and the method comes from `--become-method`, `ansible.cfg` or `ansible_become_method`, the run ends with exit code 2 before any task.

`become_user` can be a template such as `{{ app_user }}`. One that changes per loop item is rendered for each item, and an item that escalates to another user runs over a link of its own.

`become_exe` and `become_flags` are read from the keyword and from `ansible_become_exe` and `ansible_become_flags`, the host variable winning. Both are split into words the way a shell splits them, and an unbalanced quote fails the task.

### The become password

The password comes from one of these:

- `-K` (`--ask-become-pass`), which turns terminal echo off on Unix.
- `--become-password-file`, which reads the first line of a file.
- `ansible_become_password`, `ansible_become_pass`, or the method's own `ansible_sudo_pass` or `ansible_su_pass`, which wins over the other two. [Host variables](#host-variables) lists which variable wins.

It is written once to `sudo`'s standard input. It never appears in a command line, a log or a result: the types that carry it print `<redacted>` in debug output, and `sudo`'s own error output is scrubbed of it before it reaches a message.

### The sudo probe

Except over a `local` connection, Volant asks `sudo` which form to use instead of assuming one. It tries `sudo -n` first, and falls back to `sudo -k -S -p ''` only when `sudo` itself rejects the request for lack of authentication. [Decision record 0004](/docs/decisions/0004-become-runs-a-second-agent-under-sudo/) explains why a guess would hang the link. On a host that ran before, Volant first starts the cached agent under `sudo -n` in the same `ssh` session as its checks, and runs the probe only when that does not work, as [The agent on your hosts](/docs/internals/agent/) describes.

When escalation fails, for a missing password, a wrong one or a `sudoers` rule that forbids the command, the task fails and the host stays reachable. The messages are Ansible's own: `Missing sudo password` or `Incorrect sudo password`. A task given another password gets an agent of its own, so a wrong password fails even after the right one worked, and `ignore_errors` covers that failure as it does any other. Over a `local` connection the messages are those of ansible-core's local connection: `Premature end of stream waiting for become success`, followed by what each stream said, and `Duplicate become password prompt encountered` for a wrong password. `Timed out waiting for become success` makes the host unreachable.

### su

`su` has no flag to read a password without a terminal, so Volant answers its prompt instead. The password is written once to the prompt, never put in a command line, a log or `-vvv` output. A wrong password fails the task with `Incorrect su password`. A prompt that never comes ends the task with `Timeout (12s) waiting for privilege escalation prompt`, as in ansible-core.

Over a `local` connection `su` runs on a terminal of its own. A wrong password fails the task with `Premature end of stream waiting for become success.` and what `su` printed, as ansible-core does there. The wait for the prompt is always 12 seconds on a local connection, whatever `-T` says. A prompt that never comes makes the host unreachable with `Timed out waiting for become success or become password prompt.`

## Not there yet

- The connection plugins other than `ssh` and `local`, listed in the [support matrix](/docs/reference/parity/#collection-connection).
- `doas`, `pbrun` and the other become methods. They can be added as other ways to start the agent, without a protocol change.

[Keywords](/docs/reference/keywords/) is the full list, generated from the tables the engine reads.
