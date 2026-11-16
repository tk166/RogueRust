# -*- coding: utf-8 -*-
"""§421 追加到 port-plan.md。"""

import io

SECTION = '''
## §421 「非boss战里的大史莱姆不该分裂」—— 按 wiki 收回 (M) 的分裂

玩家：「非boss战里的大史莱姆是不会分裂的，这一块需要详细对齐 wiki」。

### 421.1 错在哪：§418 我多给了一级

wiki（`slaythespire.wiki.gg/wiki/Slimes`，与 SlaySpireDB 两个独立来源一致）：

> **Spike Slime (M)** … *Identical to Spike Slime (L) but it **cannot Split**.*
> **Acid Slime (M)** 的模式表里同样**没有** Split 行（只有 (L) 那两段有 `Powers: Split`）。

所以整块的真实规则是**两级**，不是三级：

| 怪 | 会分裂吗 | 依据 |
|---|---|---|
| Slime Boss | ✅ ≤50%（它自己的回合）→ 1×Acid(L) + 1×Spike(L)，各带当前血 | Boss 页 Pattern 的 `Split` 行 |
| Acid/Spike Slime **(L)** | ✅ ≤50% → **2×(M)**，各带当前血 | `Slimes` 页 `Powers: Split` |
| Acid/Spike Slime **(M)** | ❌ **cannot Split** | `Slimes` 页原文 |
| Acid/Spike Slime **(S)** | ❌ | `Slimes` 页没有 Split |

§418 我按"L → M → S 三级链"实现（还写了"整条链"的测试），把 (M) 也给了 `split_*_m`。
**"同一机制往下多推一级"看起来完全合理，只有拿 wiki 对才知道错** —— 而玩家一眼就看出来了。

### 421.2 修法（内容 + 内核 + 闸门三处一起收）

1. 内容：删掉 `standard.split_spike_m` / `standard.split_acid_m` 两条状态；(M) 的
   `StartingStatuses` 与所有出生点的 `Statuses` 重新对齐名册（149 条状态）。
2. 内核：`status_catalog` 不再声明它们。
3. 测试：
   * `host.rs`：分裂测试只跑 **L→M**；**新增负控** —— 把分裂出来的 (M) 打到半血，敌人数
     **不许变**、也不许出现 (S)；
   * `rd-wasm`：`the_slime_chain_stops_at_medium_in_a_real_fight` —— Boss→2L→4M，然后
     "把 (M) 打到半血不许分裂"（这条负控才是抓 §418 那种错的那一条）。
4. **新闸门** `sts_content_check [7d] slime split is only on (L)`：名册里除了
   `spike_slime_l` / `acid_slime_l`，任何史莱姆的起始状态里出现 `split` 都红。
   这是"wiki 事实写进闸门"的那一步 —— 下次谁再想往下推一级，机器先说话。

### 421.3 玩家那份回放的结局（诚实记录）

把玩家的脚本逐拍回放（`rd_run_replay_from` 逐步截断），那场是 `enc_small_slimes`：

```
fight_begin       round 1: acid_slime_m(28/28) | spike_slime_s(10/10)
…                 打到 spike_slime_s 死
play,2,0          round 2: acid_slime_m(22/28)
play,1,0          round 3: spike_slime_s(0/10)(死) | acid_slime_s(14/8) | acid_slime_s(14/8)
                            ↑ 这一步就是 §418 的错：(M) 分裂成了两只 (S)，而且血 14 上限 8
```

修完之后同一个动作只会把 (M) 打到 14/28，**不再分裂**。

⚠️ 内容指纹变了（`9aac6a8d` → `7cb00d80`），所以这份旧回放会被拒绝 —— 这是设计。

### 421.4 数字

闸门 **60**；状态 **149**（-2）；内容 full **190288 B** / core **152480 B**；
wasm **1,380,627 B**；`coverage-matrix` 957 行；内核测试 819 + 233 + 209。

### 421.5 还欠（这块与 wiki 的**剩余**偏差，逐条列清）

1. **(L) 的分裂时机**：wiki 是"血量降到 ≤50% 时**意图被改成 Split**，然后**它自己的回合**
   才分裂"（Boss 页与 (L) 页都这么写）。我们现在是 `DamageTaken` 触发器**立刻**分裂
   （玩家打牌的回合里就炸开）。要对齐得给 (L) 加 `*.split` 敌人动作 + `intent.healthPercent`
   规则（Boss 已经这么做了），这是一次独立改动。
2. **Easy / Hard 池**：wiki 是"前 3 场从 Easy 池抽，之后从 Hard 池抽"。我们只有一张
   `EncounterTables.Weak`（权重 14/15/7/10 混在一起）。
3. **Small Slimes 的两种组合**：wiki 是 *"Either (Spike Slime(M) + Acid Slime(S)) or
   (Acid Slime(M) + Spike Slime(S))"*；我们固定成后者。
4. **三处"降级"起始状态**（内容里已写 `AiNote`，但与 wiki 不符）：Spike Slime (S) 带
   `thorns 3`（wiki 无，Thorns 属第二幕 Spiker）、Spike Slime (M) 带 `metallicize 3`
   （属 Lagavulin）、Acid Slime (M) 带 `spore_cloud`（属 Fungi Beast）。这三条是**为了让机制
   在真实战斗里被用到**而故意挂的，撤掉会掉覆盖率 —— 要撤得先决定覆盖从哪来。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §421" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §421")
