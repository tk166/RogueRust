// 闸门 60 `ui-card-hit`：**点在牌上就该选中这张牌**（外缘也要中）。
//
// ## 为什么要有它
//
// 玩家报的是一条体验细节：「手牌大部分时候是单击就能选中，但是有时候需要连点两下」。
// 查下去是两个几何问题叠在一起（§420）：
//
// 1. 命中面写死 `z = 1.2`，而牌面在 `FAN_Z`（≈0.5）——差 0.7 个世界单位，透视投影就错开：
//    牌 0 的命中矩形 [161,296] 而牌面 [189,315]，**外缘约 24px 是死区**，越靠边的牌偏得越多。
// 2. 牌是**斜着**摆的（±15°），而 `layout.cards` 的 `w/h` 是**外接矩形**。斜矩形在中间那一行
//    比外接矩形窄约 19% —— 悬停（按外接矩形判）会亮，点下去（按斜矩形判）什么都没有。
//
// ## 判据
//
// * 每张牌三个点（左缘+4 / 牌心 / 右缘-4）都必须选中**它自己**；
// * **负控**：牌上方 40px（外接矩形之外）必须什么都不选中；
// * 390px 窄屏（手牌重叠、只剩一条露出来的边）时，点**露条中心**也必须选中它自己。
//
// ⚠️ 探针只 `mousePressed` 然后 `pointercancel`：**不许出牌**。第一版用"按下+抬起"，
// 而无目标牌（defend）抬手就出牌 ⇒ 手牌位移、布局变旧，测出来"第 3 张开始全点不到"
// 全是假的（8 个假 FAIL）。**探针不许改变被测状态。**

import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { openPage } from "../web/cdp.mjs";

const GATE = "UI_CARD_HIT";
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

/** 按下 → 读 handSlot → pointercancel（**不出牌、手牌不位移**）。 */
async function probe(page, x, y) {
  const send = (params) => page.send("Input.dispatchMouseEvent", params);
  await send({ type: "mouseMoved", x, y, button: "none", buttons: 0 });
  await sleep(20);
  await send({ type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
  await sleep(40);
  const slot = (await page.evaluate("window.__p1.state()")).handSlot;
  await page.evaluate(
    `window.dispatchEvent(new PointerEvent("pointercancel", { pointerId: 1, bubbles: true }))`
  );
  await send({ type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 });
  await sleep(40);
  return slot;
}

let probed = 0;

// ── 1. 真运行层（1280）：每张牌的三个点 ─────────────────────────────────────
{
  const page = await openPage({
    page: "web-next/dist/run.html",
    query: "motion=off",
    gate: GATE,
    viewport: { width: 1280, height: 800 },
    waitFor: "Boolean(window.__run && window.__run.ready)",
  });
  const ev = (expression) => page.evaluate(expression);

  await ev("window.__run.start(7, 0)");
  const blessings = await ev("window.__run.blessings()");
  await ev(`window.__run.choose(${blessings.find((b) => !/card/.test(b.id)).slot})`);
  const map = await ev("window.__run.map()");
  const node = map.nodes.filter((n) => n.reachable).find((n) => n.kind === 1);
  await ev(`window.__run.enter(${node.index})`);
  await sleep(150);
  await ev("window.__run.fightBegin()");
  await sleep(1400); // 等扇形入场动画收敛（命中面与牌面同深，但要等牌到位）

  const layout = await ev("window.__p1.layout()");
  check(layout.cards.length >= 4, "手牌至少有 4 张（否则测不到叠放）", `${layout.cards.length} 张`);

  for (const card of layout.cards) {
    const points = {
      "左缘+4": Math.round(card.x - card.w / 2 + 4),
      "牌心": Math.round(card.x),
      "右缘-4": Math.round(card.x + card.w / 2 - 4),
    };
    const misses = [];
    for (const [label, x] of Object.entries(points)) {
      const got = await probe(page, x, Math.round(card.y));
      probed += 1;
      if (got !== card.slot) misses.push(`${label}(${x})→${got < 0 ? "空" : got}`);
    }
    check(
      misses.length === 0,
      `slot ${card.slot}：牌面三个点都选中它自己`,
      misses.length ? misses.join(" ") : `[${Math.round(card.x - card.w / 2)},${Math.round(card.x + card.w / 2)}]`
    );
  }

  // ── 负控：外接矩形之外什么都不该选中 ──────────────────────────────────────
  const first = layout.cards[0];
  const above = await probe(page, Math.round(first.x), Math.round(first.y - first.h / 2 - 40));
  check(above < 0, "负控：牌上方 40px 点不中任何牌", above < 0 ? "空" : `选中了 ${above}`);

  await page.close();
}

// ── 2. 390px 窄屏：手牌重叠，只剩一条露出来的边 ────────────────────────────
{
  const page = await openPage({
    page: "web-next/dist/index.html",
    query: "motion=off",
    gate: GATE,
    viewport: { width: 390, height: 844 },
    waitFor: "Boolean(window.__p1)",
  });
  await sleep(900);
  const layout = await page.evaluate("window.__p1.layout()");
  const overlapping = layout.cards.filter((card) => card.visibleW < card.w - 1);
  check(overlapping.length > 0, "390px 下手牌确实重叠（露条比牌窄）", `${overlapping.length} 张`);
  const misses = [];
  for (const card of layout.cards) {
    // 露出来的那一条的中间 —— 重叠时这才是该点的地方。
    const x = Math.round(card.x - (card.w - card.visibleW) / 2);
    const got = await probe(page, x, Math.round(card.y));
    probed += 1;
    if (got !== card.slot) misses.push(`slot ${card.slot}(${x})→${got < 0 ? "空" : got}`);
  }
  check(misses.length === 0, "390px：每张牌的露条中心都选中它自己", misses.join(" ") || "逐张命中");
  await page.close();
}

console.log("");
if (failures > 0) {
  console.error(`${GATE} FAIL: ${failures} 条`);
  process.exit(1);
}
console.log(`${GATE} PASS points=${probed}`);
