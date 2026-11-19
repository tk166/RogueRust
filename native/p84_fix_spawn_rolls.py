#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§437 修复：`apply_spawn_setup` 按**槽位序认领**战斗员（同名的第二只也要拿到自己的掷骰）。

用户报障：第一层的虫子"受攻击后没有蜷缩"。实测（`enc_three_louses`，名单是
`[louse_green, louse_red, louse_red]`）：第二只红虫的战斗员 id 是 `louse_red#2`（`#n` 是**全局**
计数器给的），而 `apply_spawn_setup` 用**内容记录的 id**（`louse_red`）找战斗员 ⇒
① `louse_red#2` 一次掷骰都没拿到 ⇒ `roll.curl_up = 0` ⇒ 蜷缩触发时**加 0 格挡**；
② 那个槽的掷骰被写到**第一只**身上（同一个 id 又命中一次），所以第一只被写了两遍。
"""

import io

PATH = "kernel/rd-core/src/battle.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''        let mut rolls = [crate::content::SpawnRoll {
            key: "",
            min: 0,
            max: 0,
        }; crate::content::MAX_SPAWN_ROLLS];'''

NEW = '''        // §437：**这个槽位对应哪一个战斗员** —— 按名册序认领"同定义、还没被认领"的那一个。
        //
        // 为什么不能直接用 `CombatantId::new(id)`：id 是**内容记录的名字**，而同一遭遇里可以有
        // **两条同名记录**（`enc_three_louses` = `[louse_green, louse_red, louse_red]`）。第二只
        // 战斗员由构建方去重成 `louse_red#2`（`#n` 是**全局**计数器，不是"第 n 只同名"），
        // 于是按记录名查找会**反复命中第一只**：第二个槽的掷骰既拿不到自己那份（`roll.curl_up`
        // 恒 0 ⇒ 蜷缩加 0 格挡），又会被写到第一只身上（同一笔掷骰写两遍）。
        // 玩家看到的就是"虫子挨打不蜷缩"（§437 的真实报障）。
        let combatant = {
            let roster = state.combatants();
            let mut claimed = [false; crate::state::MAX_COMBATANTS];
            let mut owner: Option<CombatantId> = None;
            for (index, unit) in roster.iter().enumerate() {
                if index >= claimed.len() {
                    break;
                }
                // 已被前面某个槽认领的同定义战斗员不能再被认领（那就是"第二只"）。
                if claimed[index] || unit.definition_id.as_str() != id {
                    continue;
                }
                claimed[index] = true;
                owner = Some(unit.id);
                break;
            }
            match owner {
                Some(owner) => owner,
                // 记录里有掷骰/计数器却没有这个战斗员 ⇒ 调用方建的局与遭遇不是同一份。不猜一个目标。
                None => return Err(SpawnRollError::MissingCombatant),
            }
        };
        let mut rolls = [crate::content::SpawnRoll {
            key: "",
            min: 0,
            max: 0,
        }; crate::content::MAX_SPAWN_ROLLS];'''

assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

# 两处 `CombatantId::new(id)` 的查找改成用已认领的 combatant
OLD2 = '''        if fixed_count > 0 {
            let combatant = CombatantId::new(id).map_err(|_| SpawnRollError::BadCombatantId)?;
            if state.combatant(&combatant).is_none() {
                return Err(SpawnRollError::MissingCombatant);
            }'''
NEW2 = '''        if fixed_count > 0 {'''
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)

OLD3 = '''        let combatant = CombatantId::new(id).map_err(|_| SpawnRollError::BadCombatantId)?;
        if state.combatant(&combatant).is_none() {
            // 记录里有掷骰却没有这个战斗员 ⇒ 调用方建的局与遭遇不是同一份。不猜一个目标。
            return Err(SpawnRollError::MissingCombatant);
        }
        for roll in rolls.iter().take(count) {'''
NEW3 = '''        for roll in rolls.iter().take(count) {'''
assert src.count(OLD3) == 1
src = src.replace(OLD3, NEW3)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("patched battle.rs")
