---
sourceHash: a1087c63978b
title: "将兼容性参考切换到 ansible-core 2.22"
description: "决策记录 0013。"
sidebar:
  label: "0013 · 参考版本 2.22"
  order: 13
---

| 状态 | 日期 |
|---|---|
| 已接受 | 2026-12-16 |

## 背景

[决策 0002](/zh-cn/docs/decisions/0002-ansible-core-2-19-as-reference/) 把 ansible-core 2.19 定为参考，并把切换到更新版本留给后续决策。ansible-core 2.22.1 现在是最新版本。2026-12-13，所有记录都用它重新生成：196 份发生了变化，741 个参考测试中有 234 个在它面前失败。

[决策 0010](/zh-cn/docs/decisions/0010-core-version-profiles/) 计划让每个项目选择版本。这个选择尚未实现，而同时维护两个参考需要第二套记录，并为每处差异加一个开关。

## 决策

Volant 复现 ansible-core 2.22.1 的行为。任何差异都是 bug。记录、对等页面和托管运行时都使用这个版本。

同一时间只有一个参考。ansible-core 大约每六个月发布一个新的次版本，届时参考会切换过去，对应的 Volant 发布说明会写明这一点，并列出对用户的变化。

配置档仍是计划（[#928](https://github.com/lorica-labs/volant/issues/928)）。在它们出现之前，`volant.lock` 中的 `core_version` 为 `2.22`。

## 影响

- `VOLANT_PYTHON` 指定的解释器需要 ansible-core 2.22，因此也需要 Python 3.13。托管运行时两者都有。
- 依赖 2.20、2.21 或 2.22 所做更改的 playbook，在 Volant 下的行为与 ansible-core 2.22 相同。[决策 0010](/zh-cn/docs/decisions/0010-core-version-profiles/) 的附录列出了这些更改。
- 为 2.19 写的 `volant.lock` 会被报告为不同，直到重新写入；ansible-core 2.19 的记录重放时会警告它不在配置档内。
- [性能页面](/zh-cn/docs/project/performance/)上的数字是对比 ansible-core 2.19.12 测得的，页面上也注明了这一点。
