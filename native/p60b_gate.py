# -*- coding: utf-8 -*-
"""§418 闸门（第二版）：逐字段比**条目**（id + 层数），不再只比 id。"""

import io

PATH = "native/sts_content_check.py"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''      `Monsters[DefinitionId].StartingStatuses` 的 id 列表；
    * 反过来，**有起始状态的怪**在出生点必须写（漏写 = 链在那一级断掉，玩家看不见）；
    * 名字里带 `split` 的状态必须真的能分裂到下一级（`Then` 里至少两个 `createCombatant`），
      否则"写着但不生效"。

    层数只支持 1（`createCombatant.Statuses` 是串列表）；内容里出生带层数的怪一个都没有 ——
    哪天有了，这条会先红（Stacks != 1 且出生点写了它）。
    """'''

NEW = '''      `Monsters[DefinitionId].StartingStatuses` 的**整份条目**（id **与层数**）；
    * 反过来，**有起始状态的怪**在出生点必须写（漏写 = 链在那一级断掉，玩家看不见）；
    * 名字里带 `split` 的状态必须真的能分裂到下一级（`Then` 里两个 `createCombatant`
      + 一个 `destroyCombatant`），否则"写着但不生效"。

    ⚠️ 第一版把 `Statuses` 写成**串列表**（只有 id），这条闸门当场抓到两件事：
    `spike_slime_m` 的 Metallicize 是 **3 层**（串列表只能给 1 层），以及"同一事实两种形状
    必然漂"。所以形状改成与 `StartingStatuses` 相同，比对也改成整份相等。
    """'''

assert src.count(OLD) == 1
src = src.replace(OLD, NEW)

OLD2 = '''    def starting_ids(definition):
        monster = monsters.get(definition)
        if monster is None:
            return None
        return [entry["StatusDefinitionId"]["value"]
                for entry in monster.get("StartingStatuses") or []]'''
NEW2 = '''    def starting_ids(definition):
        """整份条目（`{StatusDefinitionId, Stacks}`）—— **层数也是事实**。"""
        monster = monsters.get(definition)
        if monster is None:
            return None
        return list(monster.get("StartingStatuses") or [])'''
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)

OLD3 = '''                    got = list(value.get("Statuses") or [])
                    if sorted(got) != sorted(declared):
                        fail("spawn_status." + definition,
                             "%s: spawn says %r, `Monsters[].StartingStatuses` says %r"
                             % (where, got, declared))
                    if got:
                        seen.add(definition)
                    # 层数只有 1（串列表不带 Stacks）
                    for entry in monsters[definition].get("StartingStatuses") or []:
                        if int(entry.get("Stacks", 1)) != 1:
                            fail("spawn_status." + definition,
                                 "StartingStatuses has Stacks=%r; `createCombatant.Statuses` "
                                 "can only carry 1" % entry.get("Stacks"))'''
NEW3 = '''                    got = value.get("Statuses") or []
                    if got != declared:
                        fail("spawn_status." + definition,
                             "%s: spawn says %r, `Monsters[].StartingStatuses` says %r"
                             % (where, got, declared))
                    if got:
                        seen.add(definition)'''
assert src.count(OLD3) == 1
src = src.replace(OLD3, NEW3)

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok gate 2")
