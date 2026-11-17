# -*- coding: utf-8 -*-
"""§425 闸门：含"选牌问句"的一局，导出→回放必须逐步复现（脚本里要有 pick/confirm）。"""

import io

PATH = "kernel/rd-wasm/src/run.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    #[test]\n    fn every_boss_fight_stays_playable_including_summons() {"
TEST = '''    /// §425：**含选牌问句的一局**也要能导出并回放。
    ///
    /// 玩家报的「头槌没有造成伤害」只能靠回放复现，而 `headbutt` 的"从弃牌堆挑一张"会打开
    /// 待决问句；脚本里以前**没有** `pick` / `confirm` 两条记录 ⇒ 回放到那一刻就卡在
    /// `pending=true`，之后每一拍都不动（看起来像"伤害没打出来"）。
    ///
    /// 判据：脚本里出现 `pick` 与 `confirm`，且**原样回放 0 分叉**。
    #[test]
    fn a_run_with_a_card_question_can_be_exported_and_replayed() {
        static DECK: [DeckEntry<'static>; 2] = [
            DeckEntry { card: "strike", count: 4 },
            DeckEntry { card: "headbutt", count: 6 },
        ];
        let session = crate::build_session_at(7, "enc_small_slimes", 200, Some(&DECK), 0, 0)
            .expect("the fight builds");
        crate::install_session(session);
        // 让运行层知道"现在有一场战斗"，这样 `log_fight_step` 才会记账。
        let run = crate::rd_run_start(11, 0);
        assert_eq!(run, 0, "开一局（脚本要有头部）");
        let _ = crate::rd_run_fight_begin();

        let find = |hand: i32| {
            (0..crate::rd_env_action_count()).find(|i| {
                crate::rd_env_action_kind(*i) == 0
                    && crate::rd_env_action_arg(*i, 0) == hand
                    && crate::rd_env_action_arg(*i, 1) >= 0
            })
        };
        let hand_slot = |name: &str| -> i32 {
            crate::slot()
                .as_ref()
                .and_then(|f| f.hand_defs.iter().position(|id| id.as_str().starts_with(name)))
                .map(|i| i as i32)
                .unwrap_or(-1)
        };
        for _ in 0..2 {
            if let Some(index) = find(hand_slot("strike")) {
                let _ = crate::rd_env_step(index);
            }
        }
        let index = find(hand_slot("headbutt")).expect("headbutt is playable");
        assert_eq!(crate::rd_env_step(index), 0, "headbutt resolves");
        assert_eq!(crate::rd_env_choice_pending(), 1, "it asks a question");
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0, "tick one option");
        assert_eq!(crate::rd_env_choice_confirm(), 0, "confirm it");
        assert_eq!(crate::rd_env_choice_pending(), 0, "the question is answered");

        let len = crate::rd_run_script_fill();
        assert!(len > 0, "script exported ({})", crate::run_error_text());
        let script = crate::run_slot().as_ref().map(|s| s.script_text_for_test());
        let script = script.expect("script text");
        assert!(
            script.contains(";pick,"),
            "the script must record the pick: {script}"
        );
        assert!(
            script.contains(";confirm,"),
            "the script must record the confirm: {script}"
        );

        let code = unsafe { rd_run_replay_from(script.as_ptr(), script.len() as i32) };
        assert_eq!(
            code, 0,
            "the script must replay with no divergence ({}); script={script}",
            crate::run_error_text()
        );
    }

'''
src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok 闸门")
