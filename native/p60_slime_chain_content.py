# -*- coding: utf-8 -*-
"""§418：史莱姆分裂链 —— 内容侧。

玩家的原话：「史莱姆老大能够分裂，但是分裂出来的大史莱姆不分裂」。

实测（`native/p60_tmp_dump.py` 加的临时测试）：

    DUMP acid_slime_l#000000 hp=60/60 statuses=[]
    DUMP spike_slime_l#000000 hp=60/60 statuses=[]

根因不是"内容没写"，而是**内容写了但出生时不应用**：`Monsters[].StartingStatuses` 只在
**开战**时由 `build_session_at` 应用；战斗中"出生"走 `node.createCombatant`，它造的是
一个只有 id + 血量的**裸**战斗员。于是 Boss 分裂出来的 L 没有 `split_*_l`，再也不分裂。

本脚本做两件事：
1. `node.createCombatant` 多一个 `Statuses`（串列表）—— 内核在 exec.rs 里按它挂状态；
2. 内容把每个出生点的状态**写全**（与 `Monsters[].StartingStatuses` 一致，由闸门钉住），
   并补上 M → S 的那两级（`standard.split_spike_m` / `standard.split_acid_m`）。
"""

import io
import json
import collections

PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
raw = io.open(PATH, encoding="utf-8").read()
doc = json.loads(raw, object_pairs_hook=collections.OrderedDict)


def find_status(status_id):
    for status in doc["Statuses"]:
        if status["Id"] == status_id:
            return status
    raise SystemExit(f"没有 {status_id}")


def create_node(definition, health, statuses):
    return collections.OrderedDict([
        ("kind", "node.createCombatant"),
        ("value", collections.OrderedDict([
            ("DefinitionId", definition),
            ("TeamId", "enemy"),
            ("Health", health),
            ("Statuses", list(statuses)),
        ])),
    ])


def current_health_expr():
    return collections.OrderedDict([
        ("kind", "currentHealth"),
        ("value", collections.OrderedDict([
            ("Selector", collections.OrderedDict([
                ("kind", "sel.source"),
                ("value", collections.OrderedDict([
                    ("Cardinality", "ZeroOrOne"),
                    ("RequiredContextCapabilities", "Source"),
                ])),
            ])),
        ])),
    ])


def destroy_node():
    return collections.OrderedDict([
        ("kind", "node.destroyCombatant"),
        ("value", collections.OrderedDict([
            ("TargetSelector", collections.OrderedDict([
                ("kind", "sel.sourceIncludingDowned"),
                ("value", collections.OrderedDict([
                    ("Cardinality", "ZeroOrOne"),
                    ("RequiredContextCapabilities", "Source"),
                ])),
            ])),
        ])),
    ])


def half_health_guard():
    """currentHealth * 2 <= maxHealth —— 与 split_*_l 完全同形。"""
    sel = lambda kind: collections.OrderedDict([
        ("kind", kind),
        ("value", collections.OrderedDict([
            ("Selector", collections.OrderedDict([
                ("kind", "sel.source"),
                ("value", collections.OrderedDict([
                    ("Cardinality", "ZeroOrOne"),
                    ("RequiredContextCapabilities", "Source"),
                ])),
            ])),
        ])),
    ])
    return collections.OrderedDict([
        ("kind", "compare"),
        ("value", collections.OrderedDict([
            ("Op", "LessOrEqual"),
            ("Left", collections.OrderedDict([
                ("kind", "multiply"),
                ("value", collections.OrderedDict([
                    ("Left", sel("currentHealth")),
                    ("Right", collections.OrderedDict([
                        ("kind", "const"),
                        ("value", collections.OrderedDict([("Value", 2)])),
                    ])),
                ])),
            ])),
            ("Right", sel("maxHealth")),
        ])),
    ])


# ── 1. 两级新状态：M → 两只 S ────────────────────────────────────────────────
for parent, child, status_id, name in [
    ("spike", "spike_slime_s", "standard.split_spike_m", "Spike"),
    ("acid", "acid_slime_s", "standard.split_acid_m", "Acid"),
]:
    if any(s["Id"] == status_id for s in doc["Statuses"]):
        raise SystemExit(f"{status_id} 已存在")
    doc["Statuses"].append(collections.OrderedDict([
        ("Id", status_id),
        ("PackageId", "sts"),
        ("NameKey", "Split"),
        ("DescriptionKey",
         "When its HP is at or below 50%, it splits into 2 smaller Slimes with its current HP."),
        ("Polarity", "Buff"),
        ("UsesStacks", False),
        ("UsesDuration", False),
        ("UsesCharges", False),
        ("StackingBehavior", "MergeWithExistingInstance"),
        ("Tags", ["buff"]),
        ("PassiveModifiers", []),
        ("Triggers", [collections.OrderedDict([
            ("Event", "DamageTaken"),
            ("Program", collections.OrderedDict([
                ("Id", collections.OrderedDict([("Value", "(unnamed)")])),
                ("Root", collections.OrderedDict([
                    ("kind", "node.conditional"),
                    ("value", collections.OrderedDict([
                        ("Condition", half_health_guard()),
                        ("Then", collections.OrderedDict([
                            ("kind", "node.sequence"),
                            ("value", collections.OrderedDict([
                                ("Children", [
                                    create_node(child, current_health_expr(), []),
                                    create_node(child, current_health_expr(), []),
                                    destroy_node(),
                                ]),
                            ])),
                        ])),
                        ("Else", None),
                    ])),
                ])),
                ("MaxNodeDepth", 64),
                ("MaxProgramSteps", 1024),
            ])),
        ])]),
    ]))

# ── 2. M 史莱姆的 StartingStatuses 补上 split（内容声明 = 出生时该有的） ──────
for monster_id, status_id in [("spike_slime_m", "standard.split_spike_m"),
                              ("acid_slime_m", "standard.split_acid_m")]:
    monster = next(m for m in doc["Monsters"] if m["Id"] == monster_id)
    have = [s["StatusDefinitionId"]["value"] for s in monster["StartingStatuses"]]
    assert status_id not in have, f"{monster_id} 已经有 {status_id}"
    monster["StartingStatuses"].append(collections.OrderedDict([
        ("StatusDefinitionId", collections.OrderedDict([("value", status_id)])),
        ("Stacks", 1),
    ]))

# ── 3. 每个出生点把状态写全（= 该定义的 StartingStatuses） ───────────────────
def statuses_of(definition):
    monster = next(m for m in doc["Monsters"] if m["Id"] == definition)
    return [s["StatusDefinitionId"]["value"] for s in monster["StartingStatuses"]]


def add_statuses_to_creates(program):
    """把 program 里每个 createCombatant 补上 Statuses（= 该定义的 StartingStatuses）。"""
    changed = 0

    def walk(node):
        nonlocal changed
        if isinstance(node, dict):
            if node.get("kind") == "node.createCombatant":
                value = node["value"]
                definition = value["DefinitionId"]
                assert "Statuses" not in value, f"{definition} 已经有 Statuses"
                value["Statuses"] = statuses_of(definition)
                changed += 1
            for child in node.values():
                walk(child)
        elif isinstance(node, list):
            for child in node:
                walk(child)

    walk(program)
    return changed


SPLIT_STATUSES = ["standard.split", "standard.split_spike_l", "standard.split_acid_l"]
ACTIONS = ["slime_boss.split"]
total = 0
for status in doc["Statuses"]:
    if status["Id"] in SPLIT_STATUSES:
        for trigger in status["Triggers"]:
            total += add_statuses_to_creates(trigger["Program"])
for action in doc["EnemyActions"]:
    if action["Id"] in ACTIONS:
        total += add_statuses_to_creates(action["Program"])
print(f"createCombatant 补了 {total} 处 Statuses")
io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok 内容已写回")
