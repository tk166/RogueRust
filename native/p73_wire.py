# -*- coding: utf-8 -*-
"""§427：把 ui-replay-file 接进验收（第 62 道）并让 impact.py 认领它。"""

import io

PATH = "tools/acceptance.ps1"
src = io.open(PATH, encoding="utf-8").read()
assert src.count("/61]") == 61, src.count("/61]")
src = src.replace("/61]", "/62]")

ANCHOR = 'Write-Output "`n" + ("-" * 78)'
assert src.count(ANCHOR) == 1
GATE = (
    'Write-Output "`n[62/62] 回放写文件（§427）：路径真实、内容与剪贴板逐字节相同、落在 .git/ 下"\n'
    "# 玩家的原话：回放加一个输出到被 gitignore 忽略的文件路径的按钮，以后直接给文件路径\n"
    "# 而不是复制粘贴（省上下文，也免掉人工转抄丢字符）。\n"
    "# 判据不是「代码里有那段 fetch」：点按钮之后结果行给出的路径上**真的有文件**，内容与剪贴板\n"
    "# 导出逐字节相同，路径在 .git/ 下（天生不被跟踪），且头部带构建的 commit（§426）。\n"
    "$results += Invoke-Gate -Name 'ui-replay-file' -Exe 'C:\\Program Files\\nodejs\\node.exe' `\n"
    "  -ArgLine (Join-Path $ROOT 'native\\ui_replay_file_check.mjs') -Workdir $ROOT `\n"
    "  -MustMatch 'UI_REPLAY_FILE PASS' -TimeoutSec 300\n"
    "\n"
)
src = src.replace(ANCHOR, GATE + ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok acceptance (+1 → 62)")

PATH = "tools/impact.py"
src = io.open(PATH, encoding="utf-8").read()
pairs = [
    (
        '            "ui-cues", "ui-assets", "ui-assets-render", "ui-card-hit",\n'
        '            "ui-readout-2",',
        '            "ui-cues", "ui-assets", "ui-assets-render", "ui-card-hit",\n'
        '            "ui-readout-2", "ui-replay-file",',
    ),
    (
        '            "ui-archive", "ui-save", "ui-wasm-fixtures", "ui-readout-2", "impact-check",',
        '            "ui-archive", "ui-save", "ui-wasm-fixtures", "ui-readout-2", "ui-replay-file",\n'
        '            "impact-check",',
    ),
]
for old, new in pairs:
    assert src.count(old) == 1, old[:50]
    src = src.replace(old, new)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok impact.py")
