// 闸门 62 `ui-replay-file`：**回放写文件**（§427）。
//
// 玩家的原话：「回放添加一个输出到被 gitignore 忽略的文件路径的按钮，以后直接给文件路径
// 而不是复制粘贴就可以省上下文了」。
//
// 判据（不是"代码里有那段 fetch"）：
// 1. 点「导出回放（到文件）」之后，结果行里有一个**真实存在的路径**；
// 2. 那个文件的内容与"导出到剪贴板"的**逐字节相同**（否则两条导出会漂）；
// 3. 路径在 `.git/` 下（天生不被 git 跟踪 ⇒ 不会出现在 `git status` 里）；
// 4. 头部带**构建的 commit**（§426）—— 文件是给人贴路径的，路径里要能看出是哪一版。

import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, relative, isAbsolute } from "node:path";
import { openPage } from "../web/cdp.mjs";

const GATE = "UI_REPLAY_FILE";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

let failures = 0;
const check = (ok, label, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${label}${detail ? ` -- ${detail}` : ""}`);
  if (!ok) failures += 1;
  return ok;
};

// `openPage` 起的是闸门自己的服务器（`web/cdp.mjs`），它挂的是**同一份**
// `web/replay_sink.mjs` —— 所以这条闸门测的就是玩家那条路。
const page = await openPage({
  page: "web-next/dist/run.html",
  query: "motion=off",
  gate: GATE,
  viewport: { width: 1280, height: 800 },
  waitFor: "Boolean(window.__run && window.__run.ready)",
});
const ev = (expression) => page.evaluate(expression);

try {
  await ev("window.__run.start(7, 0)");
  const blessings = await ev("window.__run.blessings()");
  await ev(`window.__run.choose(${blessings.find((b) => !/card/.test(b.id)).slot})`);
  const map = await ev("window.__run.map()");
  const node = map.nodes.filter((n) => n.reachable).find((n) => n.kind === 1);
  await ev(`window.__run.enter(${node.index})`);
  await sleep(150);
  await ev("window.__run.fightBegin()");
  await sleep(300);

  const clipboardText = await ev("window.__run.exportReplay()");
  check(typeof clipboardText === "string" && clipboardText.length > 20, "先导出一份到剪贴板（对照）");

  await ev("window.__run.click('[data-settings-open]')");
  await sleep(150);
  await ev("window.__run.click('[data-replay-file]')");
  await sleep(700);
  const note = await ev(`(document.querySelector("[data-replay-result]") || {}).textContent || ""`);
  const match = String(note).match(/已写入 (.+?)（/);
  check(match !== null, "结果行给出了写入的路径", String(note).slice(0, 90));

  if (match) {
    const path = match[1];
    check(isAbsolute(path) && existsSync(path), "那个路径上真的有文件", path);
    const text = readFileSync(path, "utf8");
    check(
      text === clipboardText,
      "文件内容与剪贴板导出**逐字节相同**（两条导出不许漂）",
      `${text.length} vs ${String(clipboardText).length}`
    );
    const rel = relative(join(process.cwd(), ".git"), path);
    check(!rel.startsWith("..") && !isAbsolute(rel), "文件落在 `.git/` 下（不被 git 跟踪）", rel);
    const head = text.split(";")[0];
    const fields = head.split(",");
    check(
      fields.length === 6 && fields[5].length > 0,
      "头部带构建的 commit（§426）",
      head
    );
  }
} finally {
  await page.close();
}

console.log("");
if (failures > 0) {
  console.error(`${GATE} FAIL: ${failures} 条`);
  process.exit(1);
}
console.log(`${GATE} PASS file=1 bytes=ok gitignored=1`);
