---
sourceHash: 85db844db76a
title: Windows 上的 Volant
description: Windows 控制端在 WSL 中运行什么、选择哪个发行版，以及如何区分脚本和数据文件。
---

Windows 控制端自己通过 `ssh` 连接 Linux 主机。有几样东西必须在它旁边的一台 Linux 机器上运行，WSL 就是这台机器：playbook 在控制端上运行的命令，以及 `connection: local` 背后的 agent。不需要其中任何一项的运行无需 WSL。

## 在 WSL 中运行的内容

- `lookup('pipe', ...)`，在发行版中以 `/bin/sh -c` 运行。
- 清单脚本、vault 密码脚本，以及本身是脚本的 `--vault-password-file` 或 `--connection-password-file`。
- 本地主机：`connection: local`、隐式的 `localhost` 和 `delegate_to: localhost`。[Windows 控制端上的 `local`](/zh-cn/docs/hosts/connections/#windows-控制端上的-local) 对此有说明。
- Python 辅助进程：它构建 Python 模块，并运行只有 ansible-core 才有的过滤器、lookup 和 action plugin。[Python 模块](#python-模块) 对此有说明。
- `volant doc` 和 `volant config`：它们用辅助进程的解释器运行 ansible-core 自己的程序。作为 Windows 路径的参数会被转换。

用 `wsl --install` 安装 WSL。没有 WSL 或没有安装发行版时，需要它的任务会失败，消息会说明是什么需要 WSL 以及如何安装，运行以退出码 2 结束。本地主机则变为不可达。需要 Python 辅助进程的运行会在第一次连接之前以这条消息停止。

## 选择哪个发行版

`VOLANT_WSL_DISTRO` 指定发行版，其次是 `ansible.cfg` 的 `[volant]` 小节中的 `wsl_distro`。两者都没有时，Volant 使用 WSL 标记为默认的那个，`wsl -l -v` 会用 `*` 标出它。WSL 不认识的名称会失败，消息会说明这一点。

Volant 用 `wsl.exe -d <distro> --cd <dir> -e <program>` 启动程序。程序以发行版的默认用户身份运行，不经过登录 shell，因此不会读取你的 shell 配置文件，也不会得到控制端的任何环境变量。未运行的发行版首次使用时需要 5 到 6 秒启动。之后的调用大约需要十分之一秒。

## Playbook 放在哪里

使用 `volant.exe` 时，把 playbook、它的角色和它的清单放在 Windows 驱动器上。放在发行版内、以 `\\wsl.localhost\<distro>\...` 或 `\\wsl$\<distro>\...` 给出的目录树也能用，但 Windows 要通过 WSL 文件共享读取其中每个文件，而文件多且小时这很慢。在一台机器上，一个带四个角色的 play 这样运行，比从 Windows 驱动器读取多花了好几秒。

如果你的 playbook 已经放在发行版内，就在那里运行 Volant 的 Linux 版本，并把目录树留在发行版自己的磁盘上。WSL 内的程序通过 `/mnt/<drive>` 读取 Windows 驱动器，对它们来说同样很慢。[Python 辅助进程](#python-模块) 也通过 `/mnt/<drive>` 读取你的项目，所以把它的解释器和你的 collection 放在发行版内。

## 脚本与路径

Windows 没有执行位，而 WSL 把 `/mnt/<盘符>` 下的每个文件都显示为可执行，所以两者都无法区分脚本和数据文件。在 Windows 上，密码文件或清单来源在前两个字节为 `#!` 时被运行，否则作为数据读取。Linux 上的 ansible-core 依据执行位来判断。脚本在发行版中通过其解释器行运行。

工作目录和脚本路径按 WSL 的规则转换：`C:\Users\me\play` 即 `/mnt/c/Users/me/play`，`\\wsl$\<distro>` 或 `\\wsl.localhost\<distro>` 下的路径即其中的 Linux 路径。没有规则覆盖的路径交给 `wslpath` 转换。脚本看到的自身名称是转换后的路径，它的退出码按 Linux 上的方式报告，标准输出和标准错误保持分开。

## Python 模块

ansible-core 不能在 Windows 上运行，所以 Python 辅助进程在发行版中运行，使用一个装有 ansible-core 2.19.12 的 Linux 解释器。这个解释器就是 Volant 的[托管运行时](#wsl-中的托管运行时)，和在 Linux 上一样，在第一次需要时或通过 `volant runtime install` 安装到发行版中。`VOLANT_PYTHON` 可以用 Linux 路径指定另一个解释器，例如 `/home/me/venv/bin/python3`；解释器在另一个发行版中时，写成 `wsl:<distro>:<path>`。托管运行时之后，Volant 尝试发行版的 `python3`。Windows `PATH` 上的 `python3` 永远不会被使用。Ubuntu 22.04 自带的 Python 是 3.10，比 ansible-core 2.19 需要的 3.11 旧，所以运行时自带 Python。

解释器从管道读取辅助进程的源码：Windows 把命令行限制在 32,767 个字符，而源码更长。辅助进程读取的路径按上面的规则转换：playbook 和角色的目录及其 `library/` 与 `module_utils/`、`ANSIBLE_CONFIG`、`ANSIBLE_COLLECTIONS_PATH` 以及任何由 Windows 路径组成的其他 `ANSIBLE_*` 变量（列表逐项转换，用 `:` 连接）、保存控制端路径的 play 变量（如 `playbook_dir` 和 `role_path`），以及 action plugin 的 `src`。你的 `ANSIBLE_*` 变量会传给辅助进程，控制端的其他变量都不会。辅助进程交回用于上传的文件，通过 `\\wsl.localhost\<distro>` 读取。

辅助进程通过 `/mnt/<盘符>` 读取你的项目，这比发行版自己的磁盘慢：在一台机器上，这样读取 1,500 个小文件所用的时间是从 Windows 读取的 68 倍。请把解释器和你的 collection 放在发行版里。发行版已经运行时，辅助进程在那台机器上启动并构建 `ping` 用了 0.4 到 0.5 秒。之后的运行会在发行版内用一次调用检查[保留的 union](/zh-cn/docs/internals/python/#union-缓存) 所依据的文件。这次调用同时检查 Volant 在之前的运行中得知的运行时信息，它保存在 `%LOCALAPPDATA%\volant\cache\wsl-runtime.json`。保留了 union 的运行在第一个任务之前只启动一次 `wsl.exe`，需要构建 union 的运行启动两次，其中一次用于辅助进程。如果运行时此后被修改或删除，Volant 会重新询问发行版。

## WSL 中的托管运行时

`volant runtime` 操作发行版中的运行时。它位于发行版里的 `~/.local/share/volant/runtime`，发行版设置了 `$XDG_DATA_HOME` 时则位于 `$XDG_DATA_HOME/volant/runtime`，占用发行版磁盘约 155 MB。下载、哈希校验、解包、pip 安装和安装锁都在发行版中运行，使用它的 `curl` 或 `wget`、`tar` 和 `sha256sum`：Windows 不下载任何东西。构建与发行版的 C 库（glibc 或 musl）和架构相匹配，固定的版本与 Linux 上相同。在一台机器上，发行版已经运行时，一次全新安装用了 5.4 秒。

`volant runtime pack` 把归档写到你给出的 Windows 路径，`volant runtime install --from` 从 Windows 路径读取归档。`volant runtime status` 会给出发行版的名字，并显示发行版中的路径。`--extras` 把它的 wheel 集安装进发行版中的运行时，所以 WinRM 或 PSRP 主机在这里同样需要 `volant runtime install --extras windows`。`--collections` 安装到发行版中运行时的 `collections` 目录：Volant 通过 `\\wsl.localhost\<distro>` 读取它，助手则在原处读取。在 Windows 上，集合归档中的链接会安装为其指向文件的副本，指向目录的链接会被略过。

发行版缺少 `curl` 和 `wget`、缺少 `tar`、home 无法写入或磁盘已满时，会以失败程序的消息和发行版的名字报错。要删除运行时，运行 `volant runtime remove --all`，或删除发行版中的 `~/.local/share/volant/runtime`。
