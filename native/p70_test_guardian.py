# -*- coding: utf-8 -*-
"""§424 验证：按 wiki 的 Guardian 相位（20 盾在**触发那一刻**、防御态只给尖刺、双子猛击/旋风给 30 盾）。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。"
TEST = '''    /// §424：Guardian 按 wiki 的相位（`docs/port-plan.md` §424）。
    #[test]
    fn the_guardian_grants_its_shift_block_immediately() {
        let session = crate::build_session_at(7, "enc_the_guardian", 200, None, 0, 0)
            .expect("the guardian builds");
        let content = session.content;
        crate::install_session(session);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let boss = rd_core::state::CombatantId::new("the_guardian").expect("guardian");
        let block = || {
            crate::slot()
                .as_ref()
                .and_then(|f| f.state.combatant(&boss))
                .map(|c| c.defensive_pools().iter().map(|p| p.pool.current).sum::<i32>())
                .unwrap_or(-1)
        };
        let intent = || {
            crate::slot()
                .as_ref()
                .and_then(|f| f.intents.first().cloned())
                .map(|i| i.text)
                .unwrap_or_default()
        };
        let hit = |amount: i32| {
            let mut host = rd_core::host::Host::new(content);
            let fight = crate::slot().as_mut().expect("slot");
            {
                let mut ctx =
                    rd_core::exec::ExecContext::new(&mut fight.state, Some(hero), None, None, 64)
                        .with_content(content);
                rd_core::exec::resolve_damage(&mut ctx, &boss, amount, false).expect("hit");
            }
            host.try_resolve_pending_queues(&mut fight.state).expect("triggers");
            fight.reobserve_after_external_change();
        };
        let end_turn = || {
            let end = (0..crate::rd_env_action_count())
                .find(|i| crate::rd_env_action_kind(*i) == 1)
                .unwrap_or(-1);
            crate::rd_env_step(end)
        };

        // ① 打 29：**不**触发（负控），没有盾
        hit(29);
        assert_eq!(block(), 0, "29 damage must not grant the shift block");
        assert!(!intent().contains("defensive_mode"), "and must not shift: {}", intent());

        // ② 再打 1（累计 30）：**当场** +20 格挡，意图变 defensive_mode
        hit(1);
        assert_eq!(block(), 20, "the shift block is granted **immediately**, not on its turn");
        assert!(intent().contains("defensive_mode"), "intent flips at once: {}", intent());

        // ③ 同一回合再打 30：不许再给一次 20（每次转换只付一次）
        hit(30);
        assert_eq!(block(), 40 - 0, "second hit in the same turn must not re-grant (block={})", block());

        // ④ 结束回合：它进防御态（只给 Sharp Hide），盾在它自己回合开始清空
        assert_eq!(end_turn(), 0);
        assert_eq!(block(), 0, "block clears at its own turn start");
        assert!(intent().contains("roll_attack"), "next: roll attack: {}", intent());

        // ⑤ Roll Attack → Twin Slam（8×2 + 30 盾）→ Whirlwind（5×4 + 30 盾）
        assert_eq!(end_turn(), 0); // roll attack
        let before = block();
        assert_eq!(end_turn(), 0); // twin slam
        assert!(
            block() >= 30,
            "Twin Slam must gain 30 block (before={before}, after={})",
            block()
        );
    }

'''
src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok 测试")
