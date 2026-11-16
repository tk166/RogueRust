# -*- coding: utf-8 -*-
"""临时诊断：headbutt 打开的选择，内核侧能不能解开（pick + confirm）。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。"
TEST = '''    #[test]
    fn tmp_headbutt_choice_resolves() {
        // 牌组：3 张打击 + headbutt。先打两张打击（弃牌堆有 2 张），再打 headbutt ⇒ 选择有 2 个候选。
        static DECK: [DeckEntry<'static>; 2] = [
            DeckEntry { card: "strike", count: 3 },
            DeckEntry { card: "headbutt", count: 7 },
        ];
        let mut session = crate::build_session_at(7, "enc_small_slimes", 200, Some(&DECK), 0, 0)
            .expect("the fight builds");
        // 打两张打击，让弃牌堆至少 2 张
        for _ in 0..2 {
            let action = session
                .actions
                .iter()
                .find(|a| a.kind == 0 && a.arg1 >= 0)
                .copied();
            let Some(action) = action else { break };
            let _ = session.step_play(action.arg0 as usize, action.arg1);
            session.reobserve_after_external_change();
        }
        let discard = session
            .state
            .card_zones(&rd_core::state::CombatantId::new("hero").expect("hero"))
            .map(|z| z.count(rd_core::state::CardZone::DiscardPile))
            .unwrap_or(0);
        println!("弃牌堆 {discard} 张");
        // 打 headbutt
        let index = session
            .hand_defs
            .iter()
            .position(|id| id.as_str().starts_with("headbutt"));
        let Some(index) = index else {
            println!("手上没有 headbutt: {:?}", session.hand_defs);
            return;
        };
        let _ = session.step_play(index, 0);
        session.reobserve_after_external_change();
        println!("headbutt 之后 pending={}", session.state.pending_choice().is_some());
        println!(
            "choice: pending={} kind={} source={} min={} max={} options={}",
            rd_env_choice_pending(),
            rd_env_choice_kind(),
            rd_env_choice_source(),
            rd_env_choice_min(),
            rd_env_choice_max(),
            rd_env_choice_count(),
        );
        let pick = rd_env_choice_pick(0, true);
        let confirm = rd_env_choice_confirm();
        session.reobserve_after_external_change();
        println!("pick={pick} confirm={confirm} 之后 pending={}", session.state.pending_choice().is_some());
        println!("错误: {}", run_error_text());
    }

'''
src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp headbutt choice")
