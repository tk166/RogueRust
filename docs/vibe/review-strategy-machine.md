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
| I12 | 抛错的节目，已入队的请求归谁 | **规格** §5.6.1 + 两条闸门（§430 / §435） | 两者 |
| I13 | 同一轮里两只不同槽位的怪不会抽到同一个数 | `two_enemies_of_the_same_kind_draw_independently` | 内核（§434 补了定义域与同名个体） |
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

### F2（**已修，§435**）抛错时已入队的请求：**照算**，而且必须**当拍**排空

⚠️ 这一节原来写的是"作废"，证据是"三拍 70→70→70" —— **那个探针是假的**：它靠"`gainBlock`
金额改成 −1"造抛错，而**负格挡并不抛错**（被受理），那一步其实是**脚本门拒绝**（英雄在位时喂
`EnemyActs`），节目根本没跑。换成真会抛的 `applyStatus` 负层数之后：FIFO 前面的伤害**照常结算**
（70→63），后面已入队的请求**滞留在队列**，会**迟到一拍**（跨回合边界 ⇒ 格挡已清）。

修法（两条路径，同一个目标：抛错当拍排空）：出牌走 `exec::drain`（§430），其它步骤走
`host.resolve_pending_queues`（§435）。判据见 `docs/vibe/queue-ownership.md`，负控是"删掉排空 ⇒
`has_pending_effects()` 为真 ⇒ 当场红"。

### F3（**已修，§434**）抽签步数的定义域静默 + 两只同名个体永远同手

**两件事，原来都说成"潜在"，实测后一件是真的可观察。**

**(a) 定义域静默。** `derived_step(round, slot) = round * 16 + slot`，两处都用 `saturating_*`；
"单射"只在 `round ∈ 1..=64 × slot ∈ 0..8` 上验证过。`slot ≥ 16` 时 `(round, 16)` 与
`(round + 1, 0)` **取到同一个数** ⇒ 两只怪永远同手，而数值测试看不出来（每只怪的伤害仍然"对"）。
现在：`DERIVED_STEP_SLOTS = 16` 是一条**语义常量**，由**编译期**断言与 `MAX_ENEMIES` 绑死
（调大 `MAX_ENEMIES` ⇒ **编不过**）；运行期 `derived_step` 返回 `Result`，越界/溢出**响亮报错**，
不再饱和。

**(b) 两只一样的怪。** 原来这条写的是"本内容只有 3 个敌人带 `Choice`，且没有一只能被召唤，
所以不可观察"——**两句都是错的**（实测：26 个敌人带加权 `Choice`；且
`enc_bronze_automaton` 的名单是 `[bronze_automaton, bronze_orb, bronze_orb]`，**同名两条**）。
`locate_enemy` 按槽位扫名单，两只 Orb **解析到同一个槽位** ⇒ 同一个 `derived_step` ⇒
带 `stasis_ready` 时它们每轮抽到同一招 —— **今天就可观察**。

修法：`twin_ordinal`（同定义战斗员里的第几个，名册序）+ `twin_salted_seed`（只给**第 2 个之后**
的个体换种子；`twin == 0` **逐位不变** ⇒ 单只敌人的抽签与旧回放一个字节都不动）。

**为什么不是"第 n 个同名个体 → 第 n 个槽位"**：`<def>#<n>` 用的是**全局**计数器
`next_combatant_number`（`exec.rs:3864`），`#3` 不代表"第 3 只 bronze_orb"。这个映射是错的，
查过才没做。

**判据**（四条，其中两条是负控）：

| 判据 | 反证 |
|---|---|
| `a_draw_step_outside_its_domain_is_refused`（`slot = 16` / `round = 0` / 溢出） | 边界值 `(64, 15)` 仍算得出来（不然"全在拒绝"） |
| `two_enemies_of_the_same_kind_draw_independently`（域内单射） | 断言 `1*16+16 == 2*16+0`（16 是碰撞边界，不是容量） |
| `two_identical_enemies_are_not_given_the_same_draw`（盐的算法） | `twin = 0 ⇒ 原样返回`（不动基线） |
| `two_bronze_orbs_with_the_same_status_do_not_always_draw_the_same_move`（**内容级**） | 去掉盐 ⇒ 64 轮一次都没分开（实测红） |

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
| `step_end_turn` | 抛错后若相位停在 `WaitingToStartTurn`，先 `start_first_turn` 再结束回合 | 抛错可以留下**半启动**的回合（**§436 有内核判据**：相位在钩子之前提交，这是规格；End 会被响亮拒绝、Start 合法） |
| `step_end_turn` | 动作①不当默认 `?`、继续循环（§174） | 抛错不能让席位卡在敌人身上 |
| `run.rs` | 目标槽位从 `plan.enemies` 改成 `combatant_at_slot`（§411、§432） | 名册会变长 |

四条里三条已经在内核有判据（§411 / §435 / §436）；第四块（槽位映射）由 §432 的产品闸门覆盖。
它们都是"名册/相位会变"这个**同一根因**的不同面。**建议**（不在本轮）：把"名册会变长"写成一条
内核不变量（`add_combatant` 之后名册与席位/槽位映射的一致性），并在内核测试里补一条"分裂之后
再走三步"的序列 —— 那样 F4 里的分叉才会收窄。

### F6（**已答，§435**）"谁拥有队列"有两个入口

`host::try_resolve_pending_queues` 与 `exec::drain` 并存，但**它们不是同一个问题的两个答案**，
而是**三个队列、两个入口**：效果可由两者排；**事件只有宿主能排**（`exec` 一侧故意不动，
否则触发器集体失约）；续延两者共用。规则一句话：**谁拥有宿主，谁就必须用宿主那个入口**。
完整版在 `docs/vibe/queue-ownership.md`（含相位表、入口表、两条判据、还欠的"链过滤"）。

F5 的四个膏药里，有两条（目标槽位、任务药水目标）已有判据；剩下两条（相位半启动修补、
抛错不 `?`）中，"抛错不 `?`"这一条**§435 已经把内核那一侧补齐**（步骤错误路径现在排空），
产品侧的相位修补仍是产品自己的账（内核不保证"抛错后相位仍可结束"）。

## 4. 建议的下一步（按性价比）

1. ~~补一条内核序列测试~~ —— **§433 已做**（F4）。
2. ~~让碰撞响亮~~ —— **§434 已做**（`DERIVED_STEP_SLOTS` + 编译期断言 + `Result`），
   并且把两条同名个体（`bronze_orb ×2`）用**种子加盐**分开了。
3. ~~队列所有权写一页~~ —— **§435 已做**（`docs/vibe/queue-ownership.md`），顺手把"抛错当拍
   必须排空"落进了 `battle.rs` 的步骤错误路径。§431 已经把"作废"钉住了，缺的是"什么时候**不该**作废"。
