# -*- coding: utf-8 -*-
"""§418：`node.createCombatant` 支持 `Statuses`（出生时挂状态）。

玩家的 bug：「史莱姆老大能分裂，但分裂出来的大史莱姆不分裂」。
根因：`Monsters[].StartingStatuses` 只在**开战**时由 `build_session_at` 应用，而战斗中出生
走这条节点 —— 它造的是只有 id + 血量的裸战斗员（实测 statuses=[]）。

修法：节点多一个可选 `Statuses`（**串列表**，`F_STRLIST`，内容自动派生，不需要格式版本）。
内核照样走 `EffectRequest::ApplyStatus` + 帧续延 —— 与卡牌/敌动作同一条路，不另写一份"加状态"。
"""

import io

PATH = "kernel/rd-core/src/exec.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = """    stats.effects = stats.effects.saturating_add(1);
    resume_later(ctx.state, frame, slot)
}

/// `node.endTurn`：请求**结束当前回合**（本内核自己的节点，`port-plan.md` §125）。"""

NEW = """    // §418：**出生时挂上它自己的状态**。
    //
    // 之前这里造的是"裸"战斗员（只有定义 id + 血量）。于是 Slime Boss 分裂出来的两只
    // L 史莱姆**没有** `standard.split_spike_l` / `standard.split_acid_l` —— 它们再也不分裂。
    // 玩家实测到的就是这一条（"老大能分裂，分裂出来的大史莱姆不分裂"）。
    //
    // 为什么不在内核里按 `DefinitionId` 去查表：镜像里**没有** `Monsters` 表（它是构建元数据，
    // 不序列化），能查到的只有各遭遇记录里的那份 `StartingStatuses`，而"同一只怪在不同遭遇里
    // 状态不同"就会变成猜。所以由**内容**在出生点显式写清 `Statuses`，内核只负责应用；
    // 两边不许漂的判据在 `native/sts_content_check.py`（出生点的 `Statuses` 必须等于该定义的
    // `Monsters[].StartingStatuses`）。
    //
    // ⚠️ 只有 id（层数固定 1、没有 Asc 维度）：StS 里出生带层数的怪一个都没有，等有了再加。
    let mut status_ids = [0u16; 8];
    let status_count = node.str_list_field("Statuses", &mut status_ids)?;
    if status_count > 0 {
        // 串 id 要靠镜像才解得开；标准包路径（`content = None`）没有镜像 ⇒ 响亮失败，不静默跳过。
        let content = ctx
            .content
            .ok_or(ExecError::Ir(IrError::Missing("Content")))?;
        for index in 0..status_count {
            let text = content
                .string(status_ids[index])
                .ok_or(ExecError::Ir(IrError::Missing("Statuses")))?;
            let definition = StatusDefinitionId::new(text)?;
            ctx.state.enqueue_effect_with_owner(
                EffectRequest::ApplyStatus {
                    target: Some(id),
                    definition,
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    // 与开战时的起始状态同一条规矩：来源就是**它自己**（不是召唤者）。
                    source: Some(id),
                    source_card: None,
                },
                Some(frame),
            )?;
            stats.effects = stats.effects.saturating_add(1);
        }
    }

    stats.effects = stats.effects.saturating_add(1);
    resume_later(ctx.state, frame, slot)
}

/// `node.endTurn`：请求**结束当前回合**（本内核自己的节点，`port-plan.md` §125）。"""

assert src.count(OLD) == 1, f"锚点命中 {src.count(OLD)} 次"
src = src.replace(OLD, NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok exec.rs")

# 节点的文档：把字段说清（玩家/内容作者读的就是这一段）
DOC_OLD = """/// 字段：`DefinitionId`（内容里 `Monsters` 的 id）、`Health`（可选表达式，缺省取定义的最大生命）、
/// `TeamId`（可选字符串，缺省 `enemy`）。"""
DOC_NEW = """/// 字段：`DefinitionId`（内容里 `Monsters` 的 id）、`Health`（可选表达式，缺省取定义的最大生命）、
/// `TeamId`（可选字符串，缺省 `enemy`）、`Statuses`（可选串列表，§418：出生时挂上的状态）。"""
src = io.open(PATH, encoding="utf-8").read()
assert src.count(DOC_OLD) == 1
src = src.replace(DOC_OLD, DOC_NEW)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok doc")
