# -*- coding: utf-8 -*-
"""§419：整条链的测试补上**血量上限**断言（出生时上限来自定义，当前血来自父体）。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''        for (definition, _, _, statuses) in &after_boss {
            let wanted = match definition.as_str() {
                "acid_slime_l" => "standard.split_acid_l",
                "spike_slime_l" => "standard.split_spike_l",
                other => panic!("unexpected child {other}"),
            };
            assert!(
                statuses.iter().any(|s| s == wanted),
                "{definition} must be born with {wanted}: {statuses:?}"
            );
        }'''
NEW = '''        for (definition, current, max, statuses) in &after_boss {
            let (wanted, declared_max) = match definition.as_str() {
                "acid_slime_l" => ("standard.split_acid_l", 65),
                "spike_slime_l" => ("standard.split_spike_l", 64),
                other => panic!("unexpected child {other}"),
            };
            assert!(
                statuses.iter().any(|s| s == wanted),
                "{definition} must be born with {wanted}: {statuses:?}"
            );
            // §419：上限是**定义的事实**（`node.createCombatant.MaxHealth`），
            // 当前血是**父体那一刻的血**（Boss 死在 60 ⇒ 60/65，而不是 60/60）。
            assert_eq!(
                *max, declared_max,
                "{definition} must be born with the definition's max, not its current HP"
            );
            assert_eq!(*current, 60, "{definition} inherits the boss's current HP");
        }'''
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

OLD2 = '''        assert_eq!(mediums.len(), 2, "the L splits into two M: {after_l:?}");
        for (_, _, _, statuses) in mediums {
            assert!(
                statuses.iter().any(|s| s == "standard.split_acid_m"),
                "an M must be born with its own split: {statuses:?}"
            );
        }'''
NEW2 = '''        assert_eq!(mediums.len(), 2, "the L splits into two M: {after_l:?}");
        for (_, current, max, statuses) in mediums {
            assert!(
                statuses.iter().any(|s| s == "standard.split_acid_m"),
                "an M must be born with its own split: {statuses:?}"
            );
            // L 的上限是 65 ⇒ 半血是 32 ⇒ 孩子带着 32 出场，上限是 M 的 28。
            // **当前血可以超过上限**（StS 的分裂就是这样，`hpMax` 从此不再等于当前血）。
            assert_eq!(*max, 28, "the M's max comes from its definition");
            assert_eq!(*current, 32, "the M inherits the L's current HP");
        }'''
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)

OLD3 = '''        assert_eq!(smalls.len(), 2, "the M splits into two S: {after_m:?}");
        for (_, _, _, statuses) in smalls {
            assert!(
                statuses.is_empty(),
                "the S slime is the end of the chain (no split): {statuses:?}"
            );
        }'''
NEW3 = '''        assert_eq!(smalls.len(), 2, "the M splits into two S: {after_m:?}");
        for (_, current, max, statuses) in smalls {
            assert!(
                statuses.is_empty(),
                "the S slime is the end of the chain (no split): {statuses:?}"
            );
            assert_eq!(*max, 8, "the S's max comes from its definition");
            assert_eq!(*current, 14, "the S inherits the M's current HP");
        }'''
assert src.count(OLD3) == 1
src = src.replace(OLD3, NEW3)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok 链测试加血量上限")
