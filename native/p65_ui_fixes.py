# -*- coding: utf-8 -*-
"""§422 玩家报的两条 UI 问题：

2. **敌人的格挡数值不显示** —— 玩家看不到，就会误判"这一下能不能穿透"。
   内核快照里 `block` 一直有（`combatView` 已经搬到 `scene.enemies[].block`），只是标签里没画。
3. **与遗物同名的状态不该显示** —— `standard.akabeko` / `standard.lantern` / `standard.nunchaku`
   这类"遗物载体状态"是实现的副产品，玩家看到的是遗物列表里那一条，状态栏再来一遍纯噪音。
   判据是**机械的**：状态 id 同时是某个遗物 id ⇒ 它是载体 ⇒ 不显示（不靠手写黑名单）。
"""

import io

# ── 2. 敌人标签加格挡 ───────────────────────────────────────────────────────
PATH = "web-next/src/overlay/TextOverlay.tsx"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''          <span className="enemy-label__intent">{enemy.intent}</span>'''
NEW = '''          {/*
            §422：**格挡必须显示**。玩家报"看不到敌人的格挡数值，容易误判"——
            格挡是"这一下打不打穿"的唯一线索，藏在数据里等于不存在。
            只在 >0 时出现（0 格挡画一个 0 只是噪音）。
          */}
          {enemy.block > 0 && (
            <span className="enemy-label__block" data-enemy-block={enemy.slot}>
              {`🛡 ${enemy.block}`}
            </span>
          )}
          <span className="enemy-label__intent">{enemy.intent}</span>'''
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok TextOverlay 格挡")

# ── 3. 过滤"与遗物同名"的状态 ───────────────────────────────────────────────
PATH = "web-next/src/view/combatView.ts"
src = io.open(PATH, encoding="utf-8").read()

OLD2 = '''/** 状态实例 → 展示形状。 */
function viewStatuses(
  names: WasmNames,
  whom: number
): readonly ViewStatus[] {
  const raw = names.statuses?.(whom) ?? [];
  return raw.map((status) => ({
    id: status.id,
    name: statusLabel(status.id),
    stacks: status.stacks,
  }));
}'''
NEW2 = '''/**
 * §422：**与遗物同名的状态不显示**。
 *
 * `standard.akabeko` / `standard.lantern` / `standard.nunchaku` 这类是"遗物载体状态"——
 * 它们存在的理由是让遗物的效果有个挂点（§260-§263），而玩家已经在遗物列表里看到了那件遗物，
 * 状态栏再来一遍是纯噪音（玩家原话："好多与遗物同名的状态可以不显示出来"）。
 *
 * 判据是**机械的**：状态 id 同时也是某个遗物 id ⇒ 载体 ⇒ 隐藏。
 * 不写手写黑名单：那份名单会与内容漂（而且每加一件遗物就要记得改）。
 */
const RELIC_IDS = new Set(Object.keys(BADGE_ASSETS.relics));

function isRelicCarrierStatus(id: string): boolean {
  return RELIC_IDS.has(id);
}

/** 状态实例 → 展示形状。 */
function viewStatuses(
  names: WasmNames,
  whom: number
): readonly ViewStatus[] {
  const raw = names.statuses?.(whom) ?? [];
  return raw
    .filter((status) => !isRelicCarrierStatus(status.id))
    .map((status) => ({
      id: status.id,
      name: statusLabel(status.id),
      stacks: status.stacks,
    }));
}'''
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)

# 需要 manifest 的 BADGE_ASSETS
if "BADGE_ASSETS" not in src.split("\n\n")[0] and 'from "../assets/manifest' not in src:
    anchor = 'import { displayName, displayText } from "../i18n"'
    if anchor in src:
        src = src.replace(anchor, anchor + '\nimport { BADGE_ASSETS } from "../assets/manifest"')
    else:
        raise SystemExit("找不到 i18n import 锚点，手工看一下")
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok combatView 过滤遗物载体状态")
