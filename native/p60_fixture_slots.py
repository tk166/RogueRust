# -*- coding: utf-8 -*-
"""§418：槽位夹具改成"打**最后一个**敌人"，并把调试输出撤掉。

为什么：分裂是 `destroyCombatant` + 两个 `createCombatant`（§178/§121）—— 父体**移出**名册，
后面的人前移一格。所以"打最低槽位的敌人"在"它会分裂"的遭遇里必然让存活者换槽位
（实测：`enc_small_slimes` 里 acid_slime_m 半血分裂 → spike_slime_s 从 1 挪到 0）。

打**最后一个**就没有这个问题：它后面没有人，分裂出来的孩子拿**新**槽位。这条夹具的本意是
"没有重新编号"，而不是"分裂不许挪位"——后者是 §178 的设计，另有闸门（`a_spawned_enemy_...`）钉住。
"""

import io

PATH = "native/ui_wasm_fixtures_check.mjs"
src = io.open(PATH, encoding="utf-8").read()

# 1. 撤掉两处调试输出
src = src.replace(
    '''const initial = await evaluate("window.__p2.snapshot()");
console.log("DBG names:", JSON.stringify(await evaluate("window.__p2.names()")));
console.log("DBG run:", JSON.stringify(await evaluate("window.__p2.run()")));''',
    '''const initial = await evaluate("window.__p2.snapshot()");''')
src = src.replace(
    '''  console.log("DBG after names:", JSON.stringify(await evaluate("window.__p2.names()")));
''', '')
src = src.replace(
    '''    JSON.stringify({ before: slotsBefore, after: state.enemies.map((enemy) => ({slot: enemy.slot, alive: enemy.alive, hp: enemy.hp, max: enemy.hpMax, st: enemy.statuses})), survivors })''',
    '''    JSON.stringify({ before: slotsBefore, after: state.enemies.map((enemy) => enemy.slot), survivors })''')

# 2. 目标改成"最后一个活着的槽位"
OLD = '''  // 优先打槽位最小的活敌人
  const alive = state.enemies.filter((enemy) => enemy.alive).map((enemy) => enemy.slot);
  const targetSlot = alive[0];'''
NEW = '''  // 打**最后一个**活着的敌人：它后面没有人，所以分裂（`destroyCombatant` + 两个孩子，§178）
  // 不会让任何存活者前移 —— 这样下面那条"保留原槽位"测的是"没有重新编号"，
  // 而不是"分裂不许挪位"（后者是设计，见 §178 的 `a_spawned_enemy_joins_the_turn_order...`）。
  const alive = state.enemies.filter((enemy) => enemy.alive).map((enemy) => enemy.slot);
  const targetSlot = alive[alive.length - 1];'''
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok fixture")
