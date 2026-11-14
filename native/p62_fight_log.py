"""§416：**战斗内的每一步也进回放脚本**（"没有战斗中存档"那个缺口的正解）。

## 为什么

`native/replay_save.mjs` 能回放**运行层**的动作，但一场战斗在脚本里只有两条记录：
`fight_begin`（带战斗 `hash_full`）与 `fight_end`。**战斗里打的每一张牌都不在脚本里。**
于是"战斗内的 bug"（比如玩家报的"头槌没伤害、下一张牌把敌人打死"）我无法复现 ——
只能靠"重建同样的遭遇 + 同样的牌"去猜，而猜不出手牌顺序。

玩家说得对：**根本没有战斗中存档这回事**，我却在两次回复里拿它当挡箭牌。

## 修法（最小闭环）

1. 两个新记录种类：`play`（`a` = 手牌槽、`b` = 目标槽）与 `end_turn`；
2. `rd_env_step` 成功之后写一条，第 5 列放**战斗**的 `hash_full`（与 `fight_begin` 同一格语义）；
3. 回放驱动认得这两条：按 `(手牌槽, 目标槽)` 在**当前**动作表里找回那条动作再 step，
   然后比对第 5 列的战斗哈希 —— 分叉就报"第 N 步之后战斗不同"；
4. 一条测试：真打一场 → 导出脚本 → 回放 ⇒ 0 分叉；把某一步的手牌槽改掉 ⇒ 必须分叉。

⚠️ 旧脚本（只有 `fight_begin`/`fight_end`）**不受影响**：新种类只在"有战斗内动作"时出现，
`rec_kind_from_name` 也认不出它们 ⇒ 旧脚本的行为逐字不变。
"""

import io

# ── 1. run.rs：两个新种类 + 名字表 + 写入函数 ──────────────────────────────
PATH = 'kernel/rd-wasm/src/run.rs'
t = io.open(PATH, encoding='utf-8').read()

OLD = '''/// §370：取走幕间的 Boss 遗物（三选一）。它改运行层（腰带），所以必须进回放脚本。
const K_BOSS_RELIC: u8 = 29;'''
NEW = '''/// §370：取走幕间的 Boss 遗物（三选一）。它改运行层（腰带），所以必须进回放脚本。
const K_BOSS_RELIC: u8 = 29;
/// §416：**战斗内**的一步（`a` = 手牌槽，`b` = 目标槽，第 5 列 = 战斗 `hash_full`）。
///
/// 加这两条之前，一场战斗在脚本里只有 `fight_begin` / `fight_end` 两条记录 ——
/// **里面打的每一张牌都不在脚本里**，所以战斗内的 bug 根本没法回放（只能重建，而重建
/// 猜不出手牌顺序）。玩家报障时我两次拿"给战斗中存档"当挡箭牌，而这个功能当时并不存在。
const K_PLAY: u8 = 30;
/// §416：战斗内结束回合（`a` = `b` = `-1`，第 5 列 = 战斗 `hash_full`）。
const K_END_TURN: u8 = 31;'''
assert t.count(OLD) == 1
t = t.replace(OLD, NEW)

# 名字表（kind → 文本）
OLD2 = '''    K_BOSS_RELIC => "boss_relic",'''
NEW2 = '''    K_BOSS_RELIC => "boss_relic",
    // §416：战斗内的两步。旧脚本里没有它们 ⇒ 旧回放逐字不变。
    K_PLAY => "play",
    K_END_TURN => "end_turn",'''
assert t.count(OLD2) == 1
t = t.replace(OLD2, NEW2)

# 名字表（文本 → kind）
OLD3 = '''        "boss_relic" => K_BOSS_RELIC,'''
NEW3 = '''        "boss_relic" => K_BOSS_RELIC,
        "play" => K_PLAY,
        "end_turn" => K_END_TURN,'''
assert t.count(OLD3) == 1
t = t.replace(OLD3, NEW3)

# 写入函数（放在 `stamp` 之后）
OLD4 = '''    /// 把**当前**状态的哈希写进最后一条记录（`finish` 调它）。'''
NEW4 = '''    /// §416：记一条**战斗内**的动作，并把战斗的 `hash_full` 写进第 5 列。
    ///
    /// 与 `log` 的区别只有一处：`log` 的"懒上戳"记的是**运行层**哈希（战斗里它不动），
    /// 而这里要记**战斗**的 —— 否则每条战斗记录的哈希都一样，"回放对拍"等于没对。
    pub(crate) fn log_fight_step(&mut self, kind: u8, hand: i32, target: i32) {
        if self.replaying {
            return;
        }
        // 先给上一条补哈希（与 `log` 同一条懒上戳规则）。
        if self.journal.last().is_some_and(|last| last.hash == 0) {
            let hash = self.state_hash();
            if let Some(last) = self.journal.last_mut() {
                last.hash = hash.unwrap_or(0);
            }
        }
        let combat = std::format!(
            "{}",
            combat_full_hash_prefix().map_or(std::string::String::new(), |h| std::format!("{h:016x}"))
        );
        self.journal.push(Rec {
            kind,
            a: hand,
            b: target,
            text: combat,
            hash: self.state_hash().unwrap_or(0),
        });
    }

    /// 把**当前**状态的哈希写进最后一条记录（`finish` 调它）。'''
assert t.count(OLD4) == 1
t = t.replace(OLD4, NEW4)

# 回放：两条新分支（放在 K_FIGHT_BEGIN 之后、K_GRANT_POTION 之前）
OLD5 = '''            K_GRANT_POTION => {'''
NEW5 = '''            // §416：战斗内的两步 —— 按 `(手牌槽, 目标槽)` 在**当前**动作表里找回那条动作，
            // 走同一个 `rd_env_step`（拒绝与接受都由它自己决定），再比对第 5 列的战斗哈希。
            K_PLAY | K_END_TURN => {
                let index = if kind == K_PLAY {
                    crate::env_action_index_for_play(a, b)
                } else {
                    crate::env_action_index_for_end_turn()
                };
                let _ = crate::rd_env_step(index);
                if !payload.is_empty() {
                    let want_fight = u64::from_str_radix(payload, 16).ok();
                    let now_fight = combat_full_hash_prefix();
                    if want_fight != now_fight {
                        session_clear_replay(checked, (index + 1) as i32);
                        set_error(&std::format!(
                            "第 {} 步之后**战斗**不同（期望 {}，回放得到 {}）· 战斗内的动作没有复现",
                            index + 1,
                            payload,
                            now_fight.map_or(std::string::String::from("none"), |h| {
                                std::format!("{h:016x}")
                            })
                        ));
                        return (index + 1) as i32;
                    }
                }
            }
            K_GRANT_POTION => {'''
assert t.count(OLD5) == 1
t = t.replace(OLD5, NEW5)
io.open(PATH, 'w', encoding='utf-8', newline='\n').write(t)
print('run.rs: K_PLAY / K_END_TURN + 回放分支')
