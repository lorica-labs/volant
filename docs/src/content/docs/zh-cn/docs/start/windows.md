---
sourceHash: cc10251daf0d
title: Windows 上的 Volant
description: Windows 控制端在 WSL 中运行什么、选择哪个发行版，以及如何区分脚本和数据文件。
---

Windows 控制端自己通过 `ssh` 连接 Linux 主机。有几样东西必须在它旁边的一台 Linux 机器上运行，WSL 就是这台机器：playbook 在控制端上运行的命令，以及 `connection: local` 背后的 agent。不需要其中任何一项的运行无需 WSL。

## 在 WSL 中运行的内容

- `lookup('pipe', ...)`，在发行版中以 `/bin/sh -c` 运行。
- 清单脚本、vault 密码脚本，以及本身是脚本的 `--vault-password-file` 或 `--connection-password-file`。
- 本地主机：`connection: local`、隐式的 `localhost` 和 `delegate_to: localhost`。[Windows 控制端上的 `local`](/zh-cn/docs/hosts/connections/#windows-控制端上的-local) 对此有说明。

用 `wsl --install` 安装 WSL。没有 WSL 或没有安装发行版时，需要它的任务会失败，消息会说明是什么需要 WSL 以及如何安装，运行以退出码 2 结束。本地主机则变为不可达。

## 选择哪个发行版

`VOLANT_WSL_DISTRO` 指定发行版，其次是 `ansible.cfg` 的 `[volant]` 小节中的 `wsl_distro`。两者都没有时，Volant 使用 WSL 标记为默认的那个，`wsl -l -v` 会用 `*` 标出它。WSL 不认识的名称会失败，消息会说明这一点。

Volant 用 `wsl.exe -d <distro> --cd <dir> -e <program>` 启动程序。程序以发行版的默认用户身份运行，不经过登录 shell，因此不会读取你的 shell 配置文件，也不会得到控制端的任何环境变量。未运行的发行版首次使用时需要 5 到 6 秒启动。之后的调用大约需要十分之一秒。

## 脚本与路径

Windows 没有执行位，而 WSL 把 `/mnt/<盘符>` 下的每个文件都显示为可执行，所以两者都无法区分脚本和数据文件。在 Windows 上，密码文件或清单来源在前两个字节为 `#!` 时被运行，否则作为数据读取。Linux 上的 ansible-core 依据执行位来判断。脚本在发行版中通过其解释器行运行。

工作目录和脚本路径按 WSL 的规则转换：`C:\Users\me\play` 即 `/mnt/c/Users/me/play`，`\\wsl$\<distro>` 或 `\\wsl.localhost\<distro>` 下的路径即其中的 Linux 路径。没有规则覆盖的路径交给 `wslpath` 转换。脚本看到的自身名称是转换后的路径，它的退出码按 Linux 上的方式报告，标准输出和标准错误保持分开。
