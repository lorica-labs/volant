---
sourceHash: 34b2f5b61265
title: 路线图
description: Volant 逐个版本的努力方向，以及从哪里接手工作。
---

Volant 处于 pre-alpha 阶段。[Volant 路线图看板](https://github.com/orgs/lorica-labs/projects/1)以 GitHub issue 的形式保存计划，并按里程碑分组。每个 issue 都写明要构建什么、ansible-core 2.19.12 的行为如何、如何检查结果，以及从代码的哪里入手，所以任何人都可以领取一个。[更新日志](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md)记录实际发布了什么。

## 接下来

| 里程碑 | 内容 |
|---|---|
| [内部工作](https://github.com/lorica-labs/volant/milestone/9) | 更短的执行器函数、声明式表格、内存占用 |
| [网络设备](https://github.com/lorica-labs/volant/milestone/8) | network_cli、netconf 和 httpapi、paramiko_ssh 以及其他 stdout callback |
| [Windows 控制节点](https://github.com/lorica-labs/volant/milestone/6) | `volant.exe`，在 Windows 上运行的引擎 |
| [Windows 主机](https://github.com/lorica-labs/volant/milestone/7) | winrm、psrp、runas 和 PowerShell 模块 |
| [超越 ansible-playbook](https://github.com/lorica-labs/volant/milestone/13) | ansible-playbook 没有的可选功能：先计划后应用、恢复运行、在连接中断后继续运行、有文档的事件流 |

已经发布：命令套件（`volant adhoc`、`vault`、`inventory` 以及 `ansible-*` 命令名）、安全切换（记录、回放和 `volant.lock`）、容器连接，以及用 Rust 实现的 `volant galaxy`、`volant pull` 和 `volant console`。[changelog](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md) 写明了每一项由哪个版本带来。

[对等性缺口](https://github.com/lorica-labs/volant/milestone/12)列出了目前发现的与 ansible-core 的差异。它们不绑定到某个版本，任何一个都可以随时修复。[对等性缺口，第三轮](https://github.com/lorica-labs/volant/milestone/14)收录了 2026 年 10 月测得的差异：同一个 playbook 在 Volant 下得到不同的结果、退出码或输出。

## 领取 issue

开始之前请先在 issue 下留言，以免两个人做同样的工作。`size/S` 大约一天，`size/M` 几天，`size/L` 一周或更久，`good first issue` 标记适合入门的任务。[CONTRIBUTING.md](https://github.com/lorica-labs/volant/blob/main/CONTRIBUTING.md) 介绍环境搭建和各项检查。

缺少什么东西、让你被卡住了？请[提交功能请求](https://github.com/lorica-labs/volant/issues/new?template=feature.yml)，或在 [Discussions](https://github.com/lorica-labs/volant/discussions) 中发起讨论。
