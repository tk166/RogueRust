# -*- coding: utf-8 -*-
"""§426 追加到 port-plan.md。"""

import io

SECTION = '''
## §426 回放脚本头带上**构建的 commit**（任意版本都能回测）

玩家提的：「回放直接加上 commit 信息，方便任意版本都能回测」。

### 426.1 做法：commit 走**清单**，不烧进 wasm

第一版我把 `git rev-parse` 塞进 `kernel/rd-wasm/build.rs`、用 `env!` 编进二进制 —— 立刻撞墙：
`web-package` 闸门要求 `web/rd_wasm.wasm` 与**重编逐字节相同**，而把 sha 编进二进制会让它
每次提交后都变（而且构建发生在提交之前，编进去的永远是**父**提交，还带 `-dirty`）。

所以改走清单：

| 环节 | 做什么 |
|---|---|
| `web-next/scripts/sync-wasm.mjs` | 把 `git rev-parse --short=9 HEAD`（脏工作区加 `-dirty`）写进 `public/wasm.json` 的 `commit` |
| `host.ts` | 装载时把清单里的 `commit` 记在 host 上（`buildCommit()`） |
| `RunStore.exportReplay` | 导出时把它拼到头部第 5 格：`RDR1,S,seed,asc,pin,commit`（`A` 头不动 —— 那一格是整份档案） |
| `run.rs` | **只负责容忍**：`S` 头 4 格（旧）与 5 格（新）都收；内容指纹不同时，报错里写出"这份脚本来自 <commit>" |

### 426.2 判据

* 闸门 51（`ui-replay`）：脚本头 `RDR1,S,7,0,pin,commit` 共 6 段，且 `commit == __run.buildCommit()`；
* 内核 `a_script_head_with_a_commit_is_accepted`：5 格头能回放，**4 格旧头也仍然能回放**
  （加判据不能把旧证据全废掉）；
* 设置面板顶部显示 `构建 <commit>`，玩家报障时不必再问"你玩的哪个版本"。

实测（页面导出）：

```
buildCommit: e6b70ab06-dirty
脚本头: RDR1,S,7,0,a9225673,e6b70ab06-dirty
```

### 426.3 还欠

* `-dirty` 表示"这份产物不是任何提交编出来的"——它仍然能回放，但**不能靠 `git checkout`
  复现**。要严格复现，请在干净工作区导出。
* 药水回放的那笔账（§425.5）仍在：`use_potion` 有记录了，但消耗时机还没对齐。

### 426.4 数字

闸门 **61**；内核 819 + 233 + 213；wasm 1,382,097 B；`coverage-matrix` 957 行 / 1267 条测试。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §426" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §426")
