# -*- coding: utf-8 -*-
"""临时诊断：逐拍回放玩家第一场，打印手牌 / 力量 / 敌人血量 / 出的是哪张牌。"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

# 先摘掉上一个临时测试
start = src.index("    #[test]\n    fn tmp_spot_weakness() {")
end = src.index("    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。")
src = src[:start] + src[end:]

ANCHOR = "    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。"
TEST = '''    #[test]
    fn tmp_replay_first_fight() {
        let script = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.git/user_replay_spot.txt"
        ))
        .expect("the player's replay");
        let parts: Vec<&str> = script.trim().split(';').filter(|p| !p.trim().is_empty()).collect();
        for k in 2..=parts.len() {
            let prefix = parts[..k].join(";") + ";";
            let code = unsafe { crate::rd_run_replay_from(prefix.as_ptr(), prefix.len() as i32) };
            if code != 0 {
                println!("k={k} code={code}");
                continue;
            }
            let Some(fight) = crate::slot() else { continue };
            let hero = rd_core::state::CombatantId::new("hero").expect("hero");
            let strength: i32 = fight
                .state
                .combatant(&hero)
                .map(|c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                        .sum()
                })
                .unwrap_or(-1);
            let enemies: Vec<String> = fight
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| {
                    let raw = c.id.as_str();
                    format!("{}({}/{})", raw.split('#').next().unwrap_or(raw), c.health_current, c.health_max)
                })
                .collect();
            let hand: Vec<&str> = fight.hand_defs.iter().map(|s| s.as_str()).collect();
            println!(
                "{:<8} str={strength} enemies=[{}] hand={hand:?}",
                parts[k - 1].split(',').next().unwrap_or("?"),
                enemies.join(" ")
            );
        }
    }

'''
src = src.replace(ANCHOR, TEST + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok tmp replay")
