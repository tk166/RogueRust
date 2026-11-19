#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""§436（F5 的最后一条）：抛错后相位停在 `WaitingToStartTurn` —— 规格如此，产品修补必要且充分。"""

import io

PATH = "kernel/rd-core/src/turn.rs"
src = io.open(PATH, encoding="utf-8").read()

TEST_ANCHOR = '''        struct EndsCombatAt(Hook);'''

TEST = '''        /// §436：**在 turn-end 的钩子上抛错** —— 相位已经提交成 `WaitingToStartTurn`。
        ///
        /// `end_current_turn` 第一件事就是 `state.turn_phase = WaitingToStartTurn`（与参考的
        /// `MarkTurnEnded`（`CombatState.cs:332-338`）同一处），**之后**才跑四个钩子。
        /// ⇒ 任何一个钩子抛错，相位都停在 `WaitingToStartTurn`，而席位可能已经推进过。
        ///
        /// 这不是缺陷，是规格：要让"抛错也算回合已开始"，就得把相位改到钩子**之后**提交 ——
        /// 那是偏离参考。产品因此需要 `start_first_turn` 再 `EndOneTurn`（`rd-wasm` 的修补）。
        struct ThrowsAt {
            /// 第几次 `resolve_pending_queues` 调用抛错（0 = 不在那里抛）。
            throw_at_queue_call: usize,
            /// 在 `run_turn_ended_triggers` 抛错。
            throw_at_triggers: bool,
            queue_calls: std::cell::Cell<usize>,
        }

        impl ThrowsAt {
            fn new() -> Self {
                Self {
                    throw_at_queue_call: 0,
                    throw_at_triggers: false,
                    queue_calls: std::cell::Cell::new(0),
                }
            }
        }

        impl TurnHost for ThrowsAt {
            fn resolve_card_queue(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                Ok(())
            }
            fn activate_pending_statuses(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                Ok(())
            }
            fn run_turn_started_triggers(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                Ok(())
            }
            fn resolve_pending_queues(&mut self, _: &mut CombatState) -> Result<(), TurnError> {
                let seen = self.queue_calls.get() + 1;
                self.queue_calls.set(seen);
                if self.throw_at_queue_call != 0 && seen == self.throw_at_queue_call {
                    return Err(TurnError::Host(HostFailure::Effect));
                }
                Ok(())
            }
            fn damage_over_time(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                Ok(())
            }
            fn hand_turn_end_lifecycle(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                Ok(())
            }
            fn run_turn_ended_triggers(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                if self.throw_at_triggers {
                    return Err(TurnError::Host(HostFailure::Effect));
                }
                Ok(())
            }
            fn decrease_timed_statuses(
                &mut self,
                _: &mut CombatState,
                _: &CombatantId,
            ) -> Result<(), TurnError> {
                Ok(())
            }
            fn hand_is_retained(&self, _: &CombatState, _: &CombatantId) -> bool {
                false
            }
        }

        /// §436：抛错留下的 `WaitingToStartTurn` **不能**再 End（响亮拒绝），但**可以** Start。
        #[test]
        fn a_thrown_turn_end_leaves_a_phase_that_can_only_be_started_not_ended_again() {
            let cfg = standard();
            let mut state = fight(&["hero", "enemy"]);
            start_current_turn(&mut state, &cfg, &mut ThrowsAt::new()).expect("第一回合开始");
            assert_eq!(state.turn_phase, CombatTurnPhase::TurnInProgress);

            // ① turn-end 的第一个钩子抛 ⇒ 相位已提交，席位还没动
            let mut host = ThrowsAt::new();
            host.throw_at_triggers = true;
            let thrown = end_current_turn(&mut state, &cfg, &mut host);
            assert_eq!(
                thrown,
                Err(TurnError::Host(HostFailure::Effect)),
                "钩子抛错必须原样冒出来（不许被吞成 Ok）"
            );
            assert_eq!(
                state.turn_phase,
                CombatTurnPhase::WaitingToStartTurn,
                "相位必须**已经**提交（参考 `MarkTurnEnded` 就在钩子之前）"
            );
            assert_eq!(
                state.active_combatant_id.as_ref().map(|id| id.as_str()),
                Some("hero"),
                "第一个钩子抛错时席位还没推进"
            );

            // ② 再 End ⇒ 响亮拒绝（不是静默无事发生）—— 这就是产品那句修补的存在理由
            let mut host = ThrowsAt::new();
            assert_eq!(
                end_current_turn(&mut state, &cfg, &mut host),
                Err(TurnError::NotInProgress),
                "相位是 `WaitingToStartTurn` ⇒ End 必须报 `NotInProgress`"
            );
            // ③ 但 Start 合法 ⇒ 状态**可恢复**，这正是产品的 `start_first_turn` 修补
            start_current_turn(&mut state, &cfg, &mut host).expect("可以从 WaitingToStartTurn 开始");
            assert_eq!(state.turn_phase, CombatTurnPhase::TurnInProgress);
            // ④ 恢复之后 End 正常 ⇒ 修补**充分**
            end_current_turn(&mut state, &cfg, &mut host).expect("恢复之后可以正常结束");
            assert_eq!(
                state.active_combatant_id.as_ref().map(|id| id.as_str()),
                Some("enemy"),
                "结束之后席位交给下一个活人"
            );
        }

        /// §436：抛错发生在**席位已经推进之后** —— 这正是产品那句话的现场
        /// （"the enemy's turn never legally began"）。
        #[test]
        fn a_thrown_round_boundary_hands_the_seat_over_while_the_phase_says_not_started() {
            let cfg = standard();
            let mut state = fight(&["hero", "enemy"]);
            start_current_turn(&mut state, &cfg, &mut ThrowsAt::new()).expect("第一回合开始");

            // turn-end 里第二次 `resolve_pending_queues` 落在 `advance_to_next_combatant` **之后**
            let mut host = ThrowsAt::new();
            host.throw_at_queue_call = 2;
            assert_eq!(
                end_current_turn(&mut state, &cfg, &mut host),
                Err(TurnError::Host(HostFailure::Effect)),
                "第二次排空要抛"
            );
            assert_eq!(
                state.active_combatant_id.as_ref().map(|id| id.as_str()),
                Some("enemy"),
                "席位已经换人（产品现场）"
            );
            assert_eq!(
                state.turn_phase,
                CombatTurnPhase::WaitingToStartTurn,
                "而相位说这一回合**还没开始** —— 两者矛盾，只能靠 Start 收拢"
            );
            // 恢复：Start 就是"让这个席位合法地开始它自己的回合"，然后就能正常结束
            let mut host = ThrowsAt::new();
            start_current_turn(&mut state, &cfg, &mut host).expect("敌人的回合可以开始");
            end_current_turn(&mut state, &cfg, &mut host).expect("然后正常结束");
            assert_eq!(
                state.active_combatant_id.as_ref().map(|id| id.as_str()),
                Some("hero"),
                "一圈之后回到英雄"
            );
        }

''' + TEST_ANCHOR

assert src.count(TEST_ANCHOR) == 1, src.count(TEST_ANCHOR)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src.replace(TEST_ANCHOR, TEST))
print("tests written")
