# -*- coding: utf-8 -*-
"""§418：把临时诊断换成真闸门 —— Boss 分裂出来的 L 必须带着自己的 split 状态。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''    #[test]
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

NEW = '''    /// §418：Boss 分裂出来的两只 L **带着自己的 split 状态**（玩家报的那一条）。
    ///
    /// 之前 `node.createCombatant` 造的是**裸**战斗员（只有 id + 血量）：实测
    /// `acid_slime_l#000000 statuses=[]` —— 于是链在第一级之后断掉，玩家看到的就是
    /// "老大能分裂，分裂出来的大史莱姆不分裂"。
    ///
    /// 这条只钉"出生时的状态"；"带了这个状态就真的会分裂"由 `host.rs` 的
    /// `a_large_slime_splits_at_half_health_with_its_current_hp` 覆盖（现在跑到第四级）。
    #[test]
    fn the_slime_boss_split_children_carry_their_own_split_status() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("id");
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("enemy turn");

        let mut seen: Vec<(String, Vec<String>)> = Vec::new();
        for combatant in session.state.combatants() {
            if combatant.lifecycle_state != rd_core::state::CombatantLifecycleState::Alive {
                continue;
            }
            let raw = combatant.id.as_str();
            let definition = raw.split('#').next().unwrap_or(raw);
            if definition == "slime_boss" || !definition.starts_with("acid_slime")
                && !definition.starts_with("spike_slime")
            {
                continue;
            }
            let carried: Vec<String> = combatant
                .statuses()
                .iter()
                .map(|s| s.definition_id.as_str().to_string())
                .collect();
            seen.push((definition.to_string(), carried));
        }

        assert_eq!(seen.len(), 2, "the boss leaves exactly two slimes: {seen:?}");
        for (definition, carried) in &seen {
            let wanted = match definition.as_str() {
                "acid_slime_l" => "standard.split_acid_l",
                "spike_slime_l" => "standard.split_spike_l",
                other => panic!("unexpected split child: {other}"),
            };
            assert!(
                carried.iter().any(|s| s == wanted),
                "{definition} must be born with {wanted} (otherwise it never splits again): {carried:?}"
            );
        }
    }
'''

assert src.count(OLD) == 1, f"锚点 {src.count(OLD)}"
src = src.replace(OLD, NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok rd-wasm test")
