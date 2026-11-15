# -*- coding: utf-8 -*-
"""撤掉临时诊断钩子，并把命中面放回**牌面所在的深度**。

根因（实测）：命中面 `z = 1.2 + index*0.008`，牌面 `z = FAN_Z + index*0.008`（≈0.5）。
两者差 0.7 个世界单位，透视投影就错开：牌 0 的命中矩形是 [161,296]，牌面是 [189,315]
—— **外缘约 24px 是死区**，而且越靠边的牌偏得越多（±2.6 处 ~24px，中间的牌几乎不偏）。
所以"点在牌上却什么都没选中，再点一下才好"是位置相关的，也就是"有时候"。

修法：命中面与牌面**同深**（`local.z`）。z 随序号单调递增，所以叠放顺序仍然"右压左"，
而"看得见的那一条"正好就是"点得中的那一条"（`visibleW/hitX` 那套逻辑本来就是按遮挡算的）。
"""

import io

# ── 1. 撤掉 Stage.tsx 的临时钩子 + 修深度 ───────────────────────────────────
PATH = "web-next/src/stage/Stage.tsx"
src = io.open(PATH, encoding="utf-8").read()

OLD_Z = "        hit.position.set(local.x, local.y, 3.0 + index * 0.008); // TEMP 实验：抬高看是否被遮挡"
NEW_Z = """        // §420：命中面必须与**牌面同深**。以前这里写死 `1.2`，而牌面在 `FAN_Z`（≈0.5）——
        // 差 0.7 个世界单位，透视投影就错开（牌 0 的命中矩形 [161,296] vs 牌面 [189,315]）：
        // **每张牌外缘约 24px 是死区**，越靠边的牌偏得越多。玩家看到的是"点在牌上没反应，
        // 再点一下才行"。同深之后，"看得见的那一条"就是"点得中的那一条"。
        // z 随序号单调递增（`fanTransform`），所以叠放顺序仍然是右压左。
        hit.position.set(local.x, local.y, local.z);"""
assert src.count(OLD_Z) == 1
src = src.replace(OLD_Z, NEW_Z)

# 临时诊断块
start = src.index("    // 临时诊断（探针用，提交前删）：命中面的真实世界坐标与缩放。")
end = src.index("    // ── 敌人：投影中心 + 半径")
src = src[:start] + src[end:]

# onPointerOver 临时钩子
src = src.replace('''          onPointerOver={() => {
            // 临时诊断（探针用，提交前删）
            (window as unknown as { __lastHit: number }).__lastHit = index;
          }}
''', "")
# __downLog
src = src.replace('''            (window as unknown as { __downLog: unknown }).__downLog = {
              index,
              point: [+event.point.x.toFixed(3), +event.point.y.toFixed(3), +event.point.z.toFixed(3)],
              client: [Math.round(event.clientX), Math.round(event.clientY)],
              plane: [+(event.object?.position.x ?? 0).toFixed(3), +(event.object?.position.y ?? 0).toFixed(3)],
            };
''', "")
# userData.slot
src = src.replace('''            hitRefs.current[index] = node;
            if (node) node.userData.slot = index;''','''            hitRefs.current[index] = node;''')

for leftover in ("__hits", "__lastHit", "__downLog", "hitRects", "hitSlots", "userData.slot", "TEMP"):
    assert leftover not in src, leftover
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok Stage.tsx")

# ── 2. 撤掉 CombatScreen.tsx 的临时钩子 ─────────────────────────────────────
PATH = "web-next/src/combat/CombatScreen.tsx"
src = io.open(PATH, encoding="utf-8").read()
src = src.replace('''      (window as unknown as { __downGate: unknown }).__downGate = {
        slot, modalOpen, fatal, frozen: !!props.frozen,
        busy: activePointer.current !== null,
        hasCard: !!view.hand[slot], handLen: view.hand.length,
      };
''', "")
assert "__downGate" not in src
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok CombatScreen.tsx")
