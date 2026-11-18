# -*- coding: utf-8 -*-
"""§428 诊断：逐步回放玩家这份脚本，打印"打的是哪张牌 + 敌人血量"。"""

import io

PATH = "kernel/rd-wasm/src/run.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = "    #[test]\n    fn every_boss_fight_stays_playable_including_summons() {"
TEST = '''    #[test]
    fn tmp_trace_headbutt() {
        let script = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.git/replays/2026-11-18T14-56-36_RDR1_S_1_0_a9225673_19de55780-dirty.rdr"
        ))
        .expect("the player's replay");
        let parts: Vec<&str> = script.trim().split(';').filter(|p| !p.trim().is_empty()).collect();
        for k in 2..=parts.len() {
            let prefix = parts[..k].join(";") + ";";
            let code = unsafe { rd_run_replay_from(prefix.as_ptr(), prefix.len() as i32) };
            if code != 0 {
                println!("k={k} code={code} err={}", run_error_text());
                break;
            }
            let Some(fight) = crate::slot() else { continue };
            let hand: Vec<&str> = fight.hand_defs.iter().map(|s| s.as_str()).collect();
            let rec = parts[k - 1];
            // 只看战斗内的记录
            if !rec.starts_with("play") && !rec.starts_with("pick") && !rec.starts_with("confirm")
                && !rec.starts_with("end_turn") && !rec.starts_with("fight_begin")
            {
                continue;
            }
            let played = if rec.starts_with("play") {
                let slot: usize = rec.split(',').nth(1).and_then(|s| s.parse().ok()).unwrap_or(999);
                hand.get(slot).copied().unwrap_or("?")
            } else {
                ""
            };
            let enemies: Vec<String> = fight
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| {
                    let raw = c.id.as_str();
                    format!(
                        "{}({}/{}){}",
                        raw.split('#').next().unwrap_or(raw),
                        c.health_current,
                        c.health_max,
                        if c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive { "" } else { "(死)" }
                    )
                })
                .collect();
            let hero = fight
                .state
                .combatant(&rd_core::state::CombatantId::new("hero").expect("hero"))
                .map(|c| c.health_current)
                .unwrap_or(-1);
            let energy = fight
                .state
                .combatant(&rd_core::state::CombatantId::new("hero").expect("hero"))
                .and_then(|c| {
                    c.resources()
                        .iter()
                        .find(|r| r.key.as_str() == "standard.energy")
                        .map(|r| r.pool.current)
                })
                .unwrap_or(-1);
            println!(
                "{:<26} played={:<12} energy={energy} hero={hero} enemies=[{}] hand={hand:?}",
                rec.split(',').take(3).collect::<Vec<_>>().join(","),
                played,
                enemies.join(" ")
            );
        }
    }

'''
src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp trace")
