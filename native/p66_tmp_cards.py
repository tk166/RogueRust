# -*- coding: utf-8 -*-
"""临时诊断：隔离测 headbutt / spot_weakness+。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。"
TEST = '''    #[test]
    fn tmp_headbutt_and_spot() {
        fn hero_strength(session: &Session) -> i32 {
            session
                .state
                .combatant(&rd_core::state::CombatantId::new("hero").expect("hero"))
                .map(|c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                        .sum()
                })
                .unwrap_or(-1)
        }
        fn enemy_hp(session: &Session, def: &str) -> i32 {
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.definition_id.as_str() == def)
                .map(|c| c.health_current)
                .unwrap_or(-1)
        }

        // ① headbutt：9 点伤害 + 从弃牌堆挑一张
        for (label, card) in [("headbutt", "headbutt"), ("headbutt+", "headbutt+")] {
            static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "headbutt", count: 10 }];
            let deck: &'static [DeckEntry<'static>] = match card {
                "headbutt+" => Box::leak(
                    vec![DeckEntry { card: "headbutt+", count: 10 }].into_boxed_slice(),
                ),
                _ => &DECK,
            };
            let mut session = crate::build_session_at(7, "enc_small_slimes", 200, Some(deck), 0, 0)
                .expect("the fight builds");
            let before = enemy_hp(&session, "acid_slime_m");
            let action = session.actions.iter().find(|a| a.kind == 0 && a.arg1 >= 0).copied();
            if let Some(action) = action {
                let code = session.step_play(action.arg0 as usize, action.arg1);
                session.reobserve_after_external_change();
                println!(
                    "{label}: play→{code:?} 敌人 {before}→{} 选择待定={} 弃牌堆={}",
                    enemy_hp(&session, "acid_slime_m"),
                    session.state.pending_choice().is_some(),
                    session.state.card_zone_count(rd_core::state::CardZone::DiscardPile)
                );
            } else {
                println!("{label}: 没有可出的动作（手牌 {:?}）", session.hand_defs);
            }
        }

        // ② spot_weakness+：打攻击意图的敌人 → +4
        {
            static DECK2: [DeckEntry<'static>; 1] =
                [DeckEntry { card: "spot_weakness+", count: 10 }];
            let mut session = crate::build_session_at(7, "enc_small_slimes", 200, Some(&DECK2), 0, 0)
                .expect("the fight builds");
            let action = session.actions.iter().find(|a| a.kind == 0 && a.arg1 >= 0).copied();
            if let Some(action) = action {
                println!(
                    "spot_weakness+: 打之前力量={} 目标槽={} 意图={:?}",
                    hero_strength(&session),
                    action.arg1,
                    session.intents.get(action.arg1 as usize).map(|i| i.text.clone())
                );
                let code = session.step_play(action.arg0 as usize, action.arg1);
                session.reobserve_after_external_change();
                println!("spot_weakness+: play→{code:?} 之后力量={}", hero_strength(&session));
            }
        }
    }

'''
src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp headbutt/spot")
