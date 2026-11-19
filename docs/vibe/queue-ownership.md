# 队列所有权（F6，§435）

> **它回答一个问题**：谁负责把队列排空、排哪几相、什么时候**必须**排。
> 这份文件是 `docs/vibe/review-strategy-machine.md` F6 的落地答案，判据在文末。

## 1. 三个相位（不是"一个队列"）

`CombatState` 里是**三个**队列，语义与消费者都不同：

| 相位 | 容器 | 生产者 | 唯一合法的消费者 |
|---|---|---|---|
| 1 效果 | `_pendingEffects` | 节目节点（`dealDamage` / `gainBlock` / `applyStatus` …） | `exec::resolve_effect`（逐条解析成状态变化） |
| 2 事件 | `_pendingEvents` | 效果解析期（`DamageDealt` / `StatusApplied` …） | **只有宿主**（`host::Host` 的触发器分发） |
| 3 续延 | `_pendingContinuations` | `resume_later` / `CloseAction` | `exec::run_continuation`（宿主与 `exec` 共用） |

**相位 2 是"只有宿主能排"的那一相**：`exec` 一侧**故意不动事件队列**（`exec.rs::drain_until_still`
的注释写明：把事件出队丢掉 = 把责任推给谁不认账，`doubt` 那条 `DamageDealt` 触发器会永远不跑）。

## 2. 两个入口

| 入口 | 谁用 | 排什么 | 门禁 |
|---|---|---|---|
| `exec::drain(state, content, anchor)` | 不拥有宿主的人：`exec::execute`（独立调用/测试）、`play::play_card`、§430 的出牌抛错分支 | 相位 1 + 相位 3，**不碰相位 2** | 效果队列空 |
| `host::try_resolve_pending_queues(state)` | 拥有宿主的人：`turn.rs`（回合边界）、`battle.rs`（`hero_plays` / `enemy_acts` / 步骤错误路径） | 相位 1 → 2 → 3 循环 | **前两相都空**才跑续延（参考的三相位门禁） |

判据：宿主侧的相位顺序由 `host.rs` 的两条钉着 ——
`the_effect_phase_runs_before_the_event_phase`（相位 1 先于 2）与
`a_continuation_waits_for_the_drain_and_runs_at_the_top_level`（续延要等排空、且跑在顶层）。

**一句话的规则**：**谁拥有宿主，谁就必须用宿主那个入口**。`exec::drain` 只配给"这一层没有触发器
可跑"的调用方；拿它去排宿主路径的队列，事件会原地不动，触发器集体失约（而且所有数字看起来对）。

## 3. 什么时候**必须**排（本轮的教训）

队列不能"等下一拍"——下一拍可能已经跨过回合边界（格挡被清、回合已结束），于是效果**迟到**。
所以**每条错误路径都要在抛错当拍把队列排空**：

| 位置 | 入口 | 章节 |
|---|---|---|
| 出牌节目抛错（`apply_plan`） | `exec::drain` | §430 |
| 其它步骤抛错（敌人动作 / 药水 / 回合机） | `host.resolve_pending_queues` | §435 |

**实测事实**（`sequence` 是批处理：先把孩子全入队、再解析）：

* **排空期抛错**（`applyStatus` 负层数）：FIFO 前面已结算（伤害照掉，70→63）；**后面已入队的
  还在队列里** ⇒ §435 之前 `has_pending_effects()` 在抛错当拍为**真**（会迟到一拍）。
* **派发期抛错**（`chopCards` 区名不合法）：整队都没解析 ⇒ §430 的闸门量到 0 vs 9。

## 4. 判据

```text
# 两条闸门（各带负控，删掉排空必须当场红）
cargo test -p rd-core --release a_program_that_fails_after_dealing_damage   # §430（出牌）
cargo test -p rd-core --release a_thrown_action_keeps_what_was_already_resolved  # §435（敌人动作）

# "谁拥有队列"这件事只有两个入口：只要不新增第三个，这条不变量就成立
rg -n "pub fn drain\(|pub fn try_resolve_pending_queues\(" kernel/rd-core/src
```

## 5. 还欠

* **相位 2 的消费者只有一个**（宿主）。如果将来 `rd-run` 层也要在一个"没有宿主"的地方分发事件，
  那就是把三相位模型拆掉的时刻 —— 现在没有这种调用方，别为了对称先建一个。
* **"事件留在队列里"的代价**：`exec` 单独跑完一个节目后 `has_pending_events()` 可能为真。今天
  所有调用方都会接着跑宿主排空（否则触发器就是失约），但这条**没有编译期保证**，只有约定。
