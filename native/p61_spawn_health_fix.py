# -*- coding: utf-8 -*-
"""§419：`node.createCombatant` 支持 `MaxHealth`，内容在每个出生点写全。

修的是"出生时上限 = 当前血"这个隐含约定：Boss 分裂出来的 L 是 `60/60`，而定义是 64 ——
半血阈值按 60 算（≤30）而不是 64（≤32），`hpMax` 也不再等于定义。

* 内核：`MaxHealth`（可选常量表达式）→ `Combatant::new(current, max)`；
  缺省仍是"上限 = 当前血"（保持旧内容可跑），但闸门要求每个出生点都写。
* 内容：每个 `createCombatant` 写 `MaxHealth = Monsters[def].MaxHealth`。
"""

import io
import json
import collections

# ── 1. 内核 ─────────────────────────────────────────────────────────────────
PATH = "kernel/rd-core/src/exec.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = """    // 生命：给了就求值，没给就用定义里的最大生命（`0` = 让 state 用默认）。
    let health = match node.node_field("Health")? {
        Some(expr) => {
            let context = ctx.expr_context();
            crate::expr::eval_int(expr, &context)?
        }
        None => 0,
    };
"""
NEW = """    // 生命：给了就求值，没给就用定义里的最大生命（`0` = 让 state 用默认）。
    let health = match node.node_field("Health")? {
        Some(expr) => {
            let context = ctx.expr_context();
            crate::expr::eval_int(expr, &context)?
        }
        None => 0,
    };
    // §419：**上限是定义的事实，不是"出生时那口血"**。以前 `Combatant::new(.., health, health)`
    // 把当前血同时当上限，于是 Boss 分裂出来的 L 是 `60/60`，而 `Monsters[spike_slime_l].MaxHealth`
    // 是 64 —— 半血分裂阈值按 60（≤30）而不是 64（≤32），`hpMax` 也不再等于定义。
    // 内容在出生点写 `MaxHealth`（闸门 `spawn_health` 要求它等于定义），缺省才回落到旧行为。
    let declared_max = match node.node_field("MaxHealth")? {
        Some(expr) => {
            let context = ctx.expr_context();
            crate::expr::eval_int(expr, &context)?
        }
        None => 0,
    };
"""
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

OLD2 = """    let max_health = if health > 0 { health } else { DEFAULT_SPLIT_HEALTH };
    let mut combatant =
        crate::state::Combatant::new(id, definition_id, team_id, max_health, max_health);"""
NEW2 = """    let max_health = if declared_max > 0 {
        declared_max
    } else if health > 0 {
        health
    } else {
        DEFAULT_SPLIT_HEALTH
    };
    // 当前血可以是**超过上限**的（StS 的分裂就是这样：孩子带着父体那一刻的血）。
    let current_health = if health > 0 { health } else { max_health };
    let mut combatant =
        crate::state::Combatant::new(id, definition_id, team_id, current_health, max_health);"""
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)

src = src.replace(
    "/// `TeamId`（可选字符串，缺省 `enemy`）、`Statuses`（可选条目列表，§418：出生时挂上的状态，\n/// 形状与遭遇记录的 `StartingStatuses` 相同：`{StatusDefinitionId, Stacks}`）。",
    "/// `TeamId`（可选字符串，缺省 `enemy`）、`Statuses`（可选条目列表，§418：出生时挂上的状态，\n/// 形状与遭遇记录的 `StartingStatuses` 相同：`{StatusDefinitionId, Stacks}`）、\n/// `MaxHealth`（可选常量，§419：上限取定义的值；当前血可以超过它）。")
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok exec.rs")

# ── 2. 内容 ─────────────────────────────────────────────────────────────────
PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
doc = json.loads(io.open(PATH, encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)
MONSTERS = {m["Id"]: m for m in doc["Monsters"]}

added = []


def walk(node):
    if isinstance(node, dict):
        if node.get("kind") == "node.createCombatant":
            value = node["value"]
            definition = value["DefinitionId"]
            want = MONSTERS[definition]["MaxHealth"]
            assert "MaxHealth" not in value, definition
            # 插在 `Health` 后面，读起来是"当前血 / 上限"一对。
            rebuilt = collections.OrderedDict()
            for key, item in value.items():
                rebuilt[key] = item
                if key == "Health":
                    rebuilt["MaxHealth"] = collections.OrderedDict([
                        ("kind", "const"),
                        ("value", collections.OrderedDict([("Value", want)])),
                    ])
            value.clear()
            value.update(rebuilt)
            added.append((definition, want))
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
print("加了 %d 处 MaxHealth：%s" % (len(added), sorted(set(added))))

io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok 内容已写回")
