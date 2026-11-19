# 策略状态机通读（2026-11，§432）

> **为什么写这份**：这台机器上是**一层层膏药**贴出来的（§174/§411/§418/§419/§430/§432……），
> 而"逻辑对不对"长期只由**旧闸门**回答 —— 旧闸门跑的是**内核切片**，产品跑的是**胶水层**。
> 这份文件把五层拆开、把每条不变量**对上**守着它的那条判据，并标出"没人守"和"守错了路径"。
>
> 读法：先看 §1 地图，再看 §2 的表（**第三列是本文件的核心**），最后看 §3 发现。

## 1. 五层地图

```text
① 运行层 (rd-run/state.rs)        幕 / 层 / 地图节点 / 牌组 / 遗物 / 药水 / 存档槽
       │  节点 = {Fight, Elite, Boss, Event, Shop, Rest, Chest, Treasure}
       ▼
② 战斗驱动层 (rd-core/battle.rs)  Step = {HeroPlays, HeroEndsTurn, EnemyActs, NextRound, EndOneTurn,
       │                                StartTurn, …}；每步一条观测 + 一条 Problem/StepCause
       ▼
③ 回合机 (rd-core/turn.rs)        CombatTurnPhase = {WaitingToStartTurn, TurnInProgress}
       │                          席位：advance_to_next_combatant（跳过死者）；回合序 = 名册序
       ▼
④ 敌方策略层 (rd-core/intent.rs)  select_action（B0..B4：规则命中 / 落回循环 / 无动作）
       │                          condition_matches（10 种条件原语，4 种能求值）
       │                          execute_action（节目 + 升阶变体 `ProgramAsc`）
       ▼
⑤ 胶水层 (rd-wasm)               一步点击 = EndOneTurn + 循环{**重新问一次**动作} + EndOneTurn
       │                          意图预览（纯函数投影）、槽位↔战斗员映射（combatant_at_slot）
       ▼
   页面 (web-next)：只由 act 驱动，读观察向量
```

**产品路径与内核路径的分叉点**（这是本文件最重要的结构事实）：

| 层 | 内核测试跑的 | 产品（rd-wasm）跑的 |
|---|---|---|
| 回合推进 | `Step::NextRound`（`battle.rs` 里 6 处测试 + `rd-fightdump`） | `Step::EndOneTurn` + 逐敌循环（`step_end_turn`） |
| 敌方动作 | 测试显式写死 `Step::EnemyActs{action}` | `action_for(active)` **当场重新选一次** |
| 目标槽位 | 直接给 `CombatantId` | 槽位 → `combatant_at_slot`（活的） |

⇒ **`NextRound` 在产品里已经不用了**（`rd-wasm/src/lib.rs:2056` 的注释原话："the reason for it
was `NextRound`, which is gone"），但 820 条内核测试仍然主要用它。§418（结束回合卡死）与
§432（攻击药水打空）**都是产品层闸门抓到的**，内核测试一条都没红 —— 这就是分叉的代价。

## 2. 不变量 × 谁在守

| # | 不变量 | 守它的判据 | 守的是哪条路径 |
|---|---|---|---|
| I1 | 选动作**零 RNG**（不推进 `random_step`） | `zero_rng_the_selector_never_touches_random_step` | 两者（纯函数共用） |
| I2 | 敌人不在遭遇名单里 ⇒ **没有动作**（不是"跳过回合"） | `b0_actor_not_in_this_encounter_has_no_action` | 内核 |
| I3 | **有规则但全不匹配 ⇒ 落回循环**（不是 `None`） | `rules_that_all_miss_fall_back_to_the_cycle_not_to_none` | 内核 |
| I4 | 同 `Priority` 的 tie 按作者顺序（稳定） | `equal_priority_keeps_author_order` | 内核 |
| I5 | 循环下标 = `(round-1) % len`（round 1 → 第 0 个） | `every_cycle_action_in_the_image_resolves_to_its_own_row`（149 敌人 × 5 轮） | 内核 |
| I6 | 条件求不出来 ⇒ **响亮报错**，不当作"不匹配" | `UnsupportedCondition` 分支 + `every_condition_kind_is_reachable` | 内核 |
| I7 | 分裂/召唤出的战斗员**还是那个定义**（`<def>#<n>`） | `locate_enemy` 的定义回退 + 产品层 §411 闸门 | 两者 |
| I8 | 槽位 → 战斗员只走**活的**名册 | `combatant_at_slot` 唯一入口（§411） | 产品 |
| I9 | 结束回合在 `活人数 + 2` 跳内回到英雄 | `every_boss_fight_stays_playable`（§418） | 产品 |
| I10 | 自动打出的牌选目标读活的名单 | `an_autoplay_target_comes_from_the_living_roster_not_the_opening_lineup`（§432，本轮新增） | 产品 |
| I11 | 回合相位只在 `WaitingToStartTurn → TurnInProgress → WaitingToStartTurn` 之间走 | `turn.rs` 里两处 `ensure_*`（**响亮拒绝**）+ 相位断言 | 两者 |
| I12 | 抛错的节目，已入队的效果归谁 | **规格**：`docs/spec/effect-program-ir.md` §5.6.1（§431） | 两者 |
| I13 | 同一轮里两只不同槽位的怪不会抽到同一个数 | `two_enemies_of_the_same_kind_draw_independently` | 内核（**覆盖不全**，见 F3） |
| I14 | 意图预览 = 实际打出的招 | **不变量不成立**（有意）：§2.4 fork 2，产品**重新问一次** | 产品（**故意违反**） |
| I15 | 牌上的"敌人打算攻击"与**页面显示的意图**一致 | `spot_weakness_follows_the_enemy_intent`（两侧各一次） | 内核（同一纯函数） |

## 3. 发现

### F1（已修，§432）攻击药水的目标读的是**开战静态名单**

`rd-wasm/src/run.rs` 的 `combat_autoplay_top` 分支用 `plan.enemies`（开战那一刻的名册）找第一只
活着的敌人。Slime Boss 分裂之后：Boss 已倒下、两只 L/M **不在那张表里** ⇒ `target = None`
⇒ 药水打出的攻击牌**打空**。与 §411（出牌目标）、§418（跳数上限）**同一形状**，只是这一处没跟着改。

* 判据：`grep -rn 'plan.enemies' kernel/rd-wasm/src/run.rs` ⇒ 现在只剩"定义名"用途（`enemy_definition`），
  取目标的都走 `Session::first_living_enemy`（`grep -rn first_living_enemy kernel/` 恰好 2 处引用）。
* 闸门两半：新选择器给出活着的、非 Boss 的敌人；**负控**断言旧写法在同一状态下选不出目标。

### F2（规格决定，§431）抛错时已入队的效果**作废**

已写进 `docs/spec/effect-program-ir.md` §5.6.1，附实测（三拍 70→70→70，既不结算也不迟到）。
出牌路径是**唯一例外**（§430，先排空再抛错）。为什么其余不照办：`finish_frame(Faulted)` 已经
当场跑完，请求属于那个帧 ⇒ 排空读不到它；要改就得挪到 `finish_frame` 之前并重排续延顺序。

### F3（潜在，未修）`derived_step` 是**饱和算术**，碰撞是静默的

`derived_step(round, slot) = round * 16 + slot`，两处都用 `saturating_*`。声称"单射"的判据只在
`round ∈ 1..=64 × slot ∈ 0..8` 上验证（`two_enemies_of_the_same_kind_draw_independently`）。
超出这个盒子（内容以后放 17+ 只怪，或第 65 轮）会**静默**碰撞 ⇒ 两只怪永远出同一招，数值
测试看不出来。项目自己的规矩是"容量常量放大后行为会变 ⇒ 溢出必须响亮失败"。

**另一条同源**：`locate_enemy` 对**同一只怪的多个召唤体**都回退到**同一个槽位**
（`by_definition` 只取第一个）⇒ 两个 `acid_slime_m#2/#3` 拿到同一个 `at.index` ⇒ 同一个
`derived_step` ⇒ 加权抽签**必然同手**。今天不可观察：本内容只有 3 个敌人带 `Choice`，
且没有一只能被召唤出两只 —— 但这条**没有判据**（没人守）。

### F4（测试路径分叉，见 §1）内核测试不再覆盖产品序列 —— **§433 已收窄**

820 条 `-p rd-core` 测试里，回合推进主要走 `Step::NextRound`，产品走 `EndOneTurn` + 重新选招。
最近两次真 bug（§418、§432）都只在产品层闸门可见。**这不是"要不要补测试"，是"哪条路径算数"**。

**已补**：`the_product_turn_sequence_survives_a_split_and_gives_the_seat_back_to_the_hero`
（`battle.rs`，§433）把产品那条循环照抄一份进内核：

```text
EndOneTurn → { 问 select_action → EnemyActs → EndOneTurn } 直到席位回到英雄
```

四件判据（都带**成对**的一半，否则会假绿）：

| 判据 | 反证（同一台机器、只改一个输入） |
|---|---|
| 分裂那一拍 `problems == 0`，之后名册 = 两只 L | Boss 满血 ⇒ 不分裂、只剩 `slime_boss` |
| 三跳：Boss 打 Split + 两只 L 各一次 | 满血 ⇒ **一跳** |
| 跳数 ≤ 活人数 + 2（§418 的内核版） | 去掉循环里的 `EndOneTurn` ⇒ 在 `活人+2` 处炸（实测过） |
| 同 seed 两遍动作序列与指纹逐字节相同 | — |

**还没收窄的**：这条只覆盖"一个回合里的分裂"。§418 的原现场是 **L → M 的第二级**（需要两个回合），
以及"抛错之后相位停在 `WaitingToStartTurn`"那条修补 —— 后者要等 §431 的语义定了才好写。

### F5（膏药清单）胶水层的四处"补丁"，每一处都在补一个内核不保证的边界

| 位置 | 补丁 | 补的是 |
|---|---|---|
| `step_end_turn` | 跳数上限从 `plan.enemies.len()+2` 改成**活人数 + 2**（§418） | 名册会变长（分裂/召唤） |
| `step_end_turn` | 抛错后若相位停在 `WaitingToStartTurn`，先 `start_first_turn` 再结束回合 | 抛错可以留下**半启动**的回合 |
| `step_end_turn` | 动作①不当默认 `?`、继续循环（§174） | 抛错不能让席位卡在敌人身上 |
| `run.rs` | 目标槽位从 `plan.enemies` 改成 `combatant_at_slot`（§411、§432） | 名册会变长 |

四条都是"名册/相位会变"这个**同一根因**的不同面。**建议**（不在本轮）：把"名册会变长"写成一条
内核不变量（`add_combatant` 之后名册与席位/槽位映射的一致性），并在内核测试里补一条"分裂之后
再走三步"的序列 —— 那样 F4 里的分叉才会收窄。

### F6（结构债）"谁拥有队列"有两个入口

`host::try_resolve_pending_queues`（宿主调用点 200+）与 `exec::drain`（直接排空，284 处）并存。
两者的区别只在"帧/续延要不要续跑"。§431 之所以不能一行修完，根子在这里：**队列里的请求
属于帧，而帧的终态转换发生在排空之前**。

## 4. 建议的下一步（按性价比）

1. ~~补一条内核序列测试~~ —— **§433 已做**（F4）。
2. **让碰撞响亮**：`derived_step` 改成返回 `Result`，或在 `weighted_action_id` 里断言
   `round ≤ 64 && slot ≤ 8`（内容一侧已有 `MAX_ENEMIES`）。F3 两条一起关。
3. **队列所有权写一页**（F6）：`drain` 与 `try_resolve_pending_queues` 各管什么，什么情况下
   请求必须跟着帧一起死。§431 已经把"作废"钉住了，缺的是"什么时候**不该**作废"。
