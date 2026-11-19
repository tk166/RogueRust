#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§438：`spot_weakness` 的两条永久闸门。

用户报障"观察弱点没加力量"。这条牌的效果是**条件性**的（敌人意图是攻击才加），所以判据必须是
"**页面显示的意图** 与 **牌的行为** 一致"，而不是"打出去就该加"。

① `the_page_intent_and_the_card_condition_agree_in_every_encounter` —— 全遭遇扫描：
   页面走 `Session::intent_action`（含召唤体的轮转兜底），牌走 `locate_enemy` + `select_action`
   （`None` ⇒ false）。两条路只要分叉，就是"页面说攻击、牌不给力量"。
② `spot_weakness_pays_out_exactly_when_the_page_shows_an_attack` —— **真打**：
   每个遭遇的每一只敌人，页面说攻击 ⇒ 打一张 `spot_weakness` ⇒ 力量必须是 3；页面不是攻击 ⇒ 0。
   顺带断言这一步**不许**有 `problems`（否则 `select_action` 报错会被 `expr.rs` 变成抛错，
   玩家看到的就是"牌什么都没做"，而且没有任何提示）。
"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    /// §437：**同名的第二只**'''

TEST = '''    /// §438：页面显示的意图与**牌里那条条件**同源（否则"观察弱点"会静默不给力量）。
    ///
    /// 页面走 `Session::intent_action`：`locate_enemy` + `select_action`，**外加**一条
    /// "召唤/分裂出来的战斗员按定义轮转"的兜底。
    /// 牌里（`expr.rs::intent.targetIntendsAttack`）走的是 `locate_enemy` + `select_action`，
    /// 且 `locate_enemy` 给 `None` 时**直接答 false**。两条路只要有分歧，玩家就会看到
    /// "界面写着 Attack，牌打出却什么都不发生"。
    #[test]
    fn the_page_intent_and_the_card_condition_agree_in_every_encounter() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let rows = content.rows(rd_core::content::Table::Encounter).count();
        let mut checked = 0usize;
        let mut disagreements: Vec<String> = Vec::new();
        for index in 0..rows {
            let Some(id) = content.entity_id(rd_core::content::Table::Encounter, index as u32)
            else {
                continue;
            };
            let Ok(session) = build_session_at(7, id, 200, None, 0, 0) else {
                continue;
            };
            install_session(session);
            let session = slot().as_ref().expect("session");
            let roster: Vec<rd_core::state::CombatantId> = session.enemy_roster().to_vec();
            for (slot_index, actor) in roster.iter().enumerate() {
                if slot_index >= session.intents.len() {
                    continue;
                }
                let page_attacks = session.intents[slot_index].kind == 1;
                let card_attacks = match locate_enemy(session.content, session.encounter, actor) {
                    Ok(Some(at)) => {
                        match select_action(
                            &session.state,
                            session.content,
                            at,
                            actor,
                            session.state.current_round,
                        ) {
                            Ok(Some(choice)) => {
                                choice.intent_kind == Some(rd_core::intent::IntentKind::Attack)
                            }
                            Ok(None) => false,
                            // 牌那一路把 `Err` 变成抛错 ⇒ 打出去既没力量**也**没有提示。
                            Err(error) => {
                                disagreements.push(std::format!(
                                    "{id} slot {slot_index} ({}): select_action 报错 {error:?}",
                                    actor.as_str()
                                ));
                                continue;
                            }
                        }
                    }
                    // `locate_enemy` 找不到 ⇒ 牌答 false；页面却可能靠轮转兜底显示 Attack。
                    Ok(None) => false,
                    Err(_) => false,
                };
                checked += 1;
                if page_attacks != card_attacks {
                    disagreements.push(std::format!(
                        "{id} slot {slot_index} ({}): 页面 attack={page_attacks} 牌 attack={card_attacks}",
                        actor.as_str()
                    ));
                }
            }
        }
        take_session();
        assert!(
            disagreements.is_empty(),
            "页面与牌的条件必须一致（检查了 {checked} 格）：\\n{}",
            disagreements.join("\\n")
        );
        assert!(checked > 100, "扫描自己坏掉了吗（只检查了 {checked} 格）");
    }

    /// §438：**真打** —— 页面说"攻击"的每一个敌人都必须真的拿到 3 点力量，反之不许加。
    ///
    /// 牌组只放 `spot_weakness`：手牌一定全是它，于是"打哪一格"变成纯输入。
    /// 每个（遭遇，敌人槽）都用**新局**，力量才不会累积。
    #[test]
    fn spot_weakness_pays_out_exactly_when_the_page_shows_an_attack() {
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
        let mut payouts = 0usize;
        let mut wrong: Vec<String> = Vec::new();
        for index in 0..rows {
            let Some(id) = content.entity_id(rd_core::content::Table::Encounter, index as u32)
            else {
                continue;
            };
            let Ok(first) = build_session_at(7, id, 200, Some(&DECK), 0, 0) else {
                continue;
            };
            let enemies = first.enemy_roster().len();
            drop(first);
            take_session();
            for slot_index in 0..enemies {
                let Ok(session) = build_session_at(7, id, 200, Some(&DECK), 0, 0) else {
                    break;
                };
                install_session(session);
                let page_attacks = {
                    let session = slot().as_ref().expect("session");
                    session
                        .intents
                        .get(slot_index)
                        .map(|intent| intent.kind == 1)
                        .unwrap_or(false)
                };
                // 手牌槽 0 一定是 `spot_weakness`（牌组只有它）。
                let play = {
                    let session = slot().as_mut().expect("session");
                    session.step_play(0, slot_index as i32)
                };
                let problems = {
                    let session = slot().as_ref().expect("session");
                    session.problems.clone()
                };
                let gained = strength();
                checked += 1;
                if page_attacks {
                    payouts += 1;
                }
                let expected = if page_attacks { 3 } else { 0 };
                if play.is_err() || gained != expected || !problems.is_empty() {
                    wrong.push(std::format!(
                        "{id} slot {slot_index}: page_attack={page_attacks} gained={gained} expected={expected} play={play:?} problems={problems:?}"
                    ));
                }
                take_session();
            }
        }
        assert!(
            wrong.is_empty(),
            "`spot_weakness` 必须与页面一致（检查了 {checked} 格）：\\n{}",
            wrong.join("\\n")
        );
        // 成对：既要有"攻击意图"的样本（付得出力量），也要有"非攻击"的样本（不许付）。
        assert!(payouts > 0, "一个'攻击意图'的样本都没有 ⇒ 这条闸门没有测到付款那一半");
        assert!(
            payouts < checked,
            "所有样本都是攻击意图 ⇒ '不该付'那一半没被覆盖"
        );
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src.replace(ANCHOR, TEST))
print("gates written")
