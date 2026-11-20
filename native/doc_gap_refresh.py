#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""`docs/sts-wiki-gap.md` 修订（§438）：口径收窄到铁甲战士 + 数字/结论按实测更新。"""

import io

P = 'docs/sts-wiki-gap.md'
s = io.open(P, encoding='utf-8').read()


def sub(old, new):
    global s
    assert s.count(old) == 1, (s.count(old), old[:80])
    s = s.replace(old, new)


def slice_replace(start_marker, end_marker, new):
    """按文件里实际出现的两段文字切片替换（避免转义/换行坑）。"""
    global s
    a = s.index(start_marker)
    b = s.index(end_marker)
    assert a < b, (a, b)
    s = s[:a] + new + s[b:]


# ── ① 文件头："最近一次重核" 更新 + 口径一句话置顶
sub('''> **最近一次重核：§233 之后**（刷新了四件事：① §1.1 的 pastable 数字；② 状态清单与
> "声明为 inert"的条数；③ **新增 §A.1 的卡牌盘点** —— 与 wiki 的 Cargo 卡表逐张对账，工具是
> `native/audit_card_gap.py`，离线索引 `native/wiki_card_index.json`；④ 篝火/无色货架两节的现状）。
> 上一版写着 §195 时代的数字（"49 卡行 / 39 状态 / 71,848 B"）与本轮之前的状态清单，**都已过期**。''',
'''> **最近一次重核：§438 之后**（2026-11）。本轮按**实测**改了六处旧结论，逐条都在文中标了"§438 更正"：
> ① 数字（状态 149 / 敌人动作 167 / 镜像 190,560 B，见 §1.1）；
> ② **Double Tap 已经不是缺口**（`play.rs` 的 tag 表 + `double_tap_only_covers_the_next_attack`）；
> ③ **`CardExhausted` 触发链已经有牌在用**（4 条状态带它）；
> ④ **"下一回合多抽 / 多能量" 在 §333 已落地**（本文件已就地更新，README 那边过期了，本轮一并修）；
> ⑤ **敌人侧逃跑已实现**（`CombatantLifecycleState::Escaped`，"主人死则随从逃"）；
> ⑥ **遗物的缺口按"归属"重算**：口内（Ironclad+Shared）缺 **3 件**（`bottled_*`），
> 不是旧文那句 `152/193`。
>
> **口径一句话**：只算**铁甲战士（Ironclad）**。别的角色的牌/遗物/机制**只在审计脚本里计数**，
> 不算缺口、不列待办（见 §0）。''')

# ── ② §0 口径：写成"三类"，把"别的角色只计数"写死
sub('''* **口径是铁甲战士（Ironclad）**，加上"三幕骨架能走通"与"一整幕可以从头打到幕末"。
  其他角色的专属内容一律**不做**，不列进缺口。''',
'''* **口径是铁甲战士（Ironclad）**，加上"三幕骨架能走通"与"一整幕可以从头打到幕末"。
  **三类内容分开写**：
  * **口内**：红卡（75）、**所有**无色 / 诅咒 / 状态牌（铁甲战士的局会遇到）、共享遗物、
    Act 1–3 的怪/遭遇/精英/Boss、33 瓶药水、36 条事件、A0–A20；
  * **口径外但已做**：少数别的角色的遗物/牌（内容里有，审计脚本会标 `content-only`）——
    它们是"机制练习"，**不构成承诺**；
  * **口径外且没做**：观者的 73 张紫色牌、Silent/Defect/Watcher 专属遗物、姿态/球/Scry/Poison/Focus
    —— **不列缺口**。''')

# ── ③ §1 表格里的四处数字 / 口径
sub('| 状态 | **148 条**；每一条要么有内核规则、要么**显式声明为 inert**（`is_declared_inert()`，**37 条**，`gap_check.py` 打印全名）。',
    '| 状态 | **149 条**；每一条要么有内核规则、要么**不在 `has_behaviour` 里**（`is_declared_inert()`，**39 条**，`gap_check.py` 打印全名）。')

sub('''⚠️ "在 inert 名单上"只说明"内核没有硬编码规则" —— 它的行为在内容的触发器里，**这不等价于"StS 语义全对"**（审阅 §4.2）''',
'''⚠️ "不在 `has_behaviour` 里"**只**说明"内核的伤害/格挡管线不认识它"，**不等于没有行为**：绝大多数
  的行为在内容的触发器/修饰器里；另有一小撮（`standard.double_tap`、`standard.energized`、
   `standard.draw_card_next_turn`、`standard.no_draw`、`standard.draw_reduction`…）的内核规则
  写在**别处**（`play.rs` 的 tag 表、宿主的 `one_shot_turn_start`）。所以这张名单**不能**当成
  "未实现清单"（§438 更正）''')

sub('| 卡牌（**数量**） | **295 行 = 155 张基础 + 140 条升级行**；口径内 **147 / 220（齐的 147 张里 Red 75/75 + Colorless 70/70 + 诅咒/状态）**，**缺的 73 张全是观者**。**逐张盘点见 §A.1** | §218–§233 / §306 核对 / `audit_card_gap.py` |',
    '| 卡牌（**数量**） | **295 行 = 155 张基础 + 140 条升级行**；**口内 0 缺**：红卡 **75 / 75**、无色 **70 / 70**、诅咒与状态齐。脚本里的 `in-scope missing: 73` **全是观者（紫）**，口径外。**逐张盘点见 §A.1** | §218–§233 / §306 / §438 / `audit_card_gap.py` |')

sub('| 遗物 | **152 / 193**；分桶与载体清单见 §D.2，逐条清单在 `docs/relic-inventory.md` | §259–§274 / §292–§305 |',
    '| 遗物 | **按归属算**：wiki 的 Ironclad 11 + Shared 153 = **口内 164，我们有 144**；**功能缺口 3 件**（`bottled_flame/lightning/tornado`）。分桶见 §D.2，逐条（含归属列）在 `docs/relic-inventory.md`（生成物） | §259–§274 / §292–§305 / §438 |')

# ── ④ §1.1 pastable 区块：换成当前脚本输出
slice_replace('monsters 61 / encounters 64 / cards 295', '---\n\n## 2. 缺口',
'''monsters 61 / encounters 64 / cards 295 (base 155 + plus 140) / statuses 149 /
enemy actions 167 / relics 152 / potions 33 / events 39 (13+16+10) / start deck 10
ascension variants 128 over 107 actions
image full   content.sts.rdcf            190560 B
image core   content.sts.core.rdcf       152752 B
```

> ⚠️ **单位必须写清**：`295` 是**卡行**（155 基础 + 140 升级行），不是 295 张不同的牌 ——
> 其中包含状态/诅咒牌与多档升级行（`searing_blow+`…`++++++`）；`128 / 107` 是**变体 / 动作**；
> `39` 是三个幕的事件池之和（`13+16+10`），**去重之后是 36 条**（3 条跨幕复用）。
> `relics 152` 是**内容行**；wiki 有 193 条，按**归属**分：口内 164（有 144，缺 3）、
> 其余 29 件是别的角色专属（口径外，其中 8 件我们已经做了）。
> **`without a variant: 60`** 是 wiki 没有出处的动作数（§438 起的数字；上一版是 59）。

''')

# ── ⑤ §A：Double Tap（已做）与 Exhaust 触发链（已有牌在用）
sub('''| **Double Tap / Entangled / Divinity** | 各自单卡页 | **Double Tap**（下一张 Attack 打两次）**还没有**（缺的是"限 Attack 的追加打出"，`standard.duplication` 是不限牌的）；**Entangled 有**（`standard.entangled` + `play::Validator::Entangled`，Red Slaver 在用）；**Divinity** 是 Watcher 姿态，口径外 | Double Tap 见 §3 的顺序表 |''',
'''| **Double Tap / Entangled / Divinity** | 各自单卡页 | **Double Tap 有**（`standard.double_tap` + `play.rs` 的"状态 → 需要的牌标签"表：`("standard.double_tap", Some("attack"))`，判据 `double_tap_only_covers_the_next_attack`，§438 更正 —— 旧版写"还没有"是**过期**的）；**Entangled 有**（`standard.entangled` + `play::Validator::Entangled`，Red Slaver 在用）；**Divinity** 是观者姿态，口径外 | — |''')

sub('''| **Exhaust 触发链**（"每当一张牌被消耗…"） | 触发器 | **载体有**（`LifecyclePrograms` 的 `CardExhausted`），**没有一张牌用它** | 内容 |''',
'''| **Exhaust 触发链**（"每当一张牌被消耗…"） | 触发器 | **有，而且已经有 4 条状态在用**：`standard.feel_no_pain` / `standard.dark_embrace` / `standard.charons_ashes` / `standard.dead_branch`（§438 更正 —— 旧版"没有一张牌用它"已经过期） | — |''')

# ── ⑥ §A.1 卡牌盘点：改成"口内 0 缺"
sub('''**现状（§252 之后没再变过）**：口径内 **147 / 220**，**缺的 73 张全是观者（紫）** ——
Red **75 / 75**、Colorless **70 / 70**、诅咒与状态齐。上面那段 pastable 区块里的
`cards 295 (base 155 + plus 140)` 是**卡行**，与这里的"张数"不是一个单位。''',
'''**现状（§438 重算，`--offline`）**：**铁甲战士口径 0 缺** —— Red **75 / 75**、Colorless **70 / 70**、
诅咒与状态齐。脚本打印的 `in-scope missing: 73` 是**它自己的** in-scope 定义（Red+Colorless+Curse+Status），
那 73 张**全是观者（紫）**：口径外，**不算缺口**。上面那段 pastable 区块里的
`cards 295 (base 155 + plus 140)` 是**卡行**，与这里的"张数"不是一个单位。''')

slice_replace('观者的 73 张不是"一张张补"能收的', '> ⚠️ **已删掉的一段**（§330）',
'''观者的 73 张**不在本项目范围内**（只做铁甲战士）。如果哪天要扩到观者，它们不是"一张张补"能收的：
成堆挂在**姿态系统**（`calm` / `wrath` / `divinity`，约 30 张）、**Mantra / Divinity**、**Scry**、
**Retain + `Establishment`**、**`Alpha` → `Beta` → `Omega`** 上 —— 那时要按**基建**聚类做。

''')

# ── ⑦ §C：逃跑那一行（内核已有 Escaped）
sub('''| **逃跑（flee）** | **有**，但只在**运行层**（`result = 3`：不给奖励、节点算用掉、Boss 战拒绝，§179）。内核的 `CombatResult` 仍是参考的三种 | 内核（若要让敌人也能"逃走"并带走金币） |''',
'''| **逃跑（flee）** | **两侧都有**：**运行层**的脱战（`result = 3`：不给奖励、节点算用掉、Boss 战拒绝，§179）+ **内核**的 `CombatantLifecycleState::Escaped`（"主人死则随从逃"，`exec.rs` 的 `Escaped` 分支 + `Escaped` beat；带钱逃走由 §201 的 `gold_carried_away` 记账）。`CombatResult` 仍是参考的三种（逃跑不是"战斗结果"，是**战斗员生命周期**）——§438 更正 | — |''')

# ── ⑧ §D 遗物一行：按归属重算
sub('''| 遗物 | **152 / 193**（`audit_relic_gap.py` 的账：`MISSING: 41`、`METADATA: 0`、`IMPLEMENTED: 内核不认识 0`）。分档、载体决策树与逐条清单见 §D.2 与 `docs/relic-inventory.md` | 内容（缺的 41 件：Blight 13 / 别的角色 20 / `bottled_*` 3 / `necronomicon` / `circlet` 2 / 其余 2） |''',
'''| 遗物 | **口内 144 / 164**（`audit_relic_gap.py` 的账：`MISSING: 41`、`METADATA: 0`、`IMPLEMENTED: 内核不认识 0`）。41 件按**归属**：**口内只缺 3**（`bottled_flame` / `bottled_lightning` / `bottled_tornado`——缺"拾取时把一张牌绑进开场手"的载体）；**明确不做 4**（`prismatic_shard`、`necronomicon`、`circlet` 两件）；**无尽模式 13**（Blight）；**别的角色 21**（Defect 9 / Silent 5 / Watcher 7）。分档与载体决策树见 §D.2，逐条（含归属列）见 `docs/relic-inventory.md` | 内容（3 件 `bottled_*`） |''')

io.open(P, 'w', encoding='utf-8', newline='\n').write(s)
print('gap doc ok')
