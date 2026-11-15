# -*- coding: utf-8 -*-
"""§418 闸门：出生点的 `Statuses` 必须等于该定义的 `Monsters[].StartingStatuses`。

为什么需要：状态表现在有**两个**入口 —— 开战时（遭遇记录里的 `StartingStatuses`）与
出生时（`node.createCombatant.Statuses`）。两处认识同一个事实就一定漂，所以让机器比。
"""

import io

PATH = "native/sts_content_check.py"
src = io.open(PATH, encoding="utf-8").read()

CHECK = '''
def check_spawn_statuses(doc):
    """§418：**出生时**的状态必须等于该定义声明的 `StartingStatuses`。

    玩家的 bug：「史莱姆老大能分裂，但分裂出来的大史莱姆不分裂」。根因是 `node.createCombatant`
    造的是裸战斗员 —— 内容写着 `Monsters[].StartingStatuses`，而只有**开战**那条路会应用它。
    现在节点自己带 `Statuses`，于是同一个事实有了两个写法；这条闸门就是让它们不许漂：

    * 每个 `node.createCombatant` 的 `Statuses`（按 id 排序）必须等于
      `Monsters[DefinitionId].StartingStatuses` 的 id 列表；
    * 反过来，**有起始状态的怪**在出生点必须写（漏写 = 链在那一级断掉，玩家看不见）；
    * 名字里带 `split` 的状态必须真的能分裂到下一级（`Then` 里至少两个 `createCombatant`），
      否则"写着但不生效"。

    层数只支持 1（`createCombatant.Statuses` 是串列表）；内容里出生带层数的怪一个都没有 ——
    哪天有了，这条会先红（Stacks != 1 且出生点写了它）。
    """
    print("[7c] spawn statuses (port-stage/§418)")
    monsters = {m["Id"]: m for m in doc.get("Monsters") or []}
    if not monsters:
        fail("spawn_status", "the document has no `Monsters` table")
        return

    def starting_ids(definition):
        """整份条目（`{StatusDefinitionId, Stacks}`），不是只有 id —— 层数也是事实。"""
        monster = monsters.get(definition)
        if monster is None:
            return None
        return list(monster.get("StartingStatuses") or [])

    def walk(node, where, seen):
        if isinstance(node, dict):
            if node.get("kind") == "node.createCombatant":
                value = node["value"]
                definition = value["DefinitionId"]
                declared = starting_ids(definition)
                if declared is None:
                    fail("spawn_status." + definition,
                         "`%s` is spawned but is not in `Monsters`" % definition)
                else:
                    got = value.get("Statuses") or []
                    if got != declared:
                        fail("spawn_status." + definition,
                             "%s: spawn says %r, `Monsters[].StartingStatuses` says %r"
                             % (where, got, declared))
                    if got:
                        seen.add(definition)
            for child in node.values():
                walk(child, where, seen)
        elif isinstance(node, list):
            for child in node:
                walk(child, where, seen)

    seen = set()
    for status in doc.get("Statuses") or []:
        for trigger in status.get("Triggers") or []:
            walk(trigger.get("Program"), status["Id"], seen)
    for action in doc.get("EnemyActions") or []:
        walk(action.get("Program"), action["Id"], seen)

    # 反向：`split` 状态必须真的分裂到下一级（两个 createCombatant + 一个 destroyCombatant）。
    for status in doc.get("Statuses") or []:
        if "split" not in status["Id"]:
            continue
        for trigger in status.get("Triggers") or []:
            root = trigger.get("Program", {}).get("Root", {})
            text = repr(root)
            creates = text.count("node.createCombatant")
            destroys = text.count("node.destroyCombatant")
            if creates != 2 or destroys != 1:
                fail("spawn_status." + status["Id"],
                     "a split must create 2 and destroy 1 (got %d creates, %d destroys)"
                     % (creates, destroys))

    ok("spawn statuses", "%d definitions born with statuses" % len(seen))


'''

ANCHOR = "def check_spawn_rolls(doc):"
assert src.count(ANCHOR) == 1
src = src.replace(ANCHOR, CHECK.lstrip("\n") + ANCHOR)

CALL_ANCHOR = "    check_spawn_rolls(doc)"
assert src.count(CALL_ANCHOR) == 1, src.count(CALL_ANCHOR)
src = src.replace(CALL_ANCHOR, CALL_ANCHOR + "\n    check_spawn_statuses(doc)")

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok sts_content_check.py")
