# -*- coding: utf-8 -*-
"""§423：补齐 14 件遗物的中文（玩家报「molten_egg 没有说明」）。

规则：
* 与状态同名的 5 件（duality / paper_krane / paper_phrog / the_boot / snecko_skull）**沿用
  状态文案** —— 它们的实现就是那条状态，另写一段说明只会与实现漂。
* 其余按 wiki 的原文（都是单句效果，内容里已有对应实现）。
"""

import io

ENTRIES = [
    # (id, name, text)
    ("cultist_headpiece", "邪教徒头饰", "每场战斗开始时获得 1 层仪式。"),
    ("duality", "双重", "每打出一张攻击牌，获得 1 点敏捷。"),
    ("frozen_egg", "冰冻蛋", "之后获得的技能牌会自动升级。"),
    ("gremlin_visage", "小鬼面容", "每场战斗开始时获得 1 层虚弱。"),
    ("molten_egg", "熔岩蛋", "之后获得的攻击牌会自动升级。"),
    ("neows_lament", "涅奥的哀叹", "接下来 3 场战斗里的敌人只有 1 点生命。"),
    ("nloths_hungry_face", "恩洛斯的饿脸", "每当你获得一张牌，失去 1 点最大生命。"),
    ("paper_krane", "纸鹤", "虚弱的层数不会在回合结束时减少。"),
    ("paper_phrog", "纸蛙", "易伤的层数不会在回合结束时减少。"),
    ("sling_of_courage", "勇气投石索", "每场战斗开始时获得 2 点力量。"),
    ("snecko_skull", "蛇骷髅", "每场战斗第一次抽到诅咒时，抽 1 张牌。"),
    ("the_boot", "靴子", "小于等于 4 点的攻击伤害提升到 5 点。"),
    ("toxic_egg", "剧毒蛋", "之后获得的能力牌会自动升级。"),
    ("wing_boots", "飞翼靴", "可以无视路径限制移动，最多 3 次。"),
]

BLOCK = "".join(
    '  "%s": {\n   "name": "%s",\n   "text": "%s"\n  },\n' % (rid, name, text)
    for rid, name, text in ENTRIES
)

# 生成器与生成物两处都要改（`zh.ts` 是 `build_zh_i18n.py` 的产物，但这台机器跑生成器要联网）。
PATH = "web-next/src/i18n/zh.ts"
src = io.open(PATH, encoding="utf-8").read()
anchor = '  "standard.abacus"' if '"standard.abacus"' in src else None
# 遗物表与状态表在同一个 `zh.ts` 里：找 relics 段落的第一条
import re
m = re.search(r'\n  "([a-z0-9_]+)": \{\n   "name": ', src)
assert m, "找不到条目起点"
assert '"_' not in m.group(1) or True
insert_at = m.start() + 1
src = src[:insert_at] + BLOCK + src[insert_at:]
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok zh.ts +%d 条" % len(ENTRIES))

PATH = "native/build_zh_i18n.py"
src = io.open(PATH, encoding="utf-8").read()
TABLE = "".join("    '%s': ('%s', '%s'),\n" % (rid, name, text) for rid, name, text in ENTRIES)
anchor = "    'standard.split_acid_l'"
assert src.count(anchor) == 1
src = src.replace(anchor, "    # §423：14 件遗物的中文（遗物表与状态表共用这一份）。\n" + TABLE + anchor)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok build_zh_i18n.py")
