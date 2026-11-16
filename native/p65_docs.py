# -*- coding: utf-8 -*-
"""§422 追加到 port-plan.md。"""

import io

SECTION = '''
## §422 Guardian 的模式转换、敌人格挡、遗物载体状态（玩家报的三条）

玩家一次报了三条，两条是 UI，一条是规则。

### 422.1 Guardian：进了防御模式，旧的 32 攻击照样生效

**根因是内容里一条触发器的时机**：`standard.mode_shift` 用 **`TurnStarted`** 把
`mode_shift_budget` 重置成 30。而 `TurnStarted` 只派给**当回合的行动者**
（`host.rs::try_run_turn_started_triggers(actor)`）—— Guardian 的回合一开始预算就被清零，
于是"预算 ≤0"这条规则在它**选招那一刻**永远不成立 ⇒ 退回 `Actions[(round-1) % 4]` 轮转，
打出 `fierce_bash`（32）。

而**预览**（英雄回合里算的，那时预算确实 ≤0）显示 `defensive_mode` —— 玩家看到的是
"要加格挡/进防御态"，结果挨了 32。这正是玩家报的"旧的 32 攻击仍旧会生效"。

修法：重置改到 **`TurnEnded`**（它自己回合结束）。这也与 wiki 的
"**单回合内**掉 30 血"一致：英雄回合里挨的伤害完整保留到它选招，选完再清零。

实测（`kernel/rd-wasm`，修后）：

```
打了 30 → 这一回合 defensive_mode（英雄掉 0 血，Guardian +20 格挡）
之后    → roll_attack(9) → twin_slam(8+8) → whirlwind(5×4) → 回到 charging_up
```

闸门 `the_guardian_shifts_mode_on_its_turn_not_through_the_old_intent`：
29 点伤害**不**换模式（负控）、30 点换、防御相位 9/16/20、之后回到进攻。
**负控证明它会红**：把触发器改回 `TurnStarted` 再跑，第一条断言就红（"defensive_mode grants 20 block"）。

### 422.2 敌人的格挡数值不显示

内核快照里 `block` 一直有，`combatView` 也搬到了 `scene.enemies[].block` —— 只是**标签里没画**。
格挡是"这一下打不打穿"的唯一线索，藏在数据里等于不存在。现在 `>0` 时画一个 `🛡 N`
（冷色，与 HP 的红区分）。

顺手补了两处**夹具缺口**（否则这条永远测不到）：
* `viewFromMock` 把 mock 的 `block` **写死成 0** ⇒ mock 那条路永远造不出"有格挡"的局面；
* `?debug` 新增 `setEnemyBlock` 夹具（与既有的 `setEnemyHp` 同一形状）。

### 422.3 与遗物同名的状态不该显示

`standard.akabeko` / `standard.lantern` / `standard.nunchaku` 这类是**遗物载体状态**
（§260-§263）：它们存在的理由是给遗物效果一个挂点，而玩家已经在遗物列表里看到了那件遗物。

判据是**机械的**：状态 id 去掉命名空间后与某个遗物 id 相同 ⇒ 载体 ⇒ 不显示。
生成器 `native/build_assets.py` 把这张表写进清单（`RELIC_CARRIER_STATUSES`，74 条），
界面按它过滤 —— 不写手写黑名单（那份名单每加一件遗物就要记得改）。

### 422.4 闸门 61 `ui-readout-2`

* 清单里 `RELIC_CARRIER_STATUSES` **非空**（否则过滤是空转）；
* `?debug` 夹具把敌人格挡设成 7 ⇒ DOM 有 `[data-enemy-block]` 且数字是 7；设回 0 ⇒ 消失；
* 真战斗里那 74 条 id 一条都不许出现在状态栏，**同时**普通状态（尖刺/金属云）照常显示
  （负控：别把状态栏整个滤空）。

### 422.5 数字

闸门 **61**（+1 `ui-readout-2`）；状态 149；内容 full 190288 B / core 152480 B；
wasm 1,380,627 B；内核测试 819 + 233 + 210；`coverage-matrix` 957 行 / 1264 条测试。

### 422.6 还欠

* 上一节 §421.5 列的四条 wiki 偏差仍在（(L) 的分裂时机、Easy/Hard 池、Small Slimes 两种组合、
  三处降级起始状态）。§422.1 修的是**触发器时机**，与"L 分裂应该在它自己回合"是同一类问题的
  另一个实例 —— 现在这两处的时机都对了，但 L 仍然是 `DamageTaken` 立即分裂，**不是**意图换招。
* 敌人格挡目前只有数字，没有"格挡图标在 3D 立绘上"的表现（`EnemyFigure` 没有护甲层）。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §422" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §422")
