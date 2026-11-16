# -*- coding: utf-8 -*-
"""§421 内容：按 wiki 收回「M 史莱姆分裂」。

wiki（`slaythespire.wiki.gg/wiki/Slimes`，两个独立来源一致）：
* **Spike Slime (M) / Acid Slime (M)**：模式表里**没有 Split**，Spike (M) 那段原文是
  "Identical to Spike Slime (L) but it **cannot Split**."
* **只有 (L)** 有 Split 之力：≤50% 时分裂成 **2 只 (M)**，血量取当前血。
* **Small Slimes** 不分裂。

§418 我按"L→M→S 三级链"实现，多给了 M 两级分裂 —— 那是错的（玩家报的就是这一条）。
这里把两条 `standard.split_*_m` 收回，并把所有出生点的 `Statuses` 重新对齐名册。
"""

import io
import json
import collections
import copy

PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
doc = json.loads(io.open(PATH, encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)

DROP = ("standard.split_spike_m", "standard.split_acid_m")

# ── 1. 删掉两条状态 ─────────────────────────────────────────────────────────
before = len(doc["Statuses"])
doc["Statuses"] = [s for s in doc["Statuses"] if s["Id"] not in DROP]
assert before - len(doc["Statuses"]) == 2, (before, len(doc["Statuses"]))

# ── 2. 名册里摘掉（M 不该有 Split） ─────────────────────────────────────────
for monster in doc["Monsters"]:
    kept = [s for s in monster.get("StartingStatuses") or []
            if s["StatusDefinitionId"]["value"] not in DROP]
    if len(kept) != len(monster.get("StartingStatuses") or []):
        monster["StartingStatuses"] = kept
        print("名册摘掉 split：", monster["Id"])

MONSTERS = {m["Id"]: m for m in doc["Monsters"]}

# ── 3. 每个出生点的 Statuses 重新对齐名册（[7c] 闸门要求逐字段相等） ────────
fixed = 0


def walk(node):
    global fixed
    if isinstance(node, dict):
        if node.get("kind") == "node.createCombatant":
            value = node["value"]
            want = copy.deepcopy(MONSTERS[value["DefinitionId"]].get("StartingStatuses") or [])
            if value.get("Statuses") != want:
                value["Statuses"] = want
                fixed += 1
        for child in node.values():
            walk(child)
    elif isinstance(node, list):
        for child in node:
            walk(child)


for status in doc["Statuses"]:
    for trigger in status.get("Triggers") or []:
        walk(trigger.get("Program"))
for action in doc["EnemyActions"]:
    walk(action.get("Program"))
print("出生点重新对齐：", fixed, "处")

io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok 内容已写回；状态数", len(doc["Statuses"]))
