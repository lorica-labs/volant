---
sourceHash: 974cbfe1dd53
title: 维护与长期可用性
description: Volant 的发布频率、跟随的 ansible-core 版本，以及当你离开或项目停止时你的 playbook 会怎样。
---

本页说明用 Volant 运行 playbook 时可以依靠什么，以及回到 `ansible-playbook` 需要付出什么。

## 谁在维护

Volant 有一名维护者和一名长期的外部贡献者。每个改动，包括维护者自己的，都要经过 pull request 和完整的 CI 才能进入 `main`。2027 年的目标是迎来第二名拥有合并权限的维护者。

## 发布频率

Volant 处于 beta 阶段。2026 年 9 月到 12 月之间发布了十三个版本。每个版本由 release-plz 准备、由 cargo-dist 构建，每个归档都附带校验和文件和来源证明（provenance attestation）。[更新日志](https://github.com/lorica-labs/volant/blob/main/CHANGELOG.md)列出了每个版本的改动。

改动合并之前，CI 会在 Linux 和 macOS 上运行测试套件，通过 SSH 在真实容器上运行 playbook，构建静态 musl 控制器，并把引擎的输出与 ansible-core 下的录制结果进行比较。[测试](/zh-cn/docs/project/tests/)页面介绍了每一步。

在 beta 阶段，命令行选项或 `[volant]` 设置仍可能在版本之间变化，发生时更新日志会注明。如果一个 playbook 在 Volant 下的结果与 `ansible-playbook` 不同，无论哪个版本，都算作缺陷。

## 跟随哪个 ansible-core 版本

每一项行为都以 ansible-core 2.22.1 为基准测量，[支持矩阵](/zh-cn/docs/reference/parity/)逐行列出结果。ansible-core 发布新的次版本时，新的 Volant 版本会切换过去，其发布说明会写明变化（[决策 0013](/zh-cn/docs/decisions/0013-ansible-core-2-22-as-reference/)）。要保持项目测试时的行为，请继续使用测试时的 Volant 版本：[`volant lock`](/zh-cn/docs/reference/cli/lock/) 会记录它。按项目选择版本已在计划中（[决策 0010](/zh-cn/docs/decisions/0010-core-version-profiles/)），但尚未实现。

## 回到 ansible-playbook

你的 playbook、角色、清单和 `ansible.cfg` 仍然是普通的 Ansible 文件。Volant 不增加任何自有语法，ansible-core 会忽略 `ansible.cfg` 中的 `[volant]` 段，所以能在 Volant 下运行的内容也能在 `ansible-playbook` 下运行。

只有在你要求时，Volant 才会往项目里写文件：运行 [`volant lock`](/zh-cn/docs/reference/cli/lock/) 时写 `volant.lock`，启用[录制回调](/zh-cn/docs/start/switch-without-risk/)时写运行录制。两者都可以删除。

如果你安装了 [`ansible-*` 命令名](/zh-cn/docs/start/ansible-command-names/)，`volant shims remove` 会移除它们，你的脚本会重新调用 ansible-core。除此之外没有需要撤销的东西。

## 如果项目停止

Volant 采用 GPL-3.0-or-later 许可。源代码、发布在 crates.io 上的 crate 和各版本的归档会一直可用，任何人都可以 fork 代码、用 `cargo build` 构建并发布自己的版本。由于你的 playbook 从未依赖 Volant，最坏的情况就是上面那种：重新运行 `ansible-playbook`。

## 安全与参与

请按照 [SECURITY.md](https://github.com/lorica-labs/volant/blob/main/SECURITY.md) 的说明报告漏洞，不要发在公开 issue 里。想要帮忙，可以在自己的仓库上运行 [`volant check`](/zh-cn/docs/reference/cli/check/)，为每个行为不同的 playbook 提交 issue，或者从[路线图](/zh-cn/docs/project/roadmap/)中认领一个 issue。
