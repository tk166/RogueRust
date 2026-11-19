#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""把 §5.6.1 按**实测**改写（前版本写的"作废"是错的）。"""

import io

SPEC = "docs/spec/effect-program-ir.md"
s = io.open(SPEC, encoding="utf-8").read()

start = s.find("#### 5.6.1 抛错时**已经入队**的效果归谁")
assert start != -1
end = s.find("### 5.7 LINQ")
assert end > start

NEW = '''#### 5.6.1 抛错时**已经入队**的效果归谁（§431 / §435，实测）

参考只写了抛错那一侧：`frame.MarkFaulted(ex); Unregister(frame); throw`（`:151-159`），**没有**写
"这个帧之前入队、还没处理的 effect 会怎样" —— 那件事发生在驱动层的队列循环里，规格书没钉住。
本节按**实测**落地（不是推断，也不是"看起来干净"）。

**先看队列是怎么填的**：`sequence` 是**批处理** —— 先把**全部孩子**入队，再逐条解析
（`NodeExecutors.cs` 的 batch 语义，本内核 `exec.rs` 同形）。所以**任何一次抛错**都可能站在
"已经排了一队、还没解析完"的位置上。

**两种抛错，位置不同，后果不同：**

| 抛错位置 | 例子 | 抛错前已入队的那些 | 实测 |
|---|---|---|---|
| **派发期**（节点自己拒收） | §430 的 `chopCards`（区名不合法） | **一条都还没解析** | 出牌那一路不排空时伤害**完全不落地**（闸门：0 vs 9，§430 修的正是这一条） |
| **排空期**（解析某个请求时违约） | `applyStatus` 负层数（`ExecError::Modifier`，三轴负数一 fault） | FIFO 前面的**已经结算**，后面的还在队列里 | 英雄**照常掉血**（70→63），且抛错当拍 `has_pending_effects()` 仍为**真**（§435 之前） |

**内核的语义（两条路径，同一个目标）：抛错当拍把队列排空，效果照算、顺序不跨拍。**

| 路径 | 入口 | 做法 |
|---|---|---|
| 出牌（`play.rs::apply_plan`） | 抛错分支 | 显式 `exec::drain(state, content, None)` —— 只有效果 + 续延，没有宿主 |
| 其它步骤（敌人动作 / 药水 / 回合机，`battle.rs` 的步骤错误路径） | 抛错分支 | `host.resolve_pending_queues(state)` —— 宿主三相位（效果 → 事件 → 续延） |

为什么不排空是错的：留在队列里的请求会在**下一拍**才结算，而下一拍可能已经跨过回合边界
（格挡被清、回合已结束）⇒ 那就是"伤害迟到"这一类顺序 bug，比"丢了"更难看出来。

判据（两条，都带负控）：

* `a_program_that_fails_after_dealing_damage_keeps_the_damage`（§430，出牌）：伤害 9 点必须落，
  删掉排空 ⇒ 当场红（`left: 0, right: 9`）；
* `a_thrown_action_keeps_what_was_already_resolved_and_leaves_the_queues_to_the_next_step`（§435，
  敌人动作）：抛错当拍 `has_pending_effects() / has_pending_events() / has_pending_continuations()`
  **三个都必须是假**，且那 7 点伤害只结算**一次**；不排空 ⇒ 当场红。

**留档的错误结论（踩过一次，别再踩）**：本节曾经写成"抛错 ⇒ 该节目已入队的效果**全部作废**"，
证据是"三拍 70→70→70"。那个探针是**假的**：它靠"把 `gainBlock` 的金额改成 −1"制造抛错，而
**负格挡并不抛错**（它被受理），于是那一步是**脚本门拒绝**（英雄在位时喂 `EnemyActs`），
程序**根本没跑** —— 三拍不动不是"作废"，是"什么都没发生"。教训：**负控必须打到真实的失败模式**
（`docs/vibe/review-strategy-machine.md` F6，以及 FACT 里那条"断言存在 ≠ 断言生效"）。

'''

s = s[:start] + NEW + s[end:]
io.open(SPEC, "w", encoding="utf-8", newline="\n").write(s)
print("spec 5.6.1 改写完成")
