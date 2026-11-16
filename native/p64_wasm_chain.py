# -*- coding: utf-8 -*-
"""§421：整链测试改成「到 (M) 为止」，并把第三级换成负控（(M) 打到半血不许分裂）。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''        assert_eq!(mediums.len(), 2, "the L splits into two M: {after_l:?}");
        for (_, current, max, statuses) in mediums {
            assert!(
                statuses.iter().any(|s| s == "standard.split_acid_m"),
                "an M must be born with its own split: {statuses:?}"
            );
            // L 的上限是 65 ⇒ 半血是 32 ⇒ 孩子带着 32 出场，上限是 M 的 28。
            // **当前血可以超过上限**（StS 的分裂就是这样，`hpMax` 从此不再等于当前血）。
            assert_eq!(*max, 28, "the M's max comes from its definition");
            assert_eq!(*current, 32, "the M inherits the L's current HP");
        }

        // ── 第三级：一只 M 被打到半血 → 两只 S（链的末端） ────────────────────
        let acid_m = session
            .state
            .combatants()
            .iter()
            .find(|c| c.definition_id.as_str() == "acid_slime_m")
            .map(|c| c.id)
            .expect("an acid M");
        halve(&mut session, &mut host, &hero, &acid_m);
        let after_m = roster(&session);
        let smalls: Vec<&(String, i32, i32, Vec<String>)> = after_m
            .iter()
            .filter(|(definition, _, _, _)| definition == "acid_slime_s")
            .collect();
        assert_eq!(smalls.len(), 2, "the M splits into two S: {after_m:?}");
        for (_, current, max, statuses) in smalls {
            assert!(
                statuses.is_empty(),
                "the S slime is the end of the chain (no split): {statuses:?}"
            );
            assert_eq!(*max, 8, "the S's max comes from its definition");
            assert_eq!(*current, 14, "the S inherits the M's current HP");
        }
    }'''

NEW = '''        assert_eq!(mediums.len(), 2, "the L splits into two M: {after_l:?}");
        for (_, current, max, statuses) in mediums {
            // §421：wiki 明写 (M) "cannot Split" —— 它出生时**不许**带 split 状态。
            assert!(
                !statuses.iter().any(|s| s.contains("split")),
                "an M must NOT be born with a split status (wiki: cannot Split): {statuses:?}"
            );
            // L 的上限是 65 ⇒ 半血是 32 ⇒ 孩子带着 32 出场，上限是 M 的 28。
            // **当前血可以超过上限**（StS 的分裂就是这样，`hpMax` 从此不再等于当前血）。
            assert_eq!(*max, 28, "the M's max comes from its definition");
            assert_eq!(*current, 32, "the M inherits the L's current HP");
        }

        // ── 链到此为止：把 (M) 打到半血，**不许**再分裂 ──────────────────────
        let acid_m = session
            .state
            .combatants()
            .iter()
            .find(|c| c.definition_id.as_str() == "acid_slime_m")
            .map(|c| c.id)
            .expect("an acid M");
        let before = roster(&session).len();
        halve(&mut session, &mut host, &hero, &acid_m);
        let after_m = roster(&session);
        assert_eq!(
            after_m.len(),
            before,
            "the M must NOT split at half HP (wiki: cannot Split): {after_m:?}"
        );
        assert!(
            after_m.iter().any(|(definition, _, _, _)| definition == "acid_slime_m"),
            "the M is still there (not replaced by small slimes): {after_m:?}"
        );
        assert!(
            !after_m.iter().any(|(definition, _, _, _)| definition == "acid_slime_s"),
            "no small slime may appear from a medium one: {after_m:?}"
        );
    }'''

assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

# 删掉两个临时诊断测试（本轮的探针）
start = src.index("    fn tmp_one_slime(encounter: &str, target_def: &str) {")
end = src.index("    /// §418：Boss 分裂出来的两只 L **带着自己的 split 状态**（玩家报的那一条）。")
src = src[:start] + src[end:]

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok rd-wasm 整链测试")
