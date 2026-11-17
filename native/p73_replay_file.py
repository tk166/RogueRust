# -*- coding: utf-8 -*-
"""§427 第二部分：回放**直接写文件**（省掉复制粘贴的上下文）。

玩家：「回放添加一个输出到被 gitignore 忽略的文件路径的按钮，以后直接给文件路径而不是
复制粘贴就可以省上下文了」。

做法：本地静态服务器（`web-next/scripts/serve.mjs`，`tools/play.ps1` 起的就是它）加一个
`POST /__replay` 端点，把脚本文本写到 **`.git/replays/`**：

* `.git/` 天生不被 git 跟踪（不需要动 `.gitignore`，也不会被 `git status` 看见）；
* 文件名带时间戳 + 种子，方便一个人贴路径、另一个人回放；
* 端点只接受 `POST`，且只写这一个目录 —— 它不是"任意写文件"的通道。

⚠️ 这**只在本机开发服务器上存在**：真部署（静态托管）没有这个端点，按钮会退化成
"复制到剪贴板"（界面会说明）。
"""

import io

# ── 1. serve.mjs：加 POST /__replay ────────────────────────────────────────
PATH = "web-next/scripts/serve.mjs"
src = io.open(PATH, encoding="utf-8").read()

# 需要 fs 的写入与 mkdir
assert 'import { createServer } from "node:http";' in src
src = src.replace(
    'import { createServer } from "node:http";',
    'import { createServer } from "node:http";\n'
    'import { mkdir, writeFile } from "node:fs/promises";\n'
    'import { join as joinPath } from "node:path";',
)

OLD = '''export function createStaticServer(entry = DEFAULT_ENTRY) {
  return createServer(async (req, res) => {
    const urlPath = req.url ?? "/";'''
NEW = '''export function createStaticServer(entry = DEFAULT_ENTRY) {
  return createServer(async (req, res) => {
    const urlPath = req.url ?? "/";
    // §427：把**回放脚本**写进 `.git/replays/`，玩家只要把路径贴出来就行（省掉整段文本）。
    //
    // 为什么放 `.git/`：它天生不被跟踪（不用改 `.gitignore`），也不会出现在 `git status` 里。
    // 只接受 POST + 只写这一个目录 ⇒ 这不是一条"任意写文件"的通道。
    if (urlPath.split("?")[0] === "/__replay") {
      if (req.method !== "POST") {
        res.writeHead(405, { "content-type": "text/plain; charset=utf-8" }).end("POST only");
        return;
      }
      const chunks = [];
      let size = 0;
      for await (const chunk of req) {
        size += chunk.length;
        if (size > 4 * 1024 * 1024) {
          res.writeHead(413).end("too large");
          return;
        }
        chunks.push(chunk);
      }
      const text = Buffer.concat(chunks).toString("utf8");
      if (text.trim() === "") {
        res.writeHead(400, { "content-type": "text/plain; charset=utf-8" }).end("empty body");
        return;
      }
      // 文件名：时间戳 + 头部里的种子/进阶（人一眼能认出是哪一局）。
      const head = text.split(";")[0] ?? "";
      const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
      const safe = head.replace(/[^0-9a-zA-Z._-]/g, "_").slice(0, 40);
      const dir = joinPath(REPO, ".git", "replays");
      const name = `${stamp}_${safe}.rdr`;
      await mkdir(dir, { recursive: true });
      await writeFile(joinPath(dir, name), text, "utf8");
      res.writeHead(200, { "content-type": "application/json; charset=utf-8" });
      res.end(JSON.stringify({ path: joinPath(dir, name), name, bytes: Buffer.byteLength(text) }));
      return;
    }'''
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok serve.mjs")
