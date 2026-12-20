// 闸门 61 `ui-readout-2`：玩家报的两条 UI 问题（§422）。
//
// 1. **敌人的格挡数值要显示**（"看不到格挡，容易误判"）。
//    判据不是"代码里有那段 JSX"：用 `?debug` 的夹具把某只敌人的格挡设成 7，DOM 上必须出现
//    `[data-enemy-block]` 且数字是 7；再设回 0，那个元素必须消失（负控：别一直画个 0）。
// 2. **与遗物同名的状态不显示**（`standard.akabeko` / `standard.lantern` …）。
//    判据：生成物 `RELIC_CARRIER_STATUSES`（状态 id 去命名空间后与遗物同名的那批）**非空**
//    —— 否则过滤是空转；再在真战斗里断言这些 id 一个都没出现在状态栏，
//    **同时**普通状态（尖刺/金属化）照常显示（负控：别把状态栏整个滤空）。
//
// 为什么需要它：这两条都是"数据在、界面没画"的形状 —— 内核一切正常，玩家却看不见。

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { openPage } from "../web/cdp.mjs";

const GATE = "UI_READOUT_2";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

let failures = 0;
const check = (ok, label, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? ` -- ${detail}` : ""}`);
  if (!ok) failures += 1;
  return ok;
};

try {
  execFileSync(process.execPath, [join("web-next", "scripts", "sync-wasm.mjs")], { stdio: "pipe" });
} catch {
  console.error(`${GATE} FAIL: 同步 wasm 失败（先跑内核构建）`);
  process.exit(1);
}

// ── 0. 生成物里的"遗物载体状态"表必须非空 ──────────────────────────────────
const manifest = readFileSync(join("web-next", "src", "assets", "manifest.ts"), "utf8");
const carriersMatch = manifest.match(/export const HIDDEN_STATUSES = (\[[^\]]*\])/);
const carriers = carriersMatch ? JSON.parse(carriersMatch[1]) : [];
check(
  carriers.length > 10,
  "生成物里有 `HIDDEN_STATUSES` 且非空（否则过滤是空转）",
  `${carriers.length} 条`
);

// ── 1. 敌人格挡（mock 页面 + `?debug` 夹具，局面是确定的）──────────────────
{
  const page = await openPage({
    page: "web-next/dist/index.html",
    query: "mock&debug&motion=off",
    gate: GATE,
    viewport: { width: 1280, height: 800 },
    waitFor: "Boolean(window.__p1 && window.__p1.debug)",
  });
  const ev = (expression) => page.evaluate(expression);
  await sleep(500);

  const hasHook = await ev(`typeof window.__p1.debug.setEnemyBlock === "function"`);
  check(hasHook, "`?debug` 提供了 `setEnemyBlock` 夹具", String(hasHook));
  if (hasHook) {
    await ev("window.__p1.debug.setEnemyBlock(0, 7)");
    await sleep(180);
    const text = await ev(
      `(() => { const n = document.querySelector('[data-enemy-block="0"]'); return n ? n.textContent.trim() : null; })()`
    );
    check(text !== null, "敌人有格挡时界面画出了 `[data-enemy-block]`", String(text));
    const shown = text === null ? -1 : Number(String(text).replace(/[^0-9]/g, ""));
    check(shown === 7, "画出来的数字就是格挡值", `${shown} vs 7`);

    await ev("window.__p1.debug.setEnemyBlock(0, 0)");
    await sleep(180);
    check(
      await ev(`document.querySelector('[data-enemy-block="0"]') === null`),
      "格挡归零后那个元素消失（不是永远画一个 0）"
    );
  }
  await page.close();
}

// ── 2. 真战斗里：遗物载体状态不显示，普通状态照常显示 ───────────────────────
{
  const page = await openPage({
    page: "web-next/dist/run.html",
    query: "motion=off",
    gate: GATE,
    viewport: { width: 1280, height: 800 },
    waitFor: "Boolean(window.__run && window.__run.ready)",
  });
  const ev = (expression) => page.evaluate(expression);
  await ev("window.__run.start(1, 0)");
  const blessings = await ev("window.__run.blessings()");
  const blessing = (blessings ?? []).find((b) => !/card/.test(b.id));
  if (blessing) await ev(`window.__run.choose(${blessing.slot})`);
  const map = await ev("window.__run.map()");
  const node = map.nodes.filter((n) => n.reachable).find((n) => n.kind === 1);
  if (node) {
    await ev(`window.__run.enter(${node.index})`);
    await sleep(150);
    await ev("window.__run.fightBegin()");
    await sleep(500);
  }

  const leaked = await ev(`(() => {
    const ids = ${JSON.stringify(carriers)};
    const nodes = Array.from(document.querySelectorAll("[data-status-id]"));
    return ids.filter((id) => nodes.some((n) => n.dataset.statusId === id));
  })()`);
  check(leaked.length === 0, "遗物载体状态没有出现在状态栏里", leaked.slice(0, 4).join(", ") || "一个都没有");

  // 负控：打出真实会施加状态的牌（如痛击施加易伤）后，普通状态必须还在（不是把状态栏整个滤空）。
  let chips = [];
  for (let step = 0; step < 24; step += 1) {
    chips = await ev(`Array.from(document.querySelectorAll("[data-status-id]")).map((n) => n.dataset.statusId)`);
    if (chips.length > 0) break;
    const hand = await ev("window.__run.hand()");
    if (!hand || hand.result !== "ongoing") break;
    const play = hand.actions.find((a) => a.kind === "play");
    if (play) await ev(`window.__run.play(${play.handSlot}, ${play.targetSlot})`);
    else await ev("window.__run.endTurn()");
    await sleep(80);
  }
  check(
    chips.length > 0,
    "负控：普通状态仍然会画（不是把状态栏整个滤空）",
    chips.slice(0, 5).join(", ") || "空"
  );
  await page.close();
}

console.log("");
if (failures > 0) {
  console.error(`${GATE} FAIL: ${failures} 条`);
  process.exit(1);
}
console.log(`${GATE} PASS block=7->shown->0->hidden carriers=${carriers.length} hidden=1`);
