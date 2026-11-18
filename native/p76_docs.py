# -*- coding: utf-8 -*-
"""§430 追加到 port-plan.md。"""

import io

SECTION = '''
## §430 节目中途抛错时，已经入队的效果不再丢失

§429.4 留下的那条。玩家看到的形状是"这张牌打了、能量扣了、敌人没掉血"——也就是**一半执行**。

### 430.1 现在的行为

`play_card`（严格面）与 `try_play_card`（请求面，**游戏真实路径**）都走同一条
`plan_play → apply_plan → drain`：

```rust
let (mut report, _frame) = apply_plan(state, &plan, Face::Strict)?;   // ← 抛错时 `?` 直接出去
exec::drain(state, content, plan.program)?;                          // ← 这一句永远不会跑
```

而 `apply_plan_in_chain` 里节目是**逐节点入队**的（`node.sequence` 的全部孩子先入队、
再统一 drain）。于是 `sequence[dealDamage, chooseCards]` 在第二段抛错时，
**第一段的伤害已经躺在队列里**，`?` 把它一起带走了：队列没人排空，效果凭空消失。
（`battle.rs` 的步骤错误路径只记 `StepThrew` 然后继续，也不排空。）

### 430.2 修法

`apply_plan` 的**抛错分支**先排空、再抛错：

```rust
if let Err(error) = outcome {
    let _ = exec::drain(state, content, None);   // anchor=None：节目已中止，只排**请求**
    return Err(error);
}
```

三条理由：
* **语义**：已经发生的效果不该因为后面的节点失败而消失（参考的队列处理器也是"入队即生效"）；
* `anchor = None`：节目已经中止，没有活着的帧可以续跑，排空只处理**效果请求**，不会去续一个死帧；
* 排空自己出错时**不覆盖原始错误** —— 原始错误才是"这张牌为什么坏了"的答案。

这覆盖**两个面**（`apply_plan` 是共用的），而且是**一处**实现 —— 这正是 §429 那类
"两份实现必然漂"的教训。

### 430.3 判据（含负控）

`a_program_that_fails_after_dealing_damage_keeps_the_damage`：

1. 读 **sts** 的 core 镜像（⚠️ `play.rs` 其他测试用的 `core_image()` 是 **roguedeck** 那份，
   里面没有 `headbutt`）；
2. 把 `headbutt` 节目的第二段 `chooseCards.Max` 改成 **0**（`Min` 仍是 1）⇒ `begin_choice`
   抛 `Count`；第一段 `dealDamage 9` 已经入队；
3. `play_card` **必须返回 Err**（错误要报），**同时**敌人掉 **9** 血。

**负控**：把那三行排空删掉再跑，断言当场红 —— `left: 0, right: 9`（伤害真的丢了）。

### 430.4 数字

闸门 **62**；内核 **820** + 233 + 216；wasm 1,394,826 B；`coverage-matrix` 957 行 / 1271 条测试。

### 430.5 还欠

* 排空**整个队列**（而不是"这一次出牌的链"）：`exec::drain` 没有链过滤。出错时队列里
  通常只有这一张牌的效果；如果将来出现"同一帧里多条来源排队"，这里要先排空再分账。
* `battle.rs` 的**其它**步骤（敌人动作、药水）抛错时仍然不排空 —— 同样的形状，同样的药。
  本轮只修了出牌这一路（它是玩家能感知到的那一路）。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §430" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §430")
