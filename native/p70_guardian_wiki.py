# -*- coding: utf-8 -*-
"""§424 按 wiki 修 The Guardian（玩家报"下一回合出现不该有的厚盾、打不过"）。

wiki 原文（`slaythespire.wiki.gg/wiki/The_Guardian`）：

* **Mode Shift**：*After losing X HP, gains **20 Block** and changes current Intent to Defensive Mode.*
  X = 30（A9 35 / A19 40）。
* **Defensive Mode**（招式）：*Gains 3 **Sharp Hide*** —— **不给格挡**。
* **Twin Slam**：*Deals 8×2. **Loses Sharp Hide. Gains 30 Block.***
* **Whirlwind**：*Deals 5×4. Loses Sharp Hide. Gains 30（A9 35 / A19 40）Block，
  increased by 10 for each time Mode Shift triggered this combat.*

我们的错误：把那 20 格挡写进了 `defensive_mode`（它**自己回合**才加）⇒ 盾晚一回合糊在玩家脸上；
Twin Slam / Whirlwind 又少了"丢尖刺外壳 + 30 格挡"。
"""

import io
import json
import collections

PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
doc = json.loads(io.open(PATH, encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)


def self_sel():
    return collections.OrderedDict([
        ("kind", "sel.source"),
        ("value", collections.OrderedDict([
            ("Cardinality", "ZeroOrOne"),
            ("RequiredContextCapabilities", "Source"),
        ])),
    ])


def counter(key):
    return collections.OrderedDict([
        ("kind", "combatantCounter"),
        ("value", collections.OrderedDict([
            ("Selector", self_sel()),
            ("CounterId", key),
        ])),
    ])


def const(value):
    return collections.OrderedDict([
        ("kind", "const"),
        ("value", collections.OrderedDict([("Value", value)])),
    ])


def set_counter(key, amount, relative):
    return collections.OrderedDict([
        ("kind", "node.setCombatantCounter"),
        ("value", collections.OrderedDict([
            ("TargetSelector", self_sel()),
            ("CounterId", collections.OrderedDict([("value", key)])),
            ("Amount", amount),
            ("Relative", relative),
            ("ResultKey", None),
        ])),
    ])


def gain_block(amount):
    return collections.OrderedDict([
        ("kind", "node.gainBlock"),
        ("value", collections.OrderedDict([
            ("TargetSelector", self_sel()),
            ("Amount", amount),
            ("ResultKey", None),
        ])),
    ])


def compare_le(left, right):
    return collections.OrderedDict([
        ("kind", "compare"),
        ("value", collections.OrderedDict([
            ("Op", "LessOrEqual"),
            ("Left", left),
            ("Right", right),
        ])),
    ])


def equal(left, right):
    return collections.OrderedDict([
        ("kind", "compare"),
        ("value", collections.OrderedDict([
            ("Op", "Equal"),
            ("Left", left),
            ("Right", right),
        ])),
    ])


def conditional(condition, then_children):
    return collections.OrderedDict([
        ("kind", "node.conditional"),
        ("value", collections.OrderedDict([
            ("Condition", condition),
            ("Then", collections.OrderedDict([
                ("kind", "node.sequence"),
                ("value", collections.OrderedDict([("Children", then_children)])),
            ])),
            ("Else", None),
            ("ResultKey", None),
        ])),
    ])


def sequence(children):
    return collections.OrderedDict([
        ("kind", "node.sequence"),
        ("value", collections.OrderedDict([("Children", children)])),
    ])


def wrap(root):
    return collections.OrderedDict([
        ("Id", collections.OrderedDict([("Value", "(unnamed)")])),
        ("Root", root),
        ("MaxNodeDepth", 64),
        ("MaxProgramSteps", 1024),
    ])


# ── 1. Mode Shift：**触发的那一刻**就 +20 格挡（英雄回合内），每次转换只给一次 ──
for status in doc["Statuses"]:
    if status["Id"] != "standard.mode_shift":
        continue
    assert [t["Event"] for t in status["Triggers"]] == ["DamageTaken", "TurnEnded"]
    # trigger[0]：先扣预算，再判断"刚跨过 0"⇒ 给 20 格挡（用 shift_paid 防重复）
    pay = conditional(
        compare_le(counter("mode_shift_budget"), const(0)),
        [
            conditional(
                equal(counter("shift_paid"), const(0)),
                [
                    gain_block(const(20)),
                    set_counter("shift_paid", const(1), False),
                ],
            )
        ],
    )
    status["Triggers"][0]["Program"] = wrap(
        sequence([
            set_counter(
                "mode_shift_budget",
                collections.OrderedDict([
                    ("kind", "subtract"),
                    ("value", collections.OrderedDict([
                        ("Left", const(0)),
                        ("Right", collections.OrderedDict([
                            ("kind", "eventAmount"),
                            ("value", collections.OrderedDict()),
                        ])),
                    ])),
                ]),
                True,
            ),
            pay,
        ])
    )
    # trigger[1]：回合结束重置预算，同时清掉"这次已付过格挡"的标记
    status["Triggers"][1]["Program"] = wrap(
        sequence([
            set_counter("mode_shift_budget", const(30), False),
            set_counter("shift_paid", const(0), False),
        ])
    )
    print("ok mode_shift：触发即 +20 格挡")

# ── 2. Defensive Mode：只给 Sharp Hide 3，**不给格挡** ──────────────────────
for action in doc["EnemyActions"]:
    if action["Id"] == "the_guardian.defensive_mode":
        children = action["Program"]["Root"]["value"]["Children"]
        before = len(children)
        action["Program"]["Root"]["value"]["Children"] = [
            child for child in children if child.get("kind") != "node.gainBlock"
        ]
        assert len(action["Program"]["Root"]["value"]["Children"]) == before - 1, "没找到那 20 格挡"
        print("ok defensive_mode：去掉 20 格挡（只留 Sharp Hide 3）")

    # ── 3. Twin Slam：8×2 + 丢尖刺外壳 + **30 格挡** ────────────────────────
    if action["Id"] == "the_guardian.twin_slam":
        children = action["Program"]["Root"]["value"]["Children"]
        if not any(c.get("kind") == "node.gainBlock" for c in children):
            children.append(gain_block(const(30)))
            print("ok twin_slam：+30 格挡")

    # ── 4. Whirlwind：5×4 + 丢尖刺外壳 + 30 格挡（每次 Mode Shift +10） ─────
    if action["Id"] == "the_guardian.whirlwind":
        children = action["Program"]["Root"]["value"]["Children"]
        if not any(c.get("kind") == "node.gainBlock" for c in children):
            # 30 + 10 × 已转换次数：`mode_shift_count` 由 defensive_mode 递增。
            children.append(
                gain_block(collections.OrderedDict([
                    ("kind", "add"),
                    ("value", collections.OrderedDict([
                        ("Left", const(30)),
                        ("Right", collections.OrderedDict([
                            ("kind", "multiply"),
                            ("value", collections.OrderedDict([
                                ("Left", counter("mode_shift_count")),
                                ("Right", const(10)),
                            ])),
                        ])),
                    ])),
                ]))
            )
            print("ok whirlwind：+30(+10×转换次数) 格挡")

io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok 写回")
