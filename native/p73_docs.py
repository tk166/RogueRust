# -*- coding: utf-8 -*-
"""§427 追加到 port-plan.md。"""

import io

SECTION = '''
## §427 药水那笔账结清 + 回放**直接写文件**

两件玩家要的：把 §425.5 的缺口补完；回放能写到一个"给我路径就行"的文件。

### 427.1 药水回放：记录要记在**动作之后**

§425 里我给 `use_potion` 加了记录，但**记在动手之前**（`log_fight_step` 会把**调用那一刻**的
战斗哈希写进第 5 列）⇒ 记录里是"用药前"，回放比的是"用药后"，必然分叉：

```
第 6 步之后战斗不同（期望 7211fbda…，回放得到 a4cac138…）
```

修法：拆成 wrapper + `use_potion_impl`，**成功之后**再记（与 `play`/`end_turn` 同一语义）。

紧接着又冒出第二处：`grant_potion` 用的是另一条 `log`（哈希靠**下一条**记录懒上戳），
而它的下一条正是"喝药水"（记在用药之后）⇒ grant 的哈希把喝药水也算进去了：

```
第 5 步之后局面不同（期望 b6914726…，回放得到 b39bf967…）
```

修法：`grant_potion` / `grant_relic` 成功之后**立刻 `stamp()`**。两处都修完，
`a_run_with_a_card_question_can_be_exported_and_replayed` 的断言从"记录都在"
**升级成"0 分叉"** —— 这条闸门现在真的在测回放正确性。

### 427.2 回放写文件（省上下文）

玩家：「回放添加一个输出到被 gitignore 忽略的文件路径的按钮，以后直接给文件路径而不是
复制粘贴就可以省上下文了」。

* 共享实现 `web/replay_sink.mjs`：`POST /__replay` → 写 `<repo>/.git/replays/<时间戳>_<头部>.rdr`。
  两个调用方都挂它：玩家的 `web-next/scripts/serve.mjs` 与闸门的 `web/cdp.mjs`
  （**同一份实现**，否则闸门测的不是玩家跑的那条路）。
* 落 `.git/` 的理由：它天生不被跟踪 —— 不用改 `.gitignore`，也不会出现在 `git status` 里。
* 安全边界：只接受 `POST`、只写这一个目录、正文上限 4 MiB。
* 界面：「导出回放（到文件）」按钮；静态托管没有这个端点时**说清原因**并退回剪贴板。
* 文件名带头部（含 §426 的 commit），一眼能认出是哪一版哪一局：

```
.git/replays/2026-11-17T03-52-21_RDR1_S_7_0_a9225673_19de55780-dirty.rdr
```

### 427.3 顺手修的一个"静默降级"

`sync-wasm.mjs` 里 `execFileSync("git", …)` 在**验收链的剥空 PATH** 里找不到 git，于是
`commit` 被写成 `unknown`（页面与闸门两边都是 unknown，看起来"一致"，其实这一格什么都没记）。
现在按"PATH → 常见安装位置"逐个试，读不到时**打印警告**（不再是静默）。

### 427.4 判据

* 闸门 62（`ui-replay-file`）：点按钮后结果行给出的路径上**真的有文件**，内容与"导出到剪贴板"
  **逐字节相同**，路径在 `.git/` 下，头部带 commit；
* 闸门 51（`ui-replay`）：脚本头 6 段且 commit == `__run.buildCommit()`；
* 内核：`a_run_with_a_card_question_can_be_exported_and_replayed`（**0 分叉**）、
  `a_script_head_with_a_commit_is_accepted`（5 格与 4 格都收）。

### 427.5 数字

闸门 **62**；内核 819 + 233 + 213；wasm 1,382,697 B；`coverage-matrix` 957 行。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §427" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §427")
