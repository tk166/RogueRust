# -*- coding: utf-8 -*-
"""§419 闸门（先红后绿）：出生点的**血量上限**必须等于该定义的血量上限。

今天的形状：`node.createCombatant` 只给 `Health`（当前血），内核把它**同时**当上限
（`Combatant::new(.., health, health)`）。于是 Boss 分裂出来的 L 是 `60/60`，而
`Monsters[spike_slime_l].MaxHealth` 是 **64** —— 半血阈值按 60 算（≤30）而不是 64（≤32），
而且 `hpMax` 这个字段从此不再等于定义。

这条闸门先只**问**，不改行为：
  * 每个出生点必须有 `MaxHealth`，且**等于** `Monsters[DefinitionId].MaxHealth`；
  * `Health` 是常量时不许超过 `MaxHealth`（常量超过上限只能是写错）；
  * `Health` 是表达式（分裂用 `currentHealth`）时，`MaxHealth` 必填 —— 否则上限就是
    "父体当时的血"，与定义无关。
"""

import io

PATH = "native/sts_content_check.py"
src = io.open(PATH, encoding="utf-8").read()

OLD = '''                    got = value.get("Statuses") or []
                    if got != declared:
                        fail("spawn_status." + definition,
                             "%s: spawn says %r, `Monsters[].StartingStatuses` says %r"
                             % (where, got, declared))
                    if got:
                        seen.add(definition)'''

NEW = '''                    got = value.get("Statuses") or []
                    if got != declared:
                        fail("spawn_status." + definition,
                             "%s: spawn says %r, `Monsters[].StartingStatuses` says %r"
                             % (where, got, declared))
                    if got:
                        seen.add(definition)
                    # §419：**血量上限**也是"这个定义的事实"。
                    declared_max = monsters[definition].get("MaxHealth")
                    node_max = value.get("MaxHealth")
                    if node_max is None:
                        fail("spawn_health." + definition,
                             "%s: `createCombatant` has no `MaxHealth` -- the kernel would use "
                             "the spawn's **current** HP as the max (definition says %r)"
                             % (where, declared_max))
                    else:
                        kind = (node_max or {}).get("kind")
                        if kind != "const":
                            fail("spawn_health." + definition,
                                 "%s: `MaxHealth` must be a constant (got kind %r)"
                                 % (where, kind))
                        else:
                            amount = (((node_max.get("value") or {}).get("value") or {})
                                      .get("Value"))
                            if amount != declared_max:
                                fail("spawn_health." + definition,
                                     "%s: `MaxHealth` %r != `Monsters[].MaxHealth` %r"
                                     % (where, amount, declared_max))
                    health = value.get("Health") or {}
                    if health.get("kind") == "const":
                        amount = ((health.get("value") or {}).get("value") or {}).get("Value")
                        if isinstance(amount, int) and isinstance(declared_max, int):
                            if amount > declared_max:
                                fail("spawn_health." + definition,
                                     "%s: spawns at %d HP, above the definition's max %d"
                                     % (where, amount, declared_max))
                    elif health.get("kind") != "currentHealth":
                        fail("spawn_health." + definition,
                             "%s: unknown `Health` kind %r (expected `const` or `currentHealth`)"
                             % (where, health.get("kind")))
                    if (monsters[definition].get("MaxHealthAsc") or []):
                        # 有升档上限的怪：出生点只能写基础值，A7+ 会差几滴 —— 记下来，不假装没有。
                        print("  note %s: `MaxHealthAsc` exists; a spawned one uses the base %r"
                              % (definition, declared_max))'''

assert src.count(OLD) == 1
src = src.replace(OLD, NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok gate (expect red)")
