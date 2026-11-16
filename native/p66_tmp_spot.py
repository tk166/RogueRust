# -*- coding: utf-8 -*-
"""临时诊断：Spot Weakness（观察弱点）打出后，力量到底加没加。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。"
assert src.count(ANCHOR) == 1

TEST = '''    #[test]
    fn tmp_spot_weakness() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "spot_weakness", count: 10 }];
        let mut session = crate::build_session_at(7, "enc_small_slimes", 200, Some(&DECK), 0, 0)
            .expect("the fight builds");
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let strength = |session: &Session| -> i32 {
            session
                .state
                .combatant(&hero)
                .map(|c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                        .sum()
                })
                .unwrap_or(-1)
        };
        println!("开局：手牌 {:?}", session.hand_defs);
        println!("开局力量: {}", strength(&session));
        for (slot, intent) in session.intents.iter().enumerate() {
            println!("  敌人 {slot} 意图: {}", intent.text);
        }
        // 找一个"意图是攻击"的敌人，把 spot_weakness 打上去
        let action = session
            .actions
            .iter()
            .find(|a| a.kind == 0 && a.target_slot >= 0)
            .copied();
        println!("可用出牌动作: {:?}", action.map(|a| (a.hand_slot, a.target_slot, a.index)));
        if let Some(action) = action {
            let code = session.step_play(action.hand_slot as usize, action.target_slot);
            println!("出牌返回 {code:?} / {}", run_error_text());
            session.reobserve_after_external_change();
            println!("出牌后力量: {}", strength(&session));
            println!("日志: {:?}", session.problems);
        }
    }

'''

src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp spot weakness")
