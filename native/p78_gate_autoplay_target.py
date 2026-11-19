# -*- coding: utf-8 -*-
"""§432 闸门：自动打出的牌挑目标必须读**活的**名册，不是开战时的静态名单。

形状：开一局 Slime Boss → 让它在自己回合打出 Split（Boss 倒下、两只 L 出现）→
① 新选择器给出**活着的、分裂出来的**那只；
② **负控**：旧写法（`plan.enemies` 里第一个活着的）在这里**一个都选不出来**
   —— 这条负控就是"攻击药水打空"的真身，不成立则闸门测不到东西。
"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    /// `enc_slime_boss` 真开一局，用**真实伤害**（`resolve_damage` + 宿主的触发器队列）把每一级'''
TEST = '''    /// §432：自动打出的牌（攻击药水 `combat_autoplay_top`）挑目标必须读**活的**名册。
    ///
    /// 反例是真实的：`plan.enemies` 是**开战那一刻**的静态名单。Slime Boss 分裂之后 Boss 已经
    /// 倒下、两只 L 不在那张表里 ⇒ 旧写法一个活着的都找不到 ⇒ `target = None` ⇒ 药水打出去的
    /// 攻击牌打空（玩家看到的就是"用了攻击药水，敌人一点血都没掉"）。
    ///
    /// 这条判据**两半都要有**：新选择器给出活着的目标，旧写法在同一状态下给出 `None`。
    /// 只有前一半的话，"两半恰好都空"会让它永远绿（§430 记的那种假绿）。
    #[test]
    fn an_autoplay_target_comes_from_the_living_roster_not_the_opening_lineup() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("boss");

        // 让 Boss 在自己回合打出 Split（与 `the_slime_chain_stops_at_medium_in_a_real_fight`
        // 同一手法：把血压到分裂阈值之下，再走真实回合）。
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("the boss splits");

        // ① 新选择器：**活着的**、分裂出来的那一只。
        let picked = session
            .first_living_enemy()
            .expect("分裂之后场上还有活着的敌人");
        let picked_state = session.state.combatant(&picked).expect("the picked enemy exists");
        assert_eq!(
            picked_state.lifecycle_state,
            rd_core::state::CombatantLifecycleState::Alive,
            "挑出来的必须真的活着：{picked:?}"
        );
        assert_ne!(
            picked.as_str(),
            "slime_boss",
            "Boss 分裂后自己已经倒下，不许再挑它：{picked:?}"
        );

        // ② 负控：旧写法在同一状态下**选不出**目标（否则这条闸门测的不是那个 bug）。
        let legacy = session
            .plan
            .enemies
            .iter()
            .find(|enemy| {
                rd_core::state::CombatantId::new(enemy.id)
                    .ok()
                    .and_then(|cid| session.state.combatant(&cid))
                    .is_some_and(|c| c.health_current > 0)
            })
            .map(|enemy| enemy.id);
        assert!(
            legacy.is_none(),
            "旧写法（`plan.enemies`）必须在这里选不出目标，否则 §432 的修复没有被验证：{legacy:?}"
        );
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1, src.count(ANCHOR)
src = src.replace(ANCHOR, TEST)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("gate written")
