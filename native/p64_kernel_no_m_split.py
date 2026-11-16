# -*- coding: utf-8 -*-
"""§421 内核侧：收回 split_*_m 的声明，并把测试改成「链到 (M) 为止 + (M) 不许分裂」。

wiki：只有 (L) 有 Split 之力，(M) 是 "cannot Split"。所以：
* `status_catalog` 不再声明那两条（内容也没有了）；
* `host.rs` 的分裂测试只跑 L→M 两级，并**新增一条负控**：把分裂出来的 (M) 打到半血，
  敌人数**不许变**；
* `rd-wasm` 的整链测试改成 Boss→2L→4M，并断言 (M) 半血不分裂。
"""

import io

# ── 1. status_catalog：删掉两条声明 ─────────────────────────────────────────
PATH = "kernel/rd-core/src/status_catalog.rs"
src = io.open(PATH, encoding="utf-8").read()
OLD = '''            // §418: the same rule one level down (M -> two S). Same shape, so the kernel still
            // needs no new rule -- but it must be **declared**, or the honesty gate says the
            // content wrote something nothing acts on.
            | "standard.split_spike_m"
            | "standard.split_acid_m"
'''
assert src.count(OLD) == 1
src = src.replace(OLD, '''            // §421: **没有** `split_*_m` —— wiki 明写 Spike Slime (M) "cannot Split"。
            // §418 曾经在这里声明过它们（按"L→M→S 三级链"实现），那是错的。
''')
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok status_catalog")

# ── 2. host.rs：只跑两级 + (M) 不分裂的负控 ─────────────────────────────────
PATH = "kernel/rd-core/src/host.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''        // §418：**整条链**，不是只有第一级。玩家报的是"分裂出来的大史莱姆不分裂"，
        // 而"大 → 中"能分裂、"中 → 小"不能，长得一模一样 —— 只测第一级永远发现不了。
        for (status_id, form) in [
            ("standard.split_spike_l", "spike_slime_m"),
            ("standard.split_acid_l", "acid_slime_m"),
            ("standard.split_spike_m", "spike_slime_s"),
            ("standard.split_acid_m", "acid_slime_s"),
        ] {'''
NEW = '''        // §421：**只有 (L) 分裂**。wiki（`Slimes`）：Spike Slime (M) 是
        // "Identical to Spike Slime (L) but it **cannot Split**."；Small 也不分裂。
        // §418 曾按"L→M→S 三级链"实现（多给了 M 两级），玩家一眼就看出来了。
        for (status_id, form) in [
            ("standard.split_spike_l", "spike_slime_m"),
            ("standard.split_acid_l", "acid_slime_m"),
        ] {'''
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

OLD2 = '''                let expected = expected_spawn_statuses(form);
                for wanted in expected {
                    assert!(
                        carried.contains(&wanted),
                        "{form} must be born with {wanted}: {carried:?}"
                    );
                }
            }'''
NEW2 = '''                let expected = expected_spawn_statuses(form);
                for wanted in expected {
                    assert!(
                        carried.contains(&wanted),
                        "{form} must be born with {wanted}: {carried:?}"
                    );
                }
                // §421 负控：**(M) 身上不许有 split 状态** —— 有的话它就会继续分裂，
                // 而那正是 §418 的错误。
                assert!(
                    !carried.iter().any(|s| s.contains("split")),
                    "{form} must not carry a split status (wiki: (M) cannot Split): {carried:?}"
                );
            }

            // §421：把分裂出来的 (M) 打到半血 —— 敌人数**不许**变（(M) 不分裂）。
            let medium = state
                .combatants()
                .iter()
                .find(|c| c.definition_id.as_str() == form)
                .map(|c| c.id)
                .expect("a medium slime");
            let count_before = state
                .combatants()
                .iter()
                .filter(|c| c.lifecycle_state == crate::state::CombatantLifecycleState::Alive)
                .count();
            let half_medium = state.combatant(&medium).expect("M").health_max / 2;
            state.combatant_mut(&medium).expect("M").health_current = half_medium + 1;
            {
                let mut ctx =
                    crate::exec::ExecContext::new(&mut state, Some(cid("hero")), None, None, 64)
                        .with_content(&content);
                crate::exec::resolve_damage(&mut ctx, &medium, 1, false).expect("hit the M");
            }
            host.try_resolve_pending_queues(&mut state).expect("triggers");
            assert_eq!(
                state
                    .combatants()
                    .iter()
                    .filter(|c| c.lifecycle_state == crate::state::CombatantLifecycleState::Alive)
                    .count(),
                count_before,
                "{form}: (M) must NOT split at half HP (wiki: cannot Split)"
            );'''
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)

OLD3 = '''        match form {
            "spike_slime_m" => vec!["standard.metallicize", "standard.split_spike_m"],
            "acid_slime_m" => vec!["standard.spore_cloud", "standard.split_acid_m"],'''
NEW3 = '''        match form {
            // §421：(M) 只带它自己的降级 power，**没有** split。
            "spike_slime_m" => vec!["standard.metallicize"],
            "acid_slime_m" => vec!["standard.spore_cloud"],'''
assert src.count(OLD3) == 1
src = src.replace(OLD3, NEW3)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok host.rs")
