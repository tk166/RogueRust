#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§437 修复（第二版）：只在**真的要用**战斗员时解析，并且按"同名的第几个"取。

用户报障：第一层的虫子挨打不蜷缩。实测 `enc_three_louses`：第二只红虫的 id 是 `louse_red#2`
（`#n` 是全局计数器），而 `apply_spawn_setup` 用**内容记录名**（`louse_red`）找战斗员 ⇒
`roll.curl_up = 0` ⇒ 蜷缩加 0 格挡；那一槽的掷骰还被写到**第一只**身上。
"""

import io

PATH = "kernel/rd-core/src/battle.rs"
src = io.open(PATH, encoding="utf-8").read()


def sub(old, new):
    global src
    assert src.count(old) == 1, (src.count(old), old[:60])
    src = src.replace(old, new)


# ① 模块级小函数：槽位 → 战斗员（同定义的"第 n 个"）
HELPER_ANCHOR = '''/// [`apply_spawn_setup`] 的失败桶。'''
HELPER = '''/// §437：这个槽位对应**哪一个**战斗员。
///
/// 参数是"内容记录的 id"与"这个定义在本遭遇里是**第几个**槽"（0 起）。不能直接用记录名查：
/// 同一遭遇里可以有**两条同名记录**（`enc_three_louses` = `[louse_green, louse_red, louse_red]`），
/// 而第二只战斗员被构建方去重成 `louse_red#2`（`#n` 是**全局**计数器，不是"第 n 只同名"）。
/// 按记录名查会**反复命中第一只** ⇒ 第二个槽拿不到自己的掷骰（蜷缩加 0 格挡），
/// 而且那一笔掷骰会写到第一只身上。玩家看到的就是"虫子挨打不蜷缩"（§437 的真实报障）。
fn slot_combatant(state: &CombatState, definition: &str, ordinal: usize) -> Option<CombatantId> {
    let mut seen = 0usize;
    for unit in state.combatants() {
        if unit.definition_id.as_str() != definition {
            continue;
        }
        if seen == ordinal {
            return Some(unit.id);
        }
        seen += 1;
    }
    None
}

''' + HELPER_ANCHOR
sub(HELPER_ANCHOR, HELPER)

# ② 槽循环里先算 ordinal
sub('''        let spec = match spec.candidates() {''',
'''        // §437：这个定义在前面出现过几次（本槽是它的"第几个"）。
        let mut ordinal = 0usize;
        for earlier in 0..slot {
            let Ok(earlier_spec) = enemies.get(earlier) else {
                continue;
            };
            let earlier_id = match resolved.get(earlier) {
                Some(chosen) if !chosen.is_empty() => *chosen,
                _ => match earlier_spec.id() {
                    Ok(found) => found,
                    Err(_) => continue,
                },
            };
            if earlier_id == id {
                ordinal = ordinal.saturating_add(1);
            }
        }
        let spec = match spec.candidates() {''')

# ③ fixed counters：用 slot_combatant
sub('''        if fixed_count > 0 {
            let combatant = CombatantId::new(id).map_err(|_| SpawnRollError::BadCombatantId)?;
            if state.combatant(&combatant).is_none() {
                return Err(SpawnRollError::MissingCombatant);
            }''',
'''        if fixed_count > 0 {
            let combatant =
                slot_combatant(state, id, ordinal).ok_or(SpawnRollError::MissingCombatant)?;''')

# ④ rolls：同样
sub('''        let combatant = CombatantId::new(id).map_err(|_| SpawnRollError::BadCombatantId)?;
        if state.combatant(&combatant).is_none() {
            // 记录里有掷骰却没有这个战斗员 ⇒ 调用方建的局与遭遇不是同一份。不猜一个目标。
            return Err(SpawnRollError::MissingCombatant);
        }''',
'''        // 记录里有掷骰却没有这个战斗员 ⇒ 调用方建的局与遭遇不是同一份。不猜一个目标。
        let combatant =
            slot_combatant(state, id, ordinal).ok_or(SpawnRollError::MissingCombatant)?;''')

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("patched")
