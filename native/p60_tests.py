# -*- coding: utf-8 -*-
"""§418 测试：把分裂链钉到"最后一级"。

1. host.rs 的 `a_large_slime_splits_at_half_health_with_its_current_hp` 现在跑**四级**：
   L(spike) → M(spike) → S(spike) 与 L(acid) → M(acid) → S(acid)。
2. rd-wasm 加一条：Boss 分裂出来的两只 L **带着**各自的 split 状态（这是玩家报的那一条），
   并断言 M 的两只也带着自己的 split 状态（否则链在第三级就断）。
"""

import io

# ── 1. host.rs：表里加两行 ──────────────────────────────────────────────────
PATH = "kernel/rd-core/src/host.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = """        for (status_id, form) in [
            ("standard.split_spike_l", "spike_slime_m"),
            ("standard.split_acid_l", "acid_slime_m"),
        ] {"""
NEW = """        // §418：**整条链**，不是只有第一级。玩家报的是"分裂出来的大史莱姆不分裂"，
        // 而"大 → 中"能分裂、"中 → 小"不能，长得一模一样 —— 只测第一级永远发现不了。
        for (status_id, form) in [
            ("standard.split_spike_l", "spike_slime_m"),
            ("standard.split_acid_l", "acid_slime_m"),
            ("standard.split_spike_m", "spike_slime_s"),
            ("standard.split_acid_m", "acid_slime_s"),
        ] {"""
assert src.count(OLD) == 1, f"锚点 {src.count(OLD)}"
src = src.replace(OLD, NEW)

# 分裂出来的孩子必须**自己带着**下一级的状态（否则链在下一级断掉）。
OLD_TAIL = """            for slime in spawned {
                assert_eq!(
                    slime.health_current, half,
                    "{status_id}: the split inherits the **current** HP ({half}), \\
                     not the maximum and not a constant"
                );
            }"""
NEW_TAIL = """            for slime in spawned {
                assert_eq!(
                    slime.health_current, half,
                    "{status_id}: the split inherits the **current** HP ({half}), \\
                     not the maximum and not a constant"
                );
            }
            // §418：孩子出生时就带着**它自己**的起始状态（`node.createCombatant.Statuses`）。
            // 没有这一条，链在下一级静默断掉 —— 这正是玩家报的那个 bug 的形状。
            let definitions: Vec<&str> = state
                .combatants()
                .iter()
                .filter(|c| c.definition_id.as_str() == form)
                .map(|c| c.definition_id.as_str())
                .collect();
            assert_eq!(definitions.len(), 2, "{status_id}: two {form}");
            for combatant in state
                .combatants()
                .iter()
                .filter(|c| c.definition_id.as_str() == form)
            {
                let carried: Vec<&str> = combatant
                    .statuses()
                    .iter()
                    .map(|s| s.definition_id.as_str())
                    .collect();
                let expected = expected_spawn_statuses(form);
                for wanted in expected {
                    assert!(
                        carried.contains(&wanted),
                        "{form} must be born with {wanted}: {carried:?}"
                    );
                }
            }"""
assert src.count(OLD_TAIL) == 1, f"尾锚点 {src.count(OLD_TAIL)}"
src = src.replace(OLD_TAIL, NEW_TAIL)

# 期望表：与内容 `Monsters[].StartingStatuses` 一致（两边不许漂，见 native/sts_content_check.py）
HELPER = '''
    /// §418：每个被分裂出来的定义"出生时该带什么状态"——**与内容一致**的那一份。
    ///
    /// 这不是第二份真相：`native/sts_content_check.py` 断言出生点的 `Statuses` 等于
    /// `Monsters[].StartingStatuses`，而这里读的正是内容编译出来的结果（`carried`）。
    /// 写在这里是为了让"链在哪一级断"这件事在测试里是**具体**的。
    fn expected_spawn_statuses(form: &str) -> Vec<&'static str> {
        match form {
            "spike_slime_m" => vec!["standard.metallicize", "standard.split_spike_m"],
            "acid_slime_m" => vec!["standard.spore_cloud", "standard.split_acid_m"],
            // 小史莱姆是链的末端：它不带任何状态（再分裂就没有下一级了）。
            _ => Vec::new(),
        }
    }
'''
ANCHOR = """    #[test]
    fn a_large_slime_splits_at_half_health_with_its_current_hp() {"""
assert src.count(ANCHOR) == 1
src = src.replace(ANCHOR, HELPER + "\n" + ANCHOR)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok host.rs")
