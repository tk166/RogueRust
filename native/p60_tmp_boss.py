# -*- coding: utf-8 -*-
"""临时：复现 every_boss_fight_stays_playable 在 enc_slime_boss 第 24 轮被拒（-3）。"""

import io

PATH = "kernel/rd-wasm/src/run.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    #[test]\n    fn every_boss_fight_stays_playable_including_summons() {"
assert src.count(ANCHOR) == 1

TEST = '''    #[test]
    fn tmp_boss_rounds() {
        let session = crate::build_session_at(7, "enc_slime_boss", 400, None, 0, 0).expect("build");
        crate::install_session(session);
        for round in 1..=25 {
            let mut played = 0;
            while played < 40 {
                let mut action = -1;
                for index in 0..rd_env_action_count() {
                    if rd_env_action_kind(index) == 0 {
                        action = index;
                        break;
                    }
                }
                if action < 0 {
                    break;
                }
                if crate::rd_env_step(action) != 0 {
                    println!("round {round}: card play refused: {}", run_error_text());
                    break;
                }
                played += 1;
            }
            let end = rd_env_action_index_of_end_turn();
            if end < 0 {
                println!("round {round}: no end-turn action (fight over?)");
                break;
            }
            let verdict = crate::rd_env_step(end);
            let roster: Vec<String> = crate::slot()
                .as_ref()
                .map(|s| {
                    s.state
                        .combatants()
                        .iter()
                        .filter(|c| {
                            c.team_id.as_str() == "enemy"
                                && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
                        })
                        .map(|c| format!("{}({}/{})", c.id.as_str(), c.health_current, c.health_max))
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "round {round}: verdict {verdict} alive {} {:?} err={:?}",
                roster.len(),
                roster,
                crate::slot().as_ref().map(|s| s.error.clone())
            );
            if verdict != 0 {
                break;
            }
        }
    }

'''

src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp boss rounds")
