# -*- coding: utf-8 -*-
"""§428 追加到 port-plan.md。"""

import io

SECTION = '''
## §428 「头槌没有让敌人减少生命」—— 候选表 8 格装不下弃牌堆

玩家这次给了**文件路径**（§427 的按钮），我直接读文件、逐拍回放，定位到了具体那一拍。

### 428.1 现场

回放里两次"没伤害"都发生在哨兵战：

```
k=98  play,2,0 (headbutt) → sentry_1 14→14   beats 只有 k9（cardPlayed）
k=114 play,1,2 (headbutt) → sentry_3 12→12   beats 只有 k9
```

对照：同一张牌打在史莱姆身上 `22→13`（9 伤害），beats 是 `k9 + k1a9`（伤害 beat 在）。

排除掉的（每一步都是实测，不是推理）：
* **格挡**：那两只哨兵 block=0；
* **artifact**：只挡负面状态，且当时已耗尽；
* **rage / 力量**：英雄力量 0，摘掉 rage 也一样；
* **能量**：牌确实离手、能量确实扣了（1→0）——所以"被拒"不成立；
* **弃牌堆大小**：堆到 8 张时仍然正常。

真正的错误藏在被吞掉的那一层（`StepThrew(Script:Effect)` 只报家族名）。把 `play_card`
直接调一遍，拿到的是：

```
play_card → Err(Effect(Capacity(Full(ChoiceOptions))))
```

### 428.2 根因：`PendingChoice.candidates` 只有 8 格

`headbutt` = **9 伤害** + "从**弃牌堆**挑一张放到抽牌堆顶"。第二段是 `node.chooseCards`，
它要把"合法候选"复制进 `PendingChoice.candidates` —— 而那一格是
`Bounded<CardInstanceId, MAX_CHOICE_OFFERED>`，**8 格**。

弃牌堆一超过 8 张，`begin_choice` 就 `Capacity(Full(ChoiceOptions))`，节目**中断**；
而第一段的伤害**已经入队但还没结算**（`sequence` 的语义是先入队、后统一 drain），
于是玩家看到的是"牌打了、能量扣了、敌人没掉血"。

⚠️ 这也解释了为什么它**时好时坏**：早期弃牌堆小（≤8）就正常，打到中后期弃牌堆一大就失灵。

### 428.3 修法

`state.rs` 新增一个**专用**容量常量，`candidates` 用它：

```rust
pub const MAX_CHOICE_CANDIDATES: usize = MAX_CARDS_PER_ZONE; // 96
```

理由：**牌区能放多少张，问句就得能列多少张** —— 否则"能摆进去却选不出来"。
`MAX_CHOICE_OFFERED`（8）继续管 `Offered` 那一类（`Discovery` 三选一），两者不是一回事。

代价：`size_of::<CombatState>()` 216,080 → **218,680 B**（+2.6 KB，上限 240 KB 仍有余量），
wasm 1,382,697 → **1,396,270 B**。

### 428.4 判据

* 内核 `a_card_question_over_a_large_pile_still_resolves`：把弃牌堆堆到 **> 8 张**再打头槌，
  敌人必须掉 **9** 血、问句必须打开、`problems` 必须为空。
  **负控**：把容量改回 8 再跑，第一条断言就红（`38` vs `29`）。
* 玩家那份回放现在**在第 96 条之后分叉** —— 那正是修好之后行为变了的证据（旧档是在有 bug 的
  构建上录的）。

### 428.5 还欠（这次新发现的两条）

* **回放分叉的提示数字自相矛盾**：`importReplay` 报「第 7 步分叉（前 96 步一致）」——
  `checked` 与 `diverged` 对不上，像是 `replay_checked` 读到了上一次的陈旧值（FACT §4 第 24 条
  那个形状）。判据在 `rd_run_replay_checked` / `rd_run_replay_diverged`。
* **"节目抛错 ⇒ 已入队的伤害丢失"** 本身是正确语义（节目中断），但它让玩家的观感变成
  "这张牌什么都没做"。至少应该在 `problems` 里把 `Capacity(Full(ChoiceOptions))` 的名字
  说出来（现在只到 `StepThrew(Script:Effect)` 这一层）。

### 428.6 数字

闸门 **62**；内核 819 + 233 + **214**；`size_of::<CombatState>()` 218,680 B；
wasm 1,396,270 B；`coverage-matrix` 957 行 / 1268 条测试。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §428" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §428")
