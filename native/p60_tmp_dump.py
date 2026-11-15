# -*- coding: utf-8 -*-
"""临时诊断：Boss 分裂之后，两只 L 身上到底有没有 split 状态。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §385：三哨兵的相位是 **1+2**（中间的从 Beam 起手）。"
assert src.count(ANCHOR) == 1

TEST = '''    #[test]
    fn tmp_dump_split_statuses() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("id");
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("enemy turn");
        for c in session.state.combatants() {
            if c.lifecycle_state != rd_core::state::CombatantLifecycleState::Alive {
                continue;
            }
            let st: Vec<&str> = c
                .statuses()
                .iter()
                .map(|s| s.definition_id.as_str())
                .collect();
            println!(
                "DUMP {} hp={}/{} statuses={:?}",
                c.id.as_str(),
                c.health_current,
                c.health_max,
                st
            );
        }
    }

'''

src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp test")
