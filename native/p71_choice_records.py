# -*- coding: utf-8 -*-
"""§425：回放脚本要记录**选择的回答**（否则含选牌的局根本重放不了）。

玩家报的「头槌没有造成伤害」这类问题，我只能靠回放复现；而 `headbutt` 的
"从弃牌堆挑一张"会打开一个**待决问句**，脚本里却没有 `pick` / `confirm` 两条记录 ⇒
回放到那一刻就卡在 `pending=true`，之后每一拍都不动（看起来像"伤害没打出来"）。

这不是"记一个日志"那么轻：`pending` 是内核在等回答，**没有回答就没有后续状态**。
所以记录里也带**战斗哈希**（与 `play`/`end_turn` 同一格语义），回放时逐步对拍。
"""

import io

# ── 1. run.rs：两个新 kind ─────────────────────────────────────────────────
PATH = "kernel/rd-wasm/src/run.rs"
src = io.open(PATH, encoding="utf-8").read()

src = src.replace(
    "pub(crate) const K_END_TURN: u8 = 31;",
    "pub(crate) const K_END_TURN: u8 = 31;\n"
    "/// §425：待决问句的**回答**。`a` = 选项下标（`confirm` 时 `-1`），`b` = 勾选/取消（1/0）。\n"
    "pub(crate) const K_PICK: u8 = 32;\n"
    "pub(crate) const K_CONFIRM: u8 = 33;",
)
src = src.replace(
    '    K_END_TURN => "end_turn",',
    '    K_END_TURN => "end_turn",\n    K_PICK => "pick",\n    K_CONFIRM => "confirm",',
)
src = src.replace(
    '        "end_turn" => K_END_TURN,',
    '        "end_turn" => K_END_TURN,\n        "pick" => K_PICK,\n        "confirm" => K_CONFIRM,',
)

# ── 2. 回放驱动：按同一套 ABI 重放，并比对战斗哈希 ─────────────────────────
OLD_DISPATCH = '''            K_GRANT_POTION => {
                let _ = rd_run_grant_potion(payload.as_ptr(), payload.len() as i32);
            }'''
NEW_DISPATCH = '''            // §425：问句的回答。走**同一个** ABI（拒绝与接受都由它决定），再比对第 5 列。
            K_PICK | K_CONFIRM => {
                let _ = if kind == K_PICK {
                    crate::rd_env_choice_pick(a, b)
                } else {
                    crate::rd_env_choice_confirm()
                };
                if !payload.is_empty() {
                    let want_fight = u64::from_str_radix(payload, 16).ok();
                    let now_fight = combat_full_hash_prefix();
                    if want_fight != now_fight {
                        session_clear_replay(checked, (index + 1) as i32);
                        set_error(&std::format!(
                            "第 {} 步之后**战斗**不同（期望 {}，回放得到 {}）· 问句的回答没有复现",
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
            K_GRANT_POTION => {
                let _ = rd_run_grant_potion(payload.as_ptr(), payload.len() as i32);
            }'''
assert src.count(OLD_DISPATCH) == 1
src = src.replace(OLD_DISPATCH, NEW_DISPATCH)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok run.rs")

# ── 3. lib.rs：两个 ABI 在**动手之后**记一条 ────────────────────────────────
PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD_PICK = '''    } else if let Some(position) = position {
        session.choice_picks.remove(position);
    }
    0
}'''
NEW_PICK = '''    } else if let Some(position) = position {
        session.choice_picks.remove(position);
    }
    // §425：问句的回答也要进回放脚本（`a` = 选项下标，`b` = 勾选/取消）。
    if let Some(run) = crate::run::run_slot().as_mut() {
        run.log_fight_step(crate::run::K_PICK, index, on);
    }
    0
}'''
assert src.count(OLD_PICK) == 1
src = src.replace(OLD_PICK, NEW_PICK)

# confirm：找到它的成功返回点
import re
m = re.search(r'(pub extern "C" fn rd_env_choice_confirm\(\) -> i32 \{[\s\S]*?)\n\}\n', src)
assert m, "找不到 confirm 函数体"
body = m.group(1)
assert "log_fight_step" not in body
# 在函数体末尾（最后一个 `0` 之前）插入记录：找到 body 里最后一个独立的 `    0\n`
idx = body.rfind("\n    0\n")
assert idx > 0, "confirm 的返回点形状变了"
body_new = body[:idx] + '''
    // §425：确认也要进脚本 —— 没有它，回放会卡在 `pending=true`（之后每一拍都不动）。
    if let Some(run) = crate::run::run_slot().as_mut() {
        run.log_fight_step(crate::run::K_CONFIRM, -1, -1);
    }
''' + body[idx:]
src = src[:m.start()] + body_new + "\n}\n" + src[m.end():]
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok lib.rs")
