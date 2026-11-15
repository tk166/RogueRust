# -*- coding: utf-8 -*-
"""临时：在**真实战斗**里跑完整条史莱姆链（Boss → L → M → S），打印每一步的名单。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §418：Boss 分裂出来的两只 L **带着自己的 split 状态**（玩家报的那一条）。"
assert src.count(ANCHOR) == 1

TEST = '''    #[test]
    fn tmp_chain_dump() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("build");
        let content = session.content;
        let host = rd_core::host::Host::new(content);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("boss");

        fn dump(session: &Session, tag: &str) {
            let mut rows: Vec<String> = Vec::new();
            for c in session.state.combatants() {
                if c.lifecycle_state != rd_core::state::CombatantLifecycleState::Alive {
                    continue;
                }
                let st: Vec<&str> = c
                    .statuses()
                    .iter()
                    .map(|s| s.definition_id.as_str())
                    .collect();
                rows.push(format!(
                    "{} {}/{} {:?}",
                    c.id.as_str(),
                    c.health_current,
                    c.health_max,
                    st
                ));
            }
            println!("{tag}: {}", rows.join(" | "));
        }

        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("boss splits");
        dump(&session, "after boss split");

        // 打一只 L 到半血以下（先设到 half+1，再打 1 点 —— 触发器要真的收到 DamageTaken）。
        let l = session
            .state
            .combatants()
            .iter()
            .find(|c| {
                c.definition_id.as_str() == "acid_slime_l"
                    && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
            })
            .map(|c| c.id)
            .expect("an acid L");
        let half = session.state.combatant(&l).expect("L").health_max / 2;
        session.state.combatant_mut(&l).expect("L").health_current = half + 1;
        {
            let mut ctx =
                rd_core::exec::ExecContext::new(&mut session.state, Some(hero), None, None, 64)
                    .with_content(content);
            rd_core::exec::resolve_damage(&mut ctx, &l, 1, false).expect("hit L");
        }
        host.try_resolve_pending_queues(&mut session.state).expect("triggers");
        dump(&session, "after L split");

        // 再打一只 M 到半血以下。
        let m = session
            .state
            .combatants()
            .iter()
            .find(|c| {
                c.definition_id.as_str() == "acid_slime_m"
                    && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
            })
            .map(|c| c.id)
            .expect("an acid M");
        let half_m = session.state.combatant(&m).expect("M").health_max / 2;
        session.state.combatant_mut(&m).expect("M").health_current = half_m + 1;
        {
            let mut ctx =
                rd_core::exec::ExecContext::new(&mut session.state, Some(hero), None, None, 64)
                    .with_content(content);
            rd_core::exec::resolve_damage(&mut ctx, &m, 1, false).expect("hit M");
        }
        host.try_resolve_pending_queues(&mut session.state).expect("triggers");
        dump(&session, "after M split");
    }

'''

src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp chain")
