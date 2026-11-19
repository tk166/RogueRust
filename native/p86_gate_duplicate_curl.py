#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§437 闸门：**同名的第二只**也要拿到自己的掷骰（用户报障："虫子挨打不蜷缩"）。

判据（两半，缺一不可）：
① `enc_three_louses` 里三只都各有 `roll.curl_up`，且**都在** 3..=7（内容声明的区间）；
② 用**产品路径**（`rd_env_step` 的出牌动作）打**第二只**红虫 ⇒ 它掉血、**加自己那份格挡**、
   蜷缩被摘除；而**第一只**的格挡与蜷缩状态**不被殃及**（那正是旧 bug 的第二个面：
   掷骰写到了第一只身上）。
"""

import io

PATH = "kernel/rd-wasm/src/lib.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    /// §209：Curl Up —— **首次**掉血时按掷骰加格挡'''

TEST = '''    /// §437：**同名的第二只**（`louse_red#2`）也要拿到自己的掷骰 —— 用户报障"虫子挨打不蜷缩"。
    ///
    /// 根因：`apply_spawn_setup` 用**内容记录名**（`louse_red`）找战斗员，而第二个同名个体被
    /// 构建方去重成 `louse_red#2` ⇒ 它一次掷骰都拿不到（`roll.curl_up = 0` ⇒ 蜷缩加 **0** 格挡，
    /// 玩家看到的就是"挨打什么都没发生"），而那一笔掷骰被写到**第一只**身上。
    ///
    /// 两半判据：三只的掷骰都在区间内；打**第二只** ⇒ 它自己加格挡、自己摘掉蜷缩，
    /// 而第一只**毫发无伤**（格挡仍是 0、蜷缩仍在）。
    #[test]
    fn the_second_louse_of_a_duplicated_record_gets_its_own_curl_up_roll() {
        let session = build_session_at(7, "enc_three_louses", 200, None, 0, 0)
            .expect("the three-louse encounter");
        install_session(session);
        let counter = |id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in(id))
                .and_then(|c| {
                    c.counters()
                        .iter()
                        .find(|e| e.key.as_str() == "roll.curl_up")
                        .map(|e| e.value)
                })
                .unwrap_or(0)
        };
        let block = |id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in(id))
                .and_then(|c| {
                    c.defensive_pools()
                        .iter()
                        .find(|p| p.key.as_str() == "standard.block")
                        .map(|p| p.pool.current)
                })
                .unwrap_or(0)
        };
        let has_curl = |id: &str| -> bool {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in(id))
                .map(|c| {
                    c.statuses()
                        .iter()
                        .any(|s| s.definition_id.as_str() == "standard.curl_up")
                })
                .unwrap_or(false)
        };
        let health = |id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in(id))
                .map(|c| c.health_current)
                .unwrap_or(-1)
        };

        // ① 三只都掷过 `roll.curl_up`，且都在内容声明的 3..=7。
        for id in ["louse_green", "louse_red", "louse_red#2"] {
            let rolled = counter(id);
            assert!(
                (3..=7).contains(&rolled),
                "`{id}` 的 `roll.curl_up` 必须在 3..=7（实测 {rolled}）—— 0 就是旧的 bug"
            );
            assert!(has_curl(id), "`{id}` 开战就带 Curl Up");
        }
        assert_eq!(block("louse_red"), 0, "开战没有格挡");

        // ② 用产品路径打**第二只**红虫（敌人槽 2）。
        let action = (0..crate::rd_env_action_count()).find(|action| {
            crate::rd_env_action_kind(*action) == crate::ACTION_PLAY
                && crate::rd_env_action_arg(*action, 0) == 0
                && crate::rd_env_action_arg(*action, 1) == 2
        });
        let action = action.expect("hand slot 0 must be playable at enemy slot 2");
        assert_eq!(rd_env_step(action), 0, "打出第一张牌");

        let hit = counter("louse_red#2");
        assert!(health("louse_red#2") < 10, "第二只必须真的掉血");
        assert!(
            block("louse_red#2") >= hit,
            "第二只必须加上**自己那份**格挡（{} ≥ {hit}）",
            block("louse_red#2")
        );
        assert!(!has_curl("louse_red#2"), "挨打之后它自己的 Curl Up 被摘掉");
        // 第一只不许被殃及（旧 bug 就是"掷骰写错人"）。
        assert_eq!(block("louse_red"), 0, "第一只没挨打 ⇒ 不许加格挡");
        assert!(has_curl("louse_red"), "第一只的 Curl Up 必须还在");
        take_session();
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src.replace(ANCHOR, TEST))
print("gate written")
