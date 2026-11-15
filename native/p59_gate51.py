# -*- coding: utf-8 -*-
"""§417：把闸门 51 的第 7 节从「旧语义」改成「§416 之后的事实」。

旧断言 `exportReplay() === null` 在第 7 节**恒成立**，但拒绝的原因是上一节留下的
`replayed = true`（「回放之后这一局没有脚本」），**不是战斗** —— 断言存在 ≠ 断言生效。
实测（native/_dbg_midfight.mjs）：干净局进战斗，内核导出 166 B，回放 4 步 code 0。
"""

import io

PATH = "native/ui_replay_check.mjs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''// ── 7. 战斗中导不出（内核拒绝，界面说原因）────────────────────────────────
await ev("window.__run.fightBegin()");
await sleep(250);
check((await ev("window.__run.scene()")).base === "SC-03b", "进入战斗");
check((await ev("window.__run.exportReplay()")) === null, "战斗中导出被拒绝（一场战斗只有结果进脚本）");
await ev("window.__run.click('[data-settings-open]')");
await sleep(150);
await ev(`window.__run.click("[data-replay-export]")`);
await sleep(200);
const blockedBox = await ev(`(document.querySelector("[data-replay-out]") || {}).value || ""`);
check(blockedBox === "", "战斗中：textarea 里没有脚本（内核拒绝）", `${blockedBox.length} 字符`);
const blockedReason = await ev(`(document.querySelector("[data-replay-result]") || {}).textContent || ""`);
check(
  blockedReason.includes("拒绝") || blockedReason.includes("战斗"),
  "战斗中：结果行说清原因",
  blockedReason.trim().slice(0, 40)
);
await ev("window.__run.click('[data-settings-close]')");
'''

NEW = '''// ── 7. 战斗中**能**导出（§416 之后的事实），而且导出的脚本能原样回放 ─────────
//
// ⚠️ 这一节以前断言 `exportReplay() === null`，理由是"一场战斗只有结果进脚本"。
// 那条理由在 §416 就作废了（战斗内每一步都进日志），但断言**照样绿** —— 因为上一节
// 把 `replayed` 置了真，拒绝来自"回放之后没有脚本"，与战斗无关。典型的假绿。
// 现在这里测两件事：① 干净局进战斗导出**成功**；② 导出的脚本回放 `code == 0`。
await ev("window.__run.start(9, 0)");
await sleep(120);
const midBlessings = await ev("window.__run.blessings()");
await ev(`window.__run.choose(${midBlessings.find((b) => !/card/.test(b.id)).slot})`);
const midMap = await ev("window.__run.map()");
const midNode = midMap.nodes.filter((n) => n.reachable).find((n) => n.kind === 1);
await ev(`window.__run.enter(${midNode.index})`);
await sleep(150);
await ev("window.__run.fightBegin()");
await sleep(250);
check((await ev("window.__run.scene()")).base === "SC-03b", "进入战斗");

const midScript = await ev("window.__run.exportReplay()");
check(
  typeof midScript === "string" && midScript.startsWith("RDR1,S,9,0,"),
  "战斗中导出**成功**（§416：战斗内每一步都进日志）",
  typeof midScript === "string" ? `${midScript.length} 字节` : String(midScript),
);
const midSteps = typeof midScript === "string" ? midScript.split(";").filter((s) => s.trim() !== "").length - 1 : 0;
check(midSteps >= 3, "战斗中的脚本里有战斗内步骤（不是只有 fight_begin/end）", `${midSteps} 步`);

const midOutcome = await ev(`window.__run.importReplay(${JSON.stringify(midScript ?? "")})`);
check(midOutcome.code === 0, "战斗中导出的脚本能**原样回放**（code 0）", JSON.stringify(midOutcome.code));
check(midOutcome.diverged === 0, "回放没有分叉", String(midOutcome.diverged));

// 界面路径：玩家点按钮也要能导（探针能导 ≠ 界面能导）。
await ev("window.__run.start(9, 0)");
await sleep(120);
const uiBlessings = await ev("window.__run.blessings()");
await ev(`window.__run.choose(${uiBlessings.find((b) => !/card/.test(b.id)).slot})`);
const uiMap = await ev("window.__run.map()");
const uiNode = uiMap.nodes.filter((n) => n.reachable).find((n) => n.kind === 1);
await ev(`window.__run.enter(${uiNode.index})`);
await sleep(150);
await ev("window.__run.fightBegin()");
await sleep(200);
await ev("window.__run.click('[data-settings-open]')");
await sleep(150);
await ev(`window.__run.click("[data-replay-export]")`);
await sleep(250);
const midBox = await ev(`(document.querySelector("[data-replay-out]") || {}).value || ""`);
check(midBox.startsWith("RDR1,S,9,0,"), "界面上战斗中也能导出（textarea 里有脚本）", `${midBox.length} 字符`);
const midNote = await ev(`(document.querySelector("[data-replay-result]") || {}).textContent || ""`);
check(
  !midNote.includes("战斗中不能导出"),
  "结果行不再说「战斗中不能导出」（§416 起那是假话）",
  midNote.trim().slice(0, 40),
);
await ev("window.__run.click('[data-settings-close]')");

// ── 7b. 真正的拒绝只有一种：回放之后 journal 为空 —— 而且原因里不许提「战斗」──
const refusal = await ev("window.__run.exportRefusalReason()");
check(
  typeof refusal === "string" && !refusal.includes("战斗"),
  "回放之后的拒绝原因**不拿战斗当借口**（上一节刚回放过）",
  String(refusal).slice(0, 60),
);
'''

assert src.count(OLD) == 1, f"锚点命中 {src.count(OLD)} 次"
src = src.replace(OLD, NEW)

# 头注释：守的第六件事要改
OLD_DOC = "// 6. **战斗中导不出**（一场战斗只有结果进脚本，回放必然分叉）。"
NEW_DOC = """// 6. **战斗中能导出**（§416：`play` / `end_turn` 都进日志），且导出的脚本能原样回放
//    `code == 0`；真正的拒绝只有「回放之后 journal 为空」，原因里不许提「战斗」。"""
assert src.count(OLD_DOC) == 1, f"doc 锚点命中 {src.count(OLD_DOC)} 次"
src = src.replace(OLD_DOC, NEW_DOC)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok ui_replay_check.mjs")
