// 把**同一份** wasm 产物同步进 `web-next/public/`，并记下 sha256。
//
// ## 为什么是"复制"而不是"再编译一次"
//
// 第十二轮 Review §2.5：`web-next/` 不应自己编译第二套来源不明的 WASM。内核产物只有一份
// （`kernel/` 编出来的 `web/rd_wasm.wasm`），`web-next` 只是**复制**它，并把 sha256 记进
// `public/wasm.json`，装载时比对。这样"两个二进制版本"在结构上不可能出现。
//
// 用法：`node scripts/sync-wasm.mjs`（`npm run wasm`）。闸门 28 会先跑这一步。
// `public/rd_wasm.wasm` 与 `public/wasm.json` 都**不入库**（一条 cargo 命令即可重建）。

import { createHash } from "node:crypto";
import { copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const WEB_NEXT = join(HERE, "..");
const REPO = join(WEB_NEXT, "..");
const SOURCE = join(REPO, "web", "rd_wasm.wasm");
const PUBLIC = join(WEB_NEXT, "public");
const TARGET = join(PUBLIC, "rd_wasm.wasm");
const MANIFEST = join(PUBLIC, "wasm.json");

let bytes;
try {
  bytes = await readFile(SOURCE);
} catch {
  console.error(
    `SYNC_WASM FAIL: 找不到 ${SOURCE}\n` +
      "  先跑一次内核构建（验收里的 wasm-rebuild 闸门会做），或手动：\n" +
      "  cargo build -p rd-wasm --release --target wasm32-unknown-unknown"
  );
  process.exit(1);
}

const sha256 = createHash("sha256").update(bytes).digest("hex");
// §426：这份产物是哪个 commit 编的。**不烧进 wasm** —— 那会让产物每次提交后都变，
// 而 `web-package` 闸门要求 `web/rd_wasm.wasm` 与重编逐字节相同。写进清单即可：
// 页面显示它，导出回放时把它拼到脚本头（内核只负责容忍那一格）。
const commit = (() => {
  // ⚠️ 验收链的 `PATH` 是**剥空**的（只剩 cargo/bin 与 System32），`git` 不在里面 ——
  // 第一版直接 `execFileSync("git", …)` 于是在验收里静默写成 `unknown`（而页面/闸门
  // 两边都是 unknown，看起来"一致"，其实这一格什么都没记）。所以按"PATH → 常见安装位置"试。
  const candidates = [
    "git",
    "C:\Program Files\Git\cmd\git.exe",
    "C:\Program Files (x86)\Git\cmd\git.exe",
    "/usr/bin/git",
    "/usr/local/bin/git",
  ];
  const run = (args) => {
    for (const exe of candidates) {
      try {
        const out = execFileSync(exe, args, { cwd: REPO });
        const text = String(out).trim();
        if (text !== "") return text;
      } catch {
        /* 试下一个 */
      }
    }
    return null;
  };
  const sha = run(["rev-parse", "--short=9", "HEAD"]);
  if (!sha) {
    console.warn("SYNC_WASM WARN: 读不到 git（commit=unknown）—— 回放脚本将不带构建信息");
    return "unknown";
  }
  const dirty = (run(["status", "--porcelain"]) ?? "") !== "";
  return sha + (dirty ? "-dirty" : "");
})();
await mkdir(PUBLIC, { recursive: true });
await copyFile(SOURCE, TARGET);
// `dist/` 入库，但 wasm 不入库 ⇒ 已构建的产物目录也要放一份，否则闸门 28 打开页面时 404。
const DIST = join(WEB_NEXT, "dist");
try {
  await copyFile(SOURCE, join(DIST, "rd_wasm.wasm"));
} catch {
  /* 还没 build 过：build 时 vite 会把 public/ 拷进 dist/，这里只是提前一份 */
}
await writeFile(
  MANIFEST,
  JSON.stringify(
    {
      note: "复制自 web/rd_wasm.wasm（唯一构建产物）。装载时比对 sha256；不一致就拒绝启动。",
      commit,
      source: "web/rd_wasm.wasm",
      bytes: bytes.length,
      sha256,
    },
    null,
    1
  ) + "\n",
  "utf8"
);
console.log(`SYNC_WASM PASS bytes=${bytes.length} sha256=${sha256.slice(0, 12)} commit=${commit}`);
