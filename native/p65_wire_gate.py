# -*- coding: utf-8 -*-
"""§422：把 ui-readout-2 接进验收（第 61 道），并让 impact.py 认领它。"""

import io

PATH = "tools/acceptance.ps1"
src = io.open(PATH, encoding="utf-8").read()
assert src.count("/60]") == 60, src.count("/60]")
src = src.replace("/60]", "/61]")

ANCHOR = 'Write-Output "`n" + ("-" * 78)'
assert src.count(ANCHOR) == 1
GATE = (
    'Write-Output "`n[61/61] 敌人格挡 + 遗物载体状态（§422）"\n'
    "# 玩家报的两条：① 看不到敌人的格挡数值，容易误判；② 与遗物同名的状态不该显示。\n"
    "# 两条都是「数据在、界面没画」的形状：内核一直有 block，`standard.akabeko` 之类是遗物挂点。\n"
    "# 判据：`?debug` 夹具把敌人格挡设成 7 ⇒ DOM 出现 `[data-enemy-block]` 且数字是 7，设回 0 ⇒ 消失；\n"
    "# 真战斗里 74 条「状态 id 去命名空间后与遗物同名」的 id 一个都不许出现，而尖刺/金属化照常显示。\n"
    "$results += Invoke-Gate -Name 'ui-readout-2' -Exe 'C:\\Program Files\\nodejs\\node.exe' `\n"
    "  -ArgLine (Join-Path $ROOT 'native\\ui_readout2_check.mjs') -Workdir $ROOT `\n"
    "  -MustMatch 'UI_READOUT_2 PASS' -TimeoutSec 300\n"
    "\n"
)
src = src.replace(ANCHOR, GATE + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok acceptance (+1 → 61)")

PATH = "tools/impact.py"
src = io.open(PATH, encoding="utf-8").read()
pairs = [
    (
        '            "ui-cues", "ui-assets", "ui-assets-render", "ui-card-hit",\n        ],',
        '            "ui-cues", "ui-assets", "ui-assets-render", "ui-card-hit",\n'
        '            "ui-readout-2",\n        ],',
    ),
    (
        '            "ui-card-hit",\n        ],\n    },\n    {\n        "id": "native-tools"',
        '            "ui-card-hit", "ui-readout-2",\n        ],\n    },\n    {\n        "id": "native-tools"',
    ),
]
for old, new in pairs:
    assert src.count(old) == 1, old[:50]
    src = src.replace(old, new)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok impact.py")
