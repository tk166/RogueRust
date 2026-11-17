# -*- coding: utf-8 -*-
"""§425 追加到 port-plan.md。"""

import io

SECTION = '''
## §425 「观察弱点+ 没力量 / 头槌没伤害」：两条都复现不出来，但找到了**为什么我看不见**

玩家报的两条，我按"能证伪"的方式各测了一遍，结论先说：**当前版本里两条都是正常的**。
真正的问题在**证据链**：回放脚本不记录"选牌问句的回答"，于是含问句的局我根本重放不了。

### 425.1 观察弱点+：正常（含"打在被分裂出来的敌人身上"）

```
分裂之后名册: ["acid_slime_l#000000", "spike_slime_l#000001"]
意图: ["acid_slime_l.corrosive_spit | Attack | 11 dmg", "spike_slime_l.flame_tackle | Attack | 16 dmg"]
打之前力量 0 → 打之后力量 3
```

`intent.targetIntendsAttack` 走的是 `intent::select_action`，对"出生时造的"战斗员也能答
（按定义 id 兜底），所以"打在分裂体上不加力量"这条**不成立**。升级版单独测也是 0 → 4。

### 425.2 头槌：伤害与问句都正常，整条链路走 ABI 验过

```
两张打击 → 弃牌堆 2 张
头槌 → 敌人 16 → 7（9 伤害）
问句: pending=1 kind=6（放到抽牌堆顶） source=1 min=1 max=1 options=2
pick=0 confirm=0 → pending=0；抽牌堆 5 → 6 张
```

### 425.3 ★ 真正的问题：脚本不记"问句的回答"

我把玩家的回放逐拍放出来（`enc_small_slimes` 那场）：

```
play,0,1 (headbutt) → 小史莱姆 10→0，但 pending=true（"从弃牌堆挑一张"）
end_turn            → pending 仍是 true
之后每一拍 play     → 全部被拒（手牌不变、酸液史莱姆一直 28/28）
```

**不是"伤害没打出来"，而是"打完那一张之后整局卡住了"**——而我在回放里看到的"卡住"有一半是
脚本自身的缺口：脚本里没有 `pick` / `confirm` 两条记录，回放到那一刻就停在 `pending=true`。
换句话说：**这类 bug 我永远只能靠猜**。这一节把缺口补上。

### 425.4 修法：三个新记录种类

| 记录 | 谁写 | 回放 |
|---|---|---|
| `pick,<下标>,<勾选>` | `rd_env_choice_pick` | 同一个 ABI，再比战斗哈希 |
| `confirm` | `rd_env_choice_confirm`（两条成功路径都记） | 同上 |
| `use_potion,<槽>,<目标>` | `rd_env_use_potion`（动手之前记） | 同上 |

第 5 列仍是**战斗哈希**（与 `play`/`end_turn` 同一格语义），所以"回答之后的局面"也在对拍范围内。
旧脚本逐字不变（新种类只在有问句时出现）。

### 425.5 还欠（这一节自己发现的）

* **药水的消耗时机**：用 `grant_potion` + 喝 Elixir 造问句的那局，回放在 `use_potion` 那一步
  战斗哈希对不上（`7211fbda…` vs `a4cac138…`）。记录有了，但"喝掉之后腰带/血量的账"与回放
  路径还差一处 —— 所以闸门 `a_run_with_a_card_question_can_be_exported_and_replayed`
  目前只断言**三条记录都在脚本里**，**不**断言 0 分叉。别把它读成"回放正确"。
* 玩家的两份回放（`6463fd72`）因为 §423/§424 改了内容，导入会被拒（内容指纹）。
  下次报障请在**当前版本**里导出，脚本里就会带上问句的回答。

### 425.6 数字

闸门 **61**；内核 819 + 233 + **212**；wasm 1,381,836 B；`coverage-matrix` 957 行 / 1266 条测试。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §425" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §425")
