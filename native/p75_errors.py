# -*- coding: utf-8 -*-
"""§429 两条报错信息链的修复。

① 回放分叉报的是**动作下标**（`K_PLAY` 分支里 `let index = ...` 遮蔽了循环的记录下标），
   于是"第 7 步分叉（前 96 步一致）"两句自相矛盾。
② 节目里抛的容量错误被 `PlayError::Effect` 包了一层，`StepCause::capacity_code` 认不出来 ⇒
   报 `StepThrew(Script:Effect)`，**说不出是哪个容器满了**（这次头槌的
   `Capacity(Full(ChoiceOptions))` 就是这样被藏起来的）。
"""

import io

# ── ① 名字表：Effect 里的容量错误要说清容器 ─────────────────────────────────
PATH = "kernel/rd-core/src/battle.rs"
src = io.open(PATH, encoding="utf-8").read()

# 一个具名常量，两处共用（"14" 不再散落）
OLD = '''impl From<crate::state::CapacityError> for BattleError {'''
NEW = '''/// `PlayError::Effect` 的线上代号。**具名**常量：同一个 14 出现在
/// [`play_code_name`] 的 match 与 wasm 侧拼错误名的地方，写两遍必漂。
pub const PLAY_CODE_EFFECT: u8 = 14;

impl From<crate::state::CapacityError> for BattleError {'''
assert src.count(OLD) == 1
src = src.replace(OLD, NEW)
src = src.replace('        PlayError::Effect(_) => 14,', '        PlayError::Effect(_) => PLAY_CODE_EFFECT,')

# capacity_code：补上"节目里的容量错误"这一支
OLD2 = '''            BattleError::Play(crate::play::PlayError::Capacity(failure)) => Some(failure),
            _ => None,'''
NEW2 = '''            BattleError::Play(crate::play::PlayError::Capacity(failure)) => Some(failure),
            // §429：**节目里**抛的容量错误被 `PlayError::Effect` 包了一层，原来落在 `_ => None`
            // ⇒ 报 `StepThrew(Script:Effect)`，说不出是哪个容器满了。
            // 实测（玩家报的"头槌没伤害"）：`ExecError::Capacity(Full(ChoiceOptions))` 走的就是这支。
            BattleError::Play(crate::play::PlayError::Effect(
                crate::exec::ExecError::Capacity(failure),
            )) => Some(failure),
            _ => None,'''
assert src.count(OLD2) == 1
src = src.replace(OLD2, NEW2)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok battle.rs")

# ── ② 名字拼接：Script:Effect + 容器名 ──────────────────────────────────────
PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()
OLD3 = '''                    let container = rd_core::state::Container::name_of(container_code);
                    if container == "?" {
                        "StepThrew(Capacity)".to_string()
                    } else {'''
NEW3 = '''                    let container = rd_core::state::Container::name_of(container_code);
                    if container == "?" {
                        "StepThrew(Capacity)".to_string()
                    } else if code == rd_core::battle::PLAY_CODE_EFFECT {
                        // §429：**节目抛的容量错误**要说清"家族 + 代号 + 容器"三样。
                        // 只说 `Script:Effect` 的话，玩家报障时我拿到的是"抛了个错"，
                        // 而真正的信息（哪个容器满了）在 `container` 这一格。
                        std::format!(
                            "StepThrew({}:{}:{})",
                            cause_name,
                            rd_core::battle::play_code_name(code),
                            container
                        )
                    } else {'''
assert src.count(OLD3) == 1
src = src.replace(OLD3, NEW3)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok lib.rs")
