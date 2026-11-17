// §427：把**回放脚本**写进 `.git/replays/` 的唯一实现。
//
// 为什么是一个共享模块：这条路径有两个调用方 ——
//   * `web-next/scripts/serve.mjs`（玩家 `tools/play.ps1` 起的那个服务器）；
//   * `web/cdp.mjs`（闸门起的那个）。
// 两处各写一份必然漂（而且闸门就测不到玩家真正跑的那条路）。
//
// 为什么落 `.git/`：它天生不被 git 跟踪 —— 不用改 `.gitignore`，也不会出现在 `git status`
// 里。玩家把路径贴出来，我就不必再让他复制一整段脚本文本（省上下文，也免掉人工转抄丢字符）。
//
// 安全边界：**只接受 POST**、**只写这一个目录**、正文上限 4 MiB。它不是一条任意写文件的通道。

import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

export const REPLAY_ENDPOINT = "/__replay";

/**
 * 处理 `POST /__replay`。
 *
 * @param {import("node:http").IncomingMessage} req
 * @param {import("node:http").ServerResponse} res
 * @param {string} repoRoot 仓库根（`<repoRoot>/.git/replays/` 会被创建）
 * @returns {Promise<boolean>} `true` = 这个请求被本模块处理掉了
 */
export async function handleReplayWrite(req, res, repoRoot) {
  const pathname = new URL(req.url ?? "/", "http://x").pathname;
  if (pathname !== REPLAY_ENDPOINT) return false;
  if (req.method !== "POST") {
    res.writeHead(405, { "content-type": "text/plain; charset=utf-8" }).end("POST only");
    return true;
  }
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > 4 * 1024 * 1024) {
      res.writeHead(413, { "content-type": "text/plain; charset=utf-8" }).end("too large");
      return true;
    }
    chunks.push(chunk);
  }
  const text = Buffer.concat(chunks).toString("utf8");
  if (text.trim() === "") {
    res.writeHead(400, { "content-type": "text/plain; charset=utf-8" }).end("empty body");
    return true;
  }
  // 文件名：时间戳 + 头部（人一眼能认出是哪一局；头部里的 `,` 换成 `_` 以免文件名难读）。
  const head = (text.split(";")[0] ?? "").replace(/[^0-9a-zA-Z._-]/g, "_").slice(0, 48);
  const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
  const dir = join(repoRoot, ".git", "replays");
  const name = `${stamp}_${head}.rdr`;
  const full = join(dir, name);
  await mkdir(dir, { recursive: true });
  await writeFile(full, text, "utf8");
  res.writeHead(200, { "content-type": "application/json; charset=utf-8" });
  res.end(JSON.stringify({ path: full, name, bytes: Buffer.byteLength(text) }));
  return true;
}
