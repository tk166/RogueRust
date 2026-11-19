#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§438（续）：把"页面 vs 牌"的判据推到**多轮** —— 计数器会变、意图会跟着变。

开局的意图是静态的；真实的报障发生在第 2/3 轮（`last_move`/`prev_move` 被敌人自己的节目写进去
之后）。这条测试对每个遭遇走 3 轮（产品路径：`step_end_turn`），每一轮：
* 断言"页面 attack" 与 "`locate_enemy`+`select_action` 得出的 attack" 一致；
* 对每一只敌人：页面说攻击 ⇒ 打一张 `spot_weakness` 必须 **+3**，否则 **+0**，且不许有 problems。
"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    /// §438：**真打** —— 页面说"攻击"的每一个敌人都必须真的拿到 3 点力量'''

TEST = '''    /// §438：**多轮**版本 —— 真实报障发生在计数器变过之后（第 2/3 轮）。
    ///
    /// 每个遭遇用产品路径走三轮（`step_end_turn`：敌人自己出手、写 `last_move`/`prev_move`），
    /// 每一轮都问两件事：
    /// 1. 页面显示的意图 vs 牌里那条条件（`locate_enemy` + `select_action`）是否一致；
    /// 2. **真打**一张：页面说攻击 ⇒ 力量 +3，否则 +0，而且这一步不许有 `problems`。
    ///
    /// 力量会累积，所以判的是**增量**。
    #[test]
    fn spot_weakness_agrees_with_the_page_through_several_rounds() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry {
            card: "spot_weakness",
            count: 10,
        }];
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let rows = content.rows(rd_core::content::Table::Encounter).count();
        let strength = || -> i32 {
            let session = slot().as_ref().expect("session");
            let hero = session.hero_id().expect("hero");
            session
                .state
                .combatant(&hero)
                .and_then(|c| {
                    c.statuses()
                        .iter()
                        .find(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                })
                .unwrap_or(0)
        };
        let mut checked = 0usize;
        let mut paid = 0usize;
        let mut wrong: Vec<String> = Vec::new();
        for index in 0..rows {
            let Some(id) = content.entity_id(rd_core::content::Table::Encounter, index as u32)
            else {
                continue;
            };
            let Ok(session) = build_session_at(7, id, 200, Some(&DECK), 0, 0) else {
                continue;
            };
            install_session(session);
            for round in 1..=3 {
                let (roster, page_kinds) = {
                    let session = slot().as_ref().expect("session");
                    (
                        session.enemy_roster().to_vec(),
                        session
                            .intents
                            .iter()
                            .map(|intent| intent.kind)
                            .collect::<Vec<i32>>(),
                    )
                };
                // ① 页面 vs 牌（不消耗状态）
                {
                    let session = slot().as_ref().expect("session");
                    for (slot_index, actor) in roster.iter().enumerate() {
                        let Some(&page_kind) = page_kinds.get(slot_index) else {
                            continue;
                        };
                        let card_attacks = match locate_enemy(
                            session.content,
                            session.encounter,
                            actor,
                        ) {
                            Ok(Some(at)) => select_action(
                                &session.state,
                                session.content,
                                at,
                                actor,
                                session.state.current_round,
                            )
                            .map(|choice| {
                                choice
                                    .map(|choice| {
                                        choice.intent_kind
                                            == Some(rd_core::intent::IntentKind::Attack)
                                    })
                                    .unwrap_or(false)
                            })
                            .unwrap_or(false),
                            _ => false,
                        };
                        let page_attacks = page_kind == 1;
                        if page_attacks != card_attacks {
                            wrong.push(std::format!(
                                "{id} r{round} slot {slot_index} ({}): 页面 attack={page_attacks} 牌 attack={card_attacks}",
                                actor.as_str()
                            ));
                        }
                    }
                }
                // ② 真打：每只敌人都试一张（用增量判，力量会累积）
                for slot_index in 0..roster.len() {
                    let page_attacks = page_kinds.get(slot_index).copied().unwrap_or(0) == 1;
                    let before = strength();
                    let play = {
                        let session = slot().as_mut().expect("session");
                        session.step_play(0, slot_index as i32)
                    };
                    let problems = {
                        let session = slot().as_ref().expect("session");
                        session.problems.clone()
                    };
                    let after = strength();
                    checked += 1;
                    if page_attacks {
                        paid += 1;
                    }
                    let expected = if page_attacks { 3 } else { 0 };
                    if play.is_err() || after - before != expected || !problems.is_empty() {
                        wrong.push(std::format!(
                            "{id} r{round} slot {slot_index}: page_attack={page_attacks} +{} expected +{expected} play={play:?} problems={problems:?}",
                            after - before
                        ));
                    }
                    // 手牌打完就补一张进来（牌组只有这一种，所以手牌槽 0 还是它）。
                    if play.is_err() {
                        break;
                    }
                }
                // 推进一轮（产品路径）
                let ended = {
                    let session = slot().as_mut().expect("session");
                    session.step_end_turn()
                };
                if ended.is_err() {
                    break;
                }
            }
            take_session();
        }
        assert!(
            wrong.is_empty(),
            "多轮判据必须全部成立（检查了 {checked} 格）：\\n{}",
            wrong.join("\\n")
        );
        assert!(checked > 300, "扫描自己坏掉了吗（只检查了 {checked} 格）");
        assert!(paid > 0, "一个'攻击意图'的样本都没有 ⇒ 付款那一半没被覆盖");
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src.replace(ANCHOR, TEST))
print("round-walking gate written")
