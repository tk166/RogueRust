# -*- coding: utf-8 -*-
"""§418 收尾：
1. `enc_lagavulin_awake` 是**声明过的变体**（唯一差别就是"没有 lagavulin_asleep"），
   我上一版把遭遇内联记录一律同步成名册 —— 把这条变体改坏了（内核测试当场红）。
2. `step_end_turn` 的跳数上限是 `plan.enemies.len() + 2` —— 那是**开局静态名单**
   （Boss 战 = 1 ⇒ 3 跳）。分裂到 4 只之后，一个回合需要 4 跳，于是"结束回合被拒绝"，
   整场卡死。上限要按**当前活着的敌人**算（它只是防死循环的护栏）。
"""

import io
import json
import collections

# ── 1. 内容：把变体改回去 ───────────────────────────────────────────────────
PATH = "tools/contentc/packages/sts/sts.roguedeck.json"
doc = json.loads(io.open(PATH, encoding="utf-8").read(),
                 object_pairs_hook=collections.OrderedDict)
fixed = 0
for encounter in doc["Encounters"]:
    if encounter["Id"]["Value"] != "enc_lagavulin_awake":
        continue
    for enemy in encounter["Enemies"]:
        if enemy["Id"] != "lagavulin":
            continue
        before = enemy["StartingStatuses"]
        assert any(s["StatusDefinitionId"]["value"] == "standard.lagavulin_asleep"
                   for s in before), before
        enemy["StartingStatuses"] = [
            s for s in before
            if s["StatusDefinitionId"]["value"] != "standard.lagavulin_asleep"
        ]
        fixed += 1
assert fixed == 1, fixed
io.open(PATH, "w", encoding="utf-8", newline="\n").write(
    json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
print("ok 变体改回")

# ── 2. 内核：跳数上限按当前活着的敌人 ────────────────────────────────────────
PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = """        self.exec(&[Step::EndOneTurn])?;
        // `plan.enemies.len() + 2` turns is the whole round plus the hero's own two hops; if the
        // seat is still not the hero after that, the turn order is not making progress and that
        // must be loud rather than a hang in the browser.
        let mut hops = 0usize;
        let limit = self.plan.enemies.len() + 2;"""

NEW = """        self.exec(&[Step::EndOneTurn])?;
        // One hop per **living** combatant, plus the hero's own two; if the seat is still not the
        // hero after that, the turn order is not making progress and that must be loud rather than
        // a hang in the browser.
        //
        // ⚠️ §418：以前这里是 `plan.enemies.len() + 2` —— 那是**开局静态名单**。Slime Boss 开战
        // 时名单只有 1 只 ⇒ 上限 3 跳；而 Boss 分裂成 2 只 L、L 再分裂成 2 只 M 之后，一个回合
        // 需要 4 跳以上，于是"结束回合"被**拒绝**、整场卡死（`every_boss_fight_stays_playable`
        // 在第 24 轮抓到）。护栏要按**现在活着的**人算，那才是"这个回合最多几跳"。
        let mut hops = 0usize;
        let limit = self
            .state
            .combatants()
            .iter()
            .filter(|unit| {
                unit.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
            })
            .count()
            + 2;"""

assert src.count(OLD) == 1, src.count(OLD)
src = src.replace(OLD, NEW)

# ── 3. 删掉两个临时测试 ────────────────────────────────────────────────────
start = src.index("    #[test]\n    fn tmp_boss_rounds() {")
end = src.index("    #[test]\n    fn every_boss_fight_stays_playable_including_summons() {")
assert start < end
src = src[:start] + src[end:]

io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok 跳数上限 + 删临时测试")
