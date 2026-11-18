# -*- coding: utf-8 -*-
"""§430 闸门：节目**中途抛错**时，已经入队的效果不许丢。

造法：把 `headbutt` 的 `chooseCards.Max` 改成 0（`Min` 仍是 1）⇒ `begin_choice` 抛错，
而它的第一段 `dealDamage 9` **已经入队**。判据：`play_card` 必须返回 Err，**且**敌人掉 9 血。
"""

import io

PATH = "kernel/rd-core/src/play.rs"
src = io.open(PATH, encoding="utf-8").read()

ANCHOR = '''    fn give_card(state: &mut CombatState, who: &str, zone: CardZone, instance: &str, definition: &str) {'''
TEST = '''    /// §430：**节目中途抛错时，已入队的效果先结算，再报错。**
    ///
    /// 玩家报的「头槌没有让敌人减少生命」有两半：前半是候选表装不下弃牌堆（§428 已修），
    /// 后半是"抛错把已经入队的伤害一起丢掉了"。这一条测的是后半：把 `chooseCards.Max` 改成 0
    /// （`Min` 仍是 1）⇒ `begin_choice` 抛错，而第一段 `dealDamage 9` 已经入队。
    ///
    /// 判据：`play_card` **返回 Err**（错误要报），**同时**敌人掉了 9 血（已发生的效果不许消失）。
    #[test]
    fn a_program_that_fails_after_dealing_damage_keeps_the_damage() {
        let mut blob = core_image();
        // ① 定位 headbutt 的节目：`sequence[dealDamage, chooseCards]`
        let choose_tid = {
            let content = parse(&blob);
            let card = content
                .lookup_in("headbutt", crate::content::EK_CARD)
                .expect("headbutt 在镜像里");
            let ir = Ir::new(&content);
            let root = ir.card_program_root(card.index).expect("节目的根");
            assert_eq!(root.kind_str(), Ok("node.sequence"), "headbutt 是 sequence");
            let mut buf = [0u16; 8];
            let count = root.term_list_field("Children", &mut buf).expect("Children");
            assert_eq!(count, 2, "两段：伤害 + 挑牌");
            let choose = NodeRef::new(&content, buf[1]);
            assert_eq!(choose.kind_str(), Ok("node.chooseCards"), "第二段是 chooseCards");
            buf[1]
        };
        // ② 把 `Max` 改成 0（`Min` 保持 1）⇒ `min > max`，`begin_choice` 抛 `Count`
        {
            let content = parse(&blob);
            let at = field_slot_offset(&content, choose_tid, "Max");
            patch16(&mut blob, at, 0);
        }
        let content = parse(&blob);
        {
            let choose = NodeRef::new(&content, choose_tid);
            assert_eq!(choose.int_field("Max").expect("Max"), Some(0), "补丁生效");
            assert_eq!(choose.int_field("Min").expect("Min"), Some(1), "Min 没被动");
        }

        // ③ 打这张牌
        let mut state = arena();
        // 弃牌堆里先放一张（让 `chooseCards` 有候选，候选数 >= Min）
        give_card(&mut state, "enemy_a", CardZone::DiscardPile, "filler_1", "defend");
        give_card(&mut state, "hero", CardZone::Hand, "headbutt_1", "headbutt");
        let hp_before = state.combatant(&cid("enemy_a")).expect("enemy").health_current;

        let outcome = crate::play::play_card(
            &mut state,
            Some(&content),
            &request("headbutt_1", Some("enemy_a")),
        );
        assert!(
            outcome.is_err(),
            "节目必须抛错（`Max=0` 而 `Min=1`）：{outcome:?}"
        );
        let hp_after = state.combatant(&cid("enemy_a")).expect("enemy").health_current;
        assert_eq!(
            hp_before - hp_after,
            9,
            "已经入队的 9 点伤害必须结算（§430：抛错只管后面的节点，不管已经排队的）"
        );
    }

''' + ANCHOR

assert src.count(ANCHOR) == 1
src = src.replace(ANCHOR, TEST)
io.open(PATH, "w", encoding="utf-8", newline="\n").write(src)
print("ok 闸门")
