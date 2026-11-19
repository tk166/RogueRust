#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§435（F6）：抛错时**已经结算/已入队**的效果去哪了 —— 钉住实测事实。

造法：`blue_slaver.rake = sequence[dealDamage 7, applyStatus(weak,1)]`，把 `Stacks` 改 -1。
`applyStatus` 的负层数在**排空期**（`resolve_effect`）抛 `ExecError::Modifier`，此时 7 点伤害
**已经在同一次 FIFO 排空里结算**。三件判据：
1. 这一步记 `StepThrew`（抛错是真的）；
2. 英雄**掉了 7 血**（排空期抛错**不**吞掉前面已经结算的）；
3. 队列**非空**（事件/续延留给宿主）⇒ 下一步由 `host.resolve_pending_queues` 收尾，
   而且伤害**不会**二次结算。
"""

import io

PATH = "kernel/rd-core/src/battle.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    fn patch16(blob: &mut [u8], at: usize, value: u16) {'''

TEST = '''    /// §435（F6）：**排空期**抛错的现场 —— 前面已结算的照旧、队列留给下一步。
    ///
    /// 这条是"队列所有权"的判据：`exec` 侧排空**效果**，`host` 侧排空**事件 + 续延**。
    /// 抛错发生在效果解析里 ⇒ 排空就地停在那一项，前面已经按 FIFO 结算的**不动**，
    /// 而事件/续延留在队列里，由下一步的宿主三相位循环收尾。
    ///
    /// ⚠️ 这条测试同时**纠正**了一条早先写错的结论：`applyStatus` 的负层数是**排空期**抛错
    /// （不是派发期），所以"抛错 ⇒ 已入队的伤害作废"在这份内容上**不成立**。
    #[test]
    fn a_thrown_action_keeps_what_was_already_resolved_and_leaves_the_queues_to_the_next_step() {
        let mut blob = sts_image();
        let (stacks_tid, slot) = {
            let content = parse(&blob);
            let rows = content.rows(crate::content::Table::EnemyAction).count() as u32;
            let row = (0..rows)
                .find(|index| {
                    content.entity_id(crate::content::Table::EnemyAction, *index)
                        == Some("blue_slaver.rake")
                })
                .expect("`blue_slaver.rake` 在 sts 镜像里");
            let root = crate::intent::enemy_action_program_root(&content, row).expect("节目根");
            assert_eq!(root.kind_str(), Ok("node.sequence"), "rake 是 sequence");
            let mut buf = [0u16; 8];
            let count = root.term_list_field("Children", &mut buf).expect("Children");
            assert_eq!(count, 2, "两段：伤害 + 状态");
            let status = crate::ir::NodeRef::new(&content, buf[1]);
            assert_eq!(status.kind_str(), Ok("node.applyStatus"), "第二段是 applyStatus");
            let stacks = status.node_field("Stacks").expect("Stacks").expect("有值");
            assert_eq!(stacks.kind_str(), Ok("const"), "Stacks 是常量");
            let mut slot = 0usize;
            let term = content.term(stacks.id()).expect("term");
            let opcode = content.opcode(term.op).expect("opcode");
            for j in 0..opcode.nfields() {
                let field = opcode.field(j).expect("字段");
                if content.string(field.name_str()) == Some("Value") {
                    break;
                }
                slot += usize::from(field.slots().expect("槽宽"));
            }
            (stacks.id(), slot)
        };
        {
            let content = parse(&blob);
            let at = term_slot_offset(&blob, &content, stacks_tid, slot);
            patch16(&mut blob, at, u16::MAX); // -1 ⇒ 受理不变量违约 ⇒ 排空期抛
        }
        let content = parse(&blob);
        {
            let node = crate::ir::NodeRef::new(&content, stacks_tid);
            assert_eq!(node.int_field("Value").expect("Value"), Some(-1), "补丁生效");
        }

        let enemies = [PlanCombatant {
            id: "blue_slaver",
            max_health: 46,
        }];
        let deck: [DeckEntry; 0] = [];
        let res = resources();
        let refill = refills();
        let plan = FightPlan {
            combat_id: "queue_ownership",
            seed: 7,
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
        let mut state = CombatState::new(CombatId::new("queue").expect("短 id"), 0);
        let mut host = Host::new(&content);
        let trace = drive(&mut state, &content, &plan, &[Step::EndOneTurn], &mut host);
        assert_eq!(trace.problems[0], 0, "先结束英雄的回合（敌人的回合才开始）");

        // 敌人出手 ⇒ 第二段抛
        let mut out = FightOutcome::new();
        run_fight(
            &mut state,
            &content,
            &plan,
            &[Step::EnemyActs {
                enemy: "blue_slaver",
                action: "blue_slaver.rake",
                target: Some("hero"),
            }],
            &mut host,
            &mut out,
        )
        .expect("步进本身不该坏");
        let problems = out.problems_of(0);
        assert!(
            problems.iter().any(|p| *p == Problem::StepThrew),
            "这一步必须记 `StepThrew`（否则这条测试测的不是抛错路径）：{problems:?}"
        );
        assert_eq!(
            health(&state, "hero"),
            70 - 7,
            "**排空期**抛错不吞掉前面已经结算的伤害（FIFO 先到先算）"
        );
        assert!(
            state.has_pending_events() || state.has_pending_continuations() || state.has_pending_effects(),
            "抛错之后队列必须**非空**（那是宿主下一步的责任，不是丢弃）"
        );

        // 下一步：宿主三相位循环把它收尾 —— 效果队列必须变空，伤害**不许**二次结算。
        let mut out2 = FightOutcome::new();
        run_fight(&mut state, &content, &plan, &[Step::EndOneTurn], &mut host, &mut out2)
            .expect("步进本身不该坏");
        assert_eq!(out2.problems_of(0), &[] as &[Problem], "收尾这一步不该再抛");
        assert!(!state.has_pending_effects(), "宿主排空之后效果队列必须是空的");
        assert_eq!(
            health(&state, "hero"),
            70 - 7,
            "那 7 点伤害只结算一次（不许因为排在队列里又来一遍）"
        );
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src.replace(ANCHOR, TEST + ANCHOR))
print("test written")
