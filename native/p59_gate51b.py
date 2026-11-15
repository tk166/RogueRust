# -*- coding: utf-8 -*-
"""§417 收尾：探针暴露 exportRefusalReason；7b 先制造真正的拒绝再读原因。"""

import io

def patch(path, pairs, label):
    src = io.open(path, encoding="utf-8").read()
    for old, new in pairs:
        n = src.count(old)
        assert n == 1, f"{label}: 锚点命中 {n} 次（应为 1）\n---\n{old[:200]}"
        src = src.replace(old, new)
    io.open(path, "w", encoding="utf-8", newline="\n").write(src)
    print(f"ok {label}")

patch("web-next/src/run/runProbe.ts", [
    (
        """  /** 导出回放脚本（`null` = 内核拒绝）。 */
  exportReplay(): string | null;""",
        """  /** 导出回放脚本（`null` = 内核拒绝）。 */
  exportReplay(): string | null;
  /** 最近一次导出被拒的**真实**原因（`null` = 上一次导出成功）。§417：界面照它显示。 */
  exportRefusalReason(): string | null;""",
    ),
    (
        """    exportReplay: () => store.exportReplay(),""",
        """    exportReplay: () => store.exportReplay(),
    exportRefusalReason: () => store.exportRefusalReason(),""",
    ),
], "runProbe.ts")

patch("native/ui_replay_check.mjs", [
    (
        """// ── 7b. 真正的拒绝只有一种：回放之后 journal 为空 —— 而且原因里不许提「战斗」──
const refusal = await ev("window.__run.exportRefusalReason()");
check(
  typeof refusal === "string" && !refusal.includes("战斗"),
  "回放之后的拒绝原因**不拿战斗当借口**（上一节刚回放过）",
  String(refusal).slice(0, 60),
);""",
        """// ── 7b. 真正的拒绝只有一种：回放之后 journal 为空 —— 而且原因里不许提「战斗」──
//
// 必须**先制造**这次拒绝再读原因：上一节结尾是"导出成功"，`refusal` 已被清成 null。
await ev(`window.__run.importReplay(${JSON.stringify(midScript ?? "")})`);
check((await ev("window.__run.exportReplay()")) === null, "回放之后再导出被拒绝（journal 为空）");
const refusal = await ev("window.__run.exportRefusalReason()");
check(
  typeof refusal === "string" && refusal.length > 0,
  "拒绝原因非空（界面不再显示「内核没给原因」）",
  String(refusal).slice(0, 60),
);
check(
  typeof refusal === "string" && !refusal.includes("战斗"),
  "回放之后的拒绝原因**不拿战斗当借口**",
  String(refusal).slice(0, 60),
);""",
    ),
], "ui_replay_check.mjs 7b")

print("done")
