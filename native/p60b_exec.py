# -*- coding: utf-8 -*-
"""§418 exec.rs：`Statuses` 是**条目列表**（与 `StartingStatuses` 同形），带层数。"""

import io

PATH = "kernel/rd-core/src/exec.rs"
src = io.open(PATH, encoding="utf-8").read()

OLD = """    // ⚠️ 只有 id（层数固定 1、没有 Asc 维度）：StS 里出生带层数的怪一个都没有，等有了再加。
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
"""

NEW = """    // 形状与遭遇记录里的 `StartingStatuses` **一模一样**（`{StatusDefinitionId, Stacks}`），
    // 所以闸门能逐字段比，而不是"id 对了就算对"（第一版串列表把 Metallicize 的 3 层写成了 1 层，
    // 被 `native/sts_content_check.py` 当场抓到）。
    let mut status_terms = [0u16; 8];
    let status_count = node.term_list_field("Statuses", &mut status_terms)?;
    for index in 0..status_count {
        let entry = NodeRef::new(
            ctx.content.ok_or(ExecError::Ir(IrError::Missing("Content")))?,
            status_terms[index],
        );
        // 与 `build_session_at` 同一条宽严：内容写 `StatusDefinitionId`，但两种拼法都收
        // （`content.rs` 的注释曾经写错过一次，见 §175.2）。
        let text = entry
            .str_field("StatusDefinitionId")?
            .or(entry.str_field("Status")?);
        let Some(text) = text else {
            return Err(ExecError::Ir(IrError::Missing("StatusDefinitionId")));
        };
        let definition = StatusDefinitionId::new(text)?;
        let stacks = entry.int_field("Stacks")?.unwrap_or(1);
        ctx.state.enqueue_effect_with_owner(
            EffectRequest::ApplyStatus {
                target: Some(id),
                definition,
                stacks,
                duration: entry.int_field("DurationTurns")?.unwrap_or(0),
                charges: entry.int_field("Charges")?.unwrap_or(0),
                // 与开战时的起始状态同一条规矩：来源就是**它自己**（不是召唤者）。
                source: Some(id),
                source_card: None,
            },
            Some(frame),
        )?;
        stats.effects = stats.effects.saturating_add(1);
    }
"""

assert src.count(OLD) == 1, f"锚点 {src.count(OLD)}"
src = src.replace(OLD, NEW)
src = src.replace(
    "/// `TeamId`（可选字符串，缺省 `enemy`）、`Statuses`（可选串列表，§418：出生时挂上的状态）。",
    "/// `TeamId`（可选字符串，缺省 `enemy`）、`Statuses`（可选条目列表，§418：出生时挂上的状态，\n/// 形状与遭遇记录的 `StartingStatuses` 相同：`{StatusDefinitionId, Stacks}`）。")
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok exec.rs")
