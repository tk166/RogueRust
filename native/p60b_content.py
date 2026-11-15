# -*- coding: utf-8 -*-
"""§418 内容（第二版）：`Statuses` 用**与 `StartingStatuses` 同形**的条目列表。

第一版用"串列表"（只有 id），闸门立刻抓到两条真实后果：
  * `spike_slime_m` 的 Metallicize 是 3 层，串列表只能给 1 层；
  * 出生点的状态与 `Monsters[].StartingStatuses` 是**同一个事实的两种写法** —— 只要形状不同，
    就一定漂。
所以改成 `[{"StatusDefinitionId": {...}, "Stacks": n}, …]`：与遭遇记录里的那份**一模一样**，
闸门可以逐字段比。
"""

import io
import json
import collections
import copy

PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
doc = json.loads(io.open(PATH, encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)

# ── 0. 从原始文档重来（第一版写过串列表） ────────────────────────────────────
doc = json.loads(io.open(".git/content_before.json", encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)

MONSTERS = {m["Id"]: m for m in doc["Monsters"]}


def status_entries(definition):
    """该定义的出生状态（深拷贝，避免共享引用）。"""
    return copy.deepcopy(MONSTERS[definition].get("StartingStatuses") or [])


def create_node(definition, health):
    return collections.OrderedDict([
        ("kind", "node.createCombatant"),
        ("value", collections.OrderedDict([
            ("DefinitionId", definition),
            ("TeamId", "enemy"),
            ("Health", health),
            ("Statuses", status_entries(definition)),
        ])),
    ])


def sel(kind):
    return collections.OrderedDict([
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


def current_health():
    return sel("currentHealth")


def half_health_guard():
    return collections.OrderedDict([
        ("kind", "compare"),
        ("value", collections.OrderedDict([
            ("Op", "LessOrEqual"),
            ("Left", collections.OrderedDict([
                ("kind", "multiply"),
                ("value", collections.OrderedDict([
                    ("Left", current_health()),
                    ("Right", collections.OrderedDict([
                        ("kind", "const"),
                        ("value", collections.OrderedDict([("Value", 2)])),
                    ])),
                ])),
            ])),
            ("Right", sel("maxHealth")),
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


# ── 1. 两级新状态：M → 两只 S（模板照抄 split_*_l） ──────────────────────────
for child, status_id in [("spike_slime_s", "standard.split_spike_m"),
                         ("acid_slime_s", "standard.split_acid_m")]:
    assert not any(s["Id"] == status_id for s in doc["Statuses"]), status_id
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
                                    create_node(child, current_health()),
                                    create_node(child, current_health()),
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

# ── 2. M 史莱姆的 StartingStatuses 补上 split ────────────────────────────────
for monster_id, status_id in [("spike_slime_m", "standard.split_spike_m"),
                              ("acid_slime_m", "standard.split_acid_m")]:
    entries = MONSTERS[monster_id]["StartingStatuses"]
    assert all(e["StatusDefinitionId"]["value"] != status_id for e in entries)
    entries.append(collections.OrderedDict([
        ("StatusDefinitionId", collections.OrderedDict([("value", status_id)])),
        ("Stacks", 1),
    ]))

# ── 3. 每个出生点：`Statuses` = 该定义的 StartingStatuses（整份） ────────────
patched = []


def add_statuses(node):
    if isinstance(node, dict):
        if node.get("kind") == "node.createCombatant":
            value = node["value"]
            definition = value["DefinitionId"]
            if definition not in MONSTERS:
                raise SystemExit(f"出生了不存在的定义 {definition}")
            want = status_entries(definition)
            if "Statuses" in value:
                assert value["Statuses"] == want, definition
            else:
                value["Statuses"] = want
                patched.append(definition)
        for child in node.values():
            add_statuses(child)
    elif isinstance(node, list):
        for child in node:
            add_statuses(child)


for status in doc["Statuses"]:
    for trigger in status.get("Triggers") or []:
        add_statuses(trigger.get("Program"))
for action in doc["EnemyActions"]:
    add_statuses(action.get("Program"))
print(f"createCombatant 补了 {len(patched)} 处：{sorted(set(patched))}")

# ── 4. 遭遇记录里的内联敌人 = 名册（既有闸门 `encounter.<id>/<mid>` 要求逐字段相等） ──
synced = 0
# ⚠️ `enc_lagavulin_awake` 这类**声明过的变体**故意与名册不同（唯一差别就是"没有 asleep"），
# 一律同步会把它改坏 —— 内核的 `the_ambush_lagavulin_starts_awake_with_siphon_soul` 当场红。
VARIANTS = {"enc_lagavulin_awake"}
for encounter in doc["Encounters"]:
    if encounter["Id"]["Value"] in VARIANTS:
        continue
    for enemy in encounter.get("Enemies") or []:
        records = enemy.get("Candidates") or [enemy]
        for record in records:
            definition = record["Id"]
            want = copy.deepcopy(MONSTERS[definition].get("StartingStatuses") or [])
            if record.get("StartingStatuses") != want:
                record["StartingStatuses"] = want
                synced += 1
print(f"遭遇内联记录同步了 {synced} 条")

io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok 内容已写回")
