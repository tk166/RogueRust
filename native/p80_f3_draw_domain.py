#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§434（F3）：抽签步数的定义域**响亮**（而不是静默饱和）+ 同定义两个个体不同手。

三处改动：
1. `DERIVED_STEP_SLOTS` 常量 + **编译期**断言把它与 `MAX_ENEMIES` 绑死；
2. `derived_step` 返回 `Result`：`round < 1` / `slot ≥ 16` / 溢出 ⇒ 报错；
3. 同定义的第 N 个个体（`twin_ordinal`）给自己的抽签种子加盐；`twin == 0` **逐位不变**。
"""

import io

PATH = "kernel/rd-core/src/intent.rs"
src = io.open(PATH, encoding="utf-8").read()


def sub(old, new, count=1):
    global src
    assert src.count(old) == count, (src.count(old), old[:70])
    src = src.replace(old, new)


# ── ① 错误变体 ────────────────────────────────────────────────────────────
sub('''    /// §195.3：规则的 `Choice` 不合法（空列表 / 权重 ≤ 0 / 总和 > 255 / 项数 > 8）。
    BadChoice,''',
'''    /// §195.3：规则的 `Choice` 不合法（空列表 / 权重 ≤ 0 / 总和 > 255 / 项数 > 8）。
    BadChoice,
    /// §434：抽签步数越出**定义域**（`slot ≥ 16`，或 `round * 16 + slot` 溢出 i32）。
    ///
    /// 为什么不静默饱和：`(round, 16)` 与 `(round + 1, 0)` 会取到**同一个数** ⇒ 两只怪永远
    /// 同手，而任何数值测试都看不出来（每只怪的伤害仍然"对"）。
    DrawStepOutOfRange { round: i32, slot: u16 },''')

# ── ② derived_step 与常量 ────────────────────────────────────────────────
sub('''/// §195.3：抽签用的 (seed, step) 里的 step。
///
/// `round * 16 + slot`：一场战斗不会超过 64 轮、一条遭遇最多 8 个敌人，所以这个映射是**单射**的
/// （同一轮里两个敌人拿到的 step 不同 ⇒ 它们不会抽到同一个数，否则"场上两只一样的怪"会永远
/// 同时出同一招，那种相关性在数值测试里看不出来）。
#[must_use]
pub fn derived_step(round: i32, slot: u16) -> i32 {
    round.saturating_mul(16).saturating_add(i32::from(slot))
}''',
'''/// §434：抽签步数的**定义域**（`step = round * 16 + slot` 里的那个 16）。
///
/// **它不是"够用就行"的容量，是语义**：同一轮内 `slot < 16` 保证互不相同；一旦 `slot ≥ 16`，
/// `(round, 16)` 与 `(round + 1, 0)` 取到**同一个值** ⇒ 两只怪永远同手，而数值测试看不出来。
///
/// 所以这个上限被两件事钉住，一处都不许单独改：
/// * **编译期**断言（[`DERIVED_STEP_SLOTS_MEETS_MAX_ENEMIES`]）：`MAX_ENEMIES` 涨过 16 就**编不过**；
/// * 运行期 [`derived_step`] 对越界/溢出**响亮报错**（不是饱和）。
pub const DERIVED_STEP_SLOTS: i32 = 16;

/// `MAX_ENEMIES` 与抽签定义域绑死（§434）：把 `MAX_ENEMIES` 调过 16 ⇒ **编译失败**，
/// 而不是静默地开始让两只怪同手。
const DERIVED_STEP_SLOTS_MEETS_MAX_ENEMIES: () =
    assert!(MAX_ENEMIES as i32 <= DERIVED_STEP_SLOTS);

/// §195.3 / §434：抽签用的 `(seed, step)` 里的 `step`。
///
/// `round * 16 + slot` 在**内核能到达的范围**（`slot < MAX_ENEMIES ≤ 16`、`round ≥ 1`）内是
/// **单射**：同一轮里两个敌人拿到的 step 不同 ⇒ 它们不会抽到同一个数（否则"场上两只一样的怪"
/// 会永远同时出同一招，那种相关性在数值测试里看不出来）。
///
/// 越界不饱和：饱和会让越界**看起来正常**，而这正是"静默撞车"的产生方式（§434）。
///
/// # Errors
///
/// `round < 1`（[`IntentError::InvalidRound`]）；`slot ≥ DERIVED_STEP_SLOTS` 或
/// `round * 16 + slot` 溢出 i32（[`IntentError::DrawStepOutOfRange`]）。
pub fn derived_step(round: i32, slot: u16) -> Result<i32, IntentError> {
    if round < 1 {
        return Err(IntentError::InvalidRound(round));
    }
    if i32::from(slot) >= DERIVED_STEP_SLOTS {
        return Err(IntentError::DrawStepOutOfRange { round, slot });
    }
    round
        .checked_mul(DERIVED_STEP_SLOTS)
        .and_then(|base| base.checked_add(i32::from(slot)))
        .ok_or(IntentError::DrawStepOutOfRange { round, slot })
}

/// §434：**同定义的第 `twin` 个个体**（0 起，名册序）用的抽签种子。
///
/// `twin == 0` ⇒ **原样返回**：单只敌人的抽签结果与改动前逐位相同（不移动任何基线、不动旧回放）。
/// `twin ≥ 1` ⇒ 异或一个与 `twin` 绑定的常量；每个 `twin` 的异或量不同，而异或是双射 ⇒
/// 不同个体拿到不同种子。
///
/// 为什么需要它：`enc_bronze_automaton` 的名单里 **`bronze_orb` 出现两次**（两条记录的 `Id`
/// 相同），`locate_enemy` 只能给出**同一个**意图槽位 ⇒ 不加盐的话两只 Orb 每轮抽出同一个数，
/// 永远同手。而 spawned 的 `<def>#<n>` 用的是**全局**计数器（`next_combatant_number`），
/// 所以"第 n 个同名个体 → 第 n 个槽位"是错的映射（§434 记了这条）。
#[must_use]
pub const fn twin_salted_seed(seed: i32, twin: u16) -> i32 {
    seed ^ (twin as i32).wrapping_mul(0x9E37_79B1u32 as i32)
}

/// §434：`actor` 是**同定义战斗员里的第几个**（0 起，名册序）。
///
/// 只用来区分"看起来一模一样的两个个体"（见 [`twin_salted_seed`]）。不在状态里 ⇒ `0`
/// （与"单只敌人"同一条路，不引入第二套行为）。
fn twin_ordinal(state: &CombatState, actor: &CombatantId) -> u16 {
    let raw = actor.as_str();
    let definition = raw.split('#').next().unwrap_or(raw);
    let mut ordinal = 0u16;
    for unit in state.combatants() {
        if unit.definition_id.as_str() != definition {
            continue;
        }
        if unit.id.as_str() == raw {
            return ordinal;
        }
        ordinal = ordinal.saturating_add(1);
    }
    0
}''')

# ── ③ weighted_action_id 加参数 + 加盐 ────────────────────────────────────
sub('''fn weighted_action_id<'a>(
    rule: crate::ir::NodeRef<'a>,
    state: &CombatState,
    round: i32,
    at: EnemySlot,
    content: &'a Content<'a>,
) -> Result<&'a str, IntentError> {''',
'''fn weighted_action_id<'a>(
    rule: crate::ir::NodeRef<'a>,
    state: &CombatState,
    round: i32,
    at: EnemySlot,
    content: &'a Content<'a>,
    twin: u16,
) -> Result<&'a str, IntentError> {''')

sub('''    let step = derived_step(round, at.index);
    let roll = crate::rng::shuffled_pick_index(total as usize, state.random_seed, step) as i32;''',
'''    let step = derived_step(round, at.index)?;
    // §434：同定义的第 N 个个体（Bronze Orb ×2）不许和第一个抽到同一个数。
    let seed = twin_salted_seed(state.random_seed, twin);
    let roll = crate::rng::shuffled_pick_index(total as usize, seed, step) as i32;''')

# ── ④ 调用点 ─────────────────────────────────────────────────────────────
sub('''                    None => weighted_action_id(rule, state, round, at, content)?,''',
'''                    None => weighted_action_id(rule, state, round, at, content, twin_ordinal(state, actor))?,''')

# ── ⑤ 旧测试改成 Result + 三条新测试 ──────────────────────────────────────
sub('''    /// §195.3: the draw is a function of `(seed, round, slot)` -- **different slots must not agree**.
    ///
    /// Two identical-looking enemies in one round would otherwise always act in lockstep, and no
    /// numeric test would notice (each enemy's damage is still "right").
    #[test]
    fn two_enemies_of_the_same_kind_draw_independently() {
        assert_ne!(derived_step(3, 0), derived_step(3, 1));
        assert_ne!(derived_step(3, 0), derived_step(4, 0));
        // ... and the mapping is injective over the ranges a fight can reach.
        let mut seen = std::collections::BTreeSet::new();
        for round in 1..=64 {
            for slot in 0..8u16 {
                assert!(seen.insert(derived_step(round, slot)), "round {round} slot {slot} collides");
            }
        }
    }''',
'''    /// §195.3 / §434: the draw is a function of `(seed, round, slot)` -- **different slots must not
    /// agree**, and the domain is tied to `MAX_ENEMIES` **at compile time**.
    ///
    /// Two identical-looking enemies in one round would otherwise always act in lockstep, and no
    /// numeric test would notice (each enemy's damage is still "right").
    #[test]
    fn two_enemies_of_the_same_kind_draw_independently() {
        assert_ne!(
            derived_step(3, 0).expect("域内"),
            derived_step(3, 1).expect("域内")
        );
        assert_ne!(
            derived_step(3, 0).expect("域内"),
            derived_step(4, 0).expect("域内")
        );
        // ... and the mapping is injective over the ranges a fight can **reach**
        // (`slot < MAX_ENEMIES`, and `MAX_ENEMIES ≤ DERIVED_STEP_SLOTS` is a compile-time assert).
        let mut seen = std::collections::BTreeSet::new();
        for round in 1..=64 {
            for slot in 0..MAX_ENEMIES as u16 {
                let step = derived_step(round, slot).expect("域内");
                assert!(
                    seen.insert(step),
                    "round {round} slot {slot} collides"
                );
            }
        }
        // 反证：**为什么那个 16 是语义而不是容量** —— `slot = 16` 时 `(1, 16)` 与 `(2, 0)`
        // 取到同一个数。不把这条写下来，下一个人会把 `DERIVED_STEP_SLOTS` 当成"够用的容量"。
        assert_eq!(1 * 16 + 16, 2 * 16 + 0, "16 是碰撞的边界");
    }

    /// §434：越出定义域**响亮拒绝**（不是静默饱和 —— 饱和会把"撞车"伪装成"正常"）。
    #[test]
    fn a_draw_step_outside_its_domain_is_refused() {
        assert_eq!(
            derived_step(1, DERIVED_STEP_SLOTS as u16),
            Err(IntentError::DrawStepOutOfRange { round: 1, slot: 16 })
        );
        assert_eq!(derived_step(0, 0), Err(IntentError::InvalidRound(0)));
        assert!(
            derived_step(i32::MAX, 0).is_err(),
            "`round * 16` 溢出必须报错（饱和会让它为 i32::MAX 而看起来正常）"
        );
        // 边界：域内最后一格仍然算得出来（否则上面两条可能只是"全都在拒绝"）。
        assert_eq!(
            derived_step(64, (DERIVED_STEP_SLOTS - 1) as u16).expect("域内"),
            64 * 16 + 15
        );
    }

    /// §434：**同定义的两个个体**不许抽到同一个数（`bronze_orb#0` / `bronze_orb#1` 在
    /// `enc_bronze_automaton` 的名单里共用同一个意图槽位）。
    #[test]
    fn two_identical_enemies_are_not_given_the_same_draw() {
        // ① 盐只对第 2 个之后的个体生效：第一个**逐位不变**（这是"不动基线"的判据）。
        for seed in [0i32, 1, 7, -1, i32::MAX, i32::MIN] {
            assert_eq!(twin_salted_seed(seed, 0), seed, "seed {seed} 的第一个个体不许被加盐");
            assert_ne!(twin_salted_seed(seed, 1), seed, "seed {seed} 的第二个个体必须换种子");
        }
        // ② 每个个体的种子互不相同（异或是双射，异或量随 `twin` 变）。
        let mut seen = std::collections::BTreeSet::new();
        for twin in 0..8u16 {
            assert!(
                seen.insert(twin_salted_seed(7, twin)),
                "twin {twin} 的种子撞了"
            );
        }
        // ③ 在**真的抽签**上至少有一轮不同（否则"加盐"在这份输入上没有可观察效果）。
        let differ = (1..=8)
            .filter(|round| {
                let step = derived_step(*round, 1).expect("域内");
                crate::rng::shuffled_pick_index(2, twin_salted_seed(7, 0), step)
                    != crate::rng::shuffled_pick_index(2, twin_salted_seed(7, 1), step)
            })
            .count();
        assert!(differ > 0, "8 轮里一次都没分开 ⇒ 这条盐没有可观察效果");
    }

    /// §434：`twin_ordinal` 按**名册序**数同定义的个体；单只敌人恒为 0（不加盐）。
    #[test]
    fn twin_ordinal_counts_definition_mates_in_roster_order() {
        let mut state = arena("bronze_orb#0");
        state
            .add_combatant(Combatant::new(
                cid("bronze_orb#1"),
                crate::state::CombatantDefinitionId::new("bronze_orb").unwrap(),
                TeamId::new("enemy").unwrap(),
                52,
                52,
            ))
            .unwrap();
        assert_eq!(twin_ordinal(&state, &cid("bronze_orb#0")), 0);
        assert_eq!(twin_ordinal(&state, &cid("bronze_orb#1")), 1);
        assert_eq!(twin_ordinal(&state, &cid("hero")), 0, "单只 ⇒ 0");
    }''')

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("patched intent.rs")
