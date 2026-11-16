# -*- coding: utf-8 -*-
"""§423 玩家报的两条（都是"数据在、界面没说"）：

3. `molten_egg` 没有说明 —— 遗物表里 14 件遗物在 `zh.ts` 里**一条都没有**（不是渲染坏了）。
   其中 5 件与状态同名（`duality` / `paper_krane` / `paper_phrog` / `the_boot` / `snecko_skull`），
   它们的实现就是那条状态 ⇒ 直接沿用状态的文案，避免"说明与实现不一致"。
4. 英雄身上多了一个"费用上限"状态 —— `standard.cap_cost_at` 是**卡牌「启蒙」的规则标记**
   （不是 StS 里的能力），显示成状态是噪音。给状态加 `Tags: ["hidden"]`，
   生成器把它并进 `HIDDEN_STATUSES`（与"遗物载体状态"同一张表），界面按表过滤。
"""

import io
import json
import collections

# ── 1. 内容：cap_cost_at 标记为 hidden ──────────────────────────────────────
PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
doc = json.loads(io.open(PATH, encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)
hit = 0
for status in doc["Statuses"]:
    if status["Id"] == "standard.cap_cost_at":
        tags = list(status.get("Tags") or [])
        assert "hidden" not in tags
        tags.append("hidden")
        status["Tags"] = tags
        hit += 1
assert hit == 1, hit
io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok cap_cost_at → hidden")

# ── 2. 生成器：HIDDEN_STATUSES = 遗物载体 ∪ 打了 hidden 标签的 ───────────────
PATH = "native/build_assets.py"
src = io.open(PATH, encoding="utf-8").read()
old = '''    carriers = sorted(
        status_id
        for status_id in badges["statuses"]
        if status_id.replace("standard.", "", 1) in badges["relics"]
    )'''
new = '''    # §423：**不该显示的状态** = 遗物载体（与遗物同名）+ 内容里打了 `hidden` 标签的
    # （例如 `standard.cap_cost_at` —— 它只是卡牌「启蒙」的规则标记，不是 StS 的能力）。
    hidden_tags = {
        status["Id"]
        for status in content.get("Statuses") or []
        if "hidden" in (status.get("Tags") or [])
    }
    carriers = sorted(
        {
            status_id
            for status_id in badges["statuses"]
            if status_id.replace("standard.", "", 1) in badges["relics"]
        }
        | hidden_tags
    )'''
assert src.count(old) == 1
src = src.replace(old, new)
src = src.replace(
    "'export const RELIC_CARRIER_STATUSES = ' + json.dumps(carriers, ensure_ascii=False) + ' as const;',",
    "'export const HIDDEN_STATUSES = ' + json.dumps(carriers, ensure_ascii=False) + ' as const;',",
)
src = src.replace(
    "'// §422：**与遗物同名的状态** —— 它们只是遗物效果的挂点（`standard.akabeko` 之类），',",
    "'// §422/§423：**不该显示的状态** —— 遗物载体（`standard.akabeko` 之类）与内容标了',\n"
    "        '// `hidden` 标签的规则标记（`standard.cap_cost_at`）。界面按这张表过滤；',",
)
src = src.replace(
    "'// 闸门 `ui-readout-2` 用它断言\"这张表非空（否则过滤是空转）且这些 id 一个都没显示\"。',",
    "'// 闸门 `ui-readout-2` 用它断言\"这张表非空（否则过滤是空转）且这些 id 一个都没显示\"。',",
)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok build_assets HIDDEN_STATUSES")
