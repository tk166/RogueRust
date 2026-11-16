# -*- coding: utf-8 -*-
"""§422 闸门：The Guardian 的 Mode Shift（玩家报"进了防御模式旧的 32 攻击照样生效"）。

根因：`standard.mode_shift` 用 **`TurnStarted`** 把预算重置成 30。而 `TurnStarted` 只派给
**当回合的行动者** —— Guardian 的回合一开始预算就被清零，于是"预算 ≤0"这条规则在它选招的
那一刻永远不成立 ⇒ 退回轮转，打出 `fierce_bash`（32）。玩家看到的却是**预览**里的
`defensive_mode`（那是在英雄回合里算的，当时预算确实 ≤0）—— 显示与执行不一致。

修法：重置改到 **`TurnEnded`**（它自己回合结束）—— 与 wiki 的"**单回合内**掉 30 血"一致：
英雄回合里挨的伤害完整保留到它选招，选完再清零。

这条闸门钉住整条相位：
  0. 29 点伤害 ⇒ 不换模式（负控：别一碰就换）
  1. 30 点伤害 ⇒ 这一回合打 `defensive_mode`（英雄不掉血、Guardian 拿 20 格挡）
  2. 之后三回合依次 `roll_attack`(9) / `twin_slam`(8+8) / `whirlwind`(5×4)
  3. 防御相位走完 ⇒ 回到进攻轮转 `charging_up`（+9 格挡）
"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §418：Boss 分裂出来的两只 L **带着自己的 split 状态**（玩家报的那一条）。"
assert src.count(ANCHOR) == 1

TEST = '''    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。
    #[test]
    fn the_guardian_shifts_mode_on_its_turn_not_through_the_old_intent() {
        fn hero_hp(session: &Session) -> i32 {
            session
                .state
                .combatant(&rd_core::state::CombatantId::new("hero").expect("hero"))
                .map(|c| c.health_current)
                .unwrap_or(-1)
        }
        fn guardian_block(session: &Session) -> i32 {
            session
                .state
                .combatant(&rd_core::state::CombatantId::new("the_guardian").expect("guardian"))
                .map(|c| c.defensive_pools().iter().map(|p| p.pool.current).sum())
                .unwrap_or(-1)
        }
        fn hit(session: &mut Session, amount: i32) {
            let content = session.content;
            let hero = rd_core::state::CombatantId::new("hero").expect("hero");
            let boss = rd_core::state::CombatantId::new("the_guardian").expect("guardian");
            let mut host = rd_core::host::Host::new(content);
            {
                let mut ctx =
                    rd_core::exec::ExecContext::new(&mut session.state, Some(hero), None, None, 64)
                        .with_content(content);
                rd_core::exec::resolve_damage(&mut ctx, &boss, amount, false).expect("hit");
            }
            host.try_resolve_pending_queues(&mut session.state).expect("triggers");
            session.reobserve_after_external_change();
        }

        // ── 负控：29 点伤害**不该**换模式（预算 30） ────────────────────────
        {
            let mut session = crate::build_session_at(7, "enc_the_guardian", 200, None, 0, 0)
                .expect("the guardian builds");
            hit(&mut session, 29);
            session.step_end_turn().expect("end turn");
            session.reobserve_after_external_change();
            let text = &session.intents[0].text;
            assert!(
                !text.contains("defensive_mode"),
                "29 damage must not shift the mode: {text}"
            );
        }

        // ── 30 点伤害 ⇒ 这一回合换模式，而不是继续 32 的老招 ────────────────
        let mut session = crate::build_session_at(7, "enc_the_guardian", 200, None, 0, 0)
            .expect("the guardian builds");
        hit(&mut session, 30);
        assert!(
            session.intents[0].text.contains("defensive_mode"),
            "the preview must already say defensive_mode: {}",
            session.intents[0].text
        );
        let before = hero_hp(&session);
        session.step_end_turn().expect("end turn");
        session.reobserve_after_external_change();
        assert_eq!(
            hero_hp(&session),
            before,
            "the shifting turn must not deal damage (it was Fierce Bash 32 before §422)"
        );
        assert_eq!(guardian_block(&session), 20, "defensive_mode grants 20 block");
        assert!(
            session.intents[0].text.contains("roll_attack"),
            "next intent is Roll Attack: {}",
            session.intents[0].text
        );

        // ── 防御相位：9 / 16 / 20，然后回到进攻 ─────────────────────────────
        let mut damages = Vec::new();
        for _ in 0..4 {
            let before = hero_hp(&session);
            session.step_end_turn().expect("end turn");
            session.reobserve_after_external_change();
            damages.push(before - hero_hp(&session));
        }
        assert_eq!(damages, vec![9, 16, 20, 0], "roll_attack / twin_slam / whirlwind / charging_up");
        assert!(
            session.intents[0].text.contains("charging_up") || session.intents[0].text.contains("fierce_bash"),
            "after the defensive phase the offensive rotation resumes: {}",
            session.intents[0].text
        );
    }

'''

src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok 闸门测试")
