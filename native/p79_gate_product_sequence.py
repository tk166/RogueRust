# -*- coding: utf-8 -*-
"""§433（F4）：把**产品序列**（EndOneTurn + 每跳重新选招）搬进内核测试。

背景：820 条内核测试主要走 `Step::NextRound`，而产品（`rd-wasm::step_end_turn`）早就改成
`EndOneTurn` + 逐敌循环、每跳**重新问一次**动作。§418 / §432 都只有产品层闸门能看见。
这条测试把产品那条循环照抄一份，让它在**内核**里也有判据：分裂之后名册变长，席位仍回到英雄。
"""

import io

PATH = "kernel/rd-core/src/battle.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    /// 同 `(plan, steps, seed)` 两遍 ⇒ 每步指纹**逐字节相同**。'''

TEST = '''    /// §433（F4）：**产品序列**在内核里走得通 —— 分裂之后名册变长，席位仍回到英雄手里。
    ///
    /// # 为什么这条测试必须存在
    ///
    /// 820 条内核测试主要用 `Step::NextRound` 推回合，而产品（`rd-wasm::step_end_turn`）早就
    /// 换成了 `Step::EndOneTurn` + 逐敌循环、**每一跳重新问一次**动作（`action_for`）。两个
    /// 最近的玩家可见 bug —— §418（结束回合在分裂之后被拒绝、整场卡死）、§432（攻击药水打空）
    /// —— 都只有**产品层**闸门抓得到，内核测试一条都没红。这就是那次分叉的代价。
    ///
    /// 这条把产品那条循环照抄一份（`EndOneTurn` → 问 `select_action` → `EnemyActs` → `EndOneTurn`），
    /// 并断言四件事：
    ///
    /// 1. **每一步都不抛错**（`problems == 0`）—— 分裂那一拍也在内；
    /// 2. 分裂之后名册是两只 L（Boss 已倒下），席位**回到英雄**；
    /// 3. 跳数 ≤ `活人数 + 2`（§418 那条上限的**内核版**：名额按当下活人算，不是开局的静态名单）；
    /// 4. 同 seed 两遍 ⇒ 动作序列与最终指纹逐字节相同（名册变长也没有破坏确定性）。
    #[test]
    fn the_product_turn_sequence_survives_a_split_and_gives_the_seat_back_to_the_hero() {
        let blob = sts_image();
        let content = parse(&blob);
        let encounter = (0..content.rows(crate::content::Table::Encounter).count() as u32)
            .find(|index| {
                content.entity_id(crate::content::Table::Encounter, *index) == Some("enc_slime_boss")
            })
            .expect("`enc_slime_boss` 在 sts 镜像里");

        let enemies = [PlanCombatant {
            id: "slime_boss",
            max_health: 150,
        }];
        let deck: [DeckEntry; 0] = [];
        let res = resources();
        let refill = refills();
        let plan = FightPlan {
            combat_id: "product_sequence",
            seed: 11,
            hero: PlanCombatant {
                id: "hero",
                max_health: 70,
            },
            enemies: &enemies,
            deck: &deck,
            cards_drawn_per_turn: CARDS_DRAWN_PER_TURN,
            shuffle_draw_pile_on_start: true,
            resources: &res,
            turn_start_refills: &refill,
        };

        /// 把产品那条循环跑一遍。返回 (执行过的动作 id, 最终指纹, 活着的敌人定义, 跳数)。
        fn product_loop(
            content: &Content<'_>,
            plan: &FightPlan<'_>,
            encounter: u32,
        ) -> (Vec<String>, String, Vec<String>, usize) {
            let mut state = CombatState::new(CombatId::new("product").expect("短 id"), 11);
            build_fight(&mut state, content, plan).expect("蓝图与镜像必须一致");
            // `select_action` / `locate_enemy` 需要遭遇号 —— 真实构建方（`apply_spawn_setup`）会写它，
            // 这里手搓 state 所以自己写。
            state.encounter = encounter;
            // Boss 的规则是"血量 ≤ 一半 ⇒ Split"（`intent.healthPercent`）：150 的一半 ⇒ 60 命中。
            state
                .combatant_mut(&cid("slime_boss"))
                .expect("boss")
                .health_current = 60;
            state.current_round = 2;

            let mut host = Host::new(content);
            // 一个步骤 = 一次 `run_fight` + 把问题折进返回值（产品侧 `Session::exec` 的形状）。
            let mut step = |state: &mut CombatState, step: Step<'_>| -> u8 {
                let mut out = FightOutcome::new();
                run_fight(
                    state,
                    content,
                    plan,
                    core::slice::from_ref(&step),
                    &mut host,
                    &mut out,
                )
                .expect("步进本身不该坏");
                assert_eq!(out.step_count, 1, "一次喂一步");
                out.steps[0].problems
            };

            // ── 产品第一次点击：结束英雄的回合 ⇒ 席位交给 Boss，它自己的回合已经开始
            assert_eq!(
                step(&mut state, Step::EndOneTurn),
                0,
                "结束英雄的回合不该有问题"
            );

            let mut acted: Vec<String> = Vec::new();
            let mut hops = 0usize;
            loop {
                let Some(active) = state.active_combatant_id else {
                    panic!("回合机没有活跃战斗员");
                };
                if active.as_str() == "hero" {
                    break;
                }
                hops += 1;
                let living = state
                    .combatants()
                    .iter()
                    .filter(|unit| {
                        unit.lifecycle_state
                            == crate::state::CombatantLifecycleState::Alive
                    })
                    .count();
                assert!(
                    hops <= living + 2,
                    "席位在 {} 跳内没有回到英雄（活人 {living}）—— 这正是 §418 的形状",
                    living + 2
                );
                // 产品是**每一跳现算**动作（不复用意图预览），这里照抄。
                let at = crate::intent::locate_enemy(content, encounter, &active)
                    .expect("locate 不该报错")
                    .expect("分裂出来的孩子也在名册里（定义回退）");
                let choice =
                    crate::intent::select_action(&state, content, at, &active, state.current_round)
                        .expect("意图要能算出来")
                        .expect("这只敌人有动作（否则产品会静默跳过它）");
                if hops == 1 {
                    assert_eq!(
                        choice.action_id, "slime_boss.split",
                        "血量 ≤ 一半 ⇒ 规则必须给 Split"
                    );
                }
                let raw = active.as_str().to_string();
                assert_eq!(
                    step(
                        &mut state,
                        Step::EnemyActs {
                            enemy: &raw,
                            action: choice.action_id,
                            target: Some("hero"),
                        }
                    ),
                    0,
                    "`{raw}` 的动作 {:?} 不该抛错",
                    choice.action_id
                );
                acted.push(choice.action_id.to_string());
                if state.result != CombatResult::Ongoing {
                    break;
                }
                assert_eq!(
                    step(&mut state, Step::EndOneTurn),
                    0,
                    "结束 `{raw}` 的回合不该有问题"
                );
            }

            let alive: Vec<String> = state
                .combatants()
                .iter()
                .filter(|unit| {
                    unit.lifecycle_state == crate::state::CombatantLifecycleState::Alive
                        && unit.team_id.as_str() == "enemy"
                })
                .map(|unit| unit.definition_id.as_str().to_string())
                .collect();
            (acted, state_hash(&state), alive, hops)
        }

        let (acted_a, hash_a, alive_a, hops_a) = product_loop(&content, &plan, encounter);

        // ① 席位回到英雄（循环自己退出 ⇒ 上面那个 `if active == hero break`）。
        // ② 分裂真的发生了：Boss 换成了两只 L（而且顺序是名册序）。
        let mut sorted = alive_a.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            vec!["acid_slime_l".to_string(), "spike_slime_l".to_string()],
            "分裂之后应当只剩两只 L 史莱姆：{alive_a:?}"
        );
        // ③ 三跳：Boss 打 Split、两只 L 各一个回合；跳数必须 ≤ 活人 + 2（§418 的内核版）。
        assert_eq!(hops_a, 3, "Boss + 两只 L = 三跳：{acted_a:?}");
        assert_eq!(acted_a.first().map(String::as_str), Some("slime_boss.split"));
        assert_eq!(
            acted_a.len(),
            3,
            "Boss 与两只 L 各出手一次，不允许有敌人一轮两次：{acted_a:?}"
        );
        assert!(
            hops_a <= alive_a.len() + 2,
            "跳数 {hops_a} 超出了活人数 {} + 2",
            alive_a.len()
        );
        // ④ 确定性：同 seed 两遍 ⇒ 动作序列与最终指纹逐字节相同（名册变长也一样）。
        let (acted_b, hash_b, _, hops_b) = product_loop(&content, &plan, encounter);
        assert_eq!(acted_a, acted_b, "同 seed 两遍的动作序列必须相同");
        assert_eq!(hops_a, hops_b, "同 seed 两遍的跳数必须相同");
        assert_eq!(hash_a, hash_b, "同 seed 两遍的最终指纹必须相同");
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1, src.count(ANCHOR)
src = src.replace(ANCHOR, TEST)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("test written")
