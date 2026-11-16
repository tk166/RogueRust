# -*- coding: utf-8 -*-
"""§421 闸门侧：内容检查里的 INV 表跟着收回两条状态，并**加一条 wiki 约束**。

新约束（这才是防回归的那一条）：**只有 (L) 史莱姆可以带 split 状态**。
wiki 原文（`slaythespire.wiki.gg/wiki/Slimes`）：Spike Slime (M) 是
"Identical to Spike Slime (L) but it **cannot Split**."；Small 也不分裂。
"""

import io

PATH = "native/sts_content_check.py"
src = io.open(PATH, encoding="utf-8").read()

# ── 1. 数量：151 → 149 ─────────────────────────────────────────────────────
src = src.replace(
    '    # §418: +2 (`standard.split_spike_m` / `standard.split_acid_m` —— 史莱姆链的第三级)。\n'
    '    "statuses": 151,',
    '    # §421: -2（`standard.split_*_m` 收回 —— wiki 明写 (M) **cannot Split**）。\n'
    '    "statuses": 149,',
)

# ── 2. INV_STATUSES 里的两条 ────────────────────────────────────────────────
src = src.replace(
    '    # §418：同一条机制的第三级（M 史莱姆 → 两只 S）。行为同样只在触发器里。\n'
    '    "standard.split_spike_m": [],\n'
    '    "standard.split_acid_m": [],\n',
    "",
)

# ── 3. 触发器分类里的大元组与 expected 表 ──────────────────────────────────
src = src.replace(
    '                     # §418：M 史莱姆的两条（链的第三级，出生时由 `createCombatant.Statuses` 挂上）。\n'
    '                     "standard.split_spike_m", "standard.split_acid_m",\n',
    "",
)
src = src.replace(
    '                        # §418：M 史莱姆的同一机制（两级，否则链在第二级断掉）。\n'
    '                        "standard.split_spike_m": ["DamageTaken"],\n'
    '                        "standard.split_acid_m": ["DamageTaken"],\n',
    "",
)

# ── 4. 新闸门：只有 L 可以带 split ─────────────────────────────────────────
ANCHOR = "def check_spawn_rolls(doc):"
assert src.count(ANCHOR) == 1
CHECK = '''def check_slime_split_is_only_on_large(doc):
    """§421：**只有 (L) 史莱姆带 Split** —— wiki 的硬事实。

    `slaythespire.wiki.gg/wiki/Slimes`：Spike Slime (M) 那段原文是
    *"Identical to Spike Slime (L) but it cannot Split."*；Small Slimes 也没有 Split 之力。
    只有 (L) 在 ≤50% 时分裂成 **2 只 (M)**（血量取当前血），Boss 在 ≤50% 时分裂成
    1 只 Acid (L) + 1 只 Spike (L)。

    为什么单独一条闸门：§418 我按"L→M→S 三级链"实现，多给了 M 两级分裂 —— 玩家一眼就看出来
    （"非boss战里的大史莱姆是不会分裂的"）。**"同一机制往下多推一级"是这里最容易犯的错**，
    而它看起来完全合理，只有拿 wiki 对才知道错。
    """
    print("[7d] slime split is only on (L) (wiki)")
    allowed = {
        "spike_slime_l": {"standard.split_spike_l"},
        "acid_slime_l": {"standard.split_acid_l"},
        # Boss 用的是**动作**（`slime_boss.split`），不是起始状态 —— 这里不列。
        "slime_boss": set(),
        "spike_slime_m": set(),
        "acid_slime_m": set(),
        "spike_slime_s": set(),
        "acid_slime_s": set(),
    }
    seen = set()
    for monster in doc.get("Monsters") or []:
        if monster["Id"] not in allowed:
            continue
        seen.add(monster["Id"])
        got = {entry["StatusDefinitionId"]["value"]
               for entry in monster.get("StartingStatuses") or []
               if "split" in entry["StatusDefinitionId"]["value"]}
        if got != allowed[monster["Id"]]:
            fail("slime_split." + monster["Id"],
                 "起始状态里的 split 是 %s，wiki 只允许 %s"
                 % (sorted(got), sorted(allowed[monster["Id"]])))
    missing = sorted(set(allowed) - seen)
    if missing:
        fail("slime_split", "名册里缺了这些史莱姆：%s" % missing)
    ok("slime split", "只有 (L) 带 split（(M) 按 wiki cannot Split）")


'''
src = src.replace(ANCHOR, CHECK + ANCHOR)
CALL = "    check_spawn_rolls(doc)"
assert src.count(CALL) == 1
src = src.replace(CALL, CALL + "\n    check_slime_split_is_only_on_large(doc)")

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok sts_content_check.py")
