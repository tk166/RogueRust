# -*- coding: utf-8 -*-
"""§418：把临时打印换成正式闸门 —— 真实战斗里的整条链 Boss → L → M → S。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

START = "    #[test]\n    fn tmp_chain_dump() {"
END = "    /// §418：Boss 分裂出来的两只 L **带着自己的 split 状态**（玩家报的那一条）。"
i = src.index(START)
j = src.index(END)
assert i < j

NEW = '''    /// §418：**真实战斗里的整条链**：Boss → 2×L → 2×M → 2×S。
    ///
    /// 玩家的原话：「史莱姆老大能够分裂，但是分裂出来的大史莱姆不分裂」。修完之后这条从
    /// `enc_slime_boss` 真开一局，用**真实伤害**（`resolve_damage` + 宿主的触发器队列）把每一级
    /// 打到半血，逐级断言"下一代出现了，而且带着自己的下一级状态"。
    ///
    /// 为什么不用 `give()` 直接塞状态（`host.rs` 那条就是这么测的）：那样测不到**出生**这一环 ——
    /// 而 bug 正好在那一环（`node.createCombatant` 造裸战斗员）。两条测试合起来才闭环：
    /// 这条管"战斗中真的会发生"，那条管"每一级的孩子带什么"。
    #[test]
    fn the_whole_slime_chain_runs_in_a_real_fight() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let content = session.content;
        let mut host = rd_core::host::Host::new(content);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("boss");

        /// 活着的敌人：(定义名, 当前血, 上限, 身上的状态 id)。
        fn roster(session: &Session) -> Vec<(String, i32, i32, Vec<String>)> {
            session
                .state
                .combatants()
                .iter()
                .filter(|c| {
                    c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
                        && c.team_id.as_str() == "enemy"
                })
                .map(|c| {
                    let raw = c.id.as_str();
                    (
                        raw.split('#').next().unwrap_or(raw).to_string(),
                        c.health_current,
                        c.health_max,
                        c.statuses()
                            .iter()
                            .map(|s| s.definition_id.as_str().to_string())
                            .collect(),
                    )
                })
                .collect()
        }

        /// 把 `target` 打到**刚好半血**（触发器要真的收到一次 `DamageTaken`）。
        fn halve(session: &mut Session, host: &mut rd_core::host::Host, hero: &rd_core::state::CombatantId, target: &rd_core::state::CombatantId) {
            let content = session.content;
            let half = session.state.combatant(target).expect("target").health_max / 2;
            session.state.combatant_mut(target).expect("target").health_current = half + 1;
            {
                let mut ctx = rd_core::exec::ExecContext::new(
                    &mut session.state,
                    Some(*hero),
                    None,
                    None,
                    64,
                )
                .with_content(content);
                rd_core::exec::resolve_damage(&mut ctx, target, 1, false).expect("the hit");
            }
            host.try_resolve_pending_queues(&mut session.state).expect("triggers");
        }

        // ── 第一级：Boss 在自己的回合打出 Split ──────────────────────────────
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("the boss splits");

        let after_boss = roster(&session);
        assert_eq!(after_boss.len(), 2, "boss leaves two L slimes: {after_boss:?}");
        for (definition, _, _, statuses) in &after_boss {
            let wanted = match definition.as_str() {
                "acid_slime_l" => "standard.split_acid_l",
                "spike_slime_l" => "standard.split_spike_l",
                other => panic!("unexpected child {other}"),
            };
            assert!(
                statuses.iter().any(|s| s == wanted),
                "{definition} must be born with {wanted}: {statuses:?}"
            );
        }

        // ── 第二级：一只 L 被打到半血 → 两只 M ───────────────────────────────
        let acid_l = session
            .state
            .combatants()
            .iter()
            .find(|c| c.definition_id.as_str() == "acid_slime_l")
            .map(|c| c.id)
            .expect("an acid L");
        halve(&mut session, &mut host, &hero, &acid_l);
        let after_l = roster(&session);
        let mediums: Vec<&(String, i32, i32, Vec<String>)> = after_l
            .iter()
            .filter(|(definition, _, _, _)| definition == "acid_slime_m")
            .collect();
        assert_eq!(mediums.len(), 2, "the L splits into two M: {after_l:?}");
        for (_, _, _, statuses) in mediums {
            assert!(
                statuses.iter().any(|s| s == "standard.split_acid_m"),
                "an M must be born with its own split: {statuses:?}"
            );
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
        for (_, _, _, statuses) in smalls {
            assert!(
                statuses.is_empty(),
                "the S slime is the end of the chain (no split): {statuses:?}"
            );
        }
    }

'''

src = src[:i] + NEW + src[j:]
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok permanent chain test")
