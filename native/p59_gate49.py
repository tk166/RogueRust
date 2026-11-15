# -*- coding: utf-8 -*-
"""§417：闸门 49（ui-archive）里断言「该用哪个」这一节存在且说清了两者的分工。

为什么放在这条闸门：它是**存档**的闸门，而「该用哪个」就是存档节头上那段解释；
两节各自只有一句定位，唯一的长解释在这里 —— 删掉它，界面就又只剩两个按钮。
"""

import io

PATH = "native/ui_archive_check.mjs"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''check(await ev(`Boolean(document.querySelector("[data-settings-archive]"))`), "设置面板里有存档区");'''
NEW = '''check(await ev(`Boolean(document.querySelector("[data-settings-archive]"))`), "设置面板里有存档区");
// §417：存档与回放的区别必须**在界面上**说清（玩家问过"这两个有什么区别"）。
const whichText = await ev(`((document.querySelector("[data-settings-which]") || {}).innerText || "")`);
check(whichText.includes("现在在哪"), "面板里说清「存档 = 现在在哪」", whichText.slice(0, 40));
check(whichText.includes("怎么走到这的"), "面板里说清「回放 = 怎么走到这的」", whichText.slice(0, 40));
check(
  whichText.includes("不含") || whichText.includes("内容指纹"),
  "面板里说清两者都不含什么（界面状态 / 内容本身）",
  whichText.slice(-40),
);
check(
  await ev(`Boolean(document.querySelector("[data-settings-archive] .settings-tag"))`),
  "存档节带「状态快照」标签",
);
const tagText = await ev(`((document.querySelector("[data-settings-archive] .settings-tag") || {}).textContent || "").trim()`);
check(tagText === "状态快照", "标签文案是「状态快照」", tagText);'''

assert src.count(OLD) == 1, f"锚点命中 {src.count(OLD)} 次"
src = src.replace(OLD, NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok ui_archive_check.mjs")
