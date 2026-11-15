# -*- coding: utf-8 -*-
"""把 impact-check 接进验收（第 59 道），并把进度标签的分母从 58 改成 59。"""

import io
import re

PATH = "tools/acceptance.ps1"
src = io.open(PATH, encoding="utf-8").read()

# 1. 分母 58 → 59（进度标签只是提示，但错的分母会让人以为少了/多了闸门）
before = src.count("/58]")
assert before == 58, before
src = src.replace("/58]", "/59]")

# 2. 新闸门：放在最后一道之后、汇总之前
ANCHOR = '''Write-Output "`n" + ("-" * 78)'''
assert src.count(ANCHOR) == 1
GATE = '''Write-Output "`n[59/59] 改动影响面（tools/impact.py）：生成物链条与闸门认领是否完整"
# 为什么这条闸门必须存在：§418 花掉的 2/3 时间是**改动的半径** —— 改一个内容字段，
# 连带要重跑 build_assets / coverage_matrix / zh.ts，还要重编 wasm、重跑 5 条 UI 闸门，
# 而这些边只记在人的脑子里。这张表把边写下来，并且**要求验收里的每道闸门都被某个区域认领**
# —— 新加一道闸门忘了登记，这里就红（否则表会像别的文档一样慢慢烂掉，而且烂得没有声音）。
$results += Invoke-Gate -Name 'impact-check' -Exe $PY `
  -ArgLine ((Join-Path $ROOT 'tools\\impact.py') + ' --check --selftest') -Workdir $ROOT `
  -MustMatch 'IMPACT SELFTEST PASS' -TimeoutSec 120

'''
src = src.replace(ANCHOR, GATE + ANCHOR)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok acceptance.ps1 (+1 gate, 58 → 59)")
