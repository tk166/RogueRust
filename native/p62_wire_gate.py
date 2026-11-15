# -*- coding: utf-8 -*-
"""§420：把 ui-card-hit 接进验收（第 60 道）并让 impact.py 认领它。"""

import io

# ── 1. 验收脚本 ─────────────────────────────────────────────────────────────
PATH = "tools/acceptance.ps1"
src = io.open(PATH, encoding="utf-8").read()
assert src.count("/59]") == 59, src.count("/59]")
src = src.replace("/59]", "/60]")

ANCHOR = 'Write-Output "`n" + ("-" * 78)'
assert src.count(ANCHOR) == 1

GATE = (
    'Write-Output "`n[60/60] 手牌命中面（§420）：点在牌上就该选中这张牌（外缘也算）"\n'
    "# 玩家报的体验细节：「大部分时候单击就能选中，有时候需要连点两下」。\n"
    "# 根因是命中面与牌面**不同深**（z=1.2 vs FAN_Z≈0.5）且**不同形**（斜牌 vs 外接矩形）——\n"
    "# 外缘约 24px 是死区，越靠边的牌偏得越多。这条闸门把「三个点都选中它自己」钉住，\n"
    "# 并带负控（牌上方 40px 什么都不该选中）。探针只按下 + pointercancel，**不出牌**。\n"
    "$results += Invoke-Gate -Name 'ui-card-hit' -Exe 'C:\\Program Files\\nodejs\\node.exe' `\n"
    "  -ArgLine (Join-Path $ROOT 'native\\ui_card_hit_check.mjs') -Workdir $ROOT `\n"
    "  -MustMatch 'UI_CARD_HIT PASS points=\\d+' -TimeoutSec 300\n"
    "\n"
)
src = src.replace(ANCHOR, GATE + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok acceptance.ps1 (+1 gate, 59 -> 60)")

# ── 2. impact.py：新闸门必须被区域认领（--check 会强制这一点） ───────────────
PATH = "tools/impact.py"
src = io.open(PATH, encoding="utf-8").read()
pairs = [
    (
        '            "ui-cues", "ui-assets", "ui-assets-render",\n        ],',
        '            "ui-cues", "ui-assets", "ui-assets-render", "ui-card-hit",\n        ],',
    ),
    (
        '            "ui-curtain", "ui-save", "ui-distributable", "ui-replay", "ui-cardface",',
        '            "ui-curtain", "ui-save", "ui-distributable", "ui-replay", "ui-cardface",\n'
        '            "ui-card-hit",',
    ),
]
for old, new in pairs:
    assert src.count(old) == 1, old[:40]
    src = src.replace(old, new)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok impact.py")
