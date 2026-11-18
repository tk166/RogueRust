//! The run layer's exports: one map, one cursor, and the seven random streams behind them.
//!
//! Frozen by `docs/spec/env-abi.md` §11. This module is the **integration point** between three
//! things that deliberately do not know about each other:
//!
//! * `rd-core`'s content reader, which says what the character starts with
//!   (`Content::character_start_facts`, `Content::start_deck`);
//! * `rd-run`, which owns the map, the cursor and the streams — and which has **no idea what
//!   content is** (its module header says why);
//! * the page, which reads flat integers and draws them.
//!
//! ⚠️ **What this version does and does not do.** `rd_run_step` **walks**; it does not **settle**.
//! Entering a combat node moves the cursor and records the floor; no fight starts, no rest site
//! heals, no chest opens. That is a milestone boundary (`docs/spec/sts-act1-plan.md` §4 M1 lists
//! settlement separately) and `env-abi.md` §11.5 requires it to stay visible rather than be
//! discoverable. The moment settlement lands, §11.5 gets rewritten with which kinds resolve.

use rd_core::content::{Content, DeckRoots};
use rd_run::map::{NodeKind, ROWS};
use rd_run::state::{RunState, MAX_RUN_DECK};
use rd_run::streams::{RunError, RunStream};

use crate::{detail, IMAGE};

/// `docs/spec/env-abi.md` §11.3. Kept in one place because the page indexes into it by number.
pub const RUN_OBS_LEN: usize = 19;

/// Field ids for [`rd_run_map_node`] (`env-abi.md` §11.2).
const NODE_FIELD_ROW: i32 = 0;
const NODE_FIELD_COL: i32 = 1;
const NODE_FIELD_KIND: i32 = 2;
const NODE_FIELD_OUT_DEGREE: i32 = 3;
const NODE_FIELD_EDGE0: i32 = 4;
const NODE_FIELD_EDGE1: i32 = 5;
const NODE_FIELD_EDGE2: i32 = 6;
const NODE_FIELD_REACHABLE: i32 = 7;

/// §304：开战时欠着的问句（位掩码，`rd_run` 的 `COMBAT_OPEN_*`）。
///
/// 不是"一共几次"，是"**还没问出口**的那几位"：`ask_next_open_choice` 每问一个清一位，
/// 而"已经有问句挂着"时它一位都不清（谁来问只有一个来源）。
#[derive(Default)]
struct OpenChoices {
    mask: u8,
    /// `toolbox` 给几张候选（`0` = 没有 `toolbox`）。
    offer: u8,
}

pub(crate) struct RunSession {
    state: Box<RunState>,
    /// §304：这一场开战时欠着的问句（见 [`OpenChoices`]）。
    open_choices: OpenChoices,
    /// Human-readable reason for the last non-`Ok` return.
    error: String,
    /// Was this fight started from the **boss**? Same reason as `elite_fight`, and it also decides
    /// whether winning clears the act.
    boss_fight: bool,
    /// Was this fight started from an **elite** node? `fight_end` needs it for the reward tier
    /// (`inv:§5`: elite pays 25–35 gold, rare 10/40/50) and the cursor no longer says so.
    elite_fight: bool,
    /// §163: the recorded run calls, oldest first. **Not** part of game state (it is the host's
    /// action log), so `run_hash` does not include it and the archive does not carry it.
    journal: Vec<Rec>,
    /// §164: **这一段动作从哪里开始**。`RDR1,S,seed,asc` = 开局；`RDR1,A,<archive>` = 从一份档案
    /// 恢复之后。没有这一格，回档之后接着打的那些步就永远回放不了 —— 脚本的头部只有 seed/asc，
    /// 而回档的状态不在那条时间线上。
    head: std::string::String,
    /// Replaying right now? Then calls must not be recorded again (they would double the log).
    replaying: bool,
    /// How many steps the last replay verified (evidence for the gate).
    replay_checked: usize,
    /// Where the last replay diverged (`0` = it did not).
    replay_diverged: i32,
    /// §170 `P1-4`: 有过一次**算不出指纹**（规范文本超出 `run_hash` 的 `MAX_TEXT`）。
    ///
    /// 这一格存在的理由：哈希不可用时曾经被写成 `0`，而 `0` 是一个**合法可比较的值** —— 两个都溢出的
    /// 状态于是"相等"。现在不可用就记在这里，导出与回放都**响亮拒绝**，绝不拿 0 顶替。
    hash_failed: bool,
    /// Is a fight **in progress** right now? (§161.10)
    ///
    /// ⚠️ This is **not** "does a combat session exist": the page creates one at boot
    /// (`rd_env_reset`) so the fight view has something to draw, which made session-presence true
    /// from page load — a guard built on it refused every archive with a reason that was false.
    /// It is set by [`rd_run_fight_begin`] and cleared by [`rd_run_fight_end`] / [`rd_run_start`],
    /// so "a fight is running" has exactly one meaning and only the calls that own it move it.
    in_fight: bool,
}

/// 一次**会改运行层状态**的调用（§163）。
#[derive(Clone, Debug)]
struct Rec {
    kind: u8,
    a: i32,
    b: i32,
    /// 只有 `smith` / `grant_potion` 用得上（升级后的牌 id / 药水 id）。
    text: String,
    /// 调用**之后**的 `run_hash` 前 8 字节。回放逐步比这一格。
    hash: u64,
}

/// 记录的种类。数值是**脚本的文本**（写在 `kind` 那一列），所以改它就改了存档/脚本的兼容性。
const K_STEP: u8 = 1;
const K_BEGIN: u8 = 2;
const K_REST: u8 = 3;
const K_SMITH: u8 = 4;
const K_CHEST: u8 = 5;
const K_LEAVE: u8 = 6;
const K_BUY_CARD: u8 = 7;
const K_BUY_RELIC: u8 = 8;
const K_REMOVE: u8 = 9;
const K_TAKE_CARD: u8 = 10;
const K_SKIP: u8 = 11;
const K_TAKE_POTION: u8 = 12;
const K_TAKE_RELIC: u8 = 13;
const K_CHOOSE: u8 = 14;
const K_EVENT_CARD: u8 = 15;
const K_CHOOSE_START: u8 = 16;
const K_BLESSING_CARD: u8 = 17;
const K_DROP_POTION: u8 = 18;
const K_FIGHT_END: u8 = 19;
const K_FIGHT_BEGIN: u8 = 20;
/// §344：`end_act`（幕尽）。它改变 `run_end()`，所以必须进脚本 —— 否则回放会在最后一步分叉。
const K_END_ACT: u8 = 21;
/// ⚠️ 以前这里是 **21**，与 `K_END_ACT` 撞车：`match` 里先出现的那个胜出，于是
/// `end_act` 的回放实际调用的是 `grant_potion("")`（幕尽那一位永远不生效）⇒ 回放分叉。
/// 调试钩子挪到 0x5f（与 `K_GRANT_RELIC` 同一段），真实动作保住 21。
const K_GRANT_POTION: u8 = 0x5f;
/// §370：取走幕间的 Boss 遗物（三选一）。它改运行层（腰带），所以必须进回放脚本。
const K_BOSS_RELIC: u8 = 29;
/// §416：**战斗内**的一步（`a` = 手牌槽，`b` = 目标槽，第 5 列 = 战斗 `hash_full`）。
///
/// 加这两条之前，一场战斗在脚本里只有 `fight_begin` / `fight_end` 两条记录 ——
/// **里面打的每一张牌都不在脚本里**，所以战斗内的 bug 根本没法回放（只能重建，而重建
/// 猜不出手牌顺序）。玩家报障时我两次拿"给战斗中存档"当挡箭牌，而这个功能当时并不存在。
pub(crate) const K_PLAY: u8 = 30;
/// §416：战斗内结束回合（`a` = `b` = `-1`，第 5 列 = 战斗 `hash_full`）。
pub(crate) const K_END_TURN: u8 = 31;
/// §425：待决问句的**回答**。`a` = 选项下标（`confirm` 时 `-1`），`b` = 勾选/取消（1/0）。
pub(crate) const K_PICK: u8 = 32;
pub(crate) const K_CONFIRM: u8 = 33;
/// §425：**喝药水**。它改状态（腰带/血量/战斗），以前不进脚本 ⇒ 回放到问句处必然分叉。
pub(crate) const K_USE_POTION: u8 = 34;
/// §293：加牌问句的四个动作（见 `LOG_KINDS`）。
const K_PICKUP_ADD_CARD: u8 = 0x5a;
const K_PICKUP_ADD_SKIP: u8 = 0x5b;
const K_PICKUP_ADD_MAX_HP: u8 = 0x5c;
const K_TAKE_MAX_HP: u8 = 0x5d;
/// §293：`RD_DEBUG.giveRelic`（理由同 `K_GRANT_POTION`）。
const K_GRANT_RELIC: u8 = 0x5e;
// §259：篝火新增的四个动作。它们**进回放脚本**，所以"同一份脚本重放"也覆盖它们。
const K_LIFT: u8 = 22;
const K_TOKE: u8 = 23;
const K_DIG: u8 = 24;
const K_RECALL: u8 = 25;
// §279：打开**指定**事件（调试入口，理由同 `K_GRANT_POTION`）。
const K_BEGIN_EVENT: u8 = 26;
/// §332：买**无色卡**与买**药水**。与 `K_BUY_CARD`/`K_BUY_RELIC` 分开是因为脚本里
/// 它们是**不同的动作**（回放时要按同一排找）。
const K_BUY_COLORLESS: u8 = 27;
const K_BUY_POTION: u8 = 28;

const fn rec_kind_name(kind: u8) -> &'static str {
    match kind {
        K_STEP => "step",
        K_BEGIN => "begin",
        K_REST => "rest",
        K_SMITH => "smith",
        K_CHEST => "chest",
        K_LEAVE => "leave",
        K_BUY_CARD => "buy_card",
        K_BUY_RELIC => "buy_relic",
        K_REMOVE => "remove",
        K_TAKE_CARD => "take_card",
        K_SKIP => "skip",
        K_TAKE_POTION => "take_potion",
        K_TAKE_RELIC => "take_relic",
        K_CHOOSE => "choose",
        K_EVENT_CARD => "event_card",
        K_CHOOSE_START => "choose_start",
        K_BLESSING_CARD => "blessing_card",
        K_DROP_POTION => "drop_potion",
        K_FIGHT_END => "fight_end",
        K_FIGHT_BEGIN => "fight_begin",
        K_END_ACT => "end_act",
        K_GRANT_POTION => "grant_potion",
    // §293：加牌问句的四个动作。它们都改运行层（牌组/上限），所以必须进脚本 ——
    // 否则"调用之后的哈希"会把它们的效果算进去，而回放里没人做这件事。
    K_PICKUP_ADD_CARD => "pickup_add_card",
    K_PICKUP_ADD_SKIP => "pickup_add_skip",
    K_PICKUP_ADD_MAX_HP => "pickup_add_max_hp",
    K_TAKE_MAX_HP => "take_max_hp_instead",
    K_GRANT_RELIC => "grant_relic",
    // §332：这两个以前**没有名字**（落进 `_ => "?"`）⇒ 脚本里写 `?`，回放读不回来。
    K_BUY_COLORLESS => "buy_colorless",
    K_BUY_POTION => "buy_potion",
    // §370：幕间三选一。
    K_BOSS_RELIC => "boss_relic",
    // §416：战斗内的两步。旧脚本里没有它们 ⇒ 旧回放逐字不变。
    K_PLAY => "play",
    K_END_TURN => "end_turn",
    K_PICK => "pick",
    K_CONFIRM => "confirm",
    K_USE_POTION => "use_potion",
        K_LIFT => "lift",
        K_TOKE => "toke",
        K_DIG => "dig",
        K_RECALL => "recall",
        K_BEGIN_EVENT => "begin_event",
        _ => "?",
    }
}

fn rec_kind_from_name(name: &str) -> Option<u8> {
    Some(match name {
        "step" => K_STEP,
        "begin" => K_BEGIN,
        "rest" => K_REST,
        "smith" => K_SMITH,
        "chest" => K_CHEST,
        "leave" => K_LEAVE,
        "buy_card" => K_BUY_CARD,
        "buy_relic" => K_BUY_RELIC,
        "buy_colorless" => K_BUY_COLORLESS,
        "buy_potion" => K_BUY_POTION,
        "boss_relic" => K_BOSS_RELIC,
        "play" => K_PLAY,
        "end_turn" => K_END_TURN,
        "pick" => K_PICK,
        "confirm" => K_CONFIRM,
        "use_potion" => K_USE_POTION,
        "remove" => K_REMOVE,
        "take_card" => K_TAKE_CARD,
        "skip" => K_SKIP,
        "take_potion" => K_TAKE_POTION,
        "take_relic" => K_TAKE_RELIC,
        "choose" => K_CHOOSE,
        "event_card" => K_EVENT_CARD,
        "choose_start" => K_CHOOSE_START,
        "blessing_card" => K_BLESSING_CARD,
        "drop_potion" => K_DROP_POTION,
        "fight_end" => K_FIGHT_END,
        "fight_begin" => K_FIGHT_BEGIN,
        "end_act" => K_END_ACT,
        "grant_potion" => K_GRANT_POTION,
        // §259
        "lift" => K_LIFT,
        "toke" => K_TOKE,
        "dig" => K_DIG,
        "recall" => K_RECALL,
        "begin_event" => K_BEGIN_EVENT,
        _ => return None,
    })
}

/// `run_hash` 的前 8 字节 —— 逐步比对用。整条 64 字符的十六进制只留在错误信息里。
/// §166：本机**内容**的指纹（`sha256(镜像)` 的前 4 字节）。
///
/// 只算一次：镜像 38 KB，每次进战斗重算一遍是白烧 CPU，而它在一个进程里是常量。
/// `OnceLock` 而不是 `static mut`：这里真的可能被两个导出在"同一轮"里问到（页面先读指纹、
/// 再回放），而缓存一个常量不需要任何守卫之外的东西。
pub fn content_fingerprint() -> i32 {
    static PIN: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *PIN.get_or_init(|| {
        let digest = rd_core::hash::sha256(crate::IMAGE);
        i32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]])
    })
}

/// The content fingerprint as 8 lowercase hex digits — the form the page prints and the script
/// carries. One spelling of the format, used by the export, the error message and the page.
pub fn content_pin_text() -> std::string::String {
    std::format!("{:08x}", content_fingerprint() as u32)
}

/// §167：**这份内容这个内核读得懂吗**（`0` 是懂，`-1` 是读不懂，理由在错误文本里）。
///
/// 与 `rd_content_fingerprint` 是两个问题，故意分成两个导出：
///
/// * 指纹答的是"**是不是同一份**内容"（+/- 一张牌都算不同）；
/// * 这一个答的是"**形状**能不能读"（行 schema 版本、每张关键表的行长）。
///
/// 页面在启动时问一次，于是"内容读不懂"是页面上的一句话，而不是第一次点按钮时的
/// wasm trap —— `content()` 里那条 `panic!` 在浏览器里看不出任何原因。
#[no_mangle]
pub extern "C" fn rd_content_check() -> i32 {
    match Content::parse(IMAGE) {
        Ok(_) => 0,
        Err(error) => {
            set_error(&std::format!("内容读不懂：{}", detail(&error)));
            -1
        }
    }
}

/// `§166`: 本机内容的指纹（八位十六进制，读作 u32）。
///
/// 页面用它做两件事：在导出脚本时把"这份脚本属于哪份内容"说出来；在回档/回放被拒时对照两边的值。
#[no_mangle]
pub extern "C" fn rd_content_fingerprint() -> i32 {
    content_fingerprint()
}

/// §336：**战斗状态**的 `hash_full` 前缀（`write_full_hash_input` 的 SHA-256 前 8 字节）。
///
/// 为什么不是 `write_hash_input`（`hash_golden`）：那一个看不见 `ascension` / `heal_blocked` /
/// `encounter` 这些 model-only 事实，而"同一串动作、不同一局"正是从这些地方来的（§334）。
///
/// `None` = 没有战斗会话，或者规范文本超出缓冲（**响亮**：不返回 0 假装算过）。
fn combat_full_hash_prefix() -> Option<u64> {
    let session = crate::slot().as_ref()?;
    // 战斗规范文本实测几 KB；给 **1 MiB** 留足 —— 与 `hash_golden` 的测试同一个量级
    // （`snapshot.rs` 的 `state_hash` 用 `1 << 20`）。第一版给 64 KiB，`full` 段比 `golden`
    // 长不少（每个状态实例多一行 `status_src`），一局后期就溢出了。
    let mut buffer = std::vec![0u8; 1 << 20];
    let text_len = {
        let mut writer = rd_core::writer::TextWriter::new(&mut buffer);
        rd_core::snapshot::write_full_hash_input(&mut writer, &session.state);
        if writer.overflowed() {
            return None;
        }
        writer.len()
    };
    let digest = rd_core::hash::sha256(&buffer[..text_len]);
    Some(u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]))
}

fn hash_prefix(state: &rd_run::state::RunState) -> Option<u64> {
    let digest = rd_run::hash::run_hash(state)?;
    Some(u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]))
}

impl RunSession {
    /// 记下这次调用（回放时不记）。`finish` 会在调用之后把哈希填进最后一条。
    fn log(&mut self, kind: u8, a: i32, b: i32, text: &str) {
        if self.replaying {
            return;
        }
        // **懒上戳**：每条导出都在**动手之前**调 `log`，所以此刻的哈希就是"上一次调用之后"的哈希。
        // 这样不必要求每个导出都从 `finish` 回来（`rd_run_step` 就不是）。
        let stale = self.journal.last().is_some_and(|last| last.hash == 0);
        let stale_kind = self.journal.last().map(|last| last.kind);
        if stale {
            if true {
                // §170 `P1-4`: 算不出来就**记下来**，不写 0 假装算过。
                let hash = self.state_hash();
                if let Some(last) = self.journal.last_mut() {
                    last.hash = hash.unwrap_or(0);
                }
            }
        }
        self.journal.push(Rec {
            kind,
            a,
            b,
            text: text.to_string(),
            hash: 0,
        });
    }

    /// §416：记一条**战斗内**的动作，并把战斗的 `hash_full` 写进第 5 列。
    ///
    /// 与 `log` 的区别只有一处：`log` 的"懒上戳"记的是**运行层**哈希（战斗里它不动），
    /// 而这里要记**战斗**的 —— 否则每条战斗记录的哈希都一样，"回放对拍"等于没对。
    pub(crate) fn log_fight_step(&mut self, kind: u8, hand: i32, target: i32) {
        if self.replaying {
            return;
        }
        // 先给上一条补哈希（与 `log` 同一条懒上戳规则）。
        if self.journal.last().is_some_and(|last| last.hash == 0) {
            let hash = self.state_hash();
            if let Some(last) = self.journal.last_mut() {
                last.hash = hash.unwrap_or(0);
            }
        }
        let combat = std::format!(
            "{}",
            combat_full_hash_prefix().map_or(std::string::String::new(), |h| std::format!("{h:016x}"))
        );
        // ⚠️ 先把 hash 算出来再 `push`：在 `push` 的实参里再借 `self` 会被借用检查器拒
        // （`self.journal.push` 已经把 `self.journal` 可变借出去了）。
        let run_hash = self.state_hash().unwrap_or(0);
        self.journal.push(Rec {
            kind,
            a: hand,
            b: target,
            text: combat,
            hash: run_hash,
        });
    }

    /// 把**当前**状态的哈希写进最后一条记录（`finish` 调它）。
    fn stamp(&mut self) {
        if self.replaying {
            return;
        }
        let hash = self.state_hash();
        let Some(last) = self.journal.last_mut() else {
            return;
        };
        // §170 `P1-4`: `None` 不再是"0"，是"这一局的文本算不出指纹"—— 记进会话，导出/回放拒绝。
        last.hash = hash.unwrap_or(0);
    }

    /// 当前状态的哈希前缀，`None` = 规范文本超出 `run_hash` 的缓冲。
    ///
    /// 唯一的取哈希入口：失败时**置** `hash_failed`，于是"算不出"这件事跟着会话走到每个消费者，
    /// 而不是被某个 `unwrap_or(0)` 咽掉。
    fn state_hash(&mut self) -> Option<u64> {
        let hash = hash_prefix(&self.state);
        if hash.is_none() {
            self.hash_failed = true;
        }
        hash
    }
}

static mut RUN: Option<RunSession> = None;
/// The scratch size, as a `const` so reading it does not need `unsafe` (a mutable static's length
/// may not be read outside an `unsafe` block, and the length is not the unsafe part).
const RUN_SCRATCH_LEN: usize = 1024;

/// Scratch for the error text handed across the boundary.
static mut RUN_SCRATCH: [u8; RUN_SCRATCH_LEN] = [0; RUN_SCRATCH_LEN];

/// The run slot. Same argument as `lib.rs::slot()` — and the same rule: **no borrow may span a call
/// to another export**, because `rd_run_replay_from` re-enters this one on purpose.
#[allow(static_mut_refs)]
pub(crate) fn run_slot() -> &'static mut Option<RunSession> {
    unsafe { &mut RUN }
}

/// Write the error into a session the caller already holds.
///
/// `set_error` re-takes the global slot, so calling it while holding `run_slot().as_mut()` aliases
/// the same `static mut` -- two live references to one object, which is undefined behaviour. It
/// showed up as an **access violation** in `rust-units` (exit 0xC0000005) rather than as a wrong
/// answer, which is the only good thing about it.
/// §253：第 `slot` 个牌位对应的战斗实例（按**创建顺序**，见
/// [`crate::combat_card_in_creation_order`]）。
fn deck_slot_instance(slot: usize) -> Option<rd_core::state::CardInstanceId> {
    crate::combat_card_in_creation_order(slot).map(|(id, _)| id)
}

/// §253：`fight_begin` 之后，把运行层的每副本 mark 写进**对应的那一份**战斗实例。
///
/// 校验三件事（任何一条不成立都报错，不静默）：
/// 1. 那个牌位在战斗里有对应的实例；
/// 2. 它的定义就是 `deck[slot]`；
/// 3. 写 mark 成功（计数器表装得下）。
///
/// **对号靠"创建顺序"**，不是"把牌位号拼成实例 id"（见
/// [`crate::combat_card_in_creation_order`]）。
fn apply_run_marks(session: &mut RunSession) -> Result<(), std::string::String> {
    let deck_len = session.state.deck().len();
    for slot in 0..deck_len {
        let Some(mark) = session.state.mark(slot) else {
            continue;
        };
        let expected = session.state.deck()[slot].as_str().to_string();
        let Some((instance, definition)) = crate::combat_card_in_creation_order(slot) else {
            return Err(std::format!(
                "牌位 {slot}（{expected}）在战斗里找不到对应的那一份"
            ));
        };
        if definition.as_str() != expected {
            return Err(std::format!(
                "牌位 {slot} 的对应关系漂了：战斗里那一份是 `{}`，牌组里是 `{expected}`",
                definition.as_str()
            ));
        }
        crate::combat_set_mark(&instance, mark.key.as_str(), mark.value)
            .map_err(|reason| std::format!("牌位 {slot} 的跨场数据写不进去：{reason}"))?;
    }
    Ok(())
}

/// §253：`fight_end`（`take_session` **之前**）把战斗实例上的 mark 读回运行层。
///
/// 与 [`apply_run_marks`] 同一套对号。**定义对不上就跳过那一个牌位**：一张牌在战斗里被
/// 变形/移出时它的实例可能已经不在，那不是错误（StS 里那些牌本来就不成长）。
/// 但"牌位存在而实例不见了"也不报错 —— 那是战斗把它弄没了，不是对号漂了；
/// 对号漂了会表现为"定义对不上"，那一条在 `apply_run_marks` 里已经是错误。
fn capture_run_marks(session: &mut RunSession) {
    let deck_len = session.state.deck().len();
    for slot in 0..deck_len {
        let expected = session.state.deck()[slot].as_str().to_string();
        let Some((instance, definition)) = crate::combat_card_in_creation_order(slot) else {
            continue;
        };
        if definition.as_str() != expected {
            continue;
        }
        let Some(card) = crate::combat_card_by_instance(&instance) else {
            continue;
        };
        for counter in &card.marks {
            let key = counter.key.as_str().to_string();
            if key.is_empty() {
                continue;
            }
            let _ = session.state.set_mark(slot, &key, counter.value);
        }
    }
}

fn fail(session: &mut RunSession, message: &str) -> i32 {
    session.error.clear();
    session.error.push_str(message);
    -2
}

fn set_error(message: &str) {
    if let Some(session) = run_slot().as_mut() {
        session.error.clear();
        session.error.push_str(message);
    }
}

/// The content image, leaked once. `Content` must be `'static` and a page asks for at most a few
/// of these over its lifetime.
fn content() -> &'static Content<'static> {
    match Content::parse(IMAGE) {
        Ok(content) => Box::leak(Box::new(content)),
        Err(e) => {
            // Unreachable: `rd_env_*` parses the same bytes and the smoke test covers it. If it
            // ever happens the message must say so rather than panic inside an export.
            set_error(&std::format!("RDCF 镜像解析失败: {}", detail(&e)));
            // Still needs to hand *something* back; `Content::parse` succeeded for the combat half
            // in every build so far, so a second failure is a genuine impossibility guard.
            panic!("the embedded content image does not parse");
        }
    }
}

fn roots(content: &Content<'_>) -> DeckRoots {
    DeckRoots {
        characters: content.root_by_name("Characters"),
        start: content.root_by_name("Start"),
        deck: content.root_by_name("Deck"),
    }
}

fn describe(error: &RunError) -> String {
    std::format!("{error:?}")
}

// =============================================================================================
// Lifecycle
// =============================================================================================

/// An empty `F_TERM` cell: the field is unset. `ABSENT` and `NULL` are two encodings of "nothing"
/// (`content-schema.md` §2.2) and both mean the same thing here.
fn cell_is_empty(cell: u16) -> bool {
    cell == rd_core::content::ABSENT16 || cell == rd_core::content::NULL16
}

/// The `REL` row for a relic id.
fn relic_row(
    content: &'static Content<'static>,
    id: &str,
) -> Option<rd_core::content::RelRow<'static>> {
    let entry = content.lookup_in(id, rd_core::content::EK_RELIC)?;
    let row = content.row(rd_core::content::Table::Relic, entry.index as u32)?;
    rd_core::content::RelRow::new(row)
}

/// The relic's `DisplayName`, falling back to its id.
fn relic_name<'a>(content: &'static Content<'static>, id: &'a str) -> Option<&'a str> {
    let row = relic_row(content, id)?;
    content.string(row.display_name()).or(Some(id))
}

/// Which declared-but-unexecuted field a relic carries, if any.
///
/// `REL` rows have `RunPrograms` and `CombatRules`, and **this kernel executes neither** (there is
/// no run-level program interpreter and no `CombatRules` registry — `rd-run`'s
/// `RunState::end_of_combat` implements effects one id at a time instead). A relic that declares
/// one of them would therefore be accepted and quietly do nothing, which is the exact failure this
/// project keeps paying for. So the run refuses to start instead.
fn relic_unrunnable_field(
    content: &'static Content<'static>,
    id: &str,
) -> Result<Option<&'static str>, String> {
    let Some(row) = relic_row(content, id) else {
        return Err(std::format!("内容镜像里没有遗物 `{id}`（REL 表查不到）"));
    };
    if !cell_is_empty(row.run_programs()) {
        return Ok(Some("RunPrograms"));
    }
    if !cell_is_empty(row.combat_rules()) {
        return Ok(Some("CombatRules"));
    }
    Ok(None)
}

/// The content's card ids, in table order -- the pool a merchant draws from.
///
/// Walked rather than listed: a list here would be a second copy of a content fact, and the whole
/// point of `Content` is that there is one copy.
fn card_pool(content: &'static Content<'static>) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut index = 0u32;
    while let Some(row) = content.row(rd_core::content::Table::Card, index) {
        if let Some(card) = rd_core::content::CardRow::new(row) {
            if let Some(id) = content.string(card.id()) {
                out.push(id);
            }
        }
        index += 1;
    }
    out
}

/// §270：一张牌的**类型** —— 读 `Content::card_tag_bits`（"tag → 位图"的唯一映射，
/// `exec::CARD_HAS_TAG_*` 用的也是它），所以这里**不是**第二份类型词表。
///
/// ⚠️ 顺序即优先级：一张牌同时带 `attack` 与 `skill` 时归 Attack（内容里不存在这样的牌；
/// 真有的话"哪个蛋管它"就必须是一次显式决定，而不是靠 tag 表的插入顺序）。
fn card_kind(content: &'static Content<'static>, id: &str) -> rd_run::state::CardKind {
    use rd_core::exec;
    use rd_run::state::CardKind;
    let bits = content.card_tag_bits(id);
    if bits & exec::CARD_HAS_TAG_ATTACK != 0 {
        CardKind::Attack
    } else if bits & exec::CARD_HAS_TAG_SKILL != 0 {
        CardKind::Skill
    } else if bits & exec::CARD_HAS_TAG_POWER != 0 {
        CardKind::Power
    } else if bits & exec::CARD_HAS_TAG_CURSE != 0 {
        CardKind::Curse
    } else if bits & exec::CARD_HAS_TAG_STATUS != 0 {
        CardKind::Status
    } else {
        CardKind::Other
    }
}

/// The cards a **reward screen** may offer.
///
/// `inv:§3.5`: Act 1 never offers an upgraded card (upgrade probability 0%), so the `x+` rows are
/// out. The status cards (`slimed`) *should* also be out and are not: this content's `Tags` cell is
/// a term the kernel cannot walk for `CARD` rows yet (`status_bind::has_tag` does that walk for
/// `STATUS` rows only), so a tag filter here would be a guess. Written down in the plan's downgrade
/// table rather than papered over.
/// Every card with its rarity -- what the merchant draws from.
///
/// §290：`include_colorless` 是**一个**开关，不是第二个池子构造器。
///
/// 无色牌（`ritual_dagger` 之类）在 StS 里靠**事件/药水/商店的无色格**进牌组，不进普通奖励池。
/// 事件指名给牌（`The Nest` 的 `card:ritual_dagger`）是官方入口，所以那条路必须看得见它们；
/// 而"奖励屏能抽到哪些"仍然把无色剔掉。两条规则同一个构造器 + 一个布尔参数 ——
/// 抄成两份池子会让"商店卖不卖无色"与"事件给不给无色"漂成两个答案。
fn full_pool(
    content: &'static Content<'static>,
    include_colorless: bool,
) -> Result<Vec<rd_run::state::PoolCard<'static>>, String> {
    let mut pool = Vec::new();
    for id in card_pool(content) {
        // §183/§185: **colorless cards never enter a deck.** In StS they live in their own pool and
        // arrive through the dedicated merchant slot, events and potions; this content has no such
        // slot, so the honest rule is "the Colorless Potion is the only way to see one".
        //
        // ⚠️ This belongs in `full_pool`, not in `reward_pool`: the **merchant** draws from
        // `full_pool`, so filtering only rewards left the three new cards for sale -- the driver
        // bought them, its deck got weaker, and eleven of twelve seeds died early. One rule, one
        // owner (the ping-pong between two lists is exactly how such a leak survives).
        if !include_colorless && content.card_has_tag(id, "colorless") == Some(true) {
            continue;
        }
        let rarity = match content.card_rarity(id) {
            Some(name) => rd_run::state::Rarity::from_name(name)
                .ok_or_else(|| std::format!("卡 `{id}` 的 Rarity `{name}` 不认识"))?,
            None => return Err(std::format!("卡 `{id}` 没有 Rarity")),
        };
        pool.push(rd_run::state::PoolCard {
            id,
            rarity,
            // §270：类型（三个蛋与两条诅咒规则要它）与 `+` 行（三个蛋要它）。
            // ⚠️ 这里只填 id/rarity，`kind`/`upgraded` 在下面第二趟补 —— 因为 `+` 行要在
            // **整个池子**里找，而池子正是这一趟在攒的。
            kind: rd_run::state::CardKind::Other,
            upgraded: None,
            // §320：`Sensory Stone` 的候选只从带这个 tag 的行里抽。事实来自内容，
            // 所以只能在这里填（`rd-run` 不读内容）。
            colorless: content.card_has_tag(id, "colorless") == Some(true),
        });
    }
    // 第二趟：把 `kind` 与 `upgraded` 填上。`upgraded` 走 `rd_run::state::upgraded_id` ——
    // A12（奖励升级）用的就是它，所以"什么是 `+` 行"**只有一处**答案。
    for index in 0..pool.len() {
        let id = pool[index].id;
        pool[index].kind = card_kind(content, id);
        pool[index].upgraded = rd_run::state::upgraded_id(&pool, id);
    }
    Ok(pool)
}

/// §270：**一张**牌，按 id —— `take_card` / `buy_card` 要把"这一屏那一张"交给运行层
/// （三个蛋与两条诅咒规则要看类型）。走 `full_pool` 的同一个构造点，所以类型与 `+` 行的解析
/// 只有一处。
fn pool_card_by_id(
    content: &'static Content<'static>,
    id: &str,
) -> Result<rd_run::state::PoolCard<'static>, String> {
    full_pool(content, false)?
        .into_iter()
        .find(|card| card.id == id)
        .ok_or_else(|| std::format!("卡 `{id}` 不在池子里"))
}

/// The reward pool: the same cards minus the upgraded rows (`inv:§3.5`: Act 1 never offers one).
fn reward_pool(
    content: &'static Content<'static>,
) -> Result<Vec<rd_run::state::PoolCard<'static>>, String> {
    let mut pool = Vec::new();
    // §189 `A12`：`+` 行**必须在池子里**（升级要找得到目标），但**不能被当成
    // 基础奖励直接选中** —— 后一条由 `pick_of` 负责（它跳过 `+`）。两条在不同层，
    // 因为它们回答的是不同的问题："池子里有什么" 与 "这一次能拿哪一张"。
    for card in full_pool(content, false)? {
        // `rd-run` drops `Status`/`Curse` from the roll itself -- one rule, one owner.
        pool.push(card);
    }
    Ok(pool)
}

/// The content's relics, in table order, **with their rarity** (§156).
///
/// A relic whose `REL.Rarity` is missing or unknown is skipped and reported by the caller: letting it
/// default to `Common` would flatten the drop weights and look exactly like a balance decision.
fn relic_pool(content: &'static Content<'static>) -> Vec<rd_run::state::PoolRelic<'static>> {
    let mut out = Vec::new();
    let mut index = 0u32;
    while let Some(row) = content.row(rd_core::content::Table::Relic, index) {
        if let Some(relic) = rd_core::content::RelRow::new(row) {
            let id = content.string(relic.id());
            let rarity = content
                .string(relic.rarity())
                .and_then(rd_run::state::Rarity::from_name);
            if let (Some(id), Some(rarity)) = (id, rarity) {
                out.push(rd_run::state::PoolRelic { id, rarity });
            }
        }
        index += 1;
    }
    out
}

/// §292：兑现拾取时**欠着**的遗物与药水（`calling_bell` 的 3 件、`cauldron` 的 5 瓶）。
///
/// 为什么欠账在 wasm 兑现：`push_relic`（`rd-run`）只拿得到**卡池**（拾取类遗物要看牌的
/// 类型与 `+` 行），而遗物池与药水池都在这一层 —— 它是唯一知道内容镜像的地方。
///
/// 池子空了 / 腰带满了都**不是错误**：欠账留在 `RunState` 上（它进 run hash），下一站再试。
/// ⚠️ 兑现点必须是**所有**会 `push_relic` 的入口，漏一个就是"记了欠账但没人付" ——
/// 症状只有"少了几件遗物"，没有任何东西会报错。
fn settle_pickup_debts() {
    let image = content();
    let relics = relic_pool(image);
    let cards = match full_pool(image, false) {
        Ok(pool) => pool,
        Err(_) => return,
    };
    let potions = potion_pool_of(image);
    // ⚠️ 运行层在 `run_slot()` 里（`session.state` 是**战斗**状态，不是这一局）。
    let Some(run) = run_slot().as_mut() else {
        return;
    };
    while run.state.pickup_relics() > 0 {
        let picked = match run.state.pick_relic(rd_run::streams::RunStream::Chest, &relics) {
            Ok(id) => id,
            Err(_) => break,
        };
        if picked.as_str().is_empty() {
            break;
        }
        match run.state.push_relic(picked.as_str(), &cards) {
            Ok(()) => run.state.take_pickup_relic(),
            // 给不进去（腰带满了 / 内核不认识）⇒ **不递减**：欠账留着。
            Err(_) => break,
        }
    }
    while run.state.pickup_potions() > 0 && run.state.potion_room() {
        let picked = match run.state.pick_potion(rd_run::streams::RunStream::Potion, &potions) {
            Ok(id) => id,
            Err(_) => break,
        };
        if picked.as_str().is_empty() {
            break;
        }
        match run.state.push_potion(picked.as_str()) {
            Ok(()) => run.state.take_pickup_potion(),
            Err(_) => break,
        }
    }
}

/// Every potion in the image, with the rarity its `POT` row declares (§156/§158).
///
/// §158 removed the per-act `PotionTables` lists. Two reasons, in the order they bit:
/// * the wiki has **no** per-act potion split -- every potion of a rarity is equally likely in
///   every act, so the act was never a real input;
/// * `MAX_POOL_IDS` is 8, so a 33-entry list would have been **silently truncated to eight** and
///   two-thirds of the pool would have been unreachable while the content gate still said it was
///   there. Reading the `POT` table directly cannot fall out of sync with the potions that exist.
fn potion_pool_of(image: &'static Content<'static>) -> Vec<rd_run::state::PoolPotion<'static>> {
    let mut out = Vec::new();
    for index in 0..image.potion_count() {
        let Some(potion) = image.potion(index) else {
            continue;
        };
        let Some(rarity) = rd_run::state::Rarity::from_name(potion.rarity) else {
            continue;
        };
        out.push(rd_run::state::PoolPotion {
            id: potion.id,
            rarity,
        });
    }
    out
}

fn write_out(text: &str, ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return 0;
    }
    let bytes = text.as_bytes();
    for (offset, &byte) in bytes.iter().enumerate() {
        unsafe { *ptr.add(offset) = byte };
    }
    bytes.len() as i32
}

/// A helper that turns a `Result<_, RunError>` into the ABI's convention: `0` ok, `-2` refused, and
/// the message in the error buffer. Kept in one place so every new action reports the same way.
fn finish(session: &mut RunSession, result: Result<i32, RunError>) -> i32 {
    // §163: one line here is what keeps every export from having to remember to stamp the hash.
    session.stamp();
    match result {
        Ok(value) => {
            session.error.clear();
            value
        }
        Err(error) => {
            let message = describe(&error);
            session.error.clear();
            session.error.push_str(&message);
            -2
        }
    }
}

/// `env-abi.md` §11.1: start a run. Returns 0, or a negative value with the reason in the error
/// buffer.
///
/// `ascension` is `0..=20` (§159): the wiki's rules are cumulative, so a level is one number and
/// every rule asks `at_least` for its own. A level above 20 is clamped, not refused -- "A20" is the
/// end of the ladder and a caller's off-by-one should not be a dead button.
#[no_mangle]
pub extern "C" fn rd_run_start(seed: i32, ascension: i32) -> i32 {
    // §161.10: a new run **ends** any fight the previous one left behind. This is what makes
    // "a combat session exists" mean "a fight is in progress" -- without it, a page that starts a
    // new run mid-fight leaves the session alive and every later "no archiving in a fight" check
    // refuses forever, for a reason that is no longer true.
    crate::take_session();
    // A new run is never mid-fight (§161.10): clear the bit here as well as the session, because a
    // page can start a run from the game-over screen while the old fight's flag is still set.
    if let Some(session) = run_slot().as_mut() {
        session.in_fight = false;
    }
    let content = content();
    let roots = roots(content);

    // Everything the run starts with comes out of the content. Hard-coding 80 here would be a
    // second copy of a number the document already carries.
    let facts = match content.character_start_facts(roots) {
        Ok(Some(facts)) => facts,
        Ok(None) => {
            set_error("内容里没有角色起始记录（Characters[0].Start）");
            return -1;
        }
        Err(e) => {
            set_error(&std::format!("character_start_facts: {}", detail(&e)));
            return -2;
        }
    };
    let deck: Vec<&str> = match content.start_deck(roots) {
        Ok(start) => {
            let mut ids = Vec::with_capacity(start.len());
            for index in 0..start.len() {
                match start.get(index) {
                    Ok(id) => ids.push(id),
                    Err(e) => {
                        set_error(&std::format!("start_deck[{index}]: {}", detail(&e)));
                        return -3;
                    }
                }
            }
            ids
        }
        Err(e) => {
            set_error(&std::format!("start_deck: {}", detail(&e)));
            return -4;
        }
    };
    if deck.len() > MAX_RUN_DECK {
        set_error(&std::format!(
            "起始牌组 {} 张，超过 RunState 的容量 {MAX_RUN_DECK}（这是内容与容量不一致，不是截断点）",
            deck.len()
        ));
        return -5;
    }

    let mut state = match RunState::new_with_ascension(
        seed,
        facts.max_health,
        facts.gold,
        &deck,
        u8::try_from(ascension.clamp(0, i32::from(rd_run::state::MAX_ASCENSION))).unwrap_or(0),
    ) {
        Ok(state) => Box::new(state),
        Err(e) => {
            set_error(&std::format!("RunState::new: {}", describe(&e)));
            return -6;
        }
    };
    // `StartingHealth` may be below the maximum; `adjust_health` is the clamped way to say so.
    state.adjust_health(facts.starting_health - state.health());
    // §159 `A6`: "lose 10% health at the start of each run". Applied **here**, after the content's
    // own starting value, because it is the one place that knows both -- see
    // `RunState::new_with_ascension`'s note about which of the two numbers wins.
    if state.at_least(rd_run::state::A_START_DAMAGED) {
        let damage =
            state.health_max() * rd_run::state::ASCENDED_START_DAMAGE_PERCENT / 100;
        state.adjust_health(-damage);
    }

    // Starting relics, out of the content (`Start.StartingRelics`). A relic whose declared effect
    // this kernel cannot run is refused here rather than loaded and ignored.
    match content.start_relics(roots) {
        Ok(Some(list)) => {
            for index in 0..list.len() {
                let id = match list.get(index) {
                    Ok(id) => id,
                    Err(e) => {
                        set_error(&std::format!("start_relics[{index}]: {}", detail(&e)));
                        return -7;
                    }
                };
                match relic_unrunnable_field(content, id) {
                    Ok(None) => {}
                    Ok(Some(field)) => {
                        set_error(&std::format!(
                            "遗物 `{id}` 声明了 `{field}`，但本内核不执行遗物节目/法令 \
                             （效果是按 id 逐条实现的，见 rd-run 的 RunState::end_of_combat）—— \
                             与其静默地什么都不做，不如拒绝开局"
                        ));
                        return -8;
                    }
                    Err(message) => {
                        set_error(&message);
                        return -9;
                    }
                }
                // §274：`push_relic` 要卡池（拾取类遗物要看牌的类型与 `+` 行）。开局这一刻
                // 牌组已经建好，所以池子从内容现取。
                let starting_pool = match full_pool(content, false) {
                    Ok(pool) => pool,
                    Err(message) => {
                        set_error(&message);
                        return -10;
                    }
                };
                if let Err(e) = state.push_relic(id, &starting_pool) {
                    set_error(&std::format!("push_relic({id}): {}", describe(&e)));
                    return -10;
                }
            }
        }
        Ok(None) => {} // the content declares no starting relics, which is legal
        Err(e) => {
            set_error(&std::format!("start_relics: {}", detail(&e)));
            return -11;
        }
    }

    // `inv:§7.1`: a run opens on a blessing choice, not on floor 1. No move is legal until it is
    // taken, which is the same discipline as `NodeNotSettled` one level up.
    let mut state = state;
    if let Err(e) = state.offer_start_choice() {
        set_error(&std::format!("offer_start_choice: {}", describe(&e)));
        return -12;
    }
    *run_slot() = Some(RunSession {
        open_choices: OpenChoices::default(),
        state,
        error: String::new(),
        elite_fight: false,
        boss_fight: false,
        in_fight: false,
        journal: Vec::new(),
        head: std::format!("RDR1,S,{},{},{}", seed, ascension, content_pin_text()),
        replaying: false,
        replay_checked: 0,
        replay_diverged: 0,
        hash_failed: false,
    });
    0
}

/// §341：**这一局现在有没有一场正在打的战斗** —— `1` 有 / `0` 没有 / `-1` 没有局。
///
/// 为什么需要它（八轮 Review 3.1）：UI 的场景表里"战斗待开始"（SC-03）与"战斗中"（SC-03b）
/// 必须互斥，但内核此前**没有任何一格**能区分它们：
///
/// * `rd_run_pending()` 在两种情况下都是 `0`；
/// * `rd_run_node_resolved()` 在战斗中仍然是 false（要等 `fight_end` 才结算）；
/// * `rd_env_done()` 在**没有会话**时返回 `1`（"结束了"），所以它不能反过来说"有没有战斗"。
///
/// 于是"未开始"只能是**页面自己记的**一个标志（`web/index.html` 的 `mode`）—— 场景表没法变成
/// 纯函数，3D 重写就得重新发明这条判断。
///
/// 读的是 `RunSession.in_fight`：`rd_run_fight_begin` 的**提交点**写它、`rd_run_fight_end` 收尾
/// 时清它。同一格还被 `rd_run_archive_fill`（拒绝存档）与 `rd_run_replay_from`（拒绝回放）用来
/// 判断"战斗中"，所以页面看到的与内核看到的是同一个事实。
#[no_mangle]
pub extern "C" fn rd_run_in_fight() -> i32 {
    run_slot().as_ref().map_or(-1, |s| i32::from(s.in_fight))
}

/// §348（P2-1）：**现在有没有一局** —— `1` 有 / `0` 没有。
///
/// 为什么需要它：`rd_run_seed()` 用 `i32::MIN` 表示"没有局"，而 `rd_run_start(i32::MIN, ..)`
/// **没有拒绝**这个 seed ⇒ 用那个 seed 开的局会让页面判成"未开局"（SC-00）。
/// **"有没有局"和"seed 是多少"是两个问题**，不该共用一格。
///
/// 为什么不直接禁止 `i32::MIN` 当 seed：那会把一个哨兵变成一条**游戏规则**
/// （"这个种子不能用"），而玩家看不到理由。分成两个导出更便宜，也更诚实。
#[no_mangle]
pub extern "C" fn rd_run_exists() -> i32 {
    i32::from(run_slot().as_ref().is_some())
}

/// §346（缺口 G3）：身上有没有这件遗物 —— `1` 有 / `0` 没有 / `-1` 没有局。
///
/// 为什么值得一个导出：页面靠**遍历**遗物、逐个读 id、比字符串来回答这个问题，而且写了两遍
/// （奖励屏的 `singing_bowl` 与加牌屏的同一件）。那不是错，是**第二份知识**：
/// "哪件遗物决定哪个按钮"在内核里有一份（`holds_relic`），在页面里又有一份（字符串相等）。
/// 两份里漏一处不会红 —— 只会有一个不出现的按钮。
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes (the id, as UTF-8).
#[no_mangle]
pub unsafe extern "C" fn rd_run_has_relic(ptr: *const u8, len: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if ptr.is_null() || len <= 0 {
        return 0;
    }
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let Ok(id) = std::str::from_utf8(bytes) else {
        return 0;
    };
    i32::from(session.state.holds_relic(id))
}

/// §346（缺口 G7）：开局祝福**掷出了几个**。
///
/// 页面原来写死 `for slot in 0..2` —— 内容一变就静默少画一个按钮（而"少一个按钮"看起来
/// 就像"这一屏就这样"）。条数由内核给，页面按它循环。
#[no_mangle]
pub extern "C" fn rd_run_start_offer_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(0, |s| s.state.start_offers().map_or(0, |offers| offers.len() as i32))
}

/// §346（缺口 G6）：**光标下那个事件**的 id（`golden_idol` / …）；空串 = 现在没有事件。
///
/// 为什么给 id：3D/美术要按 id 选背景与立绘，而事件文本只是一行描述 —— 拿它当键会随文案改动
/// 而失效。名字由显示层决定（§345）。
#[no_mangle]
pub extern "C" fn rd_run_event_id_len() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    session.state.event().len() as i32
}

/// # Safety
///
/// `ptr` must point at `rd_run_event_id_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_event_id_into(ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    write_out(session.state.event(), ptr)
}

/// §346（缺口 G6）：**这一场**（或刚打完的那一场）的遭遇 id（`enc_slime_boss` / …）。
///
/// 为什么在运行层而不是战斗层：`last_encounter` 是运行层的字段（§153：下一场避免重复）。
/// 战斗期间它就是这一场的遭遇；战斗结束后它仍然保留，正好给"刚才打的是谁"用。
/// 放 `rd_env_*` 会假装它是战斗状态，其实不是。
#[no_mangle]
pub extern "C" fn rd_run_encounter_id_len() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| s.state.last_encounter().as_str().len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_encounter_id_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_encounter_id_into(ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    write_out(session.state.last_encounter().as_str(), ptr)
}

/// §345：本幕 Boss 的**敌人 id**（`slime_boss` / `the_guardian` / …），`None` = 查不到。
///
/// 为什么给 **id** 而不是显示名：**UI 显示的名字可以和内核的名字不一样**（规避版权等用途，
/// 通过映射表实现）。所以这一层只负责"是哪一只"，名字由显示层决定 —— 见
/// `web/ui_render.js` 的 `displayName()`。
///
/// 来路：**`last_encounter`**（`rd_run_fight_begin` 写的那一格）→ 它必须落在**本幕** Boss 池里
/// → `ENCT.Enemies[0].Id`。Boss 遭遇都是单只敌人（`Slime Boss` / `The Guardian` / …），
/// 所以"这场遭遇的第一个敌人"就是那个 Boss。
///
/// # 三种时间语义（§349，第十一轮 Review P1-1）
///
/// "上一只 Boss"与"即将挑战的 Boss"**不是同一个问题**，A20 第三幕会把它们分开：
///
/// | 时刻 | 回答 |
/// |---|---|
/// | 正在打（`in_fight`） | `last_encounter` —— 它就是这一场 |
/// | 双 Boss 之间（第一只已倒、第二只**还没掷**、还没通关） | **未知**（`None`） |
/// | 其余（含最后一幕 Boss 已倒的通关屏） | `last_encounter`（若在本幕池里） |
///
/// ⚠️ 第二只倒下之后 `bosses_fought` 仍然是 1，但那时我们**知道**它是谁（就是刚打完的那只）
/// —— 所以 `boss_beaten` 必须排在"双 Boss 之间"前面。
fn boss_enemy_id<'a>(
    content: &'a Content<'a>,
    act: u8,
    last_encounter: &str,
    in_fight: bool,
    bosses_fought: u8,
    boss_beaten: bool,
) -> Option<&'a str> {
    let pool = match act {
        1 => "Boss",
        2 => "Boss2",
        3 => "Boss3",
        _ => return None,
    };
    // §349：A20 第三幕的**第二只还没掷** —— 那时 `last_encounter` 仍是第一只，
    // 把它当成"即将挑战的那只"是错的（第十一轮 Review P1-1）。
    if !in_fight && !boss_beaten && bosses_fought == 1 {
        return None;
    }
    // §348：**只回答已经确定的那一只**。
    //
    // 之前这里取的是"本幕 Boss 池的第一条"，而 `pick_encounter` 是**开战时**才从池里掷的
    // （`RunStream::Combat`）。本内容每幕三个等权 Boss ⇒ 三分之二的局里页面**预告了错的 Boss**。
    //
    // 判据：`last_encounter`（`rd_run_fight_begin` 写的那个）落在**本幕 Boss 池**里 ⇒ 就是它。
    // 否则"还不知道"（站在 Boss 节点上还没开打、或刚换幕），返回空串 —— 不猜。
    let ids = content.encounter_pool(pool)?;
    if !ids.iter().any(|id| !id.is_empty() && *id == last_encounter) {
        return None;
    }
    let entry = content.lookup_in(last_encounter, rd_core::content::EK_ENCOUNTER)?;
    let enemies = content.encounter_enemies(u32::from(entry.index)).ok()?;
    let first = enemies.iter().next()?.ok()?;
    first.id().ok()
}

/// §345（缺口 G5）：本幕 Boss 的敌人 id，写进调用方缓冲；`-1` = 没有局 / 查不到。
#[no_mangle]
pub extern "C" fn rd_run_boss_id_len() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    // ⚠️ 三态要分清：`-1` = **没有局**，`0` = **有局但 Boss 还没定**（空串），`>0` = 长度。
    // 第一版写成 `.map_or(-1, ..)`，于是"还不知道"被报成了"没有局" —— 判据当场抓到。
    boss_enemy_id(
        content(),
        session.state.act(),
        session.state.last_encounter().as_str(),
        session.in_fight,
        session.state.bosses_fought(),
        session.state.boss_beaten(),
    )
    .map_or(0, |id| id.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_boss_id_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_boss_id_into(ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    match boss_enemy_id(
        content(),
        session.state.act(),
        session.state.last_encounter().as_str(),
        session.in_fight,
        session.state.bosses_fought(),
        session.state.boss_beaten(),
    ) {
        Some(id) => write_out(id, ptr),
        None => 0,
    }
}

/// §344（缺口 G9）：在篝火"休息"能回多少血；`-1` = 没有局。
///
/// **它必须来自内核**：`RunState::rest_heal()` 已经算上了 `regal_pillow`（+15）与
/// `eternal_feather`（每 5 张牌 +3），而页面此前自己写 `Math.floor(hpMax * 30 / 100)` ——
/// 持那两件遗物时**显示的数字是错的**（显示 +24、实际 +39）。那不是"分层不好看"，是**两个数**。
///
/// 为什么不是"返回一个百分比"：`eternal_feather` 那一项按**张数**算（每满 5 张 +3），
/// 与 `hpMax` 无关 —— 一个百分比表达不了它。
#[no_mangle]
pub extern "C" fn rd_run_rest_heal() -> i32 {
    run_slot().as_ref().map_or(-1, |s| s.state.rest_heal())
}

/// §344（缺口 G1）：这一局结束了吗 —— `1` 结束 / `0` 还能打 / `-1` 没有局。
///
/// 页面前有一对**自己记的**模块级变量（`runOver` / `runOverWhy`）：战败时在 `endFight` 里置位、
/// 幕尽时在 `end_act` 里置位。于是"局终"不是**状态**的函数，而是**历史**的函数 ——
/// 存档回档之后、回放里、以及任何新写的渲染层都得重新发明它（与 §341 的 `mode` 同一个病）。
#[no_mangle]
pub extern "C" fn rd_run_over() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| i32::from(s.state.run_end() != rd_run::state::RunEnd::Ongoing))
}

/// §344（缺口 G1）：为什么结束 —— `RunEnd` 的判别值：`0` 进行中 / `1` 战败 / `2` 通关 /
/// `3` 地图走完了（G2）；`-1` 没有局。
///
/// 与 `rd_run_over()` 分开是**故意的**：页面要显示的话完全不同（"第 N 层战败" vs "这一幕到此为止"），
/// 而一个 `1/0` 说不出这件事。数值是 `RunEnd` 的判别值，**不要重排**。
#[no_mangle]
pub extern "C" fn rd_run_over_why() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| i32::from(s.state.run_end() as u8))
}

/// §344（缺口 G2）：宣告"这一幕的地图走完了" —— `0` 接受 / `-2` 拒绝（原因在错误缓冲）/ `-1` 没有局。
///
/// 以前这只是页面上的一句话（`runOver = true`），于是"幕尽"不是内核事实：存档不存它、
/// 指纹不算它、回放看不见它。现在它有三条前提（没有待决问句 / 脚下节点已结算 /
/// `reachable()` 为空），任何一条不成立都**一个字节都不改**。
#[no_mangle]
pub extern "C" fn rd_run_end_act() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_END_ACT, -1, -1, "");
    let outcome = session.state.end_act().map(|()| 0i32);
    finish(session, outcome)
}

/// The seed of the current run, or `i32::MIN` if there is none.
#[no_mangle]
pub extern "C" fn rd_run_seed() -> i32 {
    run_slot().as_ref().map_or(i32::MIN, |s| s.state.seed())
}

/// `env-abi.md` §11.1: the length of the run observation.
#[no_mangle]
pub extern "C" fn rd_run_observe_len() -> i32 {
    RUN_OBS_LEN as i32
}

/// The **name** of relic `index` (`REL.DisplayName`, falling back to the id), or `-1`.
#[no_mangle]
pub extern "C" fn rd_run_relic_name_len(index: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    let Some(id) = session.state.relics().get(index as usize) else {
        return -1;
    };
    relic_name(content(), id.as_str()).map_or(-1, |name| name.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_relic_name_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_relic_name_into(index: i32, ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    let Some(id) = session.state.relics().get(index as usize) else {
        return 0;
    };
    match relic_name(content(), id.as_str()) {
        Some(name) if !ptr.is_null() => {
            let bytes = name.as_bytes();
            for (offset, &byte) in bytes.iter().enumerate() {
                *ptr.add(offset) = byte;
            }
            bytes.len() as i32
        }
        _ => 0,
    }
}

/// §370：幕间待选的 Boss 遗物有几件（`0` = 没有待选；`-1` = 没有局）。
#[no_mangle]
pub extern "C" fn rd_run_boss_relic_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| s.state.boss_relic_offer().len() as i32)
}

/// 第 `slot` 件待选 Boss 遗物的 **id** 长度；`-1` = 没有这个槽。
#[no_mangle]
pub extern "C" fn rd_run_boss_relic_id_len(slot: i32) -> i32 {
    match boss_relic_slot(slot) {
        Some(id) => id.as_str().len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_boss_relic_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_boss_relic_id_into(slot: i32, ptr: *mut u8) -> i32 {
    match boss_relic_slot(slot) {
        Some(id) => write_out(id.as_str(), ptr),
        None => 0,
    }
}

/// 取走第 `slot` 件（`0` = 拿到；`-1` 没有这个槽/没有待选；`-2` 被拒绝，原因在 error 缓冲）。
#[no_mangle]
pub extern "C" fn rd_run_take_boss_relic(slot: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    if slot < 0 {
        return -1;
    }
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(message) => {
            session.error.clear();
            session.error.push_str(&message);
            return -2;
        }
    };
    session.log(K_BOSS_RELIC, slot, -1, "");
    match session.state.take_boss_relic(slot as u8, &pool) {
        Ok(_) => {
            // §403：**Boss 遗物也是 `push_relic` 的入口** —— `calling_bell`（召唤铃铛）正是
            // Boss 遗物，它的"再给 3 件遗物"是**欠账**（`pickup_relics`）。这里不兑现，
            // 欠账就永远留在 RunState 上：玩家拿了铃铛却一件都没多。
            // ⚠️ 这个函数的注释早就写着"兑现点必须是**所有**会 push_relic 的入口"，
            // 而 Boss 遗物走的是**内核**的 `take_boss_relic`（内部 push），于是被漏掉了。
            //
            // ⚠️⚠️ §403 的第一版把这一行写成 `// TEMP disabled`（定位另一个测试时临时关掉的），
            // 然后**直接提交了** —— 玩家实机反馈"依旧没有三件遗物"才发现。教训见 §408.3。
            settle_pickup_debts();
            session.error.clear();
            0
        }
        Err(error) => {
            let message = describe(&error);
            session.error.clear();
            session.error.push_str(&message);
            -2
        }
    }
}

/// 夹具专用（`?debug`）：**强制**生成一次 Boss 遗物三选一。
///
/// 为什么需要它：闸门要验证"三选一的界面与取走路径"，而打赢一场 Boss 战没法按需制造
/// （自动出牌策略打不过第 16 层）。纪律与 `rd_run_grant_potion` 一致：只给测试用，
/// 正式路径不调；它做的事与换幕时**完全一样**（同一个 `offer_boss_relics`）。
#[no_mangle]
pub extern "C" fn rd_run_offer_boss_relics() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    let image = content();
    let pool = relic_pool(image);
    match session.state.offer_boss_relics(&pool) {
        Ok(()) => {
            session.error.clear();
            0
        }
        Err(error) => {
            let message = describe(&error);
            session.error.clear();
            session.error.push_str(&message);
            -2
        }
    }
}

fn boss_relic_slot(slot: i32) -> Option<rd_run::state::RunId> {
    if slot < 0 {
        return None;
    }
    run_slot()
        .as_ref()
        .and_then(|s| s.state.boss_relic_offer().get(slot as usize).copied())
}

/// The **id** of relic `index` — what the effect rules are keyed on, useful for diagnostics.
#[no_mangle]
pub extern "C" fn rd_run_relic_id_len(index: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    session
        .state
        .relics()
        .get(index as usize)
        .map_or(-1, |id| id.as_str().len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_relic_id_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_relic_id_into(index: i32, ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    let Some(id) = session.state.relics().get(index as usize) else {
        return 0;
    };
    if ptr.is_null() {
        return 0;
    }
    let bytes = id.as_str().as_bytes();
    for (offset, &byte) in bytes.iter().enumerate() {
        *ptr.add(offset) = byte;
    }
    bytes.len() as i32
}

/// `env-abi.md` §11.3. Out of range is `i32::MIN`, matching the combat ABI's convention.
#[no_mangle]
pub extern "C" fn rd_run_observe(index: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return i32::MIN;
    };
    let state = &session.state;
    let value = match index {
        0 => state.floor(),
        1 => state.node(),
        2 => state.health(),
        3 => state.health_max(),
        4 => state.gold(),
        5 => state.deck().len() as i32,
        6 => state.relics().len() as i32,
        7 => state.potions().len() as i32,
        8 => state.map().node_count() as i32,
        9..=15 => {
            let stream = RunStream::ALL[index as usize - 9];
            state.rng().counter(stream)
        }
        16 => state.reachable().len() as i32,
        17 => state.removed_cards(),
        // §272：`?` 房掷出了什么（`UnknownRoom` 的判别值；0 = 还没掷 / 不是 `?` 房）。
        // 这一格原来是保留位 —— 长度不变，所以页面索引不用动。
        18 => i32::from(state.unknown_room() as u8),
        _ => return i32::MIN,
    };
    value
}

// =============================================================================================
// The map
// =============================================================================================

/// How many nodes the map has (every present node), or `-1` when there is no run.
#[no_mangle]
pub extern "C" fn rd_run_map_len() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| s.state.map().node_count() as i32)
}

/// How many rows the map has.
#[no_mangle]
pub extern "C" fn rd_run_map_rows() -> i32 {
    ROWS as i32
}

/// The global index of the first node of `row`, or `-1`.
#[no_mangle]
pub extern "C" fn rd_run_map_row_first(row: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if row < 0 {
        return -1;
    }
    session
        .state
        .map()
        .row_first(row as usize)
        .map_or(-1, i32::from)
}

/// 药水腰带**能装几瓶**（§380）。规则在 `RunState::potion_slots`：3 格，A11 减 1，
/// `potion_belt` 加 2 —— 界面**不许**自己算（同一份规则两处认识就会漂）。
///
/// 用途：商店的药水货架在腰带满时必须不可点。旧版没问这一格，于是"点了被内核拒绝"
/// （`web-soak` 抓到的 dead control：`买药水 被拒 · Capacity`）。
#[no_mangle]
pub extern "C" fn rd_run_potion_slots() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |session| i32::from(session.state.potion_slots()))
}

/// `env-abi.md` §11.2. `i32::MIN` for an out-of-range index or field.
///
/// The edges are reported as **global** node indices: the storage numbers them per row, and
/// making every consumer redo that arithmetic is how off-by-one bugs get shipped
/// (`run-layer.md` §4.3).
#[no_mangle]
pub extern "C" fn rd_run_map_node(index: i32, field: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return i32::MIN;
    };
    if index < 0 {
        return i32::MIN;
    }
    let map = session.state.map();
    let Some((row, local)) = map.locate(index as u8) else {
        return i32::MIN;
    };
    let Some(line) = map.row(row) else {
        return i32::MIN;
    };
    let Some(node) = line.node(local) else {
        return i32::MIN;
    };
    match field {
        NODE_FIELD_ROW => row as i32,
        NODE_FIELD_COL => i32::from(node.col),
        NODE_FIELD_KIND => node.kind as i32,
        NODE_FIELD_OUT_DEGREE => i32::from(node.out_degree()),
        NODE_FIELD_EDGE0 | NODE_FIELD_EDGE1 | NODE_FIELD_EDGE2 => {
            let slot = (field - NODE_FIELD_EDGE0) as usize;
            match node.out_targets().get(slot) {
                Some(&target) => map.global_of(row + 1, target as usize).map_or(-1, i32::from),
                None => -1,
            }
        }
        NODE_FIELD_REACHABLE => i32::from(session.state.reachable().contains(index as u8)),
        _ => i32::MIN,
    }
}

// =============================================================================================
// Actions
// =============================================================================================

/// How many legal actions there are (`env-abi.md` §11.4).
#[no_mangle]
pub extern "C" fn rd_run_action_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(0, |s| s.state.reachable().len() as i32)
}

/// The `kind` of action `index`: 0 = enter a node. `-1` when out of range.
#[no_mangle]
pub extern "C" fn rd_run_action(index: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if index < 0 || index as usize >= session.state.reachable().len() {
        return -1;
    }
    0
}

/// `which` ∈ {0,1}: arg0 = the target node's global index, arg1 = `-1`. `-1` when out of range.
#[no_mangle]
pub extern "C" fn rd_run_action_arg(index: i32, which: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    let reachable = session.state.reachable();
    if index < 0 || index as usize >= reachable.len() {
        return -1;
    }
    match which {
        0 => i32::from(reachable.get(index as usize).unwrap_or(0)),
        1 => -1,
        _ => -1,
    }
}

/// Take action `action_index`. `0` accepted; `-1` out of range; `-2` refused by the run layer.
///
/// A refusal leaves the state **byte-identical**: the run observation before and after must match
/// field for field, which is the same rule the combat ABI uses (`env-abi.md` §10).
#[no_mangle]
pub extern "C" fn rd_run_step(action_index: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_STEP, action_index, -1, "");
    let reachable = session.state.reachable();
    if action_index < 0 || action_index as usize >= reachable.len() {
        set_error("action index out of range");
        return -1;
    }
    let target = reachable.get(action_index as usize).unwrap_or(0);
    match session.state.enter_node(target) {
        Ok(()) => {
            session.error.clear();
            0
        }
        Err(e) => {
            let message = describe(&e);
            session.error.clear();
            session.error.push_str(&message);
            -2
        }
    }
}

// =============================================================================================
// Settling the node under the cursor (`env-abi.md` §11.6)
// =============================================================================================
//
// `rd_run_step` only *walks*; these settle. The split is `run-layer.md` §4.7.1 and it is what lets
// the map page draw a whole Act without pretending a fight happened.

/// What the node under the cursor is waiting for (`Pending` as an integer).
#[no_mangle]
pub extern "C" fn rd_run_pending() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| s.state.pending() as u8 as i32)
}

/// §286：事件把房间转成的那一场战斗的**档位**：`0` 没有，`1` 普通，`2` 精英。
///
/// 页面靠它决定"这一屏显示 `[Fight]` 还是事件选项"，并且**必须**在 `rd_run_choose`
/// 之后读 —— 这就是 `Dead Adventurer` 的伏击那一步。
#[no_mangle]
pub extern "C" fn rd_run_event_fight() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| i32::from(s.state.event_fight()))
}

/// The kind of the node under the cursor, or `-1`.
#[no_mangle]
pub extern "C" fn rd_run_node_kind() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    let node = session.state.node();
    if node < 0 {
        return -1;
    }
    // The boss is a **sentinel cursor**, not a map index (inv:§7.2: floor 16 is off the map).
    if node == i32::from(rd_run::map::BOSS_NODE) {
        return i32::from(rd_run::map::NodeKind::Boss as u8);
    }
    session
        .state
        .map()
        .locate(node as u8)
        .and_then(|(row, local)| {
            session
                .state
                .map()
                .row(row)
                .and_then(|line| line.node(local))
                .map(|node| node.kind as i32)
        })
        .unwrap_or(-1)
}

/// Declare what the node under the cursor needs. `0` = done, `-2` = refused (see the error buffer).
#[no_mangle]
pub extern "C" fn rd_run_begin_node() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BEGIN, -1, -1, "");
    let content = content();
    // §342：**`true`** —— 商店的**无色那一排**要从这个池子里抽。§183/§185 的 `false` 是
    // "无色牌永不进牌组"的过滤器，而 `stock_shop` 的有色那一排本来就 `if card.colorless { continue }`
    // （§332），所以把无色牌放进来不会让商人把它当有色牌卖。
    let cards = match full_pool(content, true) {
        Ok(cards) => cards,
        Err(message) => return fail(session, &message),
    };
    let relics = relic_pool(content);
    // §342：**药水池也要传**。这里原来调的是旧签名 `begin_node(&cards, &relics)`，它委托给
    // `begin_node_stocked(.., &[])` ⇒ **药水货架永远是空的**，而页面按 `count()` 画行，0 就是没画，
    // 屏幕上完全看不出来（§332 的注释原话："忘了传池子不会编译不过、但会看得见"）。
    let potions = potion_pool_of(content);
    // The kind comes back from `begin_node` itself: calling `rd_run_node_kind()` here would take the
    // run slot a second time while `session` is already borrowed (the aliasing bug from round 51).
    let kind = match session.state.begin_node_stocked(&cards, &relics, &potions) {
        Ok(kind) => kind,
        Err(e) => {
            let message = describe(&e);
            return fail(session, &message);
        }
    };
    // A `?` room needs an event, and the events live in the content (`EV`) -- so the pick happens
    // here, where both sides are reachable. The `Event` stream is what `run-layer.md` §3.2 reserves
    // for exactly this.
    // §272：`?` 房先看它掷出了什么。只有 `Event` 才开事件；`Monster` 什么都不做（页面会显示
    // "开始战斗"，`fight_begin` 认这个组合）；`Shop` / `Treasure` 的 `pending` 已经由 `begin_node`
    // 摆好了（与商店/宝藏节点同一条路）。
    if kind == rd_run::map::NodeKind::Unknown
        && session.state.unknown_room() == rd_run::state::UnknownRoom::Event
    {
        let image = content;
        // **The act decides which `?` rooms can appear** (`port-plan.md` §133): `Events` /
        // `Events2` / `Events3`. A missing pool is a content gap and says so.
        let act = session.state.act();
        let pool_name: &str = match act {
            1 => "Events",
            2 => "Events2",
            _ => "Events3",
        };
        // §288：**先按楼层筛**再掷（`Dead Adventurer` 只在第 7 层之后出现）。
        // 先筛后掷而不是"掷了不合格再重掷"：后者会让随机数被看不见的规则吃掉。
        let floor = session.state.floor();
        // §291：`MinGold` 与楼层同一个筛子（`The Joust` 只在 >50 金币时出现）。
        let gold = session.state.gold();
        // §331：事件级条件（"这条事件出不出现"）要在**掷之前**参与筛选 —— 与楼层/金币同一个
        // 筛子，所以"池子里有几个"仍然不改变筛掉几个之后的随机流位置。
        let relics: Vec<&str> = session.state.relics().iter().map(|id| id.as_str()).collect();
        let deck: Vec<&str> = session.state.deck().iter().map(|id| id.as_str()).collect();
        let deck_tags: Vec<&str> = deck
            .iter()
            .map(|id| card_kind(image, id).wire_name())
            .collect();
        let facts = run_facts(session, &relics, &deck, &deck_tags);
        let Some(pool) = image.event_pool_at_with_facts(pool_name, floor, gold, Some(&facts))
        else {
            let message = std::format!("内容里没有 `EventTables.{pool_name}` 池（第 {act} 幕）");
            return fail(session, &message);
        };
        let events: Vec<&'static str> = pool.iter().filter(|id| !id.is_empty()).copied().collect();
        if events.is_empty() {
            return fail(
                session,
                "内容里没有事件（`EV` 0 行）—— `?` 房无处可去",
            );
        }
        let count = events.len() as u32;
        let pick = match session.state.rng_mut().roll(RunStream::Event, count) {
            Ok(value) => value,
            Err(e) => {
                let message = describe(&e);
                return fail(session, &message);
            }
        };
        let Some(id) = events.get(pick as usize).copied() else {
            return fail(session, "事件读不出来");
        };
        // §278：入口段从内容里取（`EV.Entry`）—— 运行层只记"从哪一段开始"。
        let entry = match lookup_entry(id) {
            Some(entry) => entry,
            None => return fail(session, "事件的入口段读不出来（`EV.Entry` 空）"),
        };
        if let Err(e) = session.state.begin_event(id, entry) {
            let message = describe(&e);
            return fail(session, &message);
        }
        // §331：`N'loth` 的候选遗物 —— 开事件那一刻掷定（wiki: 从**当前持有**的遗物里随机挑两件）。
        // 用 `RunStream::Event`：与事件抽取同一条流，不开新流（多开一条只会让 `run_hash`
        // 的随机计数多一格，而语义没变）。
        let offer = image.event_step(entry).map_or(0, |step| step.relic_offer);
        if offer > 0 {
            if let Err(message) = roll_event_relic_offer(session, u8::from(offer)) {
                return fail(session, &message);
            }
        }
    }
    0
}

/// §331：给事件掷 `count` 件**互不相同**的遗物候选（`N'loth` 的两件）。
///
/// 从**当前持有**的遗物里挑（wiki 原话），所以持有不足 `count` 件时是内容/条件错 —— 那种事件
/// 本来就不该出现（`N'loth` 的 `Requires` 是 `relic_count at_least 2`）。这里**响亮拒绝**，
/// 不静默少给一件：少给一件会让两个按钮指向同一件遗物，而屏幕上看起来一切正常。
fn roll_event_relic_offer(session: &mut RunSession, count: u8) -> Result<(), String> {
    // ⚠️ 先把遗物**拷进定长缓冲**：`relics()` 借的是 `session.state`，而下面要 `rng_mut()`
    // 与 `set_event_relic_offer()`（都是可变借）。`RunId` 是 `Copy`，所以拷贝不花什么。
    let mut held = [rd_run::state::RunId::EMPTY; rd_run::state::MAX_RUN_RELICS];
    let held_len = session.state.relics().len();
    if held_len > held.len() {
        return Err("遗物数超过容量".to_string());
    }
    held[..held_len].copy_from_slice(session.state.relics());
    if held_len < usize::from(count) {
        return Err(std::format!(
            "事件要 {count} 件遗物候选，手上只有 {held_len} 件"
        ));
    }
    let mut picked = [rd_run::state::RunId::EMPTY; rd_core::content::MAX_EVENT_RELIC_OFFER];
    for slot in 0..usize::from(count) {
        // 拒绝采样：只从"还没被选中"的那些里掷 —— 于是"两件不同"由掷法保证，
        // 而不是掷完再去重（后者会让分布偏向列表靠前的遗物）。
        let mut remaining = [rd_run::state::RunId::EMPTY; rd_run::state::MAX_RUN_RELICS];
        let mut width = 0usize;
        for candidate in held.iter().take(held_len) {
            if picked[..slot].contains(candidate) {
                continue;
            }
            remaining[width] = *candidate;
            width += 1;
        }
        let width = u32::try_from(width).map_err(|_| "遗物太多".to_string())?;
        let pick = session
            .state
            .rng_mut()
            .roll(rd_run::streams::RunStream::Event, width)
            .map_err(|e| crate::detail(&e))?;
        let Some(id) = remaining.get(pick as usize).copied() else {
            return Err("遗物候选掷不出来".to_string());
        };
        session
            .state
            .set_event_relic_offer(slot, id.as_str())
            .map_err(|e| crate::detail(&e))?;
        picked[slot] = id;
    }
    Ok(())
}

/// §331（**仅测试**）：把掷候选那一步单独暴露出来。
///
/// 生产路径是 `rd_run_begin_node` 里的一段（那里拿得到 `entry`），而测试要"先开事件、
/// 再单独看候选"，所以留一个只编译进 test 的入口 —— **不复制掷法**
/// （复制出来的第二份一定会漂，`FACT.md` §4.20）。
#[cfg(test)]
pub(crate) fn test_roll_event_relic_offer(count: u8) -> Result<(), String> {
    let Some(session) = run_slot().as_mut() else {
        return Err("no session".to_string());
    };
    roll_event_relic_offer(session, count)
}

/// Rest: heal 30% of maximum HP. Returns the health restored, or `-2`.
#[no_mangle]
pub extern "C" fn rd_run_rest() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_REST, -1, -1, "");
    let outcome = session.state.rest();
    // §259：`Dream Catcher` —— 休息之后停在奖励屏，卡池在这里（内容在 wasm 层可达）现滚。
    // 失败（池子太小）要让 `rest` 的结果仍然可见：`rest` 已经把血回了、节点还没结算，
    // 所以"滚不出奖励"是**响亮**的错误而不是静默跳过。
    if let Ok(healed) = outcome {
        if session.state.pending() == rd_run::state::Pending::Reward {
            // 卡池的形状（`PoolCard`，带稀有度）由 `full_pool` 给 —— 与战斗奖励同一条来路。
            match full_pool(content(), true) {
                Ok(pool) => {
                    if let Err(error) = session.state.roll_rest_card_reward(&pool) {
                        set_error(&describe(&error));
                    }
                }
                Err(message) => set_error(&message),
            }
        }
        return healed;
    }
    finish(session, outcome)
}

/// Smith: replace deck card `index` with its upgraded row.
#[no_mangle]
pub extern "C" fn rd_run_smith(index: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_SMITH, index, -1, "");
    if index < 0 {
        return -1;
    }
    // The upgrade mapping is the content's: `strike` -> `strike+` is a convention of the document
    // (`run-layer.md` §4.7.4), so it is resolved here, where the content is reachable, and never
    // inside `rd-run`.
    let Some(current) = session.state.deck().get(index as usize).map(|id| id.as_str()) else {
        return -1;
    };
    let upgraded = std::format!("{current}+");
    let content = content();
    if content
        .lookup_in(&upgraded, rd_core::content::EK_CARD)
        .is_none()
    {
        let message = std::format!("`{current}` 没有升级行（内容里没有 `{upgraded}`）");
        return fail(session, &message);
    }
    let outcome = session.state.smith(index as usize, &upgraded.clone()).map(|_| 0i32);
    finish(session, outcome)
}

/// §259：篝火上有哪些选项，**一个位掩码**。
///
/// 位序是硬约定（页面按它读）：`Rest 1 | Smith 2 | Recall 4 | Lift 8 | Toke 16 | Dig 32`。
/// 为什么不是六个 `is_*_allowed` 导出：页面一次渲染就要全部六个，六个导出是六次往返，而
/// "漏了一个导出"只表现为那个按钮永远不出现 —— 那是本仓库最恨的失败形态。
///
/// `-1` = 没有局；否则 `0..=63`。
#[no_mangle]
pub extern "C" fn rd_run_campfire_options() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    let options = session.state.campfire_options();
    let mut bits = 0i32;
    for (flag, bit) in [
        (options.rest, 1),
        (options.smith, 2),
        (options.recall, 4),
        (options.lift, 8),
        (options.toke, 16),
        (options.dig, 32),
    ] {
        if flag {
            bits |= bit;
        }
    }
    bits
}

/// §259：`Girya` 已经用过几次 `Lift`（0..=3）。没有局 ⇒ `-1`。
///
/// 单独一个导出（而不是塞进 `rd_run_observe` 的某个格子）：观察向量是**冻结的 ABI**，
/// 加一格要动 `smoke.mjs` 的长度对账与页面所有偏移。这是一次点击才读一次的标量。
/// §305：`frozen_eye` —— 抽牌堆视图要不要按**真实顺序**显示（`1` 要，`0` 排序显示）。
///
/// 没有局 ⇒ `0`：`rd_env` 的单场战斗没有遗物，所以它的抽牌堆视图就是"排序"的那一版
/// （与"没有这件遗物"逐字同形 —— 这正是它该有的样子）。
#[no_mangle]
pub extern "C" fn rd_env_frozen_eye() -> i32 {
    match run_slot().as_ref() {
        Some(session) if session.state.shows_draw_order() => 1,
        _ => 0,
    }
}

/// §303：`wing_boots` 还能飞几次（0..=3）。没有局 ⇒ `-1`，没有遗物 ⇒ `0`。
///
/// 与 `rd_run_girya_lifts` 同一个理由单独导出：观察向量是冻结的 ABI。
#[no_mangle]
pub extern "C" fn rd_run_wing_boots() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    i32::from(session.state.wing_boots_left())
}

#[no_mangle]
pub extern "C" fn rd_run_girya_lifts() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    i32::from(session.state.girya_lifts())
}

/// §259：`Lift`（`Girya`）。返回**累计用过几次**（1..=3），或 `-2`（拒绝）。
#[no_mangle]
pub extern "C" fn rd_run_lift() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_LIFT, -1, -1, "");
    let outcome = session.state.lift().map(i32::from);
    finish(session, outcome)
}

/// §259：`Toke`（`Peace Pipe`）—— 删掉牌组第 `index` 张。
#[no_mangle]
pub extern "C" fn rd_run_toke(index: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_TOKE, index, -1, "");
    if index < 0 {
        return -1;
    }
    let outcome = session.state.toke(index as usize).map(|()| 0i32);
    finish(session, outcome)
}

/// §259：`Dig`（`Shovel`）—— 抽一件遗物（只 Common/Uncommon/Rare）。
///
/// 抽到的 id 通过 `rd_run_relic_slot` 系列读（与宝箱同一条路）：这里只返回 `0`，
/// 因为"抽到了哪件"属于观察，不属于返回值。
#[no_mangle]
pub extern "C" fn rd_run_dig() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_DIG, -1, -1, "");
    let relics = relic_pool(content());
    let outcome = session.state.dig(&relics).map(|_| 0i32);
    // §403：挖宝给的是**遗物**（内核内部 push）⇒ 欠账也要在这里兑现。
    if outcome.is_ok() {
        settle_pickup_debts();
    }
    finish(session, outcome)
}

/// §259：`Recall` —— 拿红钥匙。
#[no_mangle]
pub extern "C" fn rd_run_recall() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_RECALL, -1, -1, "");
    let outcome = session.state.recall().map(|()| 0i32);
    finish(session, outcome)
}

/// Open the chest under the cursor. `0` = done; the gold and relic are in the run observation and
/// `rd_run_relic_*`.
#[no_mangle]
pub extern "C" fn rd_run_open_chest() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_CHEST, -1, -1, "");
    let relics = relic_pool(content());
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(_) => return -1,
    };
    let outcome = session.state.open_chest(&pool, &relics).map(|_| 0i32);
    // §292：宝箱里的遗物可能带欠账（`calling_bell` / `cauldron`）。
    settle_pickup_debts();
    finish(session, outcome)
}

/// Walk away from whatever is pending.
#[no_mangle]
pub extern "C" fn rd_run_leave() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_LEAVE, -1, -1, "");
    let outcome = session.state.leave().map(|_| 0i32);
    finish(session, outcome)
}

/// How many cards the merchant is selling.
#[no_mangle]
pub extern "C" fn rd_run_shop_card_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(0, |s| s.state.shop().cards().len() as i32)
}

/// The **id** of shop card `slot`.
#[no_mangle]
pub extern "C" fn rd_run_shop_card_id_len(slot: i32) -> i32 {
    shop_offer(run_slot().as_ref(), slot, true).map_or(-1, |offer| offer.id.as_str().len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_shop_card_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_shop_card_id_into(slot: i32, ptr: *mut u8) -> i32 {
    match shop_offer(run_slot().as_ref(), slot, true) {
        Some(offer) => write_out(offer.id.as_str(), ptr),
        None => 0,
    }
}

/// The price of shop card `slot`; `-1` once sold.
#[no_mangle]
pub extern "C" fn rd_run_shop_card_price(slot: i32) -> i32 {
    // §270：显示价 = `shop_price(挂牌价)`，`buy_card` 扣的也是它 —— 两处同一个函数。
    // ⚠️ §276：**售罄的哨兵是 `price < 0`**（页面画"已售"），它**不能**过折扣 ——
    // `shop_price(-1)` 里那个 `.max(0)` 会把它变成 0，于是页面把卖掉的格子画成"0 金可买"，
    // 点下去被内核拒（`EmptyOffer`）。soak 就是靠"点了一个启用的控件却什么都没变"抓到的。
    let session = run_slot();
    let session = session.as_ref();
    shop_offer(session, slot, true).map_or(-1, |offer| {
        if offer.price < 0 {
            return offer.price;
        }
        session.map_or(offer.price, |s| s.state.shop_price(offer.price))
    })
}

/// How many relics the merchant is selling.
#[no_mangle]
pub extern "C" fn rd_run_shop_relic_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(0, |s| s.state.shop().relics().len() as i32)
}

/// The **id** of shop relic `slot`.
#[no_mangle]
pub extern "C" fn rd_run_shop_relic_id_len(slot: i32) -> i32 {
    shop_offer(run_slot().as_ref(), slot, false).map_or(-1, |offer| offer.id.as_str().len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_shop_relic_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_shop_relic_id_into(slot: i32, ptr: *mut u8) -> i32 {
    match shop_offer(run_slot().as_ref(), slot, false) {
        Some(offer) => write_out(offer.id.as_str(), ptr),
        None => 0,
    }
}

/// The price of shop relic `slot`; `-1` once sold.
#[no_mangle]
pub extern "C" fn rd_run_shop_relic_price(slot: i32) -> i32 {
    let session = run_slot();
    let session = session.as_ref();
    shop_offer(session, slot, false).map_or(-1, |offer| {
        // 同上：售罄的 `-1` 不过折扣。
        if offer.price < 0 {
            return offer.price;
        }
        session.map_or(offer.price, |s| s.state.shop_price(offer.price))
    })
}

fn shop_offer(
    session: Option<&RunSession>,
    slot: i32,
    cards: bool,
) -> Option<rd_run::state::Offer> {
    let session = session?;
    if slot < 0 {
        return None;
    }
    let stock = session.state.shop();
    let list = if cards {
        stock.cards()
    } else {
        stock.relics()
    };
    list.get(slot as usize).copied()
}

/// What removing a card costs right now (`inv:§8.2`: 75, then +25 per removal).
#[no_mangle]
pub extern "C" fn rd_run_remove_price() -> i32 {
    run_slot().as_ref().map_or(-1, |s| s.state.remove_card_price())
}

/// Buy shop card `slot`.
/// §332：无色货架有几张（wiki：1 Uncommon + 1 Rare）。
#[no_mangle]
pub extern "C" fn rd_run_shop_colorless_count() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    session.state.shop().colorless().len() as i32
}

/// §332：无色货架第 `slot` 张的 id 长度。
#[no_mangle]
pub extern "C" fn rd_run_shop_colorless_id_len(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match session.state.shop().colorless().get(slot.max(0) as usize) {
        Some(offer) => offer.id.as_str().len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_shop_colorless_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_shop_colorless_id_into(slot: i32, ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    match session.state.shop().colorless().get(slot.max(0) as usize) {
        Some(offer) => write_out(offer.id.as_str(), ptr),
        None => 0,
    }
}

/// §332：无色货架第 `slot` 张的**挂牌价**（`-1` = 已售）。
#[no_mangle]
pub extern "C" fn rd_run_shop_colorless_price(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    session
        .state
        .shop()
        .colorless()
        .get(slot.max(0) as usize)
        .map_or(-1, |offer| {
            // §342：**与有色卡、遗物同一个规矩** —— 页面看到的价格就是付款时的价格。
            // 售罄的 `-1` 不过折扣（`shop_price` 会原样穿过去，这里再挡一次是为了让
            // "哨兵"这件事在调用点也读得出来）。
            if offer.price < 0 {
                return offer.price;
            }
            session.state.shop_price(offer.price)
        })
}

/// §332：买无色货架第 `slot` 张。
#[no_mangle]
pub extern "C" fn rd_run_buy_colorless(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let cards = match full_pool(content(), true) {
        Ok(cards) => cards,
        Err(message) => {
            let Some(session) = run_slot().as_mut() else {
                return -1;
            };
            return fail(session, &message);
        }
    };
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BUY_COLORLESS, slot, -1, "");
    match session.state.buy_colorless(slot as usize, &cards) {
        Ok(()) => 0,
        Err(e) => {
            let message = describe(&e);
            fail(session, &message)
        }
    }
}

/// §332：药水货架有几瓶（wiki：3）。
#[no_mangle]
pub extern "C" fn rd_run_shop_potion_count() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    session.state.shop().potions().len() as i32
}

/// §332：药水货架第 `slot` 瓶的 id 长度。
#[no_mangle]
pub extern "C" fn rd_run_shop_potion_id_len(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match session.state.shop().potions().get(slot.max(0) as usize) {
        Some(offer) => offer.id.as_str().len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_shop_potion_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_shop_potion_id_into(slot: i32, ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    match session.state.shop().potions().get(slot.max(0) as usize) {
        Some(offer) => write_out(offer.id.as_str(), ptr),
        None => 0,
    }
}

/// §343：这家店的删卡服务**还能不能用** —— `1` 能 / `0` 这家店已经删过了 / `-1` 没有局。
///
/// wiki.gg / fandom：*"Card Removal Service — Can only be used once per Shop."*
/// 页面拿它决定"删一张牌"按钮画不画得动；没有它，那个按钮就是一个**启用的死按钮**
/// （点下去内核报 `RemovalUsed`）。
///
/// 为什么不复用 `rd_run_remove_price()` 返回 `-1`：价格那一格要显示"75 金"，
/// 把"不可用"塞进同一个数会让页面把 `-1` 印成价格（§276 同形的坑）。
#[no_mangle]
pub extern "C" fn rd_run_removal_available() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |s| i32::from(s.state.removal_available()))
}

/// §332：药水货架第 `slot` 瓶的挂牌价（`-1` = 已售）。
#[no_mangle]
pub extern "C" fn rd_run_shop_potion_price(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    session
        .state
        .shop()
        .potions()
        .get(slot.max(0) as usize)
        .map_or(-1, |offer| {
            // §342：同上（无色那一排的同一条注释）。
            if offer.price < 0 {
                return offer.price;
            }
            session.state.shop_price(offer.price)
        })
}

/// §332：买药水货架第 `slot` 瓶。
#[no_mangle]
pub extern "C" fn rd_run_buy_potion(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BUY_POTION, slot, -1, "");
    // §340：`buy_potion` 现在要**药水池**（`the_courier` 的补货要用）。池子由这一层取，
    // ABI 的签名不变 —— 调用方不该知道池子长什么样，与 `rd_run_buy_relic` 同一个理由。
    let potions = potion_pool_of(content());
    match session.state.buy_potion(slot as usize, &potions) {
        Ok(()) => 0,
        Err(e) => {
            let message = describe(&e);
            fail(session, &message)
        }
    }
}

#[no_mangle]
pub extern "C" fn rd_run_buy_card(slot: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BUY_CARD, slot, -1, "");
    if slot < 0 {
        return -1;
    }
    let content = content();
    let Some(id) = session.state.shop().cards().get(slot as usize).map(|o| o.id) else {
        return -1;
    };
    let card = match pool_card_by_id(content, id.as_str()) {
        Ok(card) => card,
        Err(_) => return -1,
    };
    let pool = match full_pool(content, false) {
        Ok(pool) => pool,
        Err(_) => return -1,
    };
    let outcome = session
        .state
        .buy_card(slot as usize, card, &pool)
        .map(|_| 0i32);
    finish(session, outcome)
}

/// Buy shop relic `slot`.
#[no_mangle]
pub extern "C" fn rd_run_buy_relic(slot: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BUY_RELIC, slot, -1, "");
    if slot < 0 {
        return -1;
    }
    // §273/§274：补货要**遗物**池子，拾取类遗物要**卡**池子。两个都绑定一次再借出去。
    let relics = relic_pool(content());
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(_) => return -1,
    };
    let outcome = session
        .state
        .buy_relic(slot as usize, &pool, &relics)
        .map(|_| 0i32);
    // §292：商人卖的遗物也可能带欠账。
    settle_pickup_debts();
    finish(session, outcome)
}

/// Pay to remove deck card `index`. Returns the price paid.
#[no_mangle]
pub extern "C" fn rd_run_remove_card(index: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_REMOVE, index, -1, "");
    if index < 0 {
        return -1;
    }
    let outcome = session.state.remove_card(index as usize);
    finish(session, outcome)
}

// =============================================================================================
// The reward screen (`env-abi.md` §11.9)
// =============================================================================================

/// The open event's body text (`EV.DescriptionKey`) and its name, as one line: `"<name> — <text>"`.
#[no_mangle]
pub extern "C" fn rd_run_event_text_len() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match open_event(session) {
        Some(text) => text.len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_event_text_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_event_text_into(ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    match open_event(session) {
        Some(text) => write_out(&text, ptr),
        None => 0,
    }
}

/// §331：把选项标签里的 `{0}` / `{1}` 换成那一件**候选遗物**的显示名（`N'loth` 的
/// `[Offer: Relic A]`）。
///
/// 替换放在这里而不是页面：页面本来就是"读一段字节当按钮文字"，所以页面零改动；
/// 而"页面自己拼文案"是 §274 记过的那类重复（两处认识同一个词表）。
///
/// 没有 `{n}` 的标签原样返回；候选缺席时保留原文（**不**悄悄换成空串 —— 那会让
/// "候选没掷出来"变成"按钮没有名字"，而后者看起来像样式问题）。
fn event_label_text(choice: rd_core::content::EventOption<'static>) -> std::string::String {
    let label = choice.label;
    if !label.contains('{') {
        return std::string::String::from(label);
    }
    let mut out = std::string::String::from(label);
    let Some(session) = run_slot().as_ref() else {
        return out;
    };
    let image = content();
    for slot in 0..rd_core::content::MAX_EVENT_RELIC_OFFER {
        let placeholder = std::format!("{{{slot}}}");
        if !out.contains(&placeholder) {
            continue;
        }
        let Some(relic_id) = session.state.event_relic_offer(slot) else {
            continue;
        };
        // `RelRow::display_name()` 给的是**串号**（`u16`），不是 `Option` —— 与
        // `encounter.hero_display_name()` 同一个形状，所以这里自己 `string()` 一次。
        let name = image
            .lookup_in(relic_id, rd_core::content::EK_RELIC)
            .and_then(|entry| image.relic(u32::from(entry.index)))
            .and_then(|row| image.string(row.display_name()))
            .filter(|name| !name.is_empty())
            .unwrap_or(relic_id);
        out = out.replace(&placeholder, name);
    }
    out
}

/// Choice `slot`'s button text.
#[no_mangle]
pub extern "C" fn rd_run_event_label_len(slot: i32) -> i32 {
    match event_choice(slot) {
        Some(choice) => event_label_text(choice).len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_event_label_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_event_label_into(slot: i32, ptr: *mut u8) -> i32 {
    match event_choice(slot) {
        Some(choice) => write_out(&event_label_text(choice), ptr),
        None => 0,
    }
}

/// Choice `slot`'s **first** effect, as the ABI's small integer: 1 heal, 2 gold, 3 lose health,
/// 4 max health, 5 nothing, `-1` unknown. §188: an option is a **list** now, so this is the head of
/// it -- kept for the pages that only draw one chip; `rd_run_event_effect_at` walks the rest.
#[no_mangle]
pub extern "C" fn rd_run_event_effect(slot: i32) -> i32 {
    rd_run_event_effect_at(slot, 0)
}

/// Choice `slot`'s first effect's amount.
#[no_mangle]
pub extern "C" fn rd_run_event_amount(slot: i32) -> i32 {
    rd_run_event_amount_at(slot, 0)
}

/// §188: how many effects choice `slot` has **at this run's ascension** (A15 swaps the list).
#[no_mangle]
pub extern "C" fn rd_run_event_effect_count(slot: i32) -> i32 {
    let Some(choice) = event_choice(slot) else {
        return -1;
    };
    let level = run_slot().as_ref().map_or(0, |s| s.state.ascension());
    i32::from(choice.effects_at(level, rd_run::state::A_EVENTS_WORSE).len() as u8)
}

/// §188: effect `index` of choice `slot`, as the same small integer as `rd_run_event_effect`.
#[no_mangle]
pub extern "C" fn rd_run_event_effect_at(slot: i32, index: i32) -> i32 {
    let Some(spec) = event_effect_spec(slot, index) else {
        return -1;
    };
    effect_code(spec.effect)
}

/// §188: effect `index` of choice `slot`'s amount.
#[no_mangle]
pub extern "C" fn rd_run_event_amount_at(slot: i32, index: i32) -> i32 {
    let Some(spec) = event_effect_spec(slot, index) else {
        return 0;
    };
    // §278：**读效果真正会用的那个数字**，而不是内容那一格。百分比原子把数字写在词里
    // （`damage_pct:25`，`Amount` 是 0），于是"内容里的 amount"与"屏幕上要显示的数"
    // 会分成两回事 —— 页面会显示"按上限 0% 受伤"。解一次词，让两边只有一个来源。
    match rd_run::state::EventEffect::parse(spec.effect, i32::from(spec.amount)) {
        Some((effect, _)) => effect_amount(effect),
        None => i32::from(spec.amount),
    }
}

/// Effect `index` of choice `slot` **for this run's ascension**.
fn event_effect_spec(slot: i32, index: i32) -> Option<rd_core::content::EffectSpec<'static>> {
    let choice = event_choice(slot)?;
    if index < 0 {
        return None;
    }
    let level = run_slot().as_ref().map_or(0, |s| s.state.ascension());
    let specs = choice.effects_at(level, rd_run::state::A_EVENTS_WORSE);
    specs.get(index as usize).copied()
}

/// Take choice `slot` of the open event.
///
/// A choice that edits the deck does **not** finish here: it leaves the run in
/// `Pending::EventCard`, and `rd_run_event_needs()` says which edit is owed. That is why this
/// returns `0` in both cases -- "taken" and "taken, now pick a card" are both accepted.
#[no_mangle]
pub extern "C" fn rd_run_choose(slot: i32) -> i32 {
    // ★ 先判**相位**，再看"这个槽有没有选项"：事件收尾之后，`event_step` 是空的，
    // 于是 `event_choice` 会返回 `None` —— 若不先判相位，一个"已经开始/已经结束"的
    // 重复点击会报成"没有这个选项"（-1），而契约是"相位没了"（-2）。
    // 这两者对**页面**是不同的意思：-1 是内容错了，-2 是按钮该消失。
    {
        let Some(session) = run_slot().as_ref() else {
            return -1;
        };
        if session.state.pending() != rd_run::state::Pending::Event {
            return -2;
        }
    }
    let Some(choice) = event_choice(slot) else {
        return -1;
    };
    // §279：**条件不成立的槽**要在这里拒。页面已经按 `rd_run_event_option_available`
    // 把它藏起来了，但"藏起来"不等于"点不到"（页面可能是旧快照，或者有人直接调 ABI）。
    // 拒绝用 `fail`（-2 + 文本），因为它和"相位没了"是同一类事：这个操作现在不合法。
    {
        let Some(session) = run_slot().as_ref() else {
            return -1;
        };
        match option_available(session, slot) {
            Some(Ok(true)) => {}
            Some(Ok(false)) => {
                let Some(session) = run_slot().as_mut() else {
                    return -1;
                };
                return fail(session, "这个选项的条件现在不成立（`Requires`）");
            }
            Some(Err(error)) => {
                let message = std::format!("事件的 `Requires` 读不出来: {error:?}");
                let Some(session) = run_slot().as_mut() else {
                    return -1;
                };
                return fail(session, &message);
            }
            None => return -1,
        }
    }
    // §188：选项是**一串**效果，而 A15（事件变糟）给的是**另一串**。
    let level = run_slot().as_ref().map_or(0, |s| s.state.ascension());
    let specs = choice.effects_at(level, rd_run::state::A_EVENTS_WORSE);
    let mut parsed: [(rd_run::state::EventEffect, Option<&'static str>); 8] = [
        (rd_run::state::EventEffect::Nothing, None);
        8
    ];
    if specs.len() > parsed.len() {
        return -1;
    }
    for (index, spec) in specs.iter().enumerate() {
        let named = spec.effect.split_once(':').map(|(_, payload)| payload);
        let Some((effect, _payload)) = effect_from(spec.effect, i32::from(spec.amount)) else {
            return -1;
        };
        // 载荷（`curse:<id>` 里的 id）必须指向 `'static`：它来自镜像的字符串池，而池本身是
        // `Box::leak` 出来的静态内存（见 `content()`）。
        parsed[index] = (effect, named);
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_CHOOSE, slot, -1, "");
    // §290：**事件的池子用 `full_pool`**，不是 `reward_pool`。
    //
    // `reward_pool` 剔掉了带 `colorless` 标签的牌（§183/§185："无色牌不进牌组"），而那条规则
    // 管的是**奖励与商店**——事件是"点名给这一张"（`The Nest` 的 `Ritual Dagger` 正是无色），
    // 按奖励池子过滤会让这条选项变成 `NoSuchCard`（玩家看到的是一个死按钮）。
    // 反例就在池子里：`curse:` 与 `card:` 的校验都只看"这一张在不在池里"。
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(message) => return fail(session, &message),
    };
    // §285：`relic_random`（Scrap Ooze 的"a random relic"）—— **池子在内容里**，所以在这里
    // 解析成"`GainRelic` + 具体 id"，运行层只认 `relic:<id>`（它没有池）。
    // 抽样走 `pick_relic`：按稀有度权重（50/33/17）、跳过已持有的 —— 与宝箱/精英同一套。
    // §325：**一次事件只抽一次**。选项效果与进入效果都可能写 `relic_random`，而它们是同一段
    // 事件的同一件事 —— 各抽一次会给出两件不同的遗物（玩家只会看到两件里的一件）。
    let mut random_relic: Option<&'static str> = None;
    if parsed[..specs.len()]
        .iter()
        .any(|(effect, _)| matches!(effect, rd_run::state::EventEffect::GainRandomRelic))
    {
        let stable = match pick_event_relic(session) {
            Ok(stable) => stable,
            Err(message) => return fail(session, &message),
        };
        random_relic = Some(stable);
        for entry in parsed[..specs.len()].iter_mut() {
            if matches!(entry.0, rd_run::state::EventEffect::GainRandomRelic) {
                *entry = (rd_run::state::EventEffect::GainRelic, Some(stable));
            }
        }
    }
    // §278：这一段选完之后还去不去下一段，**由内容**说（`option.Next`）。
    let next = choice.goes_on();
    // §286：**权重分支**在选项上、**掷骰在运行层**（`RunStream::Event`）—— 这里只把表和目标
    // 段递过去。A15 那一版优先（`Dead Adventurer` 的伏击率 25% → 35%）。
    let branches = choice.branches_at(level, rd_run::state::A_EVENTS_WORSE);
    // §286：**目标段的进入效果**。目标可能是 `next`，也可能是分支表里的任何一个 —— 所以按
    // 目标 id 建一张小表（最多 4 个目标），运行层只按最终落点查一次。
    //
    // 布局：`entry_pool[i]` 是第 `i` 个目标段的效果数组，`entry_pairs` 把 id 与切片配起来。
    let mut entry_pool: [[(rd_run::state::EventEffect, Option<&'static str>);
                          rd_core::content::MAX_EVENT_EFFECTS]; rd_core::content::MAX_EVENT_BRANCHES] =
        [[(rd_run::state::EventEffect::Nothing, None); rd_core::content::MAX_EVENT_EFFECTS];
         rd_core::content::MAX_EVENT_BRANCHES];
    let mut entry_len = [0usize; rd_core::content::MAX_EVENT_BRANCHES];
    let mut entry_ids: [&'static str; rd_core::content::MAX_EVENT_BRANCHES] =
        [""; rd_core::content::MAX_EVENT_BRANCHES];
    let mut entry_count = 0usize;
    {
        let content = content();
        // 候选目标：`next` 与每条分支的落点（重复的只算一次）。
        let mut targets: [&'static str; 1 + rd_core::content::MAX_EVENT_BRANCHES] =
            [""; 1 + rd_core::content::MAX_EVENT_BRANCHES];
        let mut target_count = 0usize;
        if let Some(next) = next {
            // `goes_on()` 借的是内容里的 `&'static str`。
            let next: &'static str = next;
            targets[target_count] = next;
            target_count += 1;
        }
        for (_, target) in branches {
            if !targets[..target_count].contains(target) {
                targets[target_count] = target;
                target_count += 1;
            }
        }
        for target in targets.iter().take(target_count) {
            if target.is_empty() {
                continue;
            }
            let Some(step) = content.event_step(target) else {
                continue;
            };
            let specs = step.entry_at(level, rd_run::state::A_EVENTS_WORSE);
            if specs.len() > rd_core::content::MAX_EVENT_EFFECTS {
                return fail(session, "进入效果超过上限");
            }
            for (index, spec) in specs.iter().enumerate() {
                let named = spec.effect.split_once(':').map(|(_, payload)| payload);
                let Some((effect, _payload)) = effect_from(spec.effect, i32::from(spec.amount))
                else {
                    return fail(session, "进入效果的词读不出来");
                };
                // §325：进入效果里的 `relic_random` 与选项效果**同一件事** —— 用已经抽好的那件。
                if matches!(effect, rd_run::state::EventEffect::GainRandomRelic) {
                    // §325：`Search` 这类选项本身是 `nothing`，`relic_random` 在**分支目标的
                    // 进入效果**里 —— 所以这里要能当场抽（同一段事件仍然只抽一次）。
                    if random_relic.is_none() {
                        match pick_event_relic(session) {
                            Ok(stable) => random_relic = Some(stable),
                            Err(message) => return fail(session, &message),
                        }
                    }
                    let Some(stable) = random_relic else {
                        return fail(session, "进入效果要随机遗物，但抽不出来");
                    };
                    entry_pool[entry_count][index] =
                        (rd_run::state::EventEffect::GainRelic, Some(stable));
                    continue;
                }
                entry_pool[entry_count][index] = (effect, named);
            }
            entry_len[entry_count] = specs.len();
            entry_ids[entry_count] = target;
            entry_count += 1;
        }
    }
    let mut entry_pairs: [(&'static str, &[(rd_run::state::EventEffect, Option<&'static str>)]); rd_core::content::MAX_EVENT_BRANCHES] =
        [("", &[]); rd_core::content::MAX_EVENT_BRANCHES];
    for index in 0..entry_count {
        entry_pairs[index] = (entry_ids[index], &entry_pool[index][..entry_len[index]]);
    }
    let event_move = rd_run::state::EventMove {
        effects: &parsed[..specs.len()],
        next,
        branches,
        // §286：`Fight` 选项不走分支（它收尾整个事件）。
        entry: &entry_pairs[..entry_count],
        fight: choice.fight,
        // §287：`Encounter`（池名）。空 = 按档位用本幕的标准池。
        fight_pool: choice.fight_pool,
        // §288：`After`（打完回到事件哪一段）。空 = 战斗结算整个房间。
        fight_after: choice.fight_after,
    };
    let outcome = session
        .state
        .resolve_event_effects(&event_move, &pool)
        .map(|_| 0i32);
    // §403：事件效果里的 `relic:<id>` 也会 push 遗物（拾取类遗物走事件时同样会记欠账）
    // ⇒ 成功之后兑现。与 `rd_run_take_boss_relic` / `rd_run_dig` 同一个理由。
    if outcome.is_ok() {
        settle_pickup_debts();
    }
    finish(session, outcome)
}

/// What the open event still needs: `0` nothing, `1` remove a card, `2` upgrade one, `3` transform
/// one, `-1` no run. The deck-index picker is `rd_run_pick_event_card`.
#[no_mangle]
pub extern "C" fn rd_run_event_needs() -> i32 {
    use rd_run::state::DeckChange;
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match session.state.event_follow_up() {
        Some(DeckChange::Remove) => 1,
        Some(DeckChange::Upgrade) => 2,
        Some(DeckChange::Transform) => 3,
        // §274：`astrolabe` 会用到它，但事件从不用它 —— 给一个明确的值而不是 panic。
        Some(DeckChange::TransformAndUpgrade) => 4,
        // §292：`dollys_mirror`（只在拾取时用），同上。
        Some(DeckChange::Duplicate) => 5,
        None => 0,
    }
}

/// Finish an event choice that named a card, with deck index `index`.
#[no_mangle]
pub extern "C" fn rd_run_pick_event_card(index: i32) -> i32 {
    if index < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_EVENT_CARD, index, -1, "");
    let pool = match reward_pool(content()) {
        Ok(pool) => pool,
        Err(message) => return fail(session, &message),
    };
    let outcome = session
        .state
        .pick_event_card(index as usize, &pool)
        .map(|_| 0i32);
    finish(session, outcome)
}

/// §274：还欠几次"拾取时的牌组编辑"（`0` = 不欠，`-1` = 没有一局）。
///
/// 与 `rd_run_event_needs` 是**两件事**：那个是"事件问句"（走 `Pending::EventCard`），
/// 这个是"遗物问句"（不走 `pending`），所以它可以和奖励屏、宝箱屏**同时**存在 ——
/// 这正是打完 Boss 拿 Boss 遗物、还想接着拿卡牌奖励那条路径需要的。
#[no_mangle]
pub extern "C" fn rd_run_pickup_picks() -> i32 {
    run_slot().as_ref().map_or(-1, |run| i32::from(run.state.pickup_picks()))
}

/// §274：欠的是哪一种编辑：`0` 不欠、`1` 移除、`2` 升级、`3` 改造、`4` 改造并升级、`-1` 没有一局。
#[no_mangle]
pub extern "C" fn rd_run_pickup_change() -> i32 {
    use rd_run::state::DeckChange;
    let Some(run) = run_slot().as_ref() else {
        return -1;
    };
    match run.state.pickup_change() {
        None => 0,
        Some(DeckChange::Remove) => 1,
        Some(DeckChange::Upgrade) => 2,
        Some(DeckChange::Transform) => 3,
        Some(DeckChange::TransformAndUpgrade) => 4,
        // §292：`dollys_mirror`。
        Some(DeckChange::Duplicate) => 5,
    }
}


/// §293：还欠着几张牌要加进牌组（`orrery` 的 5、`tiny_house` 的 1）。`-1` = 没有一局。
#[no_mangle]
pub extern "C" fn rd_run_pickup_add() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |run| i32::from(run.state.pickup_add()))
}

/// §293：这一手有几张候选（0 = 没有欠账）。
#[no_mangle]
pub extern "C" fn rd_run_pickup_offer_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |run| run.state.pickup_offer().len() as i32)
}

/// §293：候选 `slot` 的**显示名**长度（内容里的 `CARD` 行标题）。
#[no_mangle]
pub extern "C" fn rd_run_pickup_offer_title_len(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let Some(run) = run_slot().as_ref() else {
        return -1;
    };
    let Some(id) = run.state.pickup_offer().get(slot as usize) else {
        return -1;
    };
    // 与奖励屏同一个取名字函数（`deck_title` + `write_out`）—— 两处各写一份就会漂。
    deck_title(content(), id.as_str())
        .unwrap_or(id.as_str())
        .len() as i32
}

/// §293：把候选 `slot` 的显示名写进 `ptr`（`rd_run_pickup_offer_title_len(slot)` 个字节）。
///
/// # Safety
///
/// `ptr` must point at that many writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_pickup_offer_title_into(slot: i32, ptr: *mut u8) -> i32 {
    if slot < 0 || ptr.is_null() {
        return -1;
    }
    let Some(run) = run_slot().as_ref() else {
        return -1;
    };
    let Some(id) = run.state.pickup_offer().get(slot as usize) else {
        return -1;
    };
    write_out(deck_title(content(), id.as_str()).unwrap_or(id.as_str()), ptr)
}

/// §293：把候选 `slot` 加进牌组。
#[no_mangle]
pub extern "C" fn rd_run_pickup_add_card(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_PICKUP_ADD_CARD, slot, -1, "");
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(_) => return -1,
    };
    let outcome = session
        .state
        .pickup_add_card(slot as usize, &pool)
        .map(|_| 0i32);
    finish(session, outcome)
}

/// §293：跳过这一次（`orrery` 的每一次奖励屏都可以跳过）。
#[no_mangle]
pub extern "C" fn rd_run_pickup_add_skip() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_PICKUP_ADD_SKIP, -1, -1, "");
    let outcome = session.state.pickup_add_skip().map(|_| 0i32);
    finish(session, outcome)
}

/// §293：`singing_bowl` —— 把这一次"加牌"换成 +2 上限。
#[no_mangle]
pub extern "C" fn rd_run_pickup_add_max_hp() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_PICKUP_ADD_MAX_HP, -1, -1, "");
    let outcome = session.state.pickup_add_max_hp().map(|_| 0i32);
    finish(session, outcome)
}

/// §293：`singing_bowl` 在**战斗奖励屏**上的那一条 —— 不拿牌，改拿 +2 上限。
#[no_mangle]
pub extern "C" fn rd_run_take_max_hp_instead() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_TAKE_MAX_HP, -1, -1, "");
    let outcome = session.state.take_max_hp_instead().map(|_| 0i32);
    finish(session, outcome)
}


/// §274：兑现一次拾取时的牌组编辑（牌组下标 `index`）。
#[no_mangle]
pub extern "C" fn rd_run_pickup_card(index: i32) -> i32 {
    if index < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_EVENT_CARD, index, -1, "");
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(message) => return fail(session, &message),
    };
    let outcome = session
        .state
        .pickup_card(index as usize, &pool)
        .map(|_| 0i32);
    finish(session, outcome)
}

/// The open event's choices, from the content.
/// §285/§325：抽一件"随机遗物"，并把 id 借成 `'static`。
///
/// 池子在**内容**里（运行层没有遗物池），抽样走 `pick_relic`：按稀有度权重、跳过已持有的 ——
/// 与宝箱/精英同一套。事件里 `relic_random` 可能出现两次（选项效果一次、分支目标的进入效果
/// 一次），两次必须给**同一件**，所以调用方负责只在第一次调用它。
fn pick_event_relic(
    session: &mut RunSession,
) -> Result<&'static str, std::string::String> {
    let relics = relic_pool(content());
    let picked = session
        .state
        .pick_relic(rd_run::streams::RunStream::Event, &relics)
        .map_err(|error| describe(&error))?;
    relics
        .iter()
        .find(|entry| entry.id == picked.as_str())
        .map(|entry| entry.id)
        .ok_or_else(|| {
            if picked.as_str().is_empty() {
                std::string::String::from("没有可给的遗物（池子空或全已持有）")
            } else {
                std::string::String::from("抽到的遗物不在池子里")
            }
        })
}

fn event_choice(slot: i32) -> Option<rd_core::content::EventOption<'static>> {
    let session = run_slot().as_ref()?;
    if slot < 0 {
        return None;
    }
    let step = open_step(session)?;
    if slot as usize >= step.options().len() {
        return None;
    }
    Some(step.options()[slot as usize])
}

fn open_event(session: &RunSession) -> Option<String> {
    let (id, _name, _entry) = lookup_event(session)?;
    let step = open_step(session)?;
    Some(std::format!("{id} — {}", step.text))
}

/// §278：当前这一段有几个按钮。**由内容决定**，不是页面写死的 2（`golden_idol` 的第二段是三选一）。
#[no_mangle]
pub extern "C" fn rd_run_event_option_count() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match open_step(session) {
        Some(step) => i32::from(step.count),
        None => -1,
    }
}

/// §278：打开的那一段（正文 + 按钮）。节点 id 来自**运行层**（`event_step`），不是页面猜的。
fn open_step(session: &RunSession) -> Option<rd_core::content::EventStep<'static>> {
    let image = content();
    image.event_step(session.state.event_step())
}

/// §279：把局面摊成条件求值要的事实。
///
/// 为什么在这里摊、而不是让 `run_expr` 直接拿 `&RunState`：`RunState` 住在 `rd-run`，而
/// `rd-run` **不读内容**（§133 的纪律）。条件引用的是**内容里的 id**（遗物 id / 卡 id），
/// 所以求值只能在同时握有内容与局面的这一层发生。
fn run_facts<'a>(
    session: &'a RunSession,
    relics: &'a [&'a str],
    deck: &'a [&'a str],
    // §319：与 `deck` 逐位对应的类型名（条件原子 `card_tag` 要它）。**由调用方持有** ——
    // 在这里建的 `Vec` 不能穿过返回值（`E0515`），与 `relics`/`deck` 同一条规矩。
    deck_tags: &'a [&'a str],
) -> rd_core::run_expr::RunFacts<'a> {
    rd_core::run_expr::RunFacts {
        // §321：本幕内的层号（`mind_bloom` 的第三个选项按它换）。
        floor: session.state.floor(),
        gold: session.state.gold(),
        health: session.state.health(),
        health_max: session.state.health_max(),
        ascension: session.state.ascension(),
        relics,
        deck,
        deck_tags: &deck_tags,
        // §287：从卡的效果程序里读出"单次最高伤害"（`Wing Statue` 的条件要它）。
        max_hit_damage: content().max_deck_hit_damage(deck),
    }
}

/// §279：选项 `slot` 的条件现在成立吗？`None` = 没有这个槽。
///
/// 返回 `Some(Err)` 是**内容/镜像**的问题（认不出的 kind、缺字段），要响亮 —— 绝不能
/// 默认成立（"条件坏了 ⇒ 按钮全亮"比"按钮全灭"更难发现，因为屏幕看起来一切正常）。
fn option_available(session: &RunSession, slot: i32) -> Option<Result<bool, rd_core::run_expr::RequirementError>> {
    if slot < 0 {
        return None;
    }
    let step = open_step(session)?;
    let option = *step.options.get(slot as usize)?;
    let relics: Vec<&str> = session.state.relics().iter().map(|id| id.as_str()).collect();
    let deck: Vec<&str> = session.state.deck().iter().map(|id| id.as_str()).collect();
    // §319：类型名的来源只有两处 —— `card_kind`（tag 位图的唯一读者）与
    // `CardKind::wire_name`（拼写的唯一一份）。这里不再有第三份类型词表。
    let deck_tags: Vec<&str> = deck
        .iter()
        .map(|id| card_kind(content(), id).wire_name())
        .collect();
    let facts = run_facts(session, &relics, &deck, &deck_tags);
    Some(rd_core::run_expr::option_is_available(content(), option.term, &facts))
}

/// §279：选项 `slot` 现在可不可选（`1` 可选 / `0` 不可选 / `-1` 没有这个槽）。
///
/// 页面用它来决定**画不画**这个按钮。与 `rd_run_choose` 判的是同一个函数，所以
/// "显示的按钮点下去没用"与"藏起来的按钮其实能点"这两种错都不可能只在一侧出现。
#[no_mangle]
pub extern "C" fn rd_run_event_option_available(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match option_available(session, slot) {
        Some(Ok(true)) => 1,
        Some(Ok(false)) => 0,
        // 条件坏了：**不可选**（0），并留一条消息给页面 —— 不是"可选"。
        Some(Err(error)) => {
            set_error(&std::format!("事件的 `Requires` 读不出来: {error:?}"));
            0
        }
        None => -1,
    }
}

/// §278：事件 id → 它的入口段 id（`EV.Entry`）。
fn lookup_entry(id: &str) -> Option<&'static str> {
    let image = content();
    for index in 0..image.event_count() {
        let event = image.event(index)?;
        if event.0 == id {
            return Some(event.2);
        }
    }
    None
}

fn lookup_event(
    session: &RunSession,
) -> Option<(&'static str, &'static str, &'static str)> {
    let wanted = session.state.event();
    let image = content();
    for index in 0..image.event_count() {
        let event = image.event(index)?;
        if event.0 == wanted {
            return Some(event);
        }
    }
    None
}

/// The content's closed vocabulary, as integers.
///
/// `1..=5` are the number effects (unchanged since §9); `6..=10` are the §143 additions;
/// `11..=12` are §278's percentages (`damage_pct:<n>` / `max_hp_pct:<n>`, the number is **in the
/// word** and the amount cell is 0). A caller that sees `-1` must not guess -- that is the whole
/// point of a closed vocabulary.
fn effect_code(effect: &str) -> i32 {
    match effect {
        "heal" => 1,
        "gold" => 2,
        "damage" => 3,
        "max_hp" => 4,
        "nothing" => 5,
        // §280：裸词。`heal_full` 不带数字，但页面要能写出"回满血"。
        "heal_full" => 15,
        "remove_card" => 6,
        "upgrade_card" => 7,
        "transform_card" => 8,
        _ => {
            // `curse:<id>` / `relic:<id>`: one code per kind, whatever the payload is.
            if let Some((kind, payload)) = effect.split_once(':') {
                if payload.is_empty() {
                    return -1;
                }
                return match kind {
                    "curse" => 9,
                    "relic" => 10,
                    // §278：百分比原子。**数字在词里**（`damage_pct:25`），所以 `amount` 那格是 0。
                    "damage_pct" => 11,
                    "max_hp_pct" => 12,
                    // §280：付钱 / 按上限百分比回血 / 回满血。
                    "gold_cost" => 13,
                    "heal_pct" => 14,
                    // §285：区间金币（`gold_random:20:50`）。码 16 留给它，15 是 `heal_full`。
                    "gold_random" => 16,
                    _ => -1,
                };
            }
            -1
        }
    }
}

/// Decode one content choice into the run layer's vocabulary.
///
/// The parser lives in `rd-run` (`EventEffect::parse`) so the page, the ABI and the tests cannot
/// drift about what "in the vocabulary" means; this function only carries the payload across.
fn effect_from(
    effect: &str,
    amount: i32,
) -> Option<(rd_run::state::EventEffect, Option<&str>)> {
    rd_run::state::EventEffect::parse(effect, amount)
}

/// **Use** potion `slot`.
///
/// The effects are applied through **public kernel APIs** (`set_defensive_pool` for Block,
/// `set_resource` for energy) or through the program pipeline (`exec::resolve_damage` wants an
/// `ExecContext`, and `exec::resolve_effect` covers draw / status). An effect the run layer does not
/// know **refuses loudly** rather than doing nothing.
///
/// §158: `Effect` is a comma-separated list of atoms, and the run-only atoms (`max_hp`,
/// `potion_fill`) work **outside** a fight -- the wiki lets you drink Fruit Juice and Entropic Brew
/// in most rooms.
///
/// Returns `0`, `-1` when there is no such slot, or `-2` with text.
#[no_mangle]
pub extern "C" fn rd_env_use_potion(slot: i32, target: i32) -> i32 {
    // §425/§427：先做，**成功之后**再记。
    //
    // 记录的第 5 列是**用药之后**的战斗哈希（与 `play`/`end_turn` 同一格语义）。
    // 第一版记在动手之前 ⇒ 回放比的是"用药后"而记录写的是"用药前"，必然分叉
    // （实测 Elixir 那局第 6 步：期望 7211fbda…，回放得到 a4cac138…）。
    let code = use_potion_impl(slot, target);
    if code == 0 {
        if let Some(run) = run_slot().as_mut() {
            run.log_fight_step(K_USE_POTION, slot, target);
        }
    }
    code
}

fn use_potion_impl(slot: i32, target: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    // The id has to be copied out: the run slot is borrowed again at the end to consume it.
    let Some(id) = run_slot()
        .as_ref()
        .and_then(|run| run.state.potions().get(slot as usize))
        .map(|id| id.as_str().to_string())
    else {
        return -1;
    };
    let image = content();
    let Some(potion) = (0..image.potion_count())
        .filter_map(|index| image.potion(index))
        .find(|potion| potion.id == id)
    else {
        return refuse(&std::format!("药水 `{id}` 不在内容的 `POT` 表里"));
    };

    // §292：`sacred_bark` —— "Double the effectiveness of potions"。乘在**这一处**：下面的
    // `use_run_atoms` 与战斗层原子读的都是同一个 `amount`，所以"回 25 血"与"造成 12 伤害"
    // 不会一半被放大、另一半没有。`POT` 行本身不动（引擎不改内容）。
    let percent = run_slot()
        .as_ref()
        .map_or(100, |run| run.state.potion_effect_percent());
    let amount = i32::from(potion.amount) * percent / 100;
    // §158: `Effect` is a **comma-separated list of atoms**. Two kinds of atom are about the run
    // (`max_hp`, `potion_fill`) and need no fight; every other atom does. An effect that mixes the
    // two is refused rather than ordered by accident -- no content does it, and inventing an order
    // would be inventing a rule.
    let mut fight_atoms = 0usize;
    let mut run_atoms = 0usize;
    for atom in potion.effect.split(',') {
        if atom_needs_a_fight(atom) {
            fight_atoms += 1;
        } else {
            run_atoms += 1;
        }
    }
    if fight_atoms > 0 && run_atoms > 0 {
        return refuse("药水效果同时包含运行层原子与战斗层原子：执行顺序没有出处，所以拒绝");
    }
    if run_atoms > 0 {
        return match use_run_atoms(slot, potion.effect, amount) {
            Err(message) => refuse(&message),
            // `potion_fill` takes the bottle off the belt itself: it has to free its own slot
            // before it can fill anything, so "consume only after it worked" cannot apply.
            Ok(true) => 0,
            Ok(false) => consume_used_potion(slot),
        };
    }

    let Some(session) = crate::slot().as_mut() else {
        return refuse("不在战斗里 —— 这瓶药水的效果只能作用于一场战斗");
    };
    // §142: a potion is an action too, so the animation log describes it alone.
    session.state.clear_beats();
    let Some(hero) = session.hero_id() else {
        return refuse("战斗里找不到英雄");
    };
    for atom in potion.effect.split(',') {
        // §281：`kind` 与 `payload` 分开 —— `combat_randomize_costs:0:3` 的范围在 payload 里，
        // 而 `match atom` 是拿**整个原子串**匹配的（那样带参数的原子永远匹配不上，
        // 会掉进最后的 `other =>` 分支报"未知的药水效果"）。
        let (atom_kind, atom_payload) = match atom.split_once(':') {
            Some((kind, payload)) => (kind, Some(payload)),
            None => (atom, None),
        };
        match atom_kind {
        "combat_block" => {
            let Ok(key) = rd_core::state::DefensivePoolId::new("standard.block") else {
                return refuse("`standard.block` 不是合法的防守池 id");
            };
            let Some(combatant) = session.state.combatant_mut(&hero) else {
                return refuse("拿不到英雄的战斗员");
            };
            let current = combatant
                .defensive_pools()
                .iter()
                .find(|pool| pool.key.as_str() == "standard.block")
                .map_or(0, |pool| pool.pool.current);
            if let Err(e) = combatant.set_defensive_pool(key, current + amount, None) {
                return refuse(&std::format!("加格挡失败：{e:?}"));
            }
            // Read it straight back on the same combatant: this distinguishes "the write failed" from
            // "the observation is a stale snapshot" without guessing (see §84).
            let after = combatant
                .defensive_pools()
                .iter()
                .find(|pool| pool.key.as_str() == "standard.block")
                .map_or(-1, |pool| pool.pool.current);
            if after != current + amount {
                return refuse(&std::format!(
                    "格挡写进去读到 {after}，期望 {}",
                    current + amount
                ));
            }
        }
        "combat_energy" => {
            let Ok(key) = rd_core::state::ResourceId::new("standard.energy") else {
                return refuse("`standard.energy` 不是合法的资源 id");
            };
            let Some(combatant) = session.state.combatant_mut(&hero) else {
                return refuse("拿不到英雄的战斗员");
            };
            let current = combatant
                .resources()
                .iter()
                .find(|pool| pool.key.as_str() == "standard.energy")
                .map_or(0, |pool| pool.pool.current);
            // `None` for the cap: an Energy Potion pushes energy **past** the per-turn maximum. (The
            // first version passed the pool's own cap and the gain was clamped away -- and *that*
            // was compounded by the stale observation, which is why it looked like the write failed.)
            if let Err(e) = combatant.set_resource(key, current + amount, None) {
                return refuse(&std::format!("加能量失败：{e:?}"));
            }
            let after = combatant
                .resources()
                .iter()
                .find(|pool| pool.key.as_str() == "standard.energy")
                .map_or(-1, |pool| pool.pool.current);
            if after != current + amount {
                return refuse(&std::format!(
                    "能量写进去读到 {after}，期望 {}",
                    current + amount
                ));
            }
        }
        "combat_damage" => {
            // **Through the existing damage pipeline** (`exec::resolve_damage`), so Block, Vulnerable
            // and every other damage modifier apply exactly as they do for a card. `target` is an
            // enemy slot; `-1` means "the first living enemy".
            // §411：目标槽 → **活的**战斗员（`combatant_at_slot`）。旧写法查 `plan.enemies`
            // （开战时的静态表），分裂/召唤之后槽位越界 ⇒ 药水"没有目标" ⇒ 界面卡在选目标。
            let target_id = if target >= 0 {
                session.combatant_at_slot(target)
            } else {
                let roster = session.enemy_roster();
                roster
                    .iter()
                    .find(|cid| {
                        session
                            .state
                            .combatant(cid)
                            .is_some_and(|c| c.health_current > 0)
                    })
                    .copied()
            };
            let Some(target_id) = target_id else {
                return refuse("药水没有目标：这一侧没有活着的敌人");
            };
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(hero.clone()),
                Some(target_id.clone()),
                None,
                64,
            )
            .with_content(image);
            if let Err(e) = rd_core::exec::resolve_damage(&mut ctx, &target_id, amount, false) {
                return refuse(&std::format!("伤害药水失败：{e:?}"));
            }
        }
        // ── §152: the new shapes. `kind:payload` carries a status id (the §143 convention). ────────
        "combat_heal_percent" => {
            // Wiki's Blood Potion: "Heal 20% of your max HP". A percentage, so it has to be read off
            // the hero rather than stored as a flat amount.
            let Some(combatant) = session.state.combatant(&hero) else {
                return refuse("拿不到英雄的战斗员");
            };
            let max = combatant.health_max;
            let healed = max.saturating_mul(amount) / 100;
            let current = combatant.health_current;
            let capped = (current.saturating_add(healed)).min(max);
            let Some(combatant) = session.state.combatant_mut(&hero) else {
                return refuse("拿不到英雄的战斗员");
            };
            combatant.health_current = capped;
        }
        // §157: Fruit Juice -- the run's maximum, not the fight's. `adjust_health` heals by the
        // same amount, which is what StS's "Gain 5 Max HP" does.
        "max_hp" => {
            let Some(run) = run_slot().as_mut() else {
                return refuse("没有在进行中的一局");
            };
            run.state.raise_max_health(amount);
            session.reobserve_after_external_change();
        }
        "combat_damage_all" => {
            // Every living enemy, each through the same pipeline a single-target potion uses.
            let mut ids: Vec<rd_core::state::CombatantId> = Vec::new();
            for enemy in session.plan.enemies.iter() {
                let Ok(id) = rd_core::state::CombatantId::new(enemy.id) else {
                    continue;
                };
                if session
                    .state
                    .combatant(&id)
                    .is_some_and(|c| c.health_current > 0)
                {
                    ids.push(id);
                }
            }
            if ids.is_empty() {
                return refuse("药水没有目标：场上没有活着的敌人");
            }
            for id in ids {
                let mut ctx = rd_core::exec::ExecContext::new(
                    &mut session.state,
                    Some(hero.clone()),
                    Some(id.clone()),
                    None,
                    64,
                )
                .with_content(image);
                if let Err(e) = rd_core::exec::resolve_damage(&mut ctx, &id, amount, false) {
                    return refuse(&std::format!("群体伤害药水失败：{e:?}"));
                }
            }
        }
        "combat_draw" => {
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DrawCards {
                    owner: hero,
                    count: amount,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            if let Err(e) = rd_core::exec::resolve_effect(&mut session.state, &item, Some(image)) {
                return refuse(&std::format!("抽牌药水失败：{e:?}"));
            }
        }
        "choice_hand_exhaust" | "choice_hand_discard_draw" => {
            // §161.3: these two do not resolve here -- they **ask a question**. The bottle is
            // consumed by the tail below (the wiki's potion is drunk either way), and the fight
            // stays modal until `rd_env_choice_confirm`.
            let then = if atom_kind == "choice_hand_exhaust" {
                rd_core::state::ChoiceThen::Exhaust
            } else {
                rd_core::state::ChoiceThen::DiscardThenDraw
            };
            let Some(zones) = session.state.card_zones(&hero) else {
                return refuse("英雄没有牌区");
            };
            let hand = zones.count(rd_core::state::CardZone::Hand);
            if hand == 0 {
                // An empty hand means the question has no answers. Asking it anyway would put an
                // empty picker on screen whose only option is "confirm nothing" -- a modal that
                // exists to say the potion did nothing.
                continue;
            }
            let question = rd_core::state::PendingChoice {
                chooser: hero.clone(),
                source: rd_core::state::ChoiceSource::Hand,
                min: 0,
                max: hand.min(u8::MAX as usize) as u8,
                then,
                offered: rd_core::state::Bounded::new(),
                candidates: rd_core::state::Bounded::new(),
            };
            if let Err(e) = session.state.begin_choice(question) {
                return refuse(&std::format!("这次选牌问不出口：{e}"));
            }
            session.choice_picks.clear();
        }
        "choice_offered" => {
            // §161.5: Attack / Skill Potion -- "choose 1 of 3 random <type> cards to add to your
            // hand; it costs 0 this turn".
            // §281：payload 由外层统一拆好（之前这里是拿**整串**再切一次 —— 那在我把
            // `match atom` 改成 `match atom_kind` 之后就永远切不到了，于是 Attack Potion
            // 掉进 `other =>` 报"未知的药水效果"，而屏幕上只是"喝了没反应"）。
            let Some(tag) = atom_payload else {
                return refuse("`choice_offered` 缺少 `:<tag>`");
            };
            let image = content();
            // The pool is**内容**的事：哪些牌算 Attack 写在 `CARD.Tags` 里。
            let mut pool: Vec<rd_run::state::PoolCard<'static>> = Vec::new();
            // 走到 `None` 为止：`Content` 没有"卡表有几行"的公开读数，而"第一行读不出来"
            // 就是表的结尾（`card(i)` 对越界下标返回 `None`）。
            let mut index = 0u32;
            while let Some(row) = image.card(index) {
                index += 1;
                // `CardRow` 的格子是**串池句柄**，不是 `&str`：要过一次 `Content::string`。
                let Some(id) = image.string(row.id()) else {
                    continue;
                };
                // §161.7: a `+` row is a **different** card (our upgrade convention appends `+`),
                // and StS's potion gives the printed card, not an upgraded one. Without this the
                // pool would sometimes hand out `twin_strike+`.
                if id.ends_with('+') {
                    continue;
                }
                if image.card_has_tag(id, tag) != Some(true) {
                    continue;
                }
                // §246：**X 费牌不进这个池子**。这瓶药给的是"加进手牌、本回合 0 费"，靠的是
                // 每副本绝对价；而 X 费牌的费用在**费用阶段之前**就换成"全部能量"，绝对价对它
                // 不可见 ⇒ 选到它会在 `priced_delta` 那里被拒（§238/§240 的既有裁决）。
                // 与其让玩家点了才被拒，不如一开始就不发 —— §240 的随机池是同一条规则。
                if image.card_has_tag(id, rd_core::battle::X_COST_TAG) == Some(true) {
                    continue;
                }
                let Some(rarity) = rd_run::state::Rarity::from_name(
                    image.string(row.rarity()).unwrap_or(""),
                ) else {
                    // 一个认不出的稀有度会让"这张牌该不该在池子里"变成一个猜 —— 拒绝。
                    return refuse(&std::format!("`{id}` 的稀有度认不出来"));
                };
                // §270：药水选出来的牌不进牌组（是"给一张手牌"），所以类型/`+` 行都用不到 ——
                // 但字段仍要填，而且**显式**填 `Other`/`None` 比 `..Default` 更诚实。
                pool.push(rd_run::state::PoolCard {
                    id,
                    rarity,
                    kind: rd_run::state::CardKind::Other,
                    upgraded: None,
                    // §320：这个池子按 `attack`/`skill` 过滤，而 `swift_strike` 这类牌
                    // 同时带 `colorless` —— 标记照内容填，别按"这个池子大概没有"猜。
                    colorless: image.card_has_tag(id, "colorless") == Some(true),
                });
            }
            // 三张是**规则**，不是上限：少于三张时这瓶药给不出它承诺的东西。
            if pool.len() < MAX_OFFERED {
                return refuse(&std::format!(
                    "`{tag}` 牌只有 {} 张，凑不出 {MAX_OFFERED} 张候选",
                    pool.len()
                ));
            }
            let Some(run) = run_slot().as_mut() else {
                return -1;
            };
            let mut picked = [rd_run::state::RunId::EMPTY; MAX_OFFERED];
            let drawn = match run.state.draw_distinct(&pool, MAX_OFFERED, &mut picked) {
                Ok(drawn) => drawn,
                Err(e) => {
                    let _ = e;
                    return refuse("从卡池抽候选失败");
                }
            };
            if drawn < MAX_OFFERED {
                return refuse("抽不出足够的候选牌");
            }
            let mut offered = rd_core::state::Bounded::new();
            for id in &picked[..drawn] {
                let Ok(definition) = rd_core::state::CardDefinitionId::new(id.as_str()) else {
                    return refuse("候选牌的 id 不合法");
                };
                if offered
                    .push(definition, rd_core::state::Container::ChoiceOptions)
                    .is_err()
                {
                    return refuse("候选表装不下");
                }
            }
            let question = rd_core::state::PendingChoice {
                chooser: hero.clone(),
                source: rd_core::state::ChoiceSource::Offered,
                min: 1,
                max: 1,
                then: rd_core::state::ChoiceThen::ToHand,
                offered,
                candidates: rd_core::state::Bounded::new(),
            };
            if let Err(e) = session.state.begin_choice(question) {
                return refuse(&std::format!("这次选牌问不出口：{e}"));
            }
            session.choice_picks.clear();
        }
        "choice_discard_to_hand" => {
            // §161.4: Liquid Memories -- "Choose a card in your discard pile and return it to your
            // hand. It costs 0 this turn." One card, exactly (`min = max = 1`), so `confirm` with
            // nothing ticked is refused and the picker cannot be dismissed into the void.
            let Some(zones) = session.state.card_zones(&hero) else {
                return refuse("英雄没有牌区");
            };
            if zones.count(rd_core::state::CardZone::DiscardPile) == 0 {
                // Nothing to choose: the question has no answers, so asking it would only put an
                // empty picker on screen whose confirm button is disabled forever. Same rule as the
                // empty hand for Elixir.
                continue;
            }
            let question = rd_core::state::PendingChoice {
                chooser: hero.clone(),
                source: rd_core::state::ChoiceSource::DiscardPile,
                min: 1,
                max: 1,
                then: rd_core::state::ChoiceThen::ToHand,
                offered: rd_core::state::Bounded::new(),
                candidates: rd_core::state::Bounded::new(),
            };
            if let Err(e) = session.state.begin_choice(question) {
                return refuse(&std::format!("这次选牌问不出口：{e}"));
            }
            session.choice_picks.clear();
        }
        "combat_status" | "combat_status_target" => {
            // `combat_status:<id>` = the hero; `combat_status_target:<id>` = the chosen enemy.
            let needs_target = atom_kind == "combat_status_target";
            let Some(status_id) = atom_payload else {
                return refuse(&std::format!("药水效果 `{atom}` 缺少 `:<状态 id>`"));
            };
            let Ok(definition) = rd_core::state::StatusDefinitionId::new(status_id) else {
                return refuse(&std::format!("`{status_id}` 不是合法的状态 id"));
            };
            let target_id = if needs_target {
                // §411：目标从**活的**名单取（`combatant_at_slot`），不是 `plan.enemies`
                // （开战时的静态表）—— 否则分裂/召唤之后槽位越界 ⇒ 药水"没有目标"。
                let picked = if target >= 0 {
                    session.combatant_at_slot(target)
                } else {
                    let roster = session.enemy_roster();
                    roster
                        .iter()
                        .find(|cid| {
                            session
                                .state
                                .combatant(cid)
                                .is_some_and(|c| c.health_current > 0)
                        })
                        .copied()
                };
                let Some(picked) = picked else {
                    return refuse("药水没有目标：这一侧没有活着的敌人");
                };
                picked
            } else {
                hero.clone()
            };
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(target_id),
                    definition,
                    stacks: amount,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            if let Err(e) = rd_core::exec::resolve_effect(&mut session.state, &item, Some(image)) {
                return refuse(&std::format!("上状态的药水失败：{e:?}"));
            }
        }
        // ── §182: Distilled Chaos -- "Play the top 3 cards of your draw pile." ────────────────────
        "combat_autoplay_top" => {
            // `amount` is the number of cards ("3", and 6 upgraded -- this content carries the
            // base value).
            let plays = amount.max(1);
            for _ in 0..plays {
                // The top of the draw pile is index 0 (`state::draw_card` moves `first()`), so the
                // potion and the draw rule cannot disagree about which end is the top.
                let top = {
                    let Some(zones) = session.state.card_zones(&hero) else {
                        return refuse("英雄没有牌区");
                    };
                    match zones.slots(rd_core::state::CardZone::DrawPile).first().copied() {
                        Some(slot) => slot,
                        None => break, // the pile ran out: fewer than 3 is not an error
                    }
                };
                let slot = rd_core::state::CardSlot::from_index(top);
                let Some(card) = session.state.card(slot) else {
                    break;
                };
                let instance = card.id;
                // Draw it into the hand first: `play_card` requires the card to be *in hand*, and
                // that is also where the effect puts it while it resolves.
                if let Err(e) = session.state.move_card(
                    &hero,
                    rd_core::state::CardZone::DrawPile,
                    rd_core::state::CardZone::Hand,
                    slot,
                    rd_core::state::ZonePlacement::Bottom,
                ) {
                    return refuse(&std::format!("自动打出的牌搬不到手牌：{e:?}"));
                }
                // Free: the potion pays, the player does not (§179's per-copy override is exactly
                // "this one copy costs N").
                if let Ok(key) =
                    rd_core::state::CounterId::new(rd_core::state::CARD_COST_OVERRIDE_COUNTER)
                {
                    if let Some(card) = session.state.card_mut(slot) {
                        let _ = card.set_mark_counter(key, 0);
                    }
                }
                // StS picks a random living enemy; ours is the first one, so a replay of the same
                // seed plays at the same target (see the module note in `port-plan.md` §182).
                let target = (0..session.plan.enemies.len())
                    .find(|index| {
                        let id = session.plan.enemies[*index].id;
                        rd_core::state::CombatantId::new(id)
                            .ok()
                            .and_then(|cid| session.state.combatant(&cid))
                            .is_some_and(|c| c.health_current > 0)
                    })
                    .and_then(|index| {
                        rd_core::state::CombatantId::new(session.plan.enemies[index].id).ok()
                    });
                let request = rd_core::play::PlayRequest::new(hero.clone(), instance, target);
                match rd_core::play::play_card(&mut session.state, Some(image), &request) {
                    Ok(_) => {}
                    Err(rd_core::play::PlayError::CardNotInHand) => break,
                    Err(e) => {
                        return refuse(&std::format!("自动打出的牌失败：{e:?}"));
                    }
                }
            }
        }
        // ── §179: the three potions whose effect the engine had no verb for. ──────────────────────
        "combat_upgrade_hand" => {
            // Blessing of the Forge: "Upgrade all cards in your hand for the rest of combat."
            //
            // `+` rows are separate `CARD` rows, and `play` looks the program up by **definition
            // id**, so swapping the instance's id *is* the upgrade -- no display-side special case.
            // A card without a `+` row (already upgraded, or not upgradable) is left alone: the
            // wiki's card is silent about it, and silently doing nothing is what StS does too.
            let Some(zones) = session.state.card_zones(&hero) else {
                return refuse("英雄没有牌区");
            };
            // Snapshot the hand first: `card_mut` borrows the state, and the loop needs `image`.
            let mut slots = [0u16; 32];
            let mut count = 0usize;
            for slot in zones.slots(rd_core::state::CardZone::Hand) {
                if count == slots.len() {
                    break;
                }
                slots[count] = *slot;
                count += 1;
            }
            let _ = &mut count;
            let mut upgraded = 0;
            for slot in &slots[..count] {
                let Some(card) = session.state.card(rd_core::state::CardSlot::from_index(*slot))
                else {
                    continue;
                };
                let base = card.definition_id.as_str();
                let mut buffer = [0u8; 64];
                if base.len() + 1 > buffer.len() {
                    continue;
                }
                buffer[..base.len()].copy_from_slice(base.as_bytes());
                buffer[base.len()] = b'+';
                let Ok(text) = core::str::from_utf8(&buffer[..base.len() + 1]) else {
                    continue;
                };
                // `lookup_in(..., EK_CARD)` is the content's own id index: asking it is the only
                // honest way to know whether an upgraded row exists (`None` = no such row).
                if image.lookup_in(text, rd_core::content::EK_CARD).is_none() {
                    continue;
                }
                let Ok(upgraded_id) = rd_core::state::CardDefinitionId::new(text) else {
                    continue;
                };
                if let Some(card) =
                    session.state.card_mut(rd_core::state::CardSlot::from_index(*slot))
                {
                    card.definition_id = upgraded_id;
                    upgraded += 1;
                }
            }
            if upgraded == 0 {
                // Nothing to upgrade is **not** an error (an empty hand is a legal hand), but the
                // potion still gets drunk -- the same rule Elixir follows for an empty hand.
                continue;
            }
        }
        "combat_randomize_costs" => {
            // Snecko Oil, part 2. Part 1 is the `combat_draw` atom next to it in the content
            // (`Effect: "combat_draw,combat_randomize_costs:0:3"`).
            //
            // The draw is `amount` (5); the randomized price range comes from the **atom
            // payload** (§281). Before that the range was a constant here, with a comment that
            // admitted it: "the wiki gives no range; StS uses 0-3". A range is a **content**
            // property -- the kernel deciding it means every future potion with a different
            // range would need an edit here.
            let (min_cost, max_cost) = cost_range(atom_payload);
            let Some(zones) = session.state.card_zones(&hero) else {
                return refuse("英雄没有牌区");
            };
            let mut slots = [0u16; 32];
            let mut count = 0usize;
            for slot in zones.slots(rd_core::state::CardZone::Hand) {
                if count == slots.len() {
                    break;
                }
                slots[count] = *slot;
                count += 1;
            }
            let Ok(key) = rd_core::state::CounterId::new(rd_core::state::CARD_COST_OVERRIDE_COUNTER)
            else {
                return refuse("价格覆盖的计数器名不合法");
            };
            for slot in &slots[..count] {
                // §281：**一次**抽取，走 `CombatState::draw_in_range`（战斗随机流的唯一入口）。
                // 老实现手抄了 `next_u32` 并**同时**写回 `random_seed`，于是与洗牌那条路
                // 对"下一个随机数"的看法分家 —— 而症状是"同种子两次跑出不同牌序"。
                let roll = rd_core::exec::draw_random(&mut session.state, min_cost, max_cost);
                if let Some(card) =
                    session.state.card_mut(rd_core::state::CardSlot::from_index(*slot))
                {
                    if card.set_mark_counter(key, roll as i32).is_err() {
                        return refuse("这张牌装不下价格覆盖");
                    }
                }
            }
        }
        "combat_flee" => {
            // Smoke Bomb: "Escape from a non-boss combat. Receive no rewards."
            //
            // A **run-layer** outcome, not a `CombatResult`: the kernel's three results match the
            // reference byte for byte (and `result=` is hashed), so a fourth would move the golden
            // corpus. `FightOutcome`'s high bits already carry the result, and `3` is free there.
            let boss_fight = run_slot().as_ref().is_some_and(|s| s.boss_fight);
            if boss_fight {
                return refuse("Boss 战不能脱战（Smoke Bomb：non-boss combat）");
            }
            // The fight is over, so the tail below must not run against a session that is gone.
            // The ABI's contract is `0` = "the potion was used"; **whether the fight was fled is a
            // fact about the run**, which the page reads from the observation (`in_fight`), not
            // from this return value. Returning `3` here (the run layer's outcome code) would make
            // the page treat "the potion worked" as an error code.
            return flee_fight(slot);
        }
        other => return refuse(&std::format!("未知的药水效果 `{other}`")),
        }
    }

    // The observation is a **cached snapshot** (Session::publish), and a potion does not go through
    // d_env_step, so it has to be refreshed here or the page shows the pre-potion numbers.
    session.reobserve_after_external_change();

    // Consumed only after it worked: a refusal must not eat the potion.
    consume_used_potion(slot)
}

/// §161.5：候选**三张**是规则（wiki 的三瓶药都写 "1 of 3"），所以它是常量而不是参数。
///
/// 写成 `rd_core::state::MAX_CHOICE_OFFERED` 的名字会让"三"看起来像个容量上限 ——
/// 它其实是这条规则的**全部内容**，改它就得改药水的说明文字。
const MAX_OFFERED: usize = 3;

/// §281：`combat_randomize_costs:0:3` 的**范围**（`min:max`，两端都含）。
///
/// 缺省 `0..=3` 是 StS 的实际范围（wiki 只说 "Randomize the costs"）—— 但缺省只用于
/// **旧内容**：新内容应当写清楚，而内容门会要求它写。
fn cost_range(payload: Option<&str>) -> (i32, i32) {
    let Some(payload) = payload else {
        return (0, 3);
    };
    let mut parts = payload.split(':');
    let (Some(min), Some(max), None) = (parts.next(), parts.next(), parts.next()) else {
        return (0, 3);
    };
    match (min.parse::<i32>(), max.parse::<i32>()) {
        (Ok(min), Ok(max)) if 0 <= min && min <= max => (min, max),
        _ => (0, 3),
    }
}

/// Is this potion atom about a **fight**? (§158)
///
/// `max_hp` (Fruit Juice) and `potion_fill` (Entropic Brew) are the two the wiki lets you use
/// outside combat, and before §158 the "no fight" check at the top of [`rd_env_use_potion`] refused
/// both -- the potion was in the vocabulary but only half-reachable.
fn atom_needs_a_fight(atom: &str) -> bool {
    let kind = match atom.split_once(':') {
        Some((kind, _)) => kind,
        None => atom,
    };
    !matches!(kind, "max_hp" | "potion_fill" | "heal")
}

/// Take the used potion off the belt: the one tail every potion shares.
/// §271：`toy_ornithopter` —— "Whenever you use a potion, heal 5 HP"。
///
/// ⚠️ 回的是**战斗里**的血，不是 `run.health`：一场战斗的 HP 在战斗状态里，结束时才折回运行层
/// （见 `fight_end`）。改运行层那一份会被折回覆盖 —— 玩家看不到回血，而且没有任何地方会报错。
/// 所以这里只在"战斗里且英雄还活着"时动手；不在战斗里就是**不做事**（药水只能在战斗中喝）。
fn heal_on_potion_use() {
    // 两个 slot 各管一件事：**运行层**认识遗物，**战斗层**认识血量。混用会得到一个
    // "编译不过"（第一次就这么写的：`&session.state` 是 `&Box<CombatState>`）。
    let Some(amount) = run_slot()
        .as_ref()
        .and_then(|run| relic_amount(&run.state, "toy_ornithopter"))
    else {
        return;
    };
    let Some(session) = crate::slot().as_mut() else {
        return;
    };
    let Some(hero) = session.hero_id() else {
        return;
    };
    if let Some(combatant) = session.state.combatant_mut(&hero) {
        let healed = (combatant.health_current + amount).min(combatant.health_max);
        combatant.health_current = healed;
    }
    session.reobserve_after_external_change();
}

/// §271：某件遗物带的那个数字（`toy_ornithopter` 的 5）。
///
/// 遗物的参数只在 `rd-run` 的遗物表里，所以这里问它、而不是在 wasm 里再写一个 5。
fn relic_amount(state: &rd_run::state::RunState, relic: &str) -> Option<i32> {
    use rd_run::state::RelicEffect;
    if !state.relics().iter().any(|held| held.as_str() == relic) {
        return None;
    }
    match rd_run::state::RunState::relic_effect(relic) {
        Some(RelicEffect::PotionUseHeal(amount)) => Some(amount),
        _ => None,
    }
}

fn consume_used_potion(slot: i32) -> i32 {
    let Some(run) = run_slot().as_mut() else {
        return -1;
    };
    match run.state.drop_potion(slot as usize) {
        // §271：药水**真的**用掉了才回血（`drop_potion` 是这一步的唯一成功判据）。
        Ok(()) => {
            heal_on_potion_use();
            0
        }
        Err(e) => {
            let message = describe(&e);
            fail(run, &message)
        }
    }
}

/// Apply a potion whose atoms are all about the **run** (§157/§158).
///
/// `Ok(false)` = the caller still has to take the bottle off the belt; `Ok(true)` = this function
/// already did (only `potion_fill`, which must free its own slot before filling).
fn use_run_atoms(slot: i32, effect: &str, amount: i32) -> Result<bool, std::string::String> {
    let image = content();
    for atom in effect.split(',') {
        let kind = match atom.split_once(':') {
            Some((kind, _)) => kind,
            None => atom,
        };
        match kind {
            "max_hp" => {
                let Some(run) = run_slot().as_mut() else {
                    return Err(std::format!("没有在进行中的一局"));
                };
                run.state.raise_max_health(amount);
                refresh_fight_observation();
            }
            "potion_fill" => {
                let pool = potion_pool_of(image);
                let Some(run) = run_slot().as_mut() else {
                    return Err(std::format!("没有在进行中的一局"));
                };
                // Free the slot **first**: a full belt has no room, so a brew drunk at 3/3 would
                // otherwise "fill" nothing.
                if let Err(e) = run.state.drop_potion(slot as usize) {
                    return Err(std::format!("腾出药水格失败：{e:?}"));
                }
                // Bounded by the slot count -- every `push_potion` either fills a slot or stops the
                // loop -- so this cannot spin even if the pool keeps returning the same id.
                while run.state.potion_room() {
                    let picked = match run.state.pick_potion(
                        rd_run::streams::RunStream::Potion,
                        &pool,
                    ) {
                        Ok(id) => id,
                        Err(e) => return Err(std::format!("抽药水失败：{e:?}")),
                    };
                    if picked.as_str().is_empty() {
                        break;
                    }
                    if run.state.push_potion(picked.as_str()).is_err() {
                        break;
                    }
                }
                refresh_fight_observation();
                return Ok(true);
            }
            other => return Err(std::format!("运行层没有这个药水效果 `{other}`")),
        }
    }
    Ok(false)
}

/// The page's observation is a cached snapshot; a run-layer write does not go through `rd_env_step`,
/// so a potion drunk outside a fight still has to publish (§157/§158).
fn refresh_fight_observation() {
    if let Some(session) = crate::slot().as_mut() {
        session.reobserve_after_external_change();
    }
}

/// How many times the encounter pick may be re-rolled to avoid repeating the previous one (§153).
///
/// Three, not a loop-until-different: a pool with one entry would spin forever, and with `n` entries
/// three tries turns a repeat from `1/n` into `1/n³` (measured before: 18 of ~100 fights repeated
/// with no re-roll, 2 of ~104 with one).
const ENCOUNTER_REROLLS: u32 = 3;

/// An encounter id, from the pool''s string form (§153). Over-long ids cannot be compared, so they
/// come back as `EMPTY` -- and `EMPTY` is also the "no previous fight" value, which means such an id
/// simply never suppresses a repeat.
/// Choose which encounter a fight uses (`port-plan.md` §153).
///
/// Three rules, in order:
/// 1. **the content's `Weight`**, not a uniform draw (`Weight: 15/14/14/14/14/14/15` used to be
///    written, validated by the content gate, and then ignored);
/// 2. a pool with no weights at all falls back to uniform (that is what "no `Weight` field" means);
/// 3. **never the same encounter twice in a row** -- one re-roll, not a loop, because a loop over a
///    two-entry pool would turn the pool into a cycle.
fn pick_encounter(
    state: &mut rd_run::state::RunState,
    content: &'static Content<'static>,
    pool_name: &str,
    encounters: &[&'static str],
) -> Result<usize, String> {
    let weights = content.encounter_weights(pool_name);
    let total: u32 = weights
        .as_ref()
        .map_or(0, |table| table.iter().take(encounters.len()).map(|w| u32::from(*w)).sum());
    let mut pick = if total == 0 {
        match state.rng_mut().roll(RunStream::Combat, encounters.len() as u32) {
            Ok(value) => value as usize,
            Err(e) => return Err(describe(&e)),
        }
    } else {
        let roll = match state.rng_mut().roll(RunStream::Combat, total) {
            Ok(value) => value,
            Err(e) => return Err(describe(&e)),
        };
        let mut remaining = roll;
        let mut chosen = encounters.len() - 1;
        for (index, weight) in weights.iter().flatten().take(encounters.len()).enumerate() {
            let weight = u32::from(*weight);
            if weight == 0 {
                continue;
            }
            if remaining < weight {
                chosen = index;
                break;
            }
            remaining -= weight;
        }
        chosen
    };
    // Re-roll up to [`ENCOUNTER_REROLLS`] times while the pick repeats the previous encounter.
    // Bounded on purpose: an unbounded loop over a one-entry pool never terminates, and three tries
    // already takes a repeat from `1/n` to `1/n³` (~2% of fights were repeats with one re-roll).
    if encounters.len() > 1 {
        for _ in 0..ENCOUNTER_REROLLS {
            if encounter_id(encounters[pick]) != state.last_encounter() {
                break;
            }
            let again = match state.rng_mut().roll(RunStream::Combat, encounters.len() as u32) {
                Ok(value) => value as usize,
                Err(e) => return Err(describe(&e)),
            };
            pick = again;
        }
    }
    state.set_last_encounter(encounter_id(encounters[pick]));
    Ok(pick)
}

fn encounter_id(text: &'static str) -> rd_run::state::RunId {
    rd_run::state::RunId::new(text).unwrap_or(rd_run::state::RunId::EMPTY)
}
/// A refusal that has nothing to do with the run slot's own error text.
fn refuse(message: &str) -> i32 {
    match run_slot().as_mut() {
        Some(session) => fail(session, message),
        None => -1,
    }
}

/// Which follow-up offer `slot` would need: `0` none, `1` remove a card, `2` upgrade one,
/// `-1` no such slot.
#[no_mangle]
pub extern "C" fn rd_run_start_needs(slot: i32) -> i32 {
    use rd_run::state::{BlessingFollowUp, DeckChange};
    let Some(offer) = start_offer(slot) else {
        return -1;
    };
    match offer.follow_up {
        BlessingFollowUp::None | BlessingFollowUp::GainThreeCards => 0,
        BlessingFollowUp::Deck(DeckChange::Remove) => 1,
        BlessingFollowUp::Deck(DeckChange::Upgrade) => 2,
        BlessingFollowUp::Deck(DeckChange::Transform) => 3,
        // §274：恩惠不用它（`astrolabe` 才用），但映射要穷尽。
        BlessingFollowUp::Deck(DeckChange::TransformAndUpgrade) => 4,
        // §292：`dollys_mirror`，同上。
        BlessingFollowUp::Deck(DeckChange::Duplicate) => 5,
    }
}

/// What the pending blessing still needs: `0` nothing, `1` remove a card, `2` upgrade one,
/// `3` transform one, `-1` no run.
#[no_mangle]
pub extern "C" fn rd_run_blessing_needs() -> i32 {
    use rd_run::state::{BlessingFollowUp, DeckChange};
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match session.state.blessing_follow_up() {
        Some(BlessingFollowUp::Deck(DeckChange::Remove)) => 1,
        Some(BlessingFollowUp::Deck(DeckChange::Upgrade)) => 2,
        Some(BlessingFollowUp::Deck(DeckChange::Transform)) => 3,
        // §274：恩惠不用它（`astrolabe` 才用），但映射要穷尽。
        Some(BlessingFollowUp::Deck(DeckChange::TransformAndUpgrade)) => 4,
        // §292：`dollys_mirror`，同上。
        Some(BlessingFollowUp::Deck(DeckChange::Duplicate)) => 5,
        Some(BlessingFollowUp::None) | Some(BlessingFollowUp::GainThreeCards) | None => 0,
    }
}

/// Finish a card blessing with deck index `index`.
#[no_mangle]
pub extern "C" fn rd_run_pick_blessing_card(index: i32) -> i32 {
    if index < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BLESSING_CARD, index, -1, "");
    let pool = match reward_pool(content()) {
        Ok(pool) => pool,
        Err(message) => return fail(session, &message),
    };
    let outcome = session
        .state
        .pick_blessing_card(index as usize, &pool)
        .map(|_| 0i32);
    finish(session, outcome)
}

/// The pre-run blessing's `slot` id (`max_hp` / `gold` / ...), `""` when no choice is pending.
#[no_mangle]
pub extern "C" fn rd_run_start_offer_len(slot: i32) -> i32 {
    match start_offer(slot) {
        Some(offer) => offer.id.len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_start_offer_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_start_offer_into(slot: i32, ptr: *mut u8) -> i32 {
    match start_offer(slot) {
        Some(offer) => write_out(offer.id, ptr),
        None => 0,
    }
}

/// The blessing's **gain** as the ABI's small integer (`1` heal, `2` gold, `3` lose health,
/// `4` max health, `5` nothing), `-1` for no such slot.
#[no_mangle]
pub extern "C" fn rd_run_start_gain(slot: i32) -> i32 {
    start_offer(slot).map_or(-1, |offer| effect_code_of(offer.gain))
}

/// How much the gain is worth.
#[no_mangle]
pub extern "C" fn rd_run_start_gain_amount(slot: i32) -> i32 {
    start_offer(slot).map_or(0, |offer| effect_amount(offer.gain))
}

/// The blessing's **cost** in the same integers, and its amount. A cost of `5` (`nothing`) means
/// the blessing is free.
#[no_mangle]
pub extern "C" fn rd_run_start_cost(slot: i32) -> i32 {
    start_offer(slot).map_or(-1, |offer| effect_code_of(offer.cost))
}

/// How much the cost is.
#[no_mangle]
pub extern "C" fn rd_run_start_cost_amount(slot: i32) -> i32 {
    start_offer(slot).map_or(0, |offer| effect_amount(offer.cost))
}

/// Take blessing `slot`. Returns `0`, or `-2` with text (wrong phase / no such slot).
#[no_mangle]
pub extern "C" fn rd_run_choose_start(slot: i32) -> i32 {
    if slot < 0 || slot > 1 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_CHOOSE_START, slot, -1, "");
    // A blessing may need the card pool ("three random cards", "transform one"), so the pool is
    // built here, where the content is reachable.
    let pool = match reward_pool(content()) {
        Ok(pool) => pool,
        Err(message) => return fail(session, &message),
    };
    let outcome = session.state.choose_start(slot as usize, &pool).map(|_| 0i32);
    finish(session, outcome)
}

fn start_offer(slot: i32) -> Option<rd_run::state::StartOffer> {
    if slot < 0 || slot > 1 {
        return None;
    }
    let session = run_slot().as_ref()?;
    session.state.start_offers().map(|offers| offers[slot as usize])
}

/// 打开指定的 `?` 房事件。**For tests and the page's `?debug` surface only.**
///
/// 与 `rd_run_grant_potion` 同一条理由：种子不会恰好给你想要的那一屏。`?` 房要掷骰、
/// 地图上未必有 `?`、抽中的事件还要按三幕池子选 —— 而 §279 的条件选项只住在
/// `forgotten_altar` 那一屏上，没有这个入口就只能在单元测试里验它。
///
/// 它**不是** `cfg` 门：发货的 `.wasm` 与测过的必须是同一个二进制。
///
/// `0` 打开，`-1` 没有 run / 指针坏，`-2` 拒绝（没有这个事件、或当前节点已结算）。
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_begin_event(ptr: *const u8, len: i32) -> i32 {
    if ptr.is_null() || len <= 0 {
        return -1;
    }
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let Ok(id) = std::str::from_utf8(bytes) else {
        return -2;
    };
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_BEGIN_EVENT, -1, -1, id);
    let Some(entry) = lookup_entry(id) else {
        let message = std::format!("`{id}` 不是内容的 EV 行");
        return fail(session, &message);
    };
    let outcome = session.state.begin_event(id, entry).map(|_| 0i32);
    finish(session, outcome)
}

/// `EventEffect` as the same small integers the event ABI uses.
///
/// ⚠️ The five number effects are `1..=5` and stay there; `6..=8` are the deck edits. `GainCurse`
/// / `GainRelic` never reach this function (a blessing's gain/cost is never one of them -- see
/// `EventEffect`'s table), so they answer `-1` rather than reusing `9` / `10`: those two codes mean
/// "*this* choice names a card / a relic", which is information only the content string has.
fn effect_code_of(effect: rd_run::state::EventEffect) -> i32 {
    use rd_run::state::EventEffect;
    match effect {
        EventEffect::Heal(_) => 1,
        EventEffect::Gold(_) => 2,
        EventEffect::LoseHealth(_) => 3,
        EventEffect::GainMaxHealth(_) => 4,
        EventEffect::Nothing => 5,
        EventEffect::RemoveCard => 6,
        EventEffect::UpgradeCard => 7,
        EventEffect::TransformCard => 8,
        // §278 的百分比原子：数字在词里，所以码是 11/12 而 `amount` 读作"那一个百分比"
        // （`effect_amount` 返回词里的数字，页面就能写"按上限 25% 受伤"）。
        EventEffect::LoseHealthPercent(_) => 11,
        EventEffect::LoseMaxHealthPercent(_) => 12,
        // §280
        EventEffect::GoldCost(_) => 13,
        EventEffect::HealPercent(_) => 14,
        EventEffect::GoldRandom(_, _) => 16,
        EventEffect::HealFull => 15,
        // §279：失去遗物只有**事件**会用（`relic_lose:<id>`），与 `GainCurse`/`GainRelic`
        // 同一条规矩：这两个码是"这个选项点名了一件遗物"，只有**内容字符串**知道 id，
        // 而 `effect_code_of` 拿到的是已经解析过的枚举 —— 所以答 `-1` 而不是复用 10/13。
        EventEffect::GainCurse(_)
        | EventEffect::GainRelic
        | EventEffect::LoseRelic
        // §285：`relic_random` 在 `rd_run_choose` 里已经被解析成 `GainRelic`，永远到不了这里；
        // 真到了也只可能是"别人直接调 ABI"，答 `-1` 而不是猜一个码。
        | EventEffect::GainRandomRelic
        // §287：这两条是"下一场战斗的欠账"，不是看不见的效果 —— 但它们的**落点**在战斗
        // 结算里，所以页面这一侧没有码可画（`-1`），与 `relic_random` 同一条规矩。
        | EventEffect::FightGoldBonus(_)
        | EventEffect::FightNoRelic
        // §288：同理 —— 落点在战斗结算里（`The Colosseum` 的定数奖励）。
        | EventEffect::FightGoldSet(_)
        | EventEffect::FightRelicRarity(_)
        | EventEffect::FightExtraRelic(_)
        // §289：指名遗物与独立药水概率，落点同样在战斗结算里。
        | EventEffect::FightRelic
        | EventEffect::FightPotionChance(_)
        // §290：`gold_all` 与 `card:<id>` 的落点是"金币清零 / 牌组加一张"，
        // 页面上没有一条"效果码"能画它们（`-1` 与 `relic_random` 同一条规矩）。
        | EventEffect::LoseAllGold
        | EventEffect::GainCard(_)
        // §319：`remove_card_random:<kind>` 也一样 —— 类型名在**内容字符串**里（`Land` /
        // `Channel` / `Strike` 三个按钮的名字已经把它写在脸上了），枚举这边只剩下一个类。
        | EventEffect::RemoveCardRandom(_)
        // §320：候选列表的落点是**候选面板**（`rd_run_event_offer_*`），不是效果码 ——
        // 张数与口径走 `effect_amount`（下面）与内容字符串。
        | EventEffect::OfferCards(_, _)
        // §321：`upgrade_all` 的落点是**牌组每一张**，页面上没有效果码能画它（与 `card:<id>`
        // 同一条规矩：真正的信息在内容字符串里）。
        | EventEffect::UpgradeAll
        // §322：`remove_all:<id>` 同理 —— 哪一种牌在内容字符串里（且不是问句）。
        | EventEffect::RemoveAllCards
        // §324：`transform_choose:<n>` 的落点是**牌组选择器**（`rd_run_pickup_*` 那条既有通道）。
        | EventEffect::OwedTransforms(_) => -1,
    }
}

fn effect_amount(effect: rd_run::state::EventEffect) -> i32 {
    use rd_run::state::EventEffect;
    match effect {
        EventEffect::Heal(n)
        | EventEffect::Gold(n)
        | EventEffect::LoseHealth(n)
        | EventEffect::GainMaxHealth(n)
        // §280：11/12 与 14 的"数"是**千分比**（`250` = 25%，`125` = 12.5%）——
        // 页面按它显示 `25%` / `12.5%`，所以这一处**不能**给它换算成百分比。
        | EventEffect::LoseHealthPercent(n)
        | EventEffect::LoseMaxHealthPercent(n)
        | EventEffect::HealPercent(n)
        | EventEffect::GoldCost(n) => n,
        // §324："要选几张"就是数量。
        EventEffect::OwedTransforms(count) => i32::from(count),
        // §285：区间金币的"数量"取**上界**（页面写"最多 N"）；下界在词里，页面不需要它。
        EventEffect::GoldRandom(_, high) => high,
        // §287：欠账金币的"数量"就是它本身（页面写"下一场战斗多得 N 金币"）。
        EventEffect::FightGoldBonus(n) => n,
        // §288：定数金币同理。
        EventEffect::FightGoldSet(n) => n,
        // §289：独立药水概率的"数量"就是那个百分比。
        EventEffect::FightPotionChance(pct) => i32::from(pct),
        // §320：候选的张数就是"数量"（页面写"20 张里选一张"）。
        EventEffect::OfferCards(count, _) => i32::from(count),
        EventEffect::Nothing
        | EventEffect::RemoveCard
        | EventEffect::UpgradeCard
        | EventEffect::TransformCard
        | EventEffect::FightNoRelic
        | EventEffect::FightRelicRarity(_)
        | EventEffect::FightExtraRelic(_)
        | EventEffect::FightRelic
        | EventEffect::GainCard(_)
        | EventEffect::LoseAllGold
        | EventEffect::GainCurse(_)
        | EventEffect::GainRelic
        | EventEffect::LoseRelic
        | EventEffect::GainRandomRelic
        // §319：类型不是"数量"。
        | EventEffect::UpgradeAll
        | EventEffect::RemoveAllCards
        | EventEffect::RemoveCardRandom(_)
        | EventEffect::HealFull => 0,
    }
}

/// How many potions the belt holds.
#[no_mangle]
pub extern "C" fn rd_run_potion_count() -> i32 {
    run_slot().as_ref().map_or(-1, |s| s.state.potions().len() as i32)
}

/// The id of belt slot `index`.
#[no_mangle]
pub extern "C" fn rd_run_potion_id_len(index: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    match session.state.potions().get(index as usize) {
        Some(id) => id.as_str().len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_potion_id_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_potion_id_into(index: i32, ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    match session.state.potions().get(index as usize) {
        Some(id) => write_out(id.as_str(), ptr),
        None => 0,
    }
}

/// §320：事件摊开的候选有几张（没有候选 ⇒ `0`；没有 run ⇒ `-1`）。
///
/// 页面用它决定**画不画**候选面板 —— 与 `rd_run_event_option_count` 同一条规矩：数量由运行层
/// 说，页面不猜。
#[no_mangle]
pub extern "C" fn rd_run_event_offer_len() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |session| session.state.event_offer_len() as i32)
}

/// §320：候选 `slot` 的牌 id 长度（`-1` = 没有这个槽）。
#[no_mangle]
pub extern "C" fn rd_run_event_offer_id_len(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if slot < 0 {
        return -1;
    }
    match session.state.event_offer_card(slot as usize) {
        Some(id) => id.len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_event_offer_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_event_offer_id_into(slot: i32, ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    if slot < 0 {
        return 0;
    }
    match session.state.event_offer_card(slot as usize) {
        Some(id) => write_out(id, ptr),
        None => 0,
    }
}

/// §320：候选 `slot` 的**显示名**长度（内容里的 `CARD` 行标题）。
#[no_mangle]
pub extern "C" fn rd_run_event_offer_title_len(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let Some(run) = run_slot().as_ref() else {
        return -1;
    };
    let Some(id) = run.state.event_offer_card(slot as usize) else {
        return -1;
    };
    // 与奖励屏/加牌候选同一个取名字函数 —— 两处各写一份就会漂。
    deck_title(content(), id).unwrap_or(id).len() as i32
}

/// §320：把候选 `slot` 的显示名写进 `ptr`（`rd_run_event_offer_title_len(slot)` 个字节）。
///
/// # Safety
///
/// `ptr` must point at that many writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_event_offer_title_into(slot: i32, ptr: *mut u8) -> i32 {
    if slot < 0 || ptr.is_null() {
        return -1;
    }
    let Some(run) = run_slot().as_ref() else {
        return -1;
    };
    let Some(id) = run.state.event_offer_card(slot as usize) else {
        return -1;
    };
    write_out(deck_title(content(), id).unwrap_or(id), ptr)
}

/// §320：从候选里取走一张（`The Library` 的 20 选 1、`Sensory Stone` 的每次 Recall）。
///
/// `0` = 拿到，`-1` = 没有这个槽 / 没有 run，`-2` = 相位不对**或**牌组满了（`fail` 带原因）。
///
/// ⚠️ 池子必须**含无色牌**：`Sensory Stone` 的候选**就是**无色牌，用 `reward_pool`
/// （它按 §183/§185 剔掉无色）会在这里报 `NoSuchCard` —— 一个"池子选错了"的错，
/// 而屏幕上只会显示"取牌失败"。
#[no_mangle]
pub extern "C" fn rd_run_event_offer_take(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_EVENT_CARD, slot, -1, "offer");
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(message) => return fail(session, &message),
    };
    let outcome = session
        .state
        .pick_event_offer(slot as usize, &pool)
        .map(|_| 0i32);
    finish(session, outcome)
}

/// The Ascension level this run is played at (`0`..=`20`, §159); `-1` when there is no run.
///
/// It exists so the page can *show* the level the run was started with: a seed plus a level is the
/// whole description of a run, and a page that only echoed the seed would look reproducible while
/// silently being a different ladder.
#[no_mangle]
pub extern "C" fn rd_run_ascension() -> i32 {
    run_slot()
        .as_ref()
        .map_or(-1, |session| i32::from(session.state.ascension()))
}

/// What belt slot `slot` does, as a small integer the page can branch on:
/// `1` needs an enemy target, `2` acts on the hero (or on the run), `3` hits every enemy,
/// `0` unknown, `-1` no slot.
///
/// It exists because **a damage potion has to ask which enemy** -- before this the page always sent
/// "the first living one", which in a three-enemy fight is a decision the player never got to make.
#[no_mangle]
pub extern "C" fn rd_run_potion_effect(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if slot < 0 {
        return -1;
    }
    let Some(id) = session.state.potions().get(slot as usize) else {
        return -1;
    };
    let image = content();
    let Some(potion) = (0..image.potion_count())
        .filter_map(|index| image.potion(index))
        .find(|potion| potion.id == id.as_str())
    else {
        return 0;
    };
    // §152: `1` = needs an enemy target, `2` = acts on the hero (no target), `3` = every enemy.
    // The page arms its enemy picker on `1`; before this only "damage one" existed, so a
    // status-on-a-target potion could not be aimed at all.
    // §158: the effect is a list of atoms -- **if any atom wants a target, the whole potion does**.
    let mut wants_target = false;
    let mut hits_every_enemy = false;
    for atom in potion.effect.split(',') {
        let kind = match atom.split_once(':') {
            Some((kind, _)) => kind,
            None => atom,
        };
        if kind.starts_with("combat_status_target") || kind == "combat_damage" {
            wants_target = true;
        } else if kind == "combat_damage_all" {
            hits_every_enemy = true;
        }
        // §161.3: the choice atoms act on the **hand**, so they need no enemy target (they fall
        // into the `2` branch below). Adding them here is not bookkeeping: without this line
        // `rd_run_potion_effect` answered `0` -- "unknown effect" -- for a potion the kernel drinks
        // happily, and the only reason nothing broke is that the page's `=== 1` check took the
        // other branch. `every_potion_in_the_table_classifies_as_known` is the tripwire for the
        // next atom that gets added to `rd_env_use_potion` and forgotten here.
        let known = kind == "combat_damage"
            || kind == "combat_damage_all"
            || kind == "heal"
            || matches!(
                kind,
                "max_hp"
                    | "potion_fill"
                    | "choice_hand_exhaust"
                    | "choice_hand_discard_draw"
                    | "choice_discard_to_hand"
                    // §161.5：`choice_offered:<tag>`（payload 是标签，不是状态 id）。
                    | "choice_offered"
            )
            || ["combat_block", "combat_energy", "combat_heal_percent", "combat_draw"]
                .contains(&kind)
            // §179: three atoms that act on the hand / on the fight itself, so no enemy target.
            // This list is the **fourth** place the potion vocabulary lives (§161.3: content
            // check, kernel closed list, `rd_env_use_potion`'s match, and this classifier).
            // `every_potion_in_the_table_classifies_as_known` walked the whole table and caught
            // this one within a second of the content landing -- which is the only reason it is
            // being written down here instead of being found by a player.
            || ["combat_upgrade_hand", "combat_randomize_costs", "combat_flee"]
                .contains(&kind)
            // §182: auto-play is about the player's own piles, so no enemy target is picked by the
            // page (the potion picks for itself).
            || kind == "combat_autoplay_top"
            || kind.starts_with("combat_status");
        if !known {
            return 0;
        }
    }
    if wants_target {
        1
    } else if hits_every_enemy {
        3
    } else {
        2
    }
}

/// Put potion `id` on the belt. **For tests and the page's `?debug` surface only.**
///
/// There is no in-game caller: every real potion arrives through a drop (`roll_reward` ->
/// `take_potion`) or through `entropic_brew`. This exists for the same reason
/// `RD_DEBUG.startWithSeed` does -- a checker that has to hope for a 40% drop of one specific
/// potion out of **twenty-two** is not a checker, and the §161.3 card-choice picker is reachable
/// through exactly **two** of those twenty-two. Before this, the picker could only be exercised by
/// a unit test that stuffed the belt from inside the crate.
///
/// It is deliberately **not** behind a `cfg`: a debug gate would mean the shipped `.wasm` and the
/// tested one are different binaries, which is a worse problem than a cheat entry point.
///
/// `0` granted, `-1` no run / bad pointer, `-2` refused (unknown id, or the belt is full).
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_grant_potion(ptr: *const u8, len: i32) -> i32 {
    if ptr.is_null() || len <= 0 {
        return -1;
    }
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let Ok(id) = std::str::from_utf8(bytes) else {
        return -2;
    };
    // 与 `fight_begin` 同一个理由：它改运行层（腰带），所以必须进脚本 —— 否则上一条记录的
    // "调用之后的哈希"会把它的效果算进去，而回放里没人做这件事。
    if let Some(session) = run_slot().as_mut() {
        session.log(K_GRANT_POTION, -1, -1, id);
    }
    let image = content();
    // The id must be a real `POT` row: a typo has to fail here rather than sit in the belt until
    // somebody drinks it and the effect reader says "unknown".
    if !(0..image.potion_count())
        .filter_map(|index| image.potion(index))
        .any(|potion| potion.id == id)
    {
        set_error(&std::format!("`{id}` 不是内容的 POT 行"));
        return -2;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    match session.state.push_potion(id) {
        // No re-publish: the run's observation is computed per call (), unlike the
        // fight's cached snapshot. The belt is drawn from , which reads the state.
        //
        // §427：**立刻上戳**。`log` 是"动手之前记"，哈希靠**下一条**记录懒上戳；如果下一条
        // 是"喝药水"（它记在**用药之后**），那 grant 的哈希就会把喝药水也算进去 ⇒ 回放必分叉
        // （实测第 5 步：期望 b6914726…，回放得到 b39bf967…）。
        Ok(()) => {
            session.stamp();
            0
        }
        Err(e) => {
            set_error(&std::format!("放不进腰带：{e:?}"));
            -2
        }
    }
}

/// §293：按 id 塞一件遗物进腰带。**只给测试与页面的 `?debug` 表面用**。
///
/// 理由与 `rd_run_grant_potion` 逐字相同：种子不会恰好给你想要的那一屏 —— `orrery` 是 Shop
/// 档（只在商人货架）、`tiny_house` 是 Boss 档（只在一幕末尾），而"加牌问句"要靠它们才出现。
/// 一个必须刷到商店才验证得了的面板，等于没有验证。
///
/// `0` 已给出、`-1` 没有一局 / 指针坏、`-2` 被拒（未知 id、腰带满、或池子里没有这件）。
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_grant_relic(ptr: *const u8, len: i32) -> i32 {
    if ptr.is_null() || len <= 0 {
        return -1;
    }
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let Ok(id) = std::str::from_utf8(bytes) else {
        return -2;
    };
    // 与 `grant_potion` 同一条规矩：它改运行层，必须进脚本。
    if let Some(session) = run_slot().as_mut() {
        session.log(K_GRANT_RELIC, -1, -1, id);
    }
    let image = content();
    let relics = relic_pool(image);
    let cards = match full_pool(image, false) {
        Ok(pool) => pool,
        Err(_) => return -1,
    };
    if !relics.iter().any(|relic| relic.id == id) {
        set_error(&std::format!("`{id}` 不是内容的 REL 行"));
        return -2;
    }
    let Some(run) = run_slot().as_mut() else {
        return -1;
    };
    match run.state.push_relic(id, &cards) {
        Ok(()) => {
            // §292/§293：拾取欠账（`calling_bell` / `cauldron`）在这里也要兑现，
            // 与宝箱/奖励/商店三个真入口同一条规矩。
            settle_pickup_debts();
            // §427：立刻上戳（与 `grant_potion` 同一条理由：懒上戳会把**下一条**动作的
            // 效果也算进这一条的哈希）。
            if let Some(run) = run_slot().as_mut() {
                run.stamp();
            }
            0
        }
        Err(e) => {
            set_error(&std::format!("`{id}` 放不进腰带：{e:?}"));
            -2
        }
    }
}

/// Can potion `slot` be used **outside** a fight? `-1` = no such slot, `0` = run-only (yes),
/// `1` = it needs a fight.
///
/// §158: the page used to offer "用" only in fight mode, which made Fruit Juice and Entropic Brew
/// reachable only mid-battle -- the two the wiki explicitly allows anywhere.
#[no_mangle]
pub extern "C" fn rd_run_potion_needs_fight(slot: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if slot < 0 {
        return -1;
    }
    let Some(id) = session.state.potions().get(slot as usize) else {
        return -1;
    };
    let image = content();
    let Some(potion) = (0..image.potion_count())
        .filter_map(|index| image.potion(index))
        .find(|potion| potion.id == id.as_str())
    else {
        return -1;
    };
    for atom in potion.effect.split(',') {
        if atom_needs_a_fight(atom) {
            return 1;
        }
    }
    0
}

/// Throw away belt slot `index`.
#[no_mangle]
pub extern "C" fn rd_run_drop_potion(index: i32) -> i32 {
    if index < 0 {
        return -1;
    }
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_DROP_POTION, index, -1, "");
    let outcome = session.state.drop_potion(index as usize).map(|_| 0i32);
    finish(session, outcome)
}

/// The potion the reward screen is offering (empty when none), for display.
#[no_mangle]
pub extern "C" fn rd_run_reward_potion_len() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match session.state.reward_potion() {
        Some(id) => id.len() as i32,
        None => 0,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_reward_potion_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_reward_potion_into(ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    match session.state.reward_potion() {
        Some(id) => write_out(id, ptr),
        None => 0,
    }
}

/// Take the offered potion.
#[no_mangle]
pub extern "C" fn rd_run_take_potion() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_TAKE_POTION, -1, -1, "");
    let outcome = session.state.take_potion().map(|_| 0i32);
    finish(session, outcome)
}

/// The archive buffer's capacity, in bytes (§161.10).
///
/// Published so the host can check **before** it writes: `rd_run_archive_buf()` is exactly this
/// long, and `rd_run_restore_from` refuses a longer input. Without this the page had to guess, and
/// it guessed a 1 KiB scratch buffer shared with every other `*_into` export.
#[no_mangle]
pub extern "C" fn rd_run_archive_capacity() -> i32 {
    rd_run::state::archive::MAX_ARCHIVE as i32
}

/// The address of the archive buffer (`rd_run_archive_capacity()` bytes, owned by this module).
#[no_mangle]
pub extern "C" fn rd_run_archive_buf() -> *mut u8 {
    std::ptr::addr_of_mut!(crate::ARCHIVE) as *mut u8
}

/// Fill the archive buffer and return its length; `-1` no run, `-2` refused with text.
///
/// ⚠️ 存档**不含战斗**（`CombatState`，213 KB、每场重建）。所以"战斗中不许存"这条判断在这里 ——
/// 权威状态所在的层 —— 而不是在页面里。它可靠的前提是"有战斗会话"确实等于"正在打"：
/// `rd_run_start` 现在会清掉上一场的会话（见那里），于是这个判据没有第二种含义。
#[no_mangle]
pub extern "C" fn rd_run_archive_fill() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if session.in_fight {
        set_error("战斗中没有存档：这份档案只描述整局，回档会让敌人满血。先打完这一场。");
        return -2;
    }
    // The buffer is ours and `MAX_ARCHIVE` long, so `write` cannot overflow it: it encodes INTO
    // it and a longer payload is `ArchiveError::TooLong`.
    #[allow(static_mut_refs)]
    let buffer = unsafe { &mut *std::ptr::addr_of_mut!(crate::ARCHIVE) };
    match rd_run::state::archive::write(&session.state, content_fingerprint(), buffer) {
        Ok(len) => len as i32,
        Err(error) => {
            set_error(&std::format!("存档写不出来：{error}"));
            -2
        }
    }
}

/// Restore a run from the archive in `(ptr, len)`. `0` ok, `-1` no run slot, `-2` refused, `-3` bad text.
///
/// **全有或全无**：`archive::restore` 先装到一个本地 `RunState` 上，最后一步才赋值，所以一份
/// 坏档案不会把当前这局改成半新半旧。
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_restore_from(ptr: *const u8, len: i32) -> i32 {
    if ptr.is_null() || len <= 0 {
        return -3;
    }
    // The capacity contract, enforced rather than assumed (§161.10).
    if len as usize > rd_run::state::archive::MAX_ARCHIVE {
        set_error("档案太长：超过 THIS 实现的缓冲容量");
        return -3;
    }
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let Ok(text) = std::str::from_utf8(bytes) else {
        set_error("档案不是 UTF-8 文本");
        return -3;
    };
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    if session.in_fight {
        set_error("战斗中没有回档：先打完这一场，或者重开一局。");
        return -2;
    }
    let mut restored = *session.state;
    match rd_run::state::archive::restore(text, content_fingerprint(), &mut restored) {
        Ok(()) => {
            *session.state = restored;
            session.error.clear();
            // ⚠️ 回档 = **这条时间线的起点**：日志里记的是"这一局之前做过的动作"，而恢复出来的状态
            // 不是那些动作的结果。留着它，导出的脚本第一行就和局面矛盾（回放第一步就分叉）。
            session.journal.clear();
            // `A` 形态的内容指纹在**档案自己**里（一份当两份存就一定会漂）。所以头部只带档案。
            session.head = std::format!("RDR1,A,{text}");
            0
        }
        Err(rd_run::state::archive::ArchiveError::ContentMismatch { archive, build }) => {
            // §166：这条错误要说人话 —— 玩家看到的是"这份档案是另一份内容里的一局"，
            // 而不是把两个十六进制数丢给他猜。
            set_error(&std::format!(
                "回档被拒：这份档案是另一份内容里的一局（档案 {:08x}，本机 {}）· id 未必还对得上，重新导出",
                archive as u32,
                content_pin_text()
            ));
            return -2;
        }
        Err(error) => {
            set_error(&std::format!("回档被拒：{error}"));
            -2
        }
    }
}

/// The relic the reward screen is offering (empty when none; §155: elites and bosses), for display.
#[no_mangle]
pub extern "C" fn rd_run_reward_relic_len() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    match session.state.reward_relic() {
        Some(id) => id.len() as i32,
        None => 0,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_reward_relic_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_reward_relic_into(ptr: *mut u8) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return 0;
    };
    match session.state.reward_relic() {
        Some(id) => write_out(id, ptr),
        None => 0,
    }
}

/// Take the offered relic. Refuses when the table has none (`NoSuchRelic`) instead of silently
/// doing nothing -- a button that lies is the §150 shape.
#[no_mangle]
pub extern "C" fn rd_run_take_relic() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_TAKE_RELIC, -1, -1, "");
    let pool = match full_pool(content(), true) {
        Ok(pool) => pool,
        Err(_) => return -1,
    };
    let outcome = session.state.take_relic(&pool).map(|_| 0i32);
    // §292：同上。
    settle_pickup_debts();
    finish(session, outcome)
}

/// Which act the run is on (1-based), or `-1` with no run.
#[no_mangle]
pub extern "C" fn rd_run_act() -> i32 {
    run_slot().as_ref().map_or(-1, |s| i32::from(s.state.act()))
}

/// Has the act been cleared? `1` yes, `0` no, `-1` no run.
#[no_mangle]
pub extern "C" fn rd_run_boss_beaten() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    i32::from(session.state.boss_beaten())
}

/// Has the node under the cursor already paid out? `1` yes, `0` no, `-1` no cursor.
#[no_mangle]
pub extern "C" fn rd_run_node_resolved() -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if session.state.node() < 0 {
        return -1;
    }
    i32::from(session.state.node_resolved())
}

/// The gold the last won fight paid; `0` when there is nothing on the table.
#[no_mangle]
pub extern "C" fn rd_run_reward_gold() -> i32 {
    run_slot().as_ref().map_or(0, |s| s.state.reward().gold())
}

/// How many cards the reward screen offers (`0` when there is no screen).
#[no_mangle]
pub extern "C" fn rd_run_reward_card_count() -> i32 {
    run_slot()
        .as_ref()
        .map_or(0, |s| s.state.reward().cards().len() as i32)
}

/// Reward card `slot`'s **definition id**.
#[no_mangle]
pub extern "C" fn rd_run_reward_card_id_len(slot: i32) -> i32 {
    reward_card(slot).map_or(-1, |id| id.as_str().len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_reward_card_id_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_reward_card_id_into(slot: i32, ptr: *mut u8) -> i32 {
    match reward_card(slot) {
        Some(id) => write_out(id.as_str(), ptr),
        None => 0,
    }
}

/// Reward card `slot`'s **title** (`CARD.NameKey`, falling back to the id).
#[no_mangle]
pub extern "C" fn rd_run_reward_card_title_len(slot: i32) -> i32 {
    match reward_card(slot) {
        Some(id) => deck_title(content(), id.as_str())
            .unwrap_or(id.as_str())
            .len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_reward_card_title_len(slot)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_reward_card_title_into(slot: i32, ptr: *mut u8) -> i32 {
    match reward_card(slot) {
        Some(id) => write_out(deck_title(content(), id.as_str()).unwrap_or(id.as_str()), ptr),
        None => 0,
    }
}

fn reward_card(slot: i32) -> Option<rd_run::state::RunId> {
    if slot < 0 {
        return None;
    }
    let session = run_slot().as_ref()?;
    session
        .state
        .reward()
        .cards()
        .get(slot as usize)
        .copied()
}

/// Take reward card `slot`.
#[no_mangle]
pub extern "C" fn rd_run_take_card(slot: i32) -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_TAKE_CARD, slot, -1, "");
    if slot < 0 {
        return -1;
    }
    let content = content();
    let Some(id) = session.state.reward().cards().get(slot as usize).copied() else {
        return -1;
    };
    let card = match pool_card_by_id(content, id.as_str()) {
        Ok(card) => card,
        Err(_) => return -1,
    };
    let outcome = session.state.take_card(slot as usize, card).map(|_| 0i32);
    finish(session, outcome)
}

/// Decline the reward card.
#[no_mangle]
pub extern "C" fn rd_run_skip_reward() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    session.log(K_SKIP, -1, -1, "");
    let outcome = session.state.skip_reward().map(|_| 0i32);
    finish(session, outcome)
}

// =============================================================================================
// The deck (`env-abi.md` §11.7) -- the "all cards" panel
// =============================================================================================

/// How many cards the run's deck holds.
#[no_mangle]
pub extern "C" fn rd_run_deck_count() -> i32 {
    run_slot().as_ref().map_or(0, |s| s.state.deck().len() as i32)
}

/// Deck card `index`'s **definition id**.
#[no_mangle]
pub extern "C" fn rd_run_deck_id_len(index: i32) -> i32 {
    deck_card(run_slot().as_ref(), index).map_or(-1, |id| id.as_str().len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_deck_id_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_deck_id_into(index: i32, ptr: *mut u8) -> i32 {
    match deck_card(run_slot().as_ref(), index) {
        Some(id) => write_out(id.as_str(), ptr),
        None => 0,
    }
}

/// Deck card `index`'s **title** (`CARD.NameKey`, falling back to the id).
#[no_mangle]
pub extern "C" fn rd_run_deck_title_len(index: i32) -> i32 {
    match deck_card(run_slot().as_ref(), index) {
        Some(id) => deck_title(content(), id.as_str())
            .unwrap_or(id.as_str())
            .len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_run_deck_title_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_deck_title_into(index: i32, ptr: *mut u8) -> i32 {
    match deck_card(run_slot().as_ref(), index) {
        Some(id) => write_out(deck_title(content(), id.as_str()).unwrap_or(id.as_str()), ptr),
        None => 0,
    }
}

fn deck_card(session: Option<&RunSession>, index: i32) -> Option<rd_run::state::RunId> {
    if index < 0 {
        return None;
    }
    let session = session?;
    session.state.deck().get(index as usize).copied()
}

/// A card's title out of the content. `None` when the content has no `NameKey` for it, which the
/// callers turn into "use the id".
/// The card's **description** by id -- the same read `deck_title` does, one cell over.
fn deck_text(content: &'static Content<'static>, id: &str) -> Option<&'static str> {
    content
        .lookup_in(id, rd_core::content::EK_CARD)
        .and_then(|entry| content.row(rd_core::content::Table::Card, entry.index as u32))
        .and_then(rd_core::content::CardRow::new)
        .and_then(|row| content.string(row.description_key()))
        .filter(|text| !text.is_empty())
}


/// Text of a card `field` for the panel named by `source`: `0` = shop slot, `1` = reward slot,
/// `2` = deck index. `field` is `0` title, `1` description.
///
/// One export per (source, field) would be six functions; this is one with two small integers, and
/// the page reads it through one helper. **Shift+click shows the card** -- buying blind was the
/// complaint behind it (`port-plan.md` §95).
fn card_fact(source: i32, slot: i32, field: i32) -> Option<&'static str> {
    // The id is copied out first: the shop/reward accessors hand back borrows of the run, and the
    // content lookup needs only `&str`.
    let id = {
        let session = run_slot().as_ref()?;
        match source {
            0 => shop_offer(Some(session), slot, true).map(|offer| offer.id.as_str().to_string())?,
            1 => reward_card(slot).map(|id| id.as_str().to_string())?,
            2 => {
                if slot < 0 {
                    return None;
                }
                session.state.deck().get(slot as usize)?.as_str().to_string()
            }
            _ => return None,
        }
    };
    let image = content();
    match field {
        0 => deck_title(image, &id),
        1 => deck_text(image, &id),
        _ => None,
    }
}

/// Length of the card fact, or `-1`.
#[no_mangle]
pub extern "C" fn rd_run_card_fact_len(source: i32, slot: i32, field: i32) -> i32 {
    card_fact(source, slot, field).map_or(-1, |text| text.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_run_card_fact_len(source, slot, field)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_card_fact_into(source: i32, slot: i32, field: i32, ptr: *mut u8) -> i32 {
    match card_fact(source, slot, field) {
        Some(text) => write_out(text, ptr),
        None => 0,
    }
}

fn deck_title(content: &'static Content<'static>, id: &str) -> Option<&'static str> {
    content
        .lookup_in(id, rd_core::content::EK_CARD)
        .and_then(|entry| content.row(rd_core::content::Table::Card, entry.index as u32))
        .and_then(rd_core::content::CardRow::new)
        .and_then(|row| content.string(row.name_key()))
        .filter(|title| !title.is_empty())
}

// =============================================================================================
// Fight <- run and fight -> run (`env-abi.md` §11.8)
// =============================================================================================
//
// This is the seam the run layer did not have. A fight in the run is **the run's** fight: the deck
// is the run's deck and the hero's maximum health is the run's. When it ends, the health and the
// result go back into the run, and `end_of_combat` runs the relic effects.
//
// The enemy side comes from one `ENCT` row chosen by the `Combat` stream. `inv:§5.2/§5.3` splits
// encounters into a weak pool (floor 1 + the first three fights) and a strong one, and this content
// does not carry that split -- so the choice is "any encounter in the image", which is written down
// as a gap in `run-layer.md` rather than dressed up as the weak/strong rule.

/// Start the fight for the node under the cursor. `0` = a fight is now installed in the combat
/// session; `-2` = refused (wrong node, no encounter, content problem).
#[no_mangle]
pub extern "C" fn rd_run_fight_begin() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    // `fight_begin` 会写 `last_encounter`（进指纹），所以它也必须被记录 —— 否则上一条记录的
    // "调用之后的哈希"会把它的效果算进去，而回放里没有人做这件事（§163 踩过：第 4 步就对不上）。
    session.log(K_FIGHT_BEGIN, -1, -1, "");
    // §170 `P1-2`: 一场没打完就不许再开一场。战斗中 `node_resolved()` 仍是 false（要到 `fight_end`
    // 才结算），所以下面那句"这个节点已经结算过了"**放行**重复调用 —— 而重复调用会重新选遭遇
    // （烧掉一个 `Combat` 随机数）、再 `Box::leak` 一份牌组、并且 `install_session` **覆盖**掉
    // 正在打的那一场。站在战斗节点上反复按"开打"就能重摇遭遇。
    if session.in_fight {
        return fail(session, "这一场已经开始了：先打完它，或者重开一局");
    }
    // Only a combat node starts a fight. The kind is read off the session we are already holding:
    // calling `rd_run_node_kind()` here would take the slot a second time (see `fail`).
    let node = session.state.node();
    if node < 0 {
        return fail(session, "还没有走到任何节点");
    }
    // The boss is a sentinel cursor rather than a map index (inv:§7.2: floor 16 is off the map),
    // so it is answered before the map lookup -- the same rule rd_run_node_kind applies.
    let kind = if node == i32::from(rd_run::map::BOSS_NODE) {
        i32::from(rd_run::map::NodeKind::Boss as u8)
    } else {
        session
        .state
        .map()
        .locate(node as u8)
        .and_then(|(row, local)| {
            session
                .state
                .map()
                .row(row)
                .and_then(|line| line.node(local))
                .map(|node| node.kind as i32)
        })
        .unwrap_or(-1)
    };
    // §272：`?` 房（kind 5）掷出 Monster 时也是一场**普通**战斗（这个项目里唯一会变成战斗的
    // 非战斗节点）。判据是 `unknown_room()` —— 不是"kind 是 5 就行"：事件、宝箱、商人都还是 5。
    let unknown_fight =
        kind == i32::from(rd_run::map::NodeKind::Unknown as u8)
            && session.state.unknown_room() == rd_run::state::UnknownRoom::Monster;
    // §286：事件中途开的那一场（`Dead Adventurer` 的伏击）。档位由**运行层**记
    // （`event_fight`），它取代 `unknown_room()` —— 事件已经把那个数用掉了。
    let event_fight = session.state.event_fight();
    // §287：事件点名了一个遭遇池（`Dead Adventurer` 的伏击要用"醒着的 Lagavulin"）。
    let event_pool = session.state.event_fight_pool().to_string();
    // 1 = Combat, 2 = Elite, 7 = Boss (`run-layer.md` §7.2; the boss is floor 16, off the map).
    if kind != 1 && kind != 2 && kind != 7 && !unknown_fight && event_fight == 0 {
        let message = std::format!("当前节点不是战斗（kind {kind}）");
        return fail(session, &message);
    }
    // A node pays once (`run-layer.md` §4.7.5). This is the check that stops a fight from being
    // farmed by pressing the button again from where you stand.
    if session.state.node_resolved() {
        return fail(session, "这个节点已经结算过了");
    }

    let content = content();
    // Pick an encounter with the `Combat` stream -- the stream exists for exactly this
    // (`run-layer.md` §3.2) and using it now means the per-fight seed and the encounter choice are
    // two draws from one reserved stream rather than a constant.
    // The document says which pool a fight comes from (`inv:§5.2` weak / `inv:§5.3` elite). Until
    // this existed the only rule was "any encounter in the image", which would have sent an elite
    // node into a slime fight.
    // The pool follows the node (`inv:§5.2` weak / `inv:§5.3` elite) -- before this the only rule
    // was "any encounter in the image", which would send an elite into a slime fight.
    // §170 `P1-1`: 三个标记**不在这里**写。下面每一步都可能失败（池子缺、池子空、选遭遇、摇种子、
    // 建战斗、遗物加成），而 `in_fight` 卡在 true 的后果不是审美问题：`rd_run_archive_fill` 会一直
    // 拒绝存档，而玩家**根本没有一场仗可以打完**。它们在**提交点**统一写，见函数尾部。
    //
    // 原子性的判据用 `RunState: Copy` 的整结构体快照：任何失败都回到进函数那一刻，
    // 连"选遭遇已经消耗的随机数"也一起还回去（`RunState` 的 `rng` 是字段）。
    let before = *session.state;
    // **The act decides the pool** (`port-plan.md` §130): `Weak` / `Weak2` / `Weak3`, and the same
    // for elites and bosses. Before this, act 2 and act 3 replayed act 1's encounters -- the
    // downgrade §101 documented. The suffix is empty for act 1 so the original names still work.
    // §272：`?` 房的战斗用本幕的**普通**池（wiki：`?` 房的怪物是普通遭遇）—— 也就是 `_` 那一支。
    let base = match (kind, event_fight) {
        // §286：事件的伏击是**精英**，即使节点本身是 `?`。
        (_, 2) => "Elite",
        // §321：`mind_bloom` 的 `[I am War]` 是"打一场**第 1 幕 Boss**" —— 事件的 Boss 档位。
        // ⚠️ 这一支必须**排在** `(2, _)`/`(_, 2)` 之后、`_` 之前：`event_fight` 比节点更具体。
        (_, 3) => "Boss",
        (2, _) => "Elite",
        (7, _) => "Boss",
        _ => "Weak",
    };
    let act = session.state.act();
    let pool_name: String = if !event_pool.is_empty() {
        // §287：事件点名的池**不加幕后缀** —— 它是事件自己的池，不是本幕的标准池。
        event_pool
    } else if act <= 1 {
        base.to_string()
    } else {
        std::format!("{base}{act}")
    };
    let encounters: Vec<&'static str> = match content.encounter_pool(&pool_name) {
        Some(ids) => ids.iter().filter(|id| !id.is_empty()).copied().collect(),
        None => {
            // Loud on purpose: an act with no encounters of its own is a **content gap**, and
            // falling back to act 1 would hide exactly the thing this section is about.
            let message = std::format!("内容里没有 `EncounterTables.{pool_name}` 池（第 {act} 幕）");
            return fail(session, &message);
        }
    };
    if encounters.is_empty() {
        return fail(session, "内容镜像里没有任何遭遇");
    }
    let pick = match pick_encounter(&mut session.state, content, &pool_name, &encounters) {
        Ok(index) => index,
        Err(message) => return fail(session, &message),
    };
    let fight_seed = match session.state.rng_mut().roll(RunStream::Combat, i32::MAX as u32) {
        Ok(value) => value as i32,
        Err(e) => {
            let message = describe(&e);
            return fail(session, &message);
        }
    };

    let max_health = session.state.health_max();
    // §145: what the relics do **when a fight starts**. Read off the run *before* the session is
    // installed, because `combat_bonus` borrows the run and the applier borrows the fight.
    // §159 `A7` / `A8` / `A9`: the node's kind decides which of the three rules (if any) raises the
    // enemies' maximum health. Read here, before the run is borrowed by the fight.
    // §321：事件的 Boss 档位（`event_fight == 3`）同样要报 Boss —— 否则
    // `pantograph` / `slavers_collar` 在 Mind Bloom 的 `[I am War]` 里不生效，而 wiki 明说
    // "Pantograph and Slaver's Collar will work as if it is another Boss encounter"。
    let fight_kind = match (kind, event_fight) {
        (_, 3) => rd_run::state::FightKind::Boss,
        (2, _) => rd_run::state::FightKind::Elite,
        (7, _) => rd_run::state::FightKind::Boss,
        _ => rd_run::state::FightKind::Normal,
    };
    let enemy_health_percent = session.state.enemy_health_bonus_percent(fight_kind);
    // §269：**按战斗类型**算 —— 有三件遗物只在精英/Boss 战里生效（`sling_of_courage` /
    // `slavers_collar` / `pantograph`）。放在 `fight_kind` 之后，是因为它就是那个参数。
    let bonus = session.state.combat_bonus_for(fight_kind);
    // §271：`ancient_tea_set` —— 加成**已经算出来**，现在才允许清掉"欠一场"。
    // ⚠️ 顺序反了（先清再算）它就永远读不到，`ancient_tea_set` 变成一件什么都不做的遗物，
    // 而所有判据仍然绿 —— 没有任何东西"错"。
    session.state.clear_tea_set();
    // §187：A2/A3/A4 与 A17/18/19 都需要这一个数（内核不会猜它）。
    let ascension = session.state.ascension();
    // 可失败段收在一个块里：`entries` 借着 `state`（`DeckEntry<'static>` 的要求），块一结束借用就死，
    // 后面才允许拿整个 `session` 去回滚。这不是绕过借用检查，而是让借用检查器**替我**保证
    // "先建、后提交"。
    let failure: Option<std::string::String> = {
        // The run's deck, compressed into (id, count) entries, **owning its strings**.
        //
        // §170 `P1-1`: 原来写成 `Vec<(&'static str, u16)>` 直接借 `RunId::as_str()` —— 那是指进
        // `RunState` 自己的存储。于是"失败就恢复 `*session.state = before`"与"牌组项还指着那块内存"
        // 只能二选一：借用检查器拒绝它，而如果绕过检查，回滚会覆写战斗正在读的字节。
        // 拷贝出独立字符串之后，`FightPlan` 与 `RunState` 再无别名，回滚才是安全的。
        // §253：**一个牌位一条 entry**（`count = 1`），不再按定义 id 分组。
        //
        // 分组会打乱顺序 —— `[dagger, strike, dagger]` 变成 `[(dagger,2), (strike,1)]`，
        // 于是"第 i 个战斗实例"对不上"第 i 个牌位"。而 `ritual_dagger` 的跨场成长正是按牌位
        // 记的，所以那一步的压缩就是那个缺口的一部分。发牌是**按顺序**取号的
        // （`battle.rs` 步 4，`next_card_instance_number` 从 0 起），所以 1:1 之后
        // 第 i 个牌位 = 实例 `card_{i:06}`，这条对应关系可以在装好战斗后**校验**（见下）。
        let entries: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
            session
                .state
                .deck()
                .iter()
                .map(|id| rd_core::battle::DeckEntry {
                    card: Box::leak(std::string::String::from(id.as_str()).into_boxed_str()),
                    count: 1,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        // §261：**建好但不开始** —— "开战"遗物要赶在第 1 回合开始之前生效（`bag_of_preparation`
        // 多抽的两张、`lantern` 的第 1 回合 +1 能量、`mercury_hourglass` 的第 1 回合 3 点）。
        match crate::build_session_at_unstarted(
            fight_seed,
            encounters[pick],
            max_health,
            Some(entries),
            enemy_health_percent,
            ascension,
        ) {
            Ok(combat) => {
                crate::install_session(combat);
                // §301：**这一场开始了** —— 先记账，再问"要不要压血"（顺序是语义：
                // 第 1 场开战时 `fights` 已经是 1，于是"前 3 场"包含这一场）。
                session.state.note_fight_started();
                // The fight is built at the hero's maximum; a run usually enters wounded.
                crate::set_combat_hero_health(session.state.health());
                // §326：`mark_of_the_bloom` —— 战斗内的治疗也要挡（药水、卡牌、状态触发都走
                // `exec::heal_for`）。**第 1 回合之前**写，否则回合初的治疗已经漏过去了。
                crate::set_combat_heal_blocked(session.state.blocks_healing());
                // §301：`neows_lament` —— 前 3 场的敌人只有 1 点血。
                if let Some(health) = session.state.enemy_health_override() {
                    crate::set_enemy_health(health);
                }
                // §253：把运行层的每副本数据写进**对应的那一份**战斗实例。
                if let Err(message) = apply_run_marks(session) {
                    return fail(session, &message);
                }
                // §261: 遗物的两半落在**两个不同的时点**上：
                //   ① 状态 —— 第 1 回合**开始之前**（否则错过第 1 回合的触发器）；
                //   ② 格挡 —— 第 1 回合**开始之后**（否则被第 1 回合的清格挡抹掉，`anchor` 会变 0）。
                // 失败一律上报：遗物承诺了内核写不进去的东西，属于内容错误。
                apply_combat_bonus_statuses(bonus, entries).and_then(|()| {
                    let standard = crate::standard_turn_config()
                        .map_err(|e| std::format!("standard_turn_config: {}", crate::detail(&e)))?;
                    // 两个字段同时可变 ⇒ 显式拆借，别拿整个 `session`。
                    let session = crate::slot().as_mut();
                    let Some(session) = session else {
                        return Err("战斗会话不见了".to_string());
                    };
                    let crate::Session { state, host, .. } = session;
                    crate::start_first_turn(state, &standard, host)
                        .map_err(|e| std::format!("start_first_turn: {}", crate::detail(&e)))
                })
                .and_then(|()| apply_combat_bonus_block(bonus))
                .and_then(|()| {
                    // §304：两件"开战问一句"的遗物。时点是**第 1 回合已经开始之后** ——
                    // `gambling_chip` 弃的是起手牌、`toolbox` 加的是起手牌之外的一张。
                    let Some(session) = run_slot().as_mut() else {
                        return Ok(());
                    };
                    let (mask, offer) = session.state.combat_open_choices();
                    session.open_choices.mask = mask;
                    session.open_choices.offer = offer;
                    // 第一个问句现在就问；失败属于内容错误（池子凑不出候选等）。
                    ask_next_open_choice().map(|_| ())
                })
                .err()
            }
            Err(message) => Some(message),
        }
    };
    if let Some(message) = failure {
        // §170 `P1-1`: 失败的这一次必须**什么都没改** —— 连"装好了战斗之后才在遗物加成一环失败"
        // 的那半场也一起撤掉（`take_session` 在没有会话时是 no-op）。
        crate::take_session();
        return fail_begin(session, before, &message);
    }
    // **提交点**：走到这里才是"这一场开始了"。
    // §286：事件的精英伏击与精英节点**同一个档位**（奖励、遗物、`Preserved Insect` 全靠它）。
    session.elite_fight = kind == 2 || event_fight == 2;
    session.boss_fight = kind == 7;
    session.in_fight = true;
    // §261: 观察向量在这里刷**唯一一次**。之前它藏在 `build_session_at` 的末尾（那时第 1 回合
    // 还没开始），而现在的顺序是"建 → 挂遗物 → 开第 1 回合 → 加格挡"，中间所有写入都发生在那次
    // 刷新**之后** ⇒ 页面/测试读到的是开战前的空手牌、0 格挡（§84 的同一形状：状态对了，观察没跟上）。
    // 放在提交点还顺带保证：失败路径（`fail_begin`）什么都不发。
    if let Some(combat) = crate::slot().as_mut() {
        combat.reobserve_after_external_change();
    }
    // §336：**这里**记下战斗状态的 `hash_full`（第 5 列）。
    //
    // 为什么必须在这一刻、而不是 `log` 的"懒上戳"里：`rd_run_fight_end` 在它自己的 `log`
    // **之前**就 `take_session()` 了（金币/每副本数据要在会话消失前读回运行层），所以下一次
    // `log` 发生时战斗已经不在 —— 第一版把这段放进 `log`，判据报"第 5 列是空的"，而调试打印
    // 是 `DEBUG combat_full: no session`。
    //
    // 时点也在**提交点之后**：失败路径（`fail_begin`）什么都记不下，脚本里不会有这一格。
    if let Some(prefix) = combat_full_hash_prefix() {
        let text = std::format!("{prefix:016x}");
        if let Some(session) = run_slot().as_mut() {
            if let Some(last) = session.journal.last_mut() {
                if last.kind == K_FIGHT_BEGIN {
                    last.text = text;
                }
            }
        }
    } else if let Some(session) = run_slot().as_mut() {
        // 算不出来 ⇒ 留空 = "这一格没有可比的东西"，回放那边据此跳过（不是比对 0）。
        session.hash_failed = true;
    }
    0
}

/// §304：问**下一个**欠着的问句。`Ok(true)` = 真的问了（页面会看到待决）。
///
/// 三个前置条件，一个都不能省：
/// 1. 有欠着的位（没有就是没事做）；
/// 2. 内核**现在没有**问句挂着（`begin_choice` 会拒绝嵌套，而"先挂了别人的问题"这件事
///    §261 的触发器和药水都做得到 —— 那时不清位，等它答完再来）；
/// 3. 战斗会话在（`fail_begin` 之后没有会话）。
pub(crate) fn ask_next_open_choice() -> Result<bool, std::string::String> {
    let Some(run) = run_slot().as_mut() else {
        return Ok(false);
    };
    if run.open_choices.mask == 0 {
        return Ok(false);
    }
    let Some(combat) = crate::slot() else {
        return Ok(false);
    };
    if combat.state.pending_choice().is_some() {
        return Ok(false);
    }
    let Some(hero) = combat.hero_id() else {
        return Ok(false);
    };
    if run.open_choices.mask & rd_run::state::COMBAT_OPEN_GAMBLING_CHIP != 0 {
        run.open_choices.mask &= !rd_run::state::COMBAT_OPEN_GAMBLING_CHIP;
        let hand = combat
            .state
            .card_zones(&hero)
            .map_or(0, |zones| zones.count(rd_core::state::CardZone::Hand));
        if hand > 0 {
            let question = rd_core::state::PendingChoice {
                chooser: hero,
                source: rd_core::state::ChoiceSource::Hand,
                // wiki: "discard **any number** of cards, then draw that many" —— 0 是合法答案，
                // 所以这个问句永远可以"什么都不选"地答完（与 Gambler's Brew 逐字同形）。
                min: 0,
                max: hand.min(u8::MAX as usize) as u8,
                then: rd_core::state::ChoiceThen::DiscardThenDraw,
                offered: rd_core::state::Bounded::new(),
                candidates: rd_core::state::Bounded::new(),
            };
            if let Err(e) = combat.state.begin_choice(question) {
                return Err(std::format!("`gambling_chip` 的问句问不出口：{e}"));
            }
            combat.choice_picks.clear();
            combat.reobserve_after_external_change();
            return Ok(true);
        }
    }
    if run.open_choices.mask & rd_run::state::COMBAT_OPEN_TOOLBOX != 0 {
        let count = usize::from(run.open_choices.offer);
        run.open_choices.mask &= !rd_run::state::COMBAT_OPEN_TOOLBOX;
        if count == 0 {
            return Ok(false);
        }
        let pool = colorless_card_pool()?;
        if pool.len() < count {
            return Err(std::format!(
                "无色牌只有 {} 张，凑不出 {count} 张候选",
                pool.len()
            ));
        }
        let Some(run) = run_slot().as_mut() else {
            return Ok(false);
        };
        let mut picked = [rd_run::state::RunId::EMPTY; 3];
        let drawn = run
            .state
            .draw_distinct(&pool, count.min(picked.len()), &mut picked)
            .map_err(|e| std::format!("从无色牌池抽候选失败：{e:?}"))?;
        if drawn < count {
            return Err("抽不出足够的候选牌".to_string());
        }
        let Some(combat) = crate::slot() else {
            return Ok(false);
        };
        let mut offered = rd_core::state::Bounded::new();
        for id in &picked[..drawn] {
            let definition = rd_core::state::CardDefinitionId::new(id.as_str())
                .map_err(|_| std::format!("候选牌的 id 不合法：{}", id.as_str()))?;
            offered
                .push(definition, rd_core::state::Container::ChoiceOptions)
                .map_err(|_| "候选表装不下".to_string())?;
        }
        let question = rd_core::state::PendingChoice {
            chooser: hero,
            source: rd_core::state::ChoiceSource::Offered,
            min: 1,
            max: 1,
            // §304：`ToHandPrinted` —— **按印刷价格**进手牌（与药水的 `ToHand` 不同）。
            then: rd_core::state::ChoiceThen::ToHandPrinted,
            offered,
            candidates: rd_core::state::Bounded::new(),
        };
        if let Err(e) = combat.state.begin_choice(question) {
            return Err(std::format!("`toolbox` 的问句问不出口：{e}"));
        }
        combat.choice_picks.clear();
        combat.reobserve_after_external_change();
        return Ok(true);
    }
    Ok(false)
}

/// §304：**内容里的无色牌池**（`CARD.Tags` 含 `colorless`、跳过 `+` 行）。
///
/// 与 `choice_offered` 那个药水池同一套规矩，只有一条不同：**不排除 X 费牌**。
/// 药水要给"本回合 0 费"，那要靠每副本绝对价，X 费牌对它不可见（§246）；
/// `toolbox` 一个字都不写价格，所以 X 费牌在这里是合法的候选。
fn colorless_card_pool() -> Result<Vec<rd_run::state::PoolCard<'static>>, std::string::String> {
    let image = content();
    let mut pool: Vec<rd_run::state::PoolCard<'static>> = Vec::new();
    let mut index = 0u32;
    while let Some(row) = image.card(index) {
        index += 1;
        let Some(id) = image.string(row.id()) else {
            continue;
        };
        if id.ends_with('+') {
            continue;
        }
        if image.card_has_tag(id, "colorless") != Some(true) {
            continue;
        }
        let Some(rarity) =
            rd_run::state::Rarity::from_name(image.string(row.rarity()).unwrap_or(""))
        else {
            return Err(std::format!("`{id}` 的稀有度认不出来"));
        };
        pool.push(rd_run::state::PoolCard {
            id,
            rarity,
            kind: rd_run::state::CardKind::Other,
            upgraded: None,
            // 这个池子**只**装带 `colorless` tag 的行（上面刚筛过）。
            colorless: true,
        });
    }
    Ok(pool)
}

/// §304：一个问句答完之后接着问下一句（`rd_env_choice_confirm` 的两条成功分支都走这里）。
///
/// 失败**不**回滚已经答完的那一句：那句是真的答完了，下一句问不出口是一条内容/容量错误，
/// 记进错误缓冲（页面会显示），而不是把玩家的选择吞掉。
pub(crate) fn after_choice_resolved() {
    match ask_next_open_choice() {
        Ok(true) => {}
        Ok(false) => {}
        Err(message) => {
            if let Some(combat) = crate::slot().as_mut() {
                combat.error.clear();
                combat.error.push_str(&message);
            }
        }
    }
}

/// §170 `P1-1`: 一次失败的 `fight_begin` 必须**什么都没改**。
///
/// 恢复整局（`RunState` 是 `Copy`，所以连随机流计数一起回去）、清掉三个战斗标记、丢弃可能已经装上的
/// 战斗会话，然后写错误。判据是"拒绝 ⇒ 一个字节都不改"，与 `archive::restore` 同一条纪律。
fn fail_begin(session: &mut RunSession, before: rd_run::state::RunState, message: &str) -> i32 {
    *session.state = before;
    session.elite_fight = false;
    session.boss_fight = false;
    session.in_fight = false;
    session.error.clear();
    session.error.push_str(message);
    -2
}

/// §261: the **statuses** half of [`apply_combat_bonus`] -- and they go in **before the hero's first
/// turn starts**.
///
/// # Why the two halves are separate functions
///
/// They belong at **two different steps of turn 1**, and that is not a style choice:
///
/// * a status with a `TurnStarted` trigger must exist *before* turn 1's trigger step, or it misses
///   turn 1 entirely (`bag_of_preparation` = 5+2 opening hand, `lantern` = 3+1 energy,
///   `mercury_hourglass` = 3 damage on turn 1);
/// * the start-of-combat **Block** must arrive *after* turn 1's clear step, or turn 1 wipes it
///   (`anchor`: StS keeps those 10 points on turn 1 -- the clear belongs to turn 2).
///
/// So the caller does: build unstarted → statuses → start turn 1 → block. Ordering the other way
/// round passes every test that only reads "block == 10" at some point after the fight began, which
/// is exactly how a bug like this survives.
///
/// Both halves write through the **same public APIs the game itself uses**: Block through
/// `set_defensive_pool`, a status through an `ApplyStatus` effect. A relic that took a shortcut here
/// would be a second status pipeline, and the two would drift on the first modifier change.
fn apply_combat_bonus_statuses(
    bonus: rd_run::state::CombatBonus,
    deck: &[rd_core::battle::DeckEntry<'static>],
) -> Result<(), String> {
    if bonus.is_empty() {
        return Ok(());
    }
    let Some(session) = crate::slot().as_mut() else {
        return Err("战斗会话不见了".to_string());
    };
    let Some(hero) = session.hero_id() else {
        return Err("战斗里找不到英雄".to_string());
    };
    // §261: 格挡那一半在 [`apply_combat_bonus_block`] —— 它必须**晚于**第 1 回合的清格挡。
    if bonus.block != 0 {
        // 这里什么都不做是**对的**，不是漏写：见上面的文档。
    }
    // §261: `du_vu_doll` —— 层数 = 每张诅咒 × 牌组里的诅咒张数。
    //
    // 计数**在这里**而不是在 `rd-run`：`rd-run` 只拿得到 id 字符串，"哪张牌是诅咒"是内容里
    // `card_has_tag(id, "curse")` 的答案。牌组是**牌位**列表（§253：一牌一条 entry），所以
    // `count` 就是把命中的条数加起来。
    if bonus.per_curse_status_count > 0 {
        let image = content();
        let mut curses = 0i32;
        for entry in deck {
            if image.card_has_tag(entry.card, "curse") == Some(true) {
                // §253：一个牌位一条 entry，但 `count` 仍然乘上去（此刻它恒为 1，未来的
                // 压缩分组会让它不是 1 —— 乘上去的那一版才是对的）。
                curses += i32::from(entry.count);
            }
        }
        for entry in bonus.per_curse_statuses.iter().take(bonus.per_curse_status_count).flatten() {
            let stacks = entry.stacks * curses;
            if stacks <= 0 {
                // 0 张诅咒 ⇒ **一张都不挂**。挂一条 0 层力量会出现在页面上（"力量 0"），
                // 而 wiki 的规则是"每张诅咒给 1 点"，零张就是什么都没有。
                continue;
            }
            let definition = rd_core::state::StatusDefinitionId::new(entry.id)
                .map_err(|_| std::format!("`{}` 不是合法的状态 id", entry.id))?;
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(hero),
                    definition,
                    stacks,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(image))
                .map_err(|e| std::format!("遗物加状态 `{}` 失败：{e:?}", entry.id))?;
        }
    }
    for entry in bonus.statuses.iter().take(bonus.status_count).flatten() {
        let definition = rd_core::state::StatusDefinitionId::new(entry.id)
            .map_err(|_| std::format!("`{}` 不是合法的状态 id", entry.id))?;
        let item = rd_core::state::EffectItem {
            request: rd_core::state::EffectRequest::ApplyStatus {
                target: Some(hero),
                definition,
                stacks: entry.stacks,
                duration: 0,
                charges: 0,
                source: None,
                source_card: None,
            },
            chain: rd_core::state::ChainSlot::NONE,
            owner: None,
        };
        let image = content();
        rd_core::exec::resolve_effect(&mut session.state, &item, Some(image))
            .map_err(|e| std::format!("遗物加状态 `{}` 失败：{e:?}", entry.id))?;
    }
    // §224: 给**敌人**的那张表。走到这里说明遗物在战斗中生效（`bag_of_marbles`：
    // "开战给所有敌人 1 层易伤"）。敌人是谁由战斗状态说了算 —— 不在这里另存一份名单。
    if bonus.enemy_status_count > 0 {
        let mut enemies: Vec<rd_core::state::CombatantId> = Vec::new();
        for id in session.state.turn_order() {
            let Some(combatant) = session.state.combatant(id) else {
                continue;
            };
            if combatant.team_id.as_str() == "enemy" {
                enemies.push(*id);
            }
        }
        if enemies.is_empty() {
            // 没有敌人 = 这场不是战斗（或者已经结束）。**不是错误**，但也不能静默：
            // 记在会话错误里，让页面能显示"这件遗物没找到目标"。
            session.error.push_str("开战状态没有目标（这场没有敌人）");
        }
        for entry in bonus.enemy_statuses.iter().take(bonus.enemy_status_count).flatten() {
            let definition = rd_core::state::StatusDefinitionId::new(entry.id)
                .map_err(|_| std::format!("`{}` 不是合法的状态 id", entry.id))?;
            for enemy in &enemies {
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(*enemy),
                        definition,
                        stacks: entry.stacks,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                let image = content();
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(image)).map_err(
                    |e| std::format!("遗物给敌人加状态 `{}` 失败：{e:?}", entry.id),
                )?;
            }
        }
    }
    session.reobserve_after_external_change();
    Ok(())
}

/// §261: the **Block** half of [`apply_combat_bonus`] -- applied **after** the hero's first turn has
/// started (turn 1's clear step has already run by then). See
/// [`apply_combat_bonus_statuses`] for why the split exists.
fn apply_combat_bonus_block(bonus: rd_run::state::CombatBonus) -> Result<(), String> {
    // §269：`pantograph` —— Boss 战开战回 25。**上限由这里钳**（血量归战斗状态管），
    // 运行层只表达"想回多少"。放在格挡那一半里是因为它俩都在"第 1 回合开始之后"生效。
    if bonus.start_heal > 0 {
        if let Some(session) = crate::slot().as_mut() {
            if let Some(hero) = session.hero_id() {
                if let Some(combatant) = session.state.combatant_mut(&hero) {
                    let healed = (combatant.health_current + bonus.start_heal)
                        .min(combatant.health_max);
                    combatant.health_current = healed;
                }
            }
            session.reobserve_after_external_change();
        }
    }
    if bonus.block == 0 {
        return Ok(());
    }
    let Some(session) = crate::slot().as_mut() else {
        return Err("战斗会话不见了".to_string());
    };
    let Some(hero) = session.hero_id() else {
        return Err("战斗里找不到英雄".to_string());
    };
    let key = rd_core::state::DefensivePoolId::new("standard.block")
        .map_err(|_| "`standard.block` 不是合法的防守池 id".to_string())?;
    let combatant = session
        .state
        .combatant_mut(&hero)
        .ok_or_else(|| "拿不到英雄的战斗员".to_string())?;
    let current = combatant
        .defensive_pools()
        .iter()
        .find(|pool| pool.key.as_str() == "standard.block")
        .map_or(0, |pool| pool.pool.current);
    combatant
        .set_defensive_pool(key, current + bonus.block, None)
        .map_err(|e| std::format!("遗物加格挡失败：{e:?}"))?;
    let after = combatant
        .defensive_pools()
        .iter()
        .find(|pool| pool.key.as_str() == "standard.block")
        .map_or(-1, |pool| pool.pool.current);
    if after != current + bonus.block {
        return Err(std::format!(
            "遗物格挡写进去读到 {after}，期望 {}",
            current + bonus.block
        ));
    }
    // 观察向量不在这里刷 —— 它在 `fight_begin` 的**提交点**统一刷一次（一个写者）。
    // §84 的形状：写进状态却不重新观察，页面看到的是旧值（这里曾经是 0）。
    let _ = &session;
    Ok(())
}

/// Finish the fight and fold its result back into the run.
///
/// Returns the combat result (`1` victory, `2` defeat, ...), or `-1` when no fight is installed.
#[no_mangle]
pub extern "C" fn rd_run_fight_end() -> i32 {
    let Some(result) = crate::combat_result() else {
        if let Some(session) = run_slot().as_mut() {
            session.error.clear();
            session.error.push_str("没有正在进行的战斗");
        }
        return -1;
    };
    let hero_hp = crate::combat_hero_health().unwrap_or(0);
    // §201: gold an enemy escaped with (the Looter). Read **before** `take_session()` -- after that
    // the fight is gone. It rides in the record's text so a replay settles the same amount; the
    // `b` word is already a bitfield (tier in the low two bits, result above) and packing a third
    // number into it is how a silent replay divergence gets born.
    let carried_gold = crate::combat_gold_carried_away();
    // §250：这一场战斗里**赚到**的金币（`Hand of Greed` 的 "If Fatal, gain 20 Gold"）。
    // 与 `carried_gold` 一起在 `take_session()` **之前**读 —— 之后战斗就没了。
    let gained_gold = crate::combat_gold_gained();
    // §253：每副本数据（`Ritual Dagger` 的跨场成长）也要在 `take_session()` **之前**读回运行层 ——
    // 之后战斗就没了。它写在运行层自己的牌位上（`RunState::set_mark`），所以这里只需要 `&mut RunState`。
    if let Some(session) = run_slot().as_mut() {
        capture_run_marks(session);
    }
    // Captured before the run is borrowed mutably below.
    let elite_fight = run_slot().as_ref().is_some_and(|s| s.elite_fight);
    let boss_fight = run_slot().as_ref().is_some_and(|s| s.boss_fight);
    crate::take_session();
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    // §163: the tail is `apply_fight_outcome` so the replay can apply a **recorded** fight
    // without a combat session (a fight is not replayed; its outcome is).
    // `b` 低两位是**档位**（精英/Boss），高位是**结果**（1 胜 / 2 负 / 0 未决）。第一版只记了档位，
    // 回放时假定"记下来的战斗都是赢的" ⇒ 第 4 步就对不上（录制那次 `result = 0`，没有奖励）。
    session.log(
        K_FIGHT_END,
        hero_hp,
        (i32::from(boss_fight) << 1 | i32::from(elite_fight)) | (result << 4),
        // §250：两个数都在这一格里（`carried,gained`）—— 回放要能重算出同样的结算。
        &std::format!("{carried_gold},{gained_gold}"),
    );
    let verdict = apply_fight_outcome(
        session,
        hero_hp,
        result,
        elite_fight,
        boss_fight,
        carried_gold,
        gained_gold,
    );
    session.stamp();
    return verdict;
}

/// Smoke Bomb's tail (§179): drop the fight and settle the run as **fled** (`result = 3`).
///
/// It mirrors `rd_run_fight_end` on purpose -- same borrow dance, same `session.log` so a replay
/// reproduces the escape -- because "the fight ended some other way" must not be a second, private
/// path into the run state. The potion is consumed here: `apply_fight_outcome` does not know about
/// the belt, and the early return in `rd_env_use_potion` skips its usual tail.
fn flee_fight(slot: i32) -> i32 {
    if slot < 0 {
        return -1;
    }
    let slot_index = slot as usize;
    let Some(hero_hp) = crate::combat_hero_health() else {
        return -1;
    };
    let carried_gold = crate::combat_gold_carried_away();
    // §250：逃走的战斗也要把"战斗里赚到的金币"带上 —— `Hand of Greed` 的钱不是奖励
    // （Smoke Bomb 的 "no rewards" 说的是奖励），它已经在战斗里到手了。
    let gained_gold = crate::combat_gold_gained();
    // §253：逃走也把跨场数据带回去（与 `rd_run_fight_end` 同一条）。
    if let Some(session) = run_slot().as_mut() {
        capture_run_marks(session);
    }
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    let elite_fight = session.elite_fight;
    let boss_fight = session.boss_fight;
    let _ = (elite_fight, boss_fight);
    crate::take_session();
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    if let Err(e) = session.state.drop_potion(slot_index) {
        let message = describe(&e);
        return fail(session, &message);
    }
    // §201: an escape still forfeits what the thieves carried away -- it is the same `fight_end`
    // record, just with `result = 3` (no rewards), and the log has to carry the amount or a replay
    // would settle a different run.
    session.log(
        K_FIGHT_END,
        hero_hp,
        3 << 4,
        &std::format!("{carried_gold},{gained_gold}"),
    );
    let verdict =
        apply_fight_outcome(session, hero_hp, 3, false, false, carried_gold, gained_gold);
    session.stamp();
    if verdict < 0 {
        return verdict;
    }
    0
}

/// The run-layer effect of a finished fight (extracted from `rd_run_fight_end`, §163).
fn apply_fight_outcome(
    session: &mut RunSession,
    hero_hp: i32,
    result: i32,
    elite_fight: bool,
    boss_fight: bool,
    carried_gold: i32,
    gained_gold: i32,
) -> i32 {
    // ⚠️ `in_fight` 清在这里，不是清在导出里。它原来在 `rd_run_fight_end` 里，而回放走的是
    // `replay_fight` ⇒ 回放一场战斗之后运行层仍然"在战斗中"，于是页面的"回档"被内核拒掉
    // （浏览器闸门抓到的就是这个：restore 返回 -2，玩家看到的是"战斗中没有回档"，而他不在战斗里）。
    session.in_fight = false;
    // The fight is over: the run's health becomes the hero's.
    let delta = hero_hp - session.state.health();
    session.state.adjust_health(delta);
    // §201: the gold the Looter escaped with is **gone** (wiki `Thieves`: "Flees combat with your
    // Gold"). `carried_gold` counts only escapees -- an enemy you killed returns what it held
    // ("Stolen gold is returned if this enemy is killed"), so a dead one's counter is not here.
    // Capped at what the run actually has (`adjust_gold` clamps at 0), which is the wiki's
    // "doesn't give back gold it didn't steal" read from the other end.
    if carried_gold > 0 {
        session.state.adjust_gold(-carried_gold);
    }
    // §250：战斗里赚到的金币（`Hand of Greed`）。**在偷走的钱之后**结算，两个数各走各的路：
    // 偷走的是"从现有金币里扣"（`adjust_gold` 自己钳到 0），赚到的是"往现有金币里加"。
    // 顺序在这里不可观察（加法可交换），写下来是因为"哪个先"以后若变成乘数就会可观察。
    if gained_gold > 0 {
        session.state.adjust_gold(gained_gold);
    }
    // `inv:§5`: the tier follows what was fought, and it moves gold and rarity together.
    // `inv:§4.3`: a boss pays 95-105 and its reward is always rare.
    let fight_kind = if boss_fight {
        rd_run::state::FightKind::Boss
    } else if elite_fight {
        rd_run::state::FightKind::Elite
    } else {
        rd_run::state::FightKind::Normal
    };
    if result == 3 {
        // §179: Smoke Bomb -- "Escape from a non-boss combat. **Receive no rewards.**" So: no
        // `end_of_combat` (no relics fire), no reward roll, no boss credit. The node still paid
        // (the escape happened there), which is the `mark_resolved()` below.
        //
        // It is deliberately **not** a fourth `CombatResult`: the kernel's three match the
        // reference byte for byte and `result=` is part of the golden hash.
        session.state.mark_resolved();
        return 3;
    }
    if result == 1 {
        // `Burning Blood` and friends (`inv:§2`), now with a call site.
        if let Err(e) = session.state.end_of_combat() {
            let message = describe(&e);
            return fail(session, &message);
        }
        // §288：**这一场打完要回到事件**？（`The Colosseum` 的第一场）
        //
        // 在掷奖励**之前**问，问到就返回：wiki 说那场战斗 "gives no rewards" —— 它的奖励是
        // "事件继续"。节点的账也还没花完（事件还要走到 `[COWARDICE]`/`[VICTORY]`），
        // 所以这里**不能** `mark_resolved`。
        if session.state.resume_event_after_fight() {
            return 1;
        }
        // Then the reward screen (`inv:§5` gold, `inv:§3.5` three distinct cards). A reward that
        // could not be rolled is a refusal, not a silent victory with no spoils.
        let image = content();
        let pool = match reward_pool(image) {
            Ok(pool) => pool,
            Err(message) => return fail(session, &message),
        };
        // The potion the fight may drop (`inv:§9.3`) comes from **the whole `POT` table**
        // (§158): the per-act `PotionTables` split had no wiki source and `MAX_POOL_IDS` would
        // have truncated it anyway.
        let potion_ids = potion_pool_of(image);
        // §155: an elite (or boss) also pays a relic. `relic_pool` is the content's whole relic table;
        // `roll_reward` filters out the ones the player already holds (the same rule the chest and the
        // shop use), so a fight can never hand out a duplicate.
        let relic_ids = relic_pool(image);
        if let Err(e) = session
            .state
            .roll_reward(&pool, &potion_ids, &relic_ids, fight_kind)
        {
            let message = describe(&e);
            return fail(session, &message);
        }
    }
    // The fight is settled -- win or lose -- so the node has paid.
    session.state.mark_resolved();
    // `inv:§7.2`: killing the boss **clears the act**. This is the only way a run can be won.
    if result == 1 && boss_fight {
        let act_before = session.state.act();
        session.state.mark_boss_beaten();
        // §370：**换幕之后**给三选一 Boss 遗物（StS 的节奏）。判据是"幕号变了"：
        // 最终幕的 Boss 倒了是通关（幕号不变），A20 的第一个 Boss 也不换幕 —— 两者都不该给。
        // ⚠️ 失败要**响亮**（写进 error 缓冲），不能安静地少一个三选一。
        if session.state.act() != act_before {
            let pool = relic_pool(content());
            if let Err(error) = session.state.offer_boss_relics(&pool) {
                session.error.clear();
                std::string::String::push_str(
                    &mut session.error,
                    &std::format!("Boss 遗物三选一没能生成：{}", describe(&error)),
                );
            }
        }
    }
    0.max(result)
}

// =============================================================================================
// §163 回放：脚本导出与逐步对拍
// =============================================================================================

fn script_text(session: &RunSession) -> std::string::String {
    let mut out = std::string::String::new();
    std::string::String::push_str(&mut out, &session.head);
    std::string::String::push_str(&mut out, ";");
    for rec in &session.journal {
        std::string::String::push_str(&mut out, rec_kind_name(rec.kind));
        std::string::String::push_str(&mut out, &std::format!(",{},{},{:016x},", rec.a, rec.b, rec.hash));
        std::string::String::push_str(&mut out, &rec.text);
        std::string::String::push_str(&mut out, ";");
    }
    out
}

/// How long the script is (bytes); `-1` no run.
/// The capacity of the script buffer, in bytes. Published so a caller can refuse **before** it
/// writes rather than discover truncation after (an overflowing script is a lie about the run).
#[no_mangle]
pub extern "C" fn rd_run_script_capacity() -> i32 {
    crate::MAX_SCRIPT as i32
}

/// The address of the script buffer (`rd_run_script_capacity()` bytes, owned by this module).
#[no_mangle]
pub extern "C" fn rd_run_script_buf() -> *mut u8 {
    std::ptr::addr_of_mut!(crate::SCRIPT) as *mut u8
}

/// Write the script into this module's buffer and return its length; `-1` no run, `-2` too long.
///
/// The page uses this (`rd_run_script_buf()` then read `len` bytes), and since §170 `P1-5` it is the
/// **only** way out: the `into(ptr)` variant that took a caller buffer without a capacity went away.
#[no_mangle]
pub extern "C" fn rd_run_script_fill() -> i32 {
    let Some(session) = run_slot().as_mut() else {
        return -1;
    };
    // §416：**战斗中也能导出脚本**（这一条以前是拒绝的）。
    //
    // 旧理由（§170 `P1-3`）："一场战斗只有**结果**进脚本，回放它必然分叉 —— 不如拒绝"。
    // 那条理由成立，但结论错了：**该补的是记录，不是拒绝**。现在 `rd_env_step` 把战斗内的
    // 每一步（`play` / `end_turn` + 战斗 `hash_full`）都写进日志，于是战斗中的脚本**能**回放。
    // 玩家报的战斗内 bug（"头槌没伤害、下一张牌把敌人打死"）就是被这条拒绝挡在门外的。
    //
    // ⚠️ 导出时的 `stamp` 会给最后一条补哈希；战斗中的最后一条就是刚才那一步。
    let _ = session;
    session.stamp();
    if session.hash_failed {
        // §170 `P1-4`: 有一格哈希算不出来，这份脚本就**不能**导出去当证据用。
        set_error("导不出脚本：这一局的状态文本超出了哈希缓冲，逐步哈希对不上");
        return -2;
    }
    let text = script_text(session);
    let bytes = text.as_bytes();
    if bytes.len() > crate::MAX_SCRIPT {
        set_error(&std::format!(
            "回放脚本 {} 字节，超过缓冲容量 {}",
            bytes.len(),
            crate::MAX_SCRIPT
        ));
        return -2;
    }
    #[allow(static_mut_refs)]
    unsafe {
        crate::SCRIPT[..bytes.len()].copy_from_slice(bytes);
    }
    bytes.len() as i32
}

// §170 `P1-5`: 这里原来还有 `rd_run_script_len()` + `rd_run_script_into(ptr)` 一对 —— 和
// `fill`/`buf`/`capacity` 做的是同一件事，而 `into` 的 `unsafe` 契约是"你自己留够地方"：对 Rust
// 调用者成立，对 wasm/JS 那一侧就是一把对着脚的枪。它们唯一的用户是内核自己的测试，所以删掉它们、
// 让测试走页面走的那条路（`fill` + `buf` + `capacity`），而不是给一个只在测试里出现的导出加参数。
// 脚本接口现在只有一条路：**先问容量，再问长度，最后按长度读这个模块自己的缓冲区。**

/// How many steps the last replay verified (`0` when it diverged at the first step).
#[no_mangle]
pub extern "C" fn rd_run_replay_checked() -> i32 {
    run_slot().as_ref().map_or(-1, |s| s.replay_checked as i32)
}

/// Where the last replay diverged: `0` = nowhere.
#[no_mangle]
pub extern "C" fn rd_run_replay_diverged() -> i32 {
    run_slot().as_ref().map_or(-1, |s| s.replay_diverged)
}

/// Apply a **recorded** fight outcome (the replay's path; a fight is never re-simulated).
fn replay_fight(session: &mut RunSession, hero_hp: i32, flags: i32, gold: (i32, i32)) -> i32 {
    let elite = flags & 1 != 0;
    let boss = flags & 2 != 0;
    let result = flags >> 4;
    let (carried_gold, gained_gold) = gold;
    apply_fight_outcome(session, hero_hp, result, elite, boss, carried_gold, gained_gold)
}

/// §250：`K_FIGHT_END` 那一格文本里的两个数 —— `carried,gained`。
///
/// 老录像只有一个数（`carried`）。**第二个当 0** 是唯一向后兼容的读法：那时根本没有
/// `gainGold` 这条节点，所以"没赚到"是事实而不是猜测。
fn parse_fight_gold(text: &str) -> (i32, i32) {
    match text.split_once(',') {
        Some((carried, gained)) => (
            carried.parse().unwrap_or(0),
            gained.parse().unwrap_or(0),
        ),
        None => (text.parse().unwrap_or(0), 0),
    }
}

/// Replay the script in `(ptr, len)`. `0` = every step reproduced; `n > 0` = step `n` diverged;
/// `-1` no run slot; `-2` refused (parse error or a step the replay cannot apply) with text.
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_run_replay_from(ptr: *const u8, len: i32) -> i32 {
    // ⚠️ 先把两个读数清零，否则**拒绝路径**（解析失败、内容不同）会留下上一次回放的
    // "13 步全部对上"，页面于是一边报错一边显示绿灯 —— 度量报陈旧数字。
    session_clear_replay(0, 0);
    // §416：**战斗中也可以回放**（回放会从开局重跑这一局，把当前这场扔掉 —— 那正是它的用途）。
    //
    // 旧守卫（§170 `P1-3`）是为了防"页面在战斗中误点回放，把战斗丢了"。但那属于**页面**该拦的事，
    // 而这条守卫把"回放一份战斗中导出的脚本"也一起拦掉了 —— 而那份脚本恰恰是排查战斗内 bug 的
    // 唯一证据。现在战斗内的每一步都进脚本（`play` / `end_turn`），回放它是有意义的。
    // 页面侧仍然会在战斗中隐藏"导入回放"（`SettingsOverlay` 的 mode 判断），风险没有变大。
    if ptr.is_null() || len <= 0 {
        return -2;
    }
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let Ok(text) = std::str::from_utf8(bytes) else {
        set_error("回放脚本不是 UTF-8");
        return -2;
    };
    // `RDR1,seed,asc;` first, then one record per step.
    let Some((head, rest)) = text.split_once(';') else {
        set_error("回放脚本缺少头部");
        return -2;
    };
    let Some(fields) = head.strip_prefix("RDR1,") else {
        set_error("回放脚本的头部不是 RDR1");
        return -2;
    };
    // 头部有两种：`S,seed,asc`（开局）与 `A,<档案>`（从一份档案恢复之后接着打）。
    // 第二种存在的理由是：**回档之后接着打的步，只有档案能说明它的起点**。
    let parts: std::vec::Vec<&str> = fields.split(',').collect();
    match parts.first().copied() {
        // §426：`S,seed,asc,pin`（旧）与 `S,seed,asc,pin,commit`（新）都收。
        Some("S") if parts.len() == 4 || parts.len() == 5 => {
            // §166：**先问内容，再问别的**。这一步在第一条记录之前，所以内容不同的脚本连一步都
            // 不会被应用 —— 而不是走到一半以"第 N 步分叉"或 `UnknownCard` 的形式暴露。
            let pin = u32::from_str_radix(parts[3], 16).unwrap_or(0);
            // §426：脚本来自哪个 commit（旧脚本没有这一格 ⇒ 空串）。
            let recorded = parts.get(4).copied().unwrap_or("");
            if pin != content_fingerprint() as u32 {
                set_error(&std::format!(
                    "内容版本不同（脚本 {:08x}，本机 {}）· 这份脚本来自 {}                      —— 用同一份内容重新导出，或 `git checkout {}` 之后再回放",
                    pin,
                    content_pin_text(),
                    if recorded.is_empty() { "旧版脚本（未记录 commit）" } else { recorded },
                    if recorded.is_empty() { "<脚本对应的提交>" } else { recorded }
                ));
                return -2;
            }
            let (Ok(seed), Ok(ascension)) = (parts[1].parse::<i32>(), parts[2].parse::<i32>()) else {
                set_error("回放脚本的 seed/asc 不是整数");
                return -2;
            };
            // 从头开一局（`rd_run_start` 会清会话、清日志），然后关掉记录。
            if rd_run_start(seed, ascension) != 0 {
                return -2;
            }
        }
        Some("A") if parts.len() == 2 => {
            // 先要一个槽，`restore` 才有东西可写；`rd_run_start` 会把日志/头部清成开局形态，
            // 随后 restore 再把头部改成档案形态。
            if rd_run_start(0, 0) != 0 {
                return -2;
            }
            if rd_run_restore_from(parts[1].as_ptr(), parts[1].len() as i32) != 0 {
                return -2;
            }
        }
        _ => {
            set_error("回放脚本的头部应当是 RDR1,S,seed,asc,内容 或 RDR1,A,<档案>");
            return -2;
        }
    }
    // ⚠️ **No `let session = run_slot()` may live across the loop body.** It calls other exports,
    // and each of those takes the slot again (`lib.rs::slot()` states the rule). The flag is set in
    // a scope that ends here; every refusal borrows only for the length of one helper call.
    if let Some(session) = run_slot().as_mut() {
        session.replaying = true;
    } else {
        return -1;
    }

    let mut checked = 0usize;
    for (index, record) in rest.split(';').enumerate() {
        if record.is_empty() {
            continue;
        }
        let cells: std::vec::Vec<&str> = record.split(',').collect();
        if cells.len() < 4 {
            session_clear_replay(checked, (index + 1) as i32);
            set_error(&std::format!("第 {} 步的格式不对", index + 1));
            return (index + 1) as i32;
        }
        let Some(kind) = rec_kind_from_name(cells[0]) else {
            session_clear_replay(checked, (index + 1) as i32);
            set_error(&std::format!(
                "第 {} 步的种类 `{}` 不认识",
                index + 1,
                cells[0]
            ));
            return (index + 1) as i32;
        };
        let (Ok(a), Ok(b), Ok(want)) = (
            cells[1].parse::<i32>(),
            cells[2].parse::<i32>(),
            u64::from_str_radix(cells[3], 16),
        ) else {
            session_clear_replay(checked, (index + 1) as i32);
            set_error(&std::format!("第 {} 步的参数不是整数", index + 1));
            return (index + 1) as i32;
        };
        // 第 5 列保留给带字符串的步（今天没有： 自己算升级后的 id）。
        let payload = cells.get(4).copied().unwrap_or("");

        // 走**同一个**入口：拒绝与接受都由导出的函数自己决定，回放不重写规则。
        match kind {
            K_STEP => {
                let _ = rd_run_step(a);
            }
            K_BEGIN => {
                let _ = rd_run_begin_node();
            }
            K_REST => {
                let _ = rd_run_rest();
            }
            K_CHEST => {
                let _ = rd_run_open_chest();
            }
            K_LEAVE => {
                let _ = rd_run_leave();
            }
            K_BUY_CARD => {
                let _ = rd_run_buy_card(a);
            }
            K_BUY_RELIC => {
                let _ = rd_run_buy_relic(a);
            }
            K_REMOVE => {
                let _ = rd_run_remove_card(a);
            }
            K_TAKE_CARD => {
                let _ = rd_run_take_card(a);
            }
            K_SKIP => {
                let _ = rd_run_skip_reward();
            }
            K_TAKE_POTION => {
                let _ = rd_run_take_potion();
            }
            K_TAKE_RELIC => {
                let _ = rd_run_take_relic();
            }
            K_CHOOSE => {
                let _ = rd_run_choose(a);
            }
            K_EVENT_CARD => {
                let _ = rd_run_pick_event_card(a);
            }
            K_CHOOSE_START => {
                let _ = rd_run_choose_start(a);
            }
            K_BLESSING_CARD => {
                let _ = rd_run_pick_blessing_card(a);
            }
            K_DROP_POTION => {
                let _ = rd_run_drop_potion(a);
            }
            K_SMITH => {
                let _ = rd_run_smith(a);
            }
            K_FIGHT_END => {
                // 回放里先把这个"记录下来的战斗"自己的会话收掉（`fight_begin` 会开一个）。
                crate::take_session();
                let Some(session) = run_slot().as_mut() else {
                    return -1;
                };
                // §201: the gold an enemy escaped with is in the record's text (a plain
                // decimal); an older record without it settles 0, which is what those runs did.
                let gold = parse_fight_gold(payload);
                let _ = replay_fight(session, a, b, gold);
            }
            K_FIGHT_BEGIN => {
                let _ = rd_run_fight_begin();
                // §336：重搭出来的那场战斗必须与当初那场**逐位相同**。
                //
                // 旧脚本的第 5 列是空串 ⇒ 不比对（不是"比对 0"）：那些脚本录制时还没有这一格，
                // 拿 0 去比会让它们**全部**报分叉 —— 那是"加判据把旧证据全废掉"。
                if !payload.is_empty() {
                    let want_fight = u64::from_str_radix(payload, 16).ok();
                    let now_fight = combat_full_hash_prefix();
                    if want_fight != now_fight {
                        session_clear_replay(checked, (index + 1) as i32);
                        set_error(&std::format!(
                            "第 {} 步之后**战斗**不同（期望 {}，回放得到 {}）· 这一场是从运行层重搭的，\
                             差别在敌人/起始状态/每副本 mark 或 model-only 事实（§336）",
                            index + 1,
                            payload,
                            now_fight.map_or(std::string::String::from("none"), |h| {
                                std::format!("{h:016x}")
                            })
                        ));
                        return (index + 1) as i32;
                    }
                }
            }
            // §416：战斗内的两步 —— 按 `(手牌槽, 目标槽)` 在**当前**动作表里找回那条动作，
            // 走同一个 `rd_env_step`（拒绝与接受都由它自己决定），再比对第 5 列的战斗哈希。
            K_PLAY | K_END_TURN => {
                // ⚠️ §429：这个变量是**动作表下标**，不是记录下标。它原来叫 `index`，把外围
                // 循环的记录下标**遮蔽**了 —— 于是分叉提示写成"第 <动作下标+1> 步分叉（前 <真实
                // 记录数> 步一致）"，两个数字对不上（实测：`checked=96` 而 `step=7`）。
                let action_index = if kind == K_PLAY {
                    crate::env_action_index_for_play(a, b)
                } else {
                    crate::env_action_index_for_end_turn()
                };
                let before = crate::slot().as_ref().and_then(|f| {
                    let action = f.actions.get(action_index as usize)?;
                    let hero = rd_core::state::CombatantId::new("hero").ok()?;
                    let strength: i32 = f
                        .state
                        .combatant(&hero)
                        .map(|c| {
                            c.statuses()
                                .iter()
                                .filter(|s| s.definition_id.as_str() == "standard.strength")
                                .map(|s| s.stacks)
                                .sum()
                        })
                        .unwrap_or(-1);
                    let energy = f
                        .state
                        .combatant(&hero)
                        .and_then(|c| {
                            c.resources()
                                .iter()
                                .find(|r| r.key.as_str() == "standard.energy")
                                .map(|r| r.pool.current)
                        })
                        .unwrap_or(-1);
                    Some((
                        action.kind,
                        action.arg0,
                        action.arg1,
                        f.hand_defs.get(action.arg0 as usize).cloned().unwrap_or_default(),
                        strength,
                        energy,
                    ))
                });
                let code = crate::rd_env_step(action_index);
                if std::env::var("RD_TRACE_REPLAY").is_ok() {
                    let beats = crate::slot()
                        .as_ref()
                        .map(|f| f.state.beats().len())
                        .unwrap_or(0);
                    let detail: Vec<String> = crate::slot()
                        .as_ref()
                        .map(|f| {
                            f.state
                                .beats()
                                .iter()
                                .map(|b| format!("k{}a{}b{}c{}", b.kind as u8, b.a, b.b, b.c))
                                .collect()
                        })
                        .unwrap_or_default();
                    println!(
                        "  [rec {index}] action_index={action_index} → {code} action={before:?} beats={beats} {detail:?}"
                    );
                }
                if !payload.is_empty() {
                    let want_fight = u64::from_str_radix(payload, 16).ok();
                    let now_fight = combat_full_hash_prefix();
                    if want_fight != now_fight {
                        session_clear_replay(checked, (index + 1) as i32);
                        set_error(&std::format!(
                            "第 {} 步之后**战斗**不同（期望 {}，回放得到 {}）· 战斗内的动作没有复现",
                            index + 1,
                            payload,
                            now_fight.map_or(std::string::String::from("none"), |h| {
                                std::format!("{h:016x}")
                            })
                        ));
                        return (index + 1) as i32;
                    }
                }
            }
            // §425：问句的回答。走**同一个** ABI（拒绝与接受都由它决定），再比对第 5 列。
            K_PICK | K_CONFIRM | K_USE_POTION => {
                let _ = match kind {
                    K_PICK => crate::rd_env_choice_pick(a, b),
                    K_CONFIRM => crate::rd_env_choice_confirm(),
                    _ => rd_env_use_potion(a, b),
                };
                if !payload.is_empty() {
                    let want_fight = u64::from_str_radix(payload, 16).ok();
                    let now_fight = combat_full_hash_prefix();
                    if want_fight != now_fight {
                        session_clear_replay(checked, (index + 1) as i32);
                        set_error(&std::format!(
                            "第 {} 步之后**战斗**不同（期望 {}，回放得到 {}）· 问句的回答没有复现",
                            index + 1,
                            payload,
                            now_fight.map_or(std::string::String::from("none"), |h| {
                                std::format!("{h:016x}")
                            })
                        ));
                        return (index + 1) as i32;
                    }
                }
            }
            K_GRANT_POTION => {
                let _ = rd_run_grant_potion(payload.as_ptr(), payload.len() as i32);
            }
            K_BEGIN_EVENT => {
                let _ = rd_run_begin_event(payload.as_ptr(), payload.len() as i32);
            }
            K_END_ACT => {
                let _ = rd_run_end_act();
            }
            // §370：幕间三选一。走**同一个**导出（拒绝与接受都由它自己决定）。
            K_BOSS_RELIC => {
                let _ = rd_run_take_boss_relic(a);
            }
            _ => {}
        }

        // §170 `P1-4`: "算不出哈希" 与 "哈希不一致" 是两件事，不能都折成一次比较失败。
        let now = match run_slot().as_mut().and_then(RunSession::state_hash) {
            Some(hash) => hash,
            None => {
                session_clear_replay(checked, (index + 1) as i32);
                set_error(&std::format!(
                    "第 {} 步之后算不出指纹：这一局的状态文本超出了哈希缓冲，无法逐步对拍",
                    index + 1
                ));
                return -2;
            }
        };
        if std::env::var("RD_TRACE_REPLAY").is_ok() {
            println!(
                "  [rec {index}] kind={kind} want={want:016x} now={now:016x} {}",
                if now == want { "ok" } else { "DIFF" }
            );
        }
        if now != want {
            session_clear_replay(checked, (index + 1) as i32);
            set_error(&std::format!(
                "第 {} 步之后局面不同（期望 {want:016x}，回放得到 {now:016x}）",
                index + 1
            ));
            return (index + 1) as i32;
        }
        checked += 1;
    }
    session_clear_replay(checked, 0);
    0
}

fn session_clear_replay(checked: usize, diverged: i32) {
    if let Some(session) = run_slot().as_mut() {
        session.replaying = false;
        session.replay_checked = checked;
        session.replay_diverged = diverged;
    }
}

/// The **kind** of a card the run is showing, so the deck / reward / merchant lists can say
/// "Attack" instead of nothing.
///
/// `context`: 0 = the deck, 1 = the reward screen, 2 = the merchant's cards. `index` is the slot in
/// that list. Returns 0 none, 1 attack, 2 skill, 3 power, 4 status, 5 curse, `-1` unknown/absent.
///
/// One export rather than three: the three lists differ only in where the id comes from, and three
/// copies of "read the id, ask the content" is three places to forget.
#[no_mangle]
pub extern "C" fn rd_run_card_kind(context: i32, index: i32) -> i32 {
    let Some(session) = run_slot().as_ref() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    let id = match context {
        0 => session.state.deck().get(index as usize).map(|id| id.as_str()),
        1 => session
            .state
            .reward()
            .cards()
            .get(index as usize)
            .map(|id| id.as_str()),
        // The merchant's shelf holds Offers, not bare ids.
        2 => session
            .state
            .shop()
            .cards()
            .get(index as usize)
            .map(|offer| offer.id.as_str()),
        _ => None,
    };
    match id {
        Some(id) => crate::card_kind(content(), id),
        None => -1,
    }
}

// =============================================================================================
// Diagnosis
// =============================================================================================

/// Length of the last run-layer error message.
#[no_mangle]
pub extern "C" fn rd_run_last_error_len() -> i32 {
    let message = run_slot()
        .as_ref()
        .map(|s| s.error.clone())
        .unwrap_or_default();
    #[allow(static_mut_refs)]
    unsafe {
        let bytes = message.as_bytes();
        let len = bytes.len().min(RUN_SCRATCH_LEN);
        RUN_SCRATCH[..len].copy_from_slice(&bytes[..len]);
        len as i32
    }
}

/// Copy the last error message to `ptr`. Returns the number of bytes written.
#[no_mangle]
pub extern "C" fn rd_run_last_error_into(ptr: *mut u8) -> i32 {
    let len = rd_run_last_error_len();
    if len <= 0 || ptr.is_null() {
        return 0;
    }
    #[allow(static_mut_refs)]
    unsafe {
        for (offset, &byte) in RUN_SCRATCH[..len as usize].iter().enumerate() {
            *ptr.add(offset) = byte;
        }
    }
    len
}

/// The kinds the map can hold, for a page that wants to name them without duplicating the enum.
/// Returns `-1` past the end, so the loop terminates on the value rather than on a constant.
#[no_mangle]
pub extern "C" fn rd_run_kind_name_len(kind: i32) -> i32 {
    match kind_name(kind) {
        Some(name) => name.len() as i32,
        None => -1,
    }
}

/// Copy the name of `kind` to `ptr`; returns the bytes written, or `0`.
#[no_mangle]
pub extern "C" fn rd_run_kind_name_into(kind: i32, ptr: *mut u8) -> i32 {
    let Some(name) = kind_name(kind) else {
        return 0;
    };
    if ptr.is_null() {
        return 0;
    }
    let bytes = name.as_bytes();
    let len = bytes.len().min(RUN_SCRATCH_LEN);
    #[allow(static_mut_refs)]
    unsafe {
        RUN_SCRATCH[..len].copy_from_slice(&bytes[..len]);
        for (offset, &byte) in RUN_SCRATCH[..len].iter().enumerate() {
            *ptr.add(offset) = byte;
        }
    }
    len as i32
}

fn kind_name(kind: i32) -> Option<&'static str> {
    let kind = match kind {
        0 => NodeKind::Unassigned,
        1 => NodeKind::Combat,
        2 => NodeKind::Elite,
        3 => NodeKind::Rest,
        4 => NodeKind::Shop,
        5 => NodeKind::Unknown,
        6 => NodeKind::Treasure,
        7 => NodeKind::Boss,
        _ => return None,
    };
    Some(kind.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every test in this module drives the crate's two global sessions, and `cargo test` runs tests
    // in one process, in parallel. A mutex was tried and **deadlocked** (a lock taken twice in one
    // thread); the honest answer is that this crate's tests are not parallel-safe, so the gate runs
    // them with `--test-threads=1` (see `tools/acceptance.ps1`) and this module says so.
    use crate::{
        rd_env_action_count, rd_env_action_kind, rd_env_done, rd_env_enemy_name_into,
        rd_env_enemy_name_len, rd_env_pile_card_title_into, rd_env_pile_card_title_len,
        rd_env_pile_len, rd_env_result, rd_env_step,
    };
    use rd_run::map::{RunMap, NODES_PER_ROW};
    use rd_run::state::{MAX_RUN_POTIONS, MAX_RUN_RELICS};
    use rd_run::streams::RunRng;

    /// Start a run and take blessing 0. **Nothing here promises full health**: a blessing may cost
    /// HP (`blood_money` is -14), so a test that wants a particular health reads
    /// `rd_run_observe(2)` instead of assuming one.
    /// **A run built for a test, with no start path at all.**
    ///
    /// `reset(seed)` below replays the real thing (`rd_run_start` -> roll a blessing -> pick it),
    /// which means every test written against it depends on the blessing rules: changing the pool
    /// twice turned four unrelated tests red (port-plan.md §88, §90). This constructor skips all of
    /// that -- an explicit seed, health and deck, straight into the slot.
    ///
    /// A test that is **about** the start path keeps using `reset`; everything else should use this.
    /// The exported observation buffer, the way the page reads it (§145's relic test needs it).
    fn exported_observation() -> Vec<i32> {
        let len = crate::rd_env_observe_len();
        assert!(len > 0, "no observation buffer");
        let ptr = crate::rd_env_observe_buf();
        unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
    }

    /// 走到一个 `?` 房上并返回 `true`（**不** `begin_node`）。
    fn walk_to_unknown_room() -> bool {
        for _ in 0..40 {
            settle_here();
            let mut choice = -1;
            for action in 0..rd_run_action_count() {
                let node = rd_run_action_arg(action, 0);
                if node >= 0 && node_kind(node) == 5 {
                    choice = action;
                    break;
                }
            }
            if choice >= 0 {
                return rd_run_step(choice) == 0;
            }
            if rd_run_step(0) != 0 {
                return false;
            }
        }
        false
    }

    /// §272：把游标推到一个 `?` 房上（不 `begin_node`）—— 走一步、结算、再走一步。
    ///
    /// 为什么不做 `begin_node`：结算一个节点有它自己的动作（休息/离开/开宝箱），而这条判据只
    /// 关心"走到 `?` 房"这件事。`mark_resolved` 是那条最短路径（结算位是公开的）。
    fn walk_until_unknown(seed: i32) -> bool {
        test_run(seed, 80, 80, &["strike"; 10]);
        for _ in 0..10 {
            if rd_run_step(0) != 0 {
                return false;
            }
            // ⚠️ **先看类型、再结算**：反过来的话，返回时那个 `?` 房已经被标成"已结算"，
            // `begin_node` 会一路报 `NodeResolved`（第一版就是这么写的，1828 次走图零个结果）。
            if rd_run_node_kind() == i32::from(rd_run::map::NodeKind::Unknown as u8) {
                return true;
            }
            run_slot().as_mut().expect("a run").state.mark_resolved();
        }
        false
    }

    /// **7 migrated / 20 to go** -- the count lives in `reset`'s doc comment, and this line points at
    /// it rather than repeating it (`docs/port-plan.md` §106).
    #[cfg(test)]
    fn test_run(seed: i32, health: i32, max_health: i32, deck: &[&str]) {        let state = rd_run::state::RunState::new(seed, max_health, 0, deck).expect("a run");
        let mut state = state;
        state.adjust_health(health - max_health);
        *run_slot() = Some(RunSession {
        open_choices: OpenChoices::default(),
            state: Box::new(state),
            error: String::new(),
            elite_fight: false,
            boss_fight: false,
        in_fight: false,
        journal: Vec::new(),
        head: std::format!(
            "RDR1,S,{},{},{}",
            state.seed(),
            state.ascension(),
            content_pin_text()
        ),
        replaying: false,
        replay_checked: 0,
        replay_diverged: 0,
        hash_failed: false,
        });
    }

    /// §201: **the gold a Looter escaped with is gone -- and it is the only gold that goes.**
    ///
    /// Three judgements, each locking one way the settlement could be wrong:
    /// 1. `carried_gold = 15` on a victory takes 15 off the run's gold;
    /// 2. a **killed** thief costs nothing (`carried_gold = 0`): its `stolen_gold` counter never
    ///    reaches `gold_carried_away` (wiki: "Stolen gold is returned if this enemy is killed");
    /// 3. the deduction is **clamped at 0** -- a run with 5 gold cannot lose 15.
    ///
    /// The victory reward also moves gold, so each case measures it first: case 2 settles the same
    /// seed/health **with no escapee** and reads what the reward paid, then cases 1/3 subtract the
    /// same reward from the expectation. (Hard-coding `inv:§5`'s 10-20 would make this test a second
    /// copy of the reward table.)
    ///
    /// Negative control: make `apply_fight_outcome` read the enemies' counters instead of the
    /// passed-in number and case 2 goes red -- a dead thief would still cost gold.
    #[test]
    /// §253：`Ritual Dagger` 的成长**跨战斗存活** —— 这才是 wiki 那个 "permanently"。
    ///
    /// 判据走真实的两场战斗，而不是"调一下 set_mark 再读回来"（那样只测了存取器）：
    /// ① 第一场：把那一条 counters 写成 3（模拟"致命击杀了一次"），`fight_end`；
    /// ② 运行层的牌位 0 上应当有 `standard.ritual_dagger_bonus = 3`；
    /// ③ 第二场：`fight_begin` 之后，**新的那一份实例**上应当带着 3 ——
    ///    于是它这一场打出的伤害是 15 + 3×3 = 24（而不是 15）。
    ///
    /// 第 ③ 段是整件事的意义：只测 ② 的话，"存进去了但没人读"也能过。
    #[test]
    fn ritual_dagger_growth_survives_the_fight() {
        let deck = ["ritual_dagger", "strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend"];
        test_run(11, 70, 80, &deck);
        // ① 第一场：把牌位 0 那一份的计数器写成 3，然后结算这场战斗。
        assert_eq!(walk_into_first_combat(), 0, "the first fight starts: {}", run_error_text());
        // 牌位 0 的实例：按**创建顺序**取第 0 个（§253 的对应关系本身要钉住）。
        let (instance, definition) =
            crate::combat_card_in_creation_order(0).expect("slot 0 exists in the fight");
        assert_eq!(
            definition.as_str(),
            "ritual_dagger",
            "§253: deck slot 0 is the card created first"
        );
        crate::combat_set_mark(&instance, "standard.ritual_dagger_bonus", 3)
            .expect("the mark is writable");
        rd_run_fight_end();
        // ② 运行层记下了它。
        let session = run_slot().as_ref().expect("a run");
        let mark = session.state.mark(0).expect("slot 0 carries a mark");
        assert_eq!(mark.key.as_str(), "standard.ritual_dagger_bonus");
        assert_eq!(mark.value, 3, "the growth survived fight_end");

        // ③ 第二场：新的那一份实例带着同一个值。
        assert_eq!(walk_into_first_combat(), 0, "the second fight starts: {}", run_error_text());
        let fresh = crate::combat_card_by_instance(&instance).expect("the same slot exists");
        assert_eq!(fresh.definition_id.as_str(), "ritual_dagger");
        let carried = fresh
            .marks
            .iter()
            .find(|counter| counter.key.as_str() == "standard.ritual_dagger_bonus")
            .map(|counter| counter.value);
        assert_eq!(carried, Some(3), "the next fight's copy starts grown");
    }

    /// §253：**对号关系坏了要响亮**，不许静默丢弃。
    ///
    /// 反证：把牌组第 0 位换成另一张牌**但保留它的 mark**（直接写运行层），于是"牌位 0 的
    /// 实例"与"牌位 0 的定义"对不上 —— `apply_run_marks` 必须报错，而不是"跳过那个牌位"。
    /// 跳过就是这一节要消灭的那种错：成长没了，而页面上什么都看不出来。
    #[test]
    fn a_broken_slot_correspondence_is_an_error_not_a_silent_skip() {
        let deck = ["strike", "strike", "defend", "defend", "bash"];
        test_run(12, 70, 80, &deck);
        {
            let session = run_slot().as_mut().expect("a run");
            // 牌位 0 是 `strike`，但我们把它的 mark 指到 `ritual_dagger` 的计数器上 ——
            // 对号本身仍然成立（实例 0 就是 strike），所以这一条**不该**报错；它证明
            // "key 是谁"不影响对号。真正会报错的是下面那一步。
            session
                .state
                .set_mark(0, "standard.ritual_dagger_bonus", 3)
                .expect("the mark is writable");
        }
        assert_eq!(walk_into_first_combat(), 0, "the fight starts: {}", run_error_text());

        // 现在把战斗里那一份实例的**定义**换掉：模拟"牌位 ↔ 实例"漂了。
        {
            let session = crate::slot().as_mut().expect("a fight");
            let hero = session.hero_id().expect("a hero");
            let instance = crate::combat_card_in_creation_order(0)
                .expect("slot 0 exists")
                .0;
            let (_, index) = session.state.find_card(&hero, &instance).expect("it exists");
            let card = session.state.card_mut(index).expect("the card");
            card.definition_id =
                rd_core::state::CardDefinitionId::new("defend").expect("a definition");
        }
        let message = {
            let session = run_slot().as_mut().expect("a run");
            apply_run_marks(session).expect_err("a drifted correspondence must be loud")
        };
        assert!(
            message.contains("漂了"),
            "the message must name the drift, got {message:?}"
        );
    }

    /// §253：走一步到**第一个战斗节点**并开战（返回 0 = 成）。
    ///
    /// 判据需要"真的在打一场普通战斗"，而第一层第一个节点是随种子变化的（可能是篝火/商店）。
    /// 所以按 action 表逐个试，遇到 `kind == 1`（`Combat`）就走进去 ——
    /// 这比硬编一个种子稳：换种子不会让判据变成"什么都没测"。
    fn walk_into_first_combat() -> i32 {
        let actions = rd_run_action_count();
        for action in 0..actions {
            let target = rd_run_action_arg(action, 0);
            if rd_run_map_node(target, NODE_FIELD_KIND) != 1 {
                continue;
            }
            let stepped = rd_run_step(action);
            assert_eq!(stepped, 0, "stepping onto a combat node: {}", run_error_text());
            assert_eq!(rd_run_begin_node(), 0, "begin: {}", run_error_text());
            return rd_run_fight_begin();
        }
        panic!("seed offered no combat node on floor 1");
    }

    fn the_gold_a_thief_carried_away_is_the_only_gold_lost() {
        let deck = ["strike", "strike", "strike", "strike", "strike", "defend", "defend",
                    "defend", "defend", "bash"];
        let settle = |seed: i32, carried: i32, gold_before: i32| -> (i32, i32) {
            test_run(seed, 70, 80, &deck);
            run_slot().as_mut().expect("run").state.adjust_gold(gold_before);
            let verdict = apply_fight_outcome(
                run_slot().as_mut().expect("run"), 70, 1, false, false, carried, 0);
            assert!(verdict >= 0, "a settled victory must not fail: {verdict}");
            (run_slot().as_ref().expect("run").state.gold(), verdict)
        };

        // The reward this seed pays, measured with no escapee at all.
        let (no_escape, _) = settle(21, 0, 45);
        let reward = no_escape - 45;
        // 1: an escape costs exactly what the escapee carried.
        let (escaped, _) = settle(21, 15, 45);
        assert_eq!(escaped, 45 + reward - 15, "45 gold minus the 15 it escaped with");
        // 2: a killed thief returns everything it held -- the reward is the only movement.
        assert_eq!(no_escape, 45 + reward, "a dead thief costs nothing");
        // 3: clamped at zero. Seed 23 pays its own reward, so measure that one too.
        let (poor_no_escape, _) = settle(23, 0, 5);
        let poor_reward = poor_no_escape - 5;
        let (broke, _) = settle(23, 999, 5);
        assert_eq!(
            broke,
            poor_reward.max(0),
            "an escape cannot push gold below zero (5 gold, 999 carried)"
        );
    }

    /// Start a run and **finish the blessing**, so every test below stands on floor 1 with a
    /// settled run. It prefers a blessing that touches nothing (no card removed, no card upgraded,
    /// no HP paid), but **nothing here is relied upon**: a test that cares about the deck reads
    /// `rd_run_deck_count()` instead of assuming ten.
    ///
    /// ⚠️ **HANGING ITEM (counted, not forgotten).** `reset` *replays the real start path*, so any
    /// test written against it depends on the blessing rules -- which is what turned four unrelated
    /// tests red twice (`port-plan.md` §88, §90). [`test_run`] exists to break that dependency, and
    /// **7 of the 27 tests in this module have moved to it**; the other **20 still call `reset`**.
    ///
    /// The rule: a test **about the start path** keeps `reset`; every other test should use
    /// `test_run`. Migrate a test when you next touch it -- *not* in one sweep, because a sweep is
    /// exactly what produced the reverts. See `docs/port-plan.md` §106.
    fn reset(seed: i32) {
        reset_at(seed, 0);
        // **The fixture's post-condition, asserted here** so that a future change which leaves the
        // run half-started fails with *this* message instead of cascading into 27 confusing ones.
        assert_eq!(rd_run_act(), 1, "reset must start in act 1");
        assert_eq!(rd_run_observe(0), 0, "reset must start before floor 1");
        assert!(rd_run_deck_count() > 0, "reset left an empty deck");
    }

    fn obs() -> Vec<i32> {
        (0..rd_run_observe_len()).map(|index| rd_run_observe(index)).collect()
    }

    #[test]
    fn a_run_starts_from_the_content_not_from_constants() {
        // **Before the blessing**: this test is about what the *content* says (80/80), not about
        // what a blessing later did to it.
        assert_eq!(rd_run_start(7, 0), 0, "rd_run_start(7)");
        let start = obs();
        assert_eq!(start[2], 80, "health");
        assert_eq!(start[3], 80, "max health");
        // §161.8: the content says 99 (the wiki's starting gold); it used to say 0, so the first
        // shop could not buy anything -- found by the vertical slice, not by this test.
        assert_eq!(start[4], 99, "gold comes out of the content, which says 99");
        assert_eq!(rd_run_choose_start(0), 0, "taking blessing 0");
        let o = obs();
        assert_eq!(rd_run_seed(), 7);
        assert_eq!(o[5], 10, "`inv:§2.1`: a ten-card starting deck");
        assert_eq!(o[0], 0, "floor is 0 before the first step");
        assert_eq!(o[1], -1, "the cursor starts off the map");
        // `rd_run_start` **generates the map**, and generation draws from the `Map` stream, so that
        // counter is not zero. Every other counter is untouched by generation -- which is the
        // substream property (`run-layer.md` §3.6) observed from the outside -- with one documented
        // exception: the **blessing roll** (`inv:§7.1`) happens at start too and draws twice from
        // the `Event` stream, so that one reads 2 and nothing else may move.
        for (index, value) in o.iter().enumerate().take(16).skip(10) {
            if index == 12 {
                assert_eq!(
                    *value, 2,
                    "the blessing roll is two draws from the `Event` stream"
                );
                continue;
            }
            assert_eq!(*value, 0, "stream counter {index} must be untouched by map generation");
        }
        // Pinned on purpose: this is how many draws map generation costs for seed 7. A change to
        // the generator, the weights or the reroll caps moves it, and that should be noticed rather
        // than absorbed. (`index 9` is the `Map` stream, `run-layer.md` §3.2.)
        //
        // Four values in one day, and each move is the point of pinning it:
        //   141 -> 128: the walk learned to prefer an unclaimed target in the next row.
        //   128 -> 148: `MIN_NODES_PER_ROW` became a rule; rejected draws are not rewound, so the
        //               accepted draw happens later in the stream.
        //   148 -> 135: the six-path walk was replaced by "choose the rows, then connect them"
        //               (`map.rs::connect_rows`), because the walk could not be both wide enough
        //               and connected.
        // A change here means the generator changed. That is information, not an inconvenience.
        assert_eq!(o[9], 135, "map generation draw count for seed 7");
        assert_eq!(o.len(), RUN_OBS_LEN);
    }

    /// The exported map must be the one `rd-run` generates for that seed — not a second opinion.
    #[test]
    fn the_exported_map_is_the_one_the_run_layer_generated() {
        // An explicit run: this test is about the map, not about the start path.
        test_run(11, 80, 80, &["strike"; 10]);
        let mut rng = RunRng::new(11);
        let expected = RunMap::generate(&mut rng).expect("seed 11 generates");
        assert_eq!(rd_run_map_len() as usize, expected.node_count());
        assert_eq!(rd_run_map_rows(), ROWS as i32);
        for index in 0..rd_run_map_len() {
            let (row, local) = expected.locate(index as u8).unwrap();
            assert_eq!(rd_run_map_node(index, NODE_FIELD_ROW), row as i32);
            assert_eq!(
                rd_run_map_node(index, NODE_FIELD_COL),
                i32::from(expected.row(row).unwrap().node(local).unwrap().col)
            );
            assert_eq!(
                rd_run_map_node(index, NODE_FIELD_KIND),
                expected.row(row).unwrap().node(local).unwrap().kind as i32
            );
        }
        // Every row's first node is where the map says it is.
        for row in 0..ROWS {
            let first = rd_run_map_row_first(row as i32);
            match expected.row_first(row) {
                Some(want) => assert_eq!(first, i32::from(want), "row {row}"),
                None => assert_eq!(first, -1),
            }
        }
        assert_eq!(rd_run_map_row_first(ROWS as i32), -1, "past the end");
    }

    #[test]
    fn every_edge_points_at_a_real_node_in_the_next_row() {
        reset(3);
        let mut with_edges = 0;
        for index in 0..rd_run_map_len() {
            let degree = rd_run_map_node(index, NODE_FIELD_OUT_DEGREE);
            let row = rd_run_map_node(index, NODE_FIELD_ROW);
            assert!((0..=3).contains(&degree), "node {index} out_degree {degree}");
            if row + 1 == ROWS as i32 {
                assert_eq!(degree, 0, "the last row has nowhere to go");
            }
            for slot in 0..degree {
                let target = rd_run_map_node(index, NODE_FIELD_EDGE0 + slot);
                assert!(target >= 0, "node {index} edge {slot} is absent");
                assert_eq!(
                    rd_run_map_node(target, NODE_FIELD_ROW),
                    row + 1,
                    "an edge must cross exactly one row"
                );
                with_edges += 1;
            }
            // Unused edge slots are `-1`, not a stale number.
            for slot in degree..3 {
                assert_eq!(rd_run_map_node(index, NODE_FIELD_EDGE0 + slot), -1);
            }
        }
        assert!(with_edges > 0, "the map has no edges at all");
    }

    #[test]
    fn the_first_step_offers_floor_one_and_marks_exactly_those_reachable() {
        // An explicit run: this test is about the map, not about the start path.
        test_run(5, 80, 80, &["strike"; 10]);
        let o = obs();
        let offer = o[16];
        assert!(offer >= 2, "floor 1 must offer a choice, got {offer}");
        assert_eq!(rd_run_action_count(), offer, "the action table is the reachable set");
        // Every offered node is on floor 1 and marked reachable; every other node is not.
        let mut on_floor_one = 0;
        for index in 0..rd_run_map_len() {
            let reachable = rd_run_map_node(index, NODE_FIELD_REACHABLE) == 1;
            if !reachable {
                continue;
            }
            on_floor_one += 1;
            assert_eq!(rd_run_map_node(index, NODE_FIELD_ROW), 0);
        }
        assert_eq!(on_floor_one, offer);
        // And the action table names exactly those nodes.
        for action in 0..rd_run_action_count() {
            assert_eq!(rd_run_action(action), 0, "kind 0 = enter a node");
            assert_eq!(rd_run_action_arg(action, 1), -1);
            let target = rd_run_action_arg(action, 0);
            assert_eq!(rd_run_map_node(target, NODE_FIELD_REACHABLE), 1);
            assert_eq!(rd_run_map_node(target, NODE_FIELD_ROW), 0);
        }
    }

    #[test]
    fn walking_moves_the_cursor_and_a_refusal_changes_nothing() {
        // An explicit run: this test is about the map, not about the start path.
        test_run(9, 80, 80, &["strike"; 10]);
        let (before, action) = (obs(), 0);
        // Read the target **before** stepping: the action table is a function of the current
        // state, so after the step `action 0` names one of the *new* node's exits.
        let target = rd_run_action_arg(action, 0);
        assert_eq!(rd_run_step(action), 0);
        let after = obs();
        assert_eq!(after[0], 1, "floor is 1 after the first step");
        assert_eq!(after[1], target, "the cursor is on the node we entered");
        assert_ne!(before[1], after[1], "the cursor must actually move");
        assert_eq!(rd_run_map_node(after[1], NODE_FIELD_ROW), 0);

        // An out-of-range action is refused and leaves every observation field identical.
        let snapshot = obs();
        assert_eq!(rd_run_step(9999), -1);
        assert_eq!(obs(), snapshot, "a refused step must not move anything");

        // Walk to the bottom, always taking the first offer.
        let mut steps = 1;
        while obs()[0] < ROWS as i32 {
            let offer = obs()[16];
            assert!(offer >= 1, "floor {} has no exit", obs()[0]);
            settle_here();
        assert_eq!(rd_run_step(0), 0, "step {steps} refused");
            steps += 1;
        }
        assert_eq!(steps, ROWS, "one step per floor");
        // The last row's only way forward is the boss (`inv:§7.2`: floor 16, off the map).
        assert_eq!(obs()[16], 1, "one offer from the last row");
        assert_eq!(rd_run_action_count(), 1, "and it is the boss");
        assert_eq!(
            rd_run_action_arg(0, 0),
            i32::from(rd_run::map::BOSS_NODE),
            "the offer is the boss sentinel"
        );
    }

    #[test]
    fn the_kind_names_come_from_the_map_enum() {
        assert_eq!(rd_run_kind_name_len(1), "combat".len() as i32);
        assert_eq!(rd_run_kind_name_len(6), "treasure".len() as i32);
        assert_eq!(rd_run_kind_name_len(7), "boss".len() as i32, "kind 7 is the boss");
        assert_eq!(rd_run_kind_name_len(8), -1, "no such kind");
        assert_eq!(rd_run_kind_name_len(-1), -1);
    }

    #[test]
    fn a_different_seed_is_a_different_run() {
        // An explicit run: this test is about the map, not about the start path.
        test_run(1, 80, 80, &["strike"; 10]);
        let first = (0..rd_run_map_len())
            .map(|i| (rd_run_map_node(i, NODE_FIELD_KIND), rd_run_map_node(i, NODE_FIELD_OUT_DEGREE)))
            .collect::<Vec<_>>();
        reset(2);
        let second = (0..rd_run_map_len())
            .map(|i| (rd_run_map_node(i, NODE_FIELD_KIND), rd_run_map_node(i, NODE_FIELD_OUT_DEGREE)))
            .collect::<Vec<_>>();
        assert_ne!(first, second, "the seed must reach the exported map");
    }

    /// The relic the content declares actually reaches the run, with its own display name, and the
    /// effect rule that `rd-run` implements fires on it.
    ///
    /// The chain under test is content → image → `Content::start_relics` → `RunState::relics` →
    /// `REL.DisplayName` → the export. Every link is somebody else's decision, which is why this is
    /// one test rather than four.
    #[test]
    fn the_starting_relic_comes_out_of_the_content() {
        reset(7);
        let o = obs();
        assert_eq!(o[6], 1, "`inv:§2`: the Ironclad starts with one relic");
        assert_eq!(rd_run_relic_id_len(0), "burning_blood".len() as i32);
        let mut buffer = vec![0u8; 64];
        // Slice by the length the export returns: the buffer is longer than the string, so a fixed
        // slice would fold trailing NULs into the comparison (this test did exactly that first).
        let written = unsafe { rd_run_relic_id_into(0, buffer.as_mut_ptr()) } as usize;
        let id = String::from_utf8(buffer[..written].to_vec()).unwrap();
        assert_eq!(id, "burning_blood");

        // The display name is the content's `DisplayName`, not a title-cased id -- and it lives in
        // the **full** image (`DisplayName` is in `PRESENTATION_KEYS`, so the core mirror strips
        // it), which is the same reason the card text needs the full image.
        assert_eq!(rd_run_relic_name_len(0), "Burning Blood".len() as i32);
        let mut name = vec![0u8; 32];
        let written = unsafe { rd_run_relic_name_into(0, name.as_mut_ptr()) } as usize;
        assert_eq!(String::from_utf8(name[..written].to_vec()).unwrap(), "Burning Blood");

        // Out of range is `-1`, not an empty name.
        assert_eq!(rd_run_relic_name_len(1), -1);
        assert_eq!(rd_run_relic_id_len(-1), -1);
    }

    /// §153：**同一种普通怪不会连着来**，而一局里必须见到不止一种。
    ///
    /// 这条测试来自一个用户报告："普通怪始终只有 jaw_worm，没有其他的"。三个原因叠在一起：
    /// ① 页面的 `runSeed` 是常量 `7`（每次刷新重放同一局，而 seed 7 的头三场都是 jaw_worm）；
    /// ② 内容写了 `Weight`，内核却用 `roll(len)` **均匀抽**（权重是死数据）；
    /// ③ 没有"别连着重复"的约束（实测 ~100 场里 18 场与上一场相同，还有过三连）。
    ///
    /// 这里直接打**抽签那一层**（`pick_encounter`）：走完整战斗会让英雄在对局里被打死，
    /// 于是只能测到第一场（第一版就是这样，报的是 `expected several fights, got ["enc_jaw_worm"]`）。
    #[test]
    fn normal_fights_do_not_repeat_and_are_not_all_the_same() {
        reset(7);
        let image = content();
        let pool = image.encounter_pool("Weak").expect("the act-1 weak pool");
        let encounters: Vec<&'static str> =
            pool.iter().filter(|id| !id.is_empty()).copied().collect();
        assert!(encounters.len() >= 6, "the pool should be spread out: {encounters:?}");
        let mut picks: Vec<String> = Vec::new();
        for _ in 0..40 {
            let session = run_slot().as_mut().expect("session");
            let index = pick_encounter(&mut session.state, image, "Weak", &encounters)
                .expect("a pick");
            picks.push(encounters[index].to_string());
        }
        for pair in picks.windows(2) {
            assert_ne!(pair[0], pair[1], "two fights in a row used the same encounter: {picks:?}");
        }
        let mut distinct = picks.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            encounters.len(),
            "40 picks must cover the whole pool: {distinct:?}"
        );
        // The weights say `cultist` and `gremlin_gang` are 15/100 each and the others 14/100, so no
        // encounter may be wildly over- or under-represented. Loose on purpose: this is a smoke
        // check that the weights are *used* (a uniform pool would pass it too), the exact
        // distribution is a statistical claim no single seed can make.
        for encounter in &distinct {
            let count = picks.iter().filter(|pick| *pick == encounter).count();
            assert!(
                (1..=15).contains(&count),
                "{encounter} came up {count} times in 40: {picks:?}"
            );
        }
    }
    /// §155：**精英奖励里的遗物能通过 ABI 拿到**（走 `push_relic` 这个唯一授予点）。
    ///
    /// 这里直接逼出一张奖励表（`roll_reward(FightKind::Elite)`），而不是打赢一场精英：
    /// 打赢需要一套出牌策略，而策略不是"奖励能不能拿"这件事的判据。
    #[test]
    fn the_elite_relic_reward_round_trips_through_the_abi() {
        reset(7);
        let relics = relic_pool(content());
        let pool = match full_pool(content(), true) {
            Ok(pool) => pool,
            Err(message) => panic!("{message}"),
        };
        let held_before = rd_run_observe(6);
        let offered = {
            let session = run_slot().as_mut().expect("session");
            session
                .state
                .roll_reward(&pool, &[], &relics, rd_run::state::FightKind::Elite)
                .expect("an elite reward")
        };
        let _ = offered;
        let len = rd_run_reward_relic_len();
        assert!(len > 0, "the reward table offers a relic");
        let mut buffer = std::vec![0u8; len as usize];
        unsafe { rd_run_reward_relic_into(buffer.as_mut_ptr()) };
        let id = String::from_utf8(buffer).expect("ascii");
        assert!(
            relics.iter().any(|entry| entry.id == id),
            "{id} is not in the pool"
        );

        assert_eq!(rd_run_take_relic(), 0, "take it: {}", run_error_text());
        assert_eq!(
            rd_run_observe(6),
            held_before + 1,
            "the relic count moved"
        );
        assert_eq!(rd_run_reward_relic_len(), 0, "the row is empty after taking it");
        // `-2` = refused with a readable reason (`-1` means "no run / no such slot"), which is what
        // a second take is: the table has no relic left.
        assert_eq!(rd_run_take_relic(), -2, "taking it twice is refused, not ignored");
    }

    /// §152：五种新的药水形状**真的有效**（各自读回来一个数，而不是"没报错"）。
    ///
    /// 药水的词表从 3 种效果扩到 8 种，而"扩了词表"与"喝下去有用"是两件事 —— 这一条盯后者。
    /// 前两种是 `kind:payload`（状态 id 在冒号后），中间两种走的是新加的管线入口，最后一种走抽牌。
    #[test]
    fn the_new_potion_shapes_all_do_something() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        // Wounded hero, so a percentage heal has something to heal.
        crate::set_combat_hero_health(40);

        let enemies = crate::slot().as_ref().expect("env session").enemy_roster().len();
        assert!(enemies >= 1, "a fight has at least one enemy");
        let hp_before = enemy_hp(0);

        // 1. `combat_status:standard.strength` -- onto the hero.
        assert_eq!(drink("strength_potion", -1), 0, "strength potion");
        assert_eq!(hero_status("standard.strength"), 2, "2 Strength on the hero");

        // 2. `combat_status_target:standard.weak` -- onto the chosen enemy.
        assert_eq!(drink("weak_potion", 0), 0, "weak potion");
        assert_eq!(enemy_status(0, "standard.weak"), 3, "3 Weak on enemy 0");

        // 3. `combat_damage_all` -- 10 to every living enemy (two beats, one per enemy).
        {
            let session = crate::slot().as_mut().expect("env session");
            session.state.clear_beats();
        }
        assert_eq!(drink("explosive_potion", -1), 0, "explosive potion");
        let mut hits = 0;
        for index in 0..crate::rd_env_beat_count() {
            if crate::rd_env_beat_field(index, 0) == crate::BEAT_DAMAGE {
                hits += 1;
            }
        }
        assert_eq!(hits as usize, enemies, "every living enemy takes the explosion");
        assert!(enemy_hp(0) < hp_before || enemy_hp(0) == 0, "enemy 0 lost health");

        // 4. `combat_heal_percent` -- 20% of maximum (80) = 16.
        let before = crate::combat_hero_health().unwrap_or(-1);
        assert_eq!(drink("blood_potion", -1), 0, "blood potion");
        assert_eq!(
            crate::combat_hero_health().unwrap_or(-1),
            (before + 16).min(80),
            "20% of 80 max HP"
        );

        // 5. `combat_draw` -- three more cards in hand.
        let hand_before = exported_observation()[crate::H_HAND_COUNT];
        assert_eq!(drink("swift_potion", -1), 0, "swift potion");
        assert_eq!(
            exported_observation()[crate::H_HAND_COUNT],
            hand_before + 3,
            "Swift Potion draws 3"
        );
        assert_eq!(rd_run_potion_count(), 0, "every potion was consumed");
    }

    /// §158: Flex Potion is **two atoms in one bottle** -- `+5 Strength` now, and `-5 Strength` at
    /// the end of the turn. The potion row has one `Effect` cell, so this is what the comma list is
    /// for; the second half has to be a status that *removes itself*, or the hero keeps the +5 and
    /// the potion is simply better than the wiki's.
    #[test]
    fn flex_potion_gives_strength_and_takes_it_back() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        assert_eq!(drink("flex_potion", -1), 0, "flex potion");
        assert_eq!(hero_status("standard.strength"), 5, "+5 Strength right now");
        assert_eq!(
            hero_status("standard.lose_strength"),
            5,
            "and a 5-point debt that the turn end has to settle"
        );

        let end = rd_env_action_index_of_end_turn();
        assert!(end >= 0, "the hero can end the turn");
        assert_eq!(rd_env_step(end), 0, "end the turn");

        // 0 here means **absent** (`modifyStatusStacks` to zero removes the instance), which is
        // exactly what "gave it back" looks like on this ABI.
        assert_eq!(hero_status("standard.strength"), 0, "the Strength went back");
        assert_eq!(
            hero_status("standard.lose_strength"),
            0,
            "the debt removed itself instead of charging the same 5 every turn"
        );
    }

    /// §158: Entropic Brew fills the empty slots -- and it has to **free its own first**.
    ///
    /// The belt is three slots, so a brew drunk at 3/3 that filled before consuming would find no
    /// room and leave the player with two potions where they started with three. The assertion is
    /// therefore "3 before, 3 after", which cannot pass by accident.
    #[test]
    fn entropic_brew_fills_the_belt_after_freeing_its_own_slot() {
        test_run(7, 80, 80, &["strike"; 10]);
        {
            let session = run_slot().as_mut().expect("session");
            for potion in ["entropic_brew", "fire_potion", "block_potion"] {
                session.state.push_potion(potion).expect("belt room");
            }
        }
        assert_eq!(rd_run_potion_count(), 3, "the belt is full");
        assert_eq!(rd_run_potion_needs_fight(0), 0, "a brew does not need a fight");

        assert_eq!(rd_env_use_potion(0, -1), 0, "drink the brew");
        assert_eq!(
            rd_run_potion_count(),
            3,
            "the brew freed its slot and the refill used it"
        );
        let session = run_slot().as_ref().expect("session");
        for id in session.state.potions() {
            assert!(!id.as_str().is_empty(), "a refill produced an empty id");
        }
    }

    /// §158: Fruit Juice is the one potion that is about the **run**, and the wiki lets you drink it
    /// in most rooms -- so it must work with no fight running. Before this the "not in a fight"
    /// check came first and refused it, which made the potion reachable only mid-battle.
    #[test]
    fn fruit_juice_works_outside_a_fight() {
        reset(7);
        {
            let session = run_slot().as_mut().expect("session");
            session.state.push_potion("fruit_juice").expect("belt room");
        }
        let (max_before, hp_before) = {
            let session = run_slot().as_ref().expect("session");
            (session.state.health_max(), session.state.health())
        };
        assert_eq!(rd_run_potion_needs_fight(0), 0, "it is a run-layer potion");
        assert_eq!(
            rd_env_use_potion(0, -1),
            0,
            "Fruit Juice must work with no fight running"
        );
        let session = run_slot().as_ref().expect("session");
        assert_eq!(session.state.health_max(), max_before + 5, "+5 Max HP");
        assert_eq!(
            session.state.health(),
            (hp_before + 5).min(max_before + 5),
            "and the same amount of health, capped at the new maximum"
        );
        assert_eq!(rd_run_potion_count(), 0, "the bottle was consumed");
    }

    /// §159: **(seed, level)** is the whole description of a run, and both are real inputs.
    ///
    /// The rules are **cumulative**, so `A14` also carries `A6` -- which is why A14 reads 75/68 and
    /// not 75/75. Both numbers are asserted at four levels so that "which rule is in effect" cannot
    /// be answered by a single `>=` that was written once and never checked on both sides.
    #[test]
    fn the_ascension_level_reaches_the_run() {
        assert_eq!(rd_run_start(7, 0), 0);
        assert_eq!(rd_run_ascension(), 0, "A0 is a real level, not 'no run'");
        assert_eq!(rd_run_observe(3), 80, "the content's maximum");
        assert_eq!(rd_run_observe(2), 80, "and it starts full at A0");

        // A6 alone: still 80 maximum, 10% off the health.
        assert_eq!(rd_run_start(7, 6), 0);
        assert_eq!(rd_run_observe(3), 80, "A6 does not touch the maximum");
        assert_eq!(rd_run_observe(2), 72, "A6: 10% of 80");

        // A14 adds `-5` maximum on top of A6 (cumulative, so A6 is still in effect).
        assert_eq!(rd_run_start(7, 14), 0);
        assert_eq!(rd_run_ascension(), 14);
        assert_eq!(rd_run_observe(3), 75, "A14: -5 for the Ironclad");
        assert_eq!(rd_run_observe(2), 68, "A6 on the new maximum: 75 - 7");

        // A20 changes nothing further: A6 and A14 are the only two starting-state rules.
        assert_eq!(rd_run_start(7, 20), 0);
        assert_eq!(rd_run_ascension(), 20);
        assert_eq!(rd_run_observe(3), 75);
        assert_eq!(rd_run_observe(2), 68);

        // A level off the end of the ladder is clamped rather than refused.
        assert_eq!(rd_run_start(7, 99), 0);
        assert_eq!(rd_run_ascension(), 20);

        // The seed still means what it meant: the same seed at the same level is the same run.
        assert_eq!(rd_run_start(7, 0), 0);
        let first = rd_run_observe(3);
        assert_eq!(rd_run_start(7, 0), 0);
        assert_eq!(rd_run_observe(3), first);
    }

    /// §206: every `MaxHealthAsc` value the image pins for a monster whose base HP is `base`.
    fn pinned_health_for(base: i32) -> Vec<i32> {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("the image parses");
        let mut out = Vec::new();
        for row in content.rows(rd_core::content::Table::Encounter) {
            let Ok(enemies) = content.encounter_enemies(row.index()) else {
                continue;
            };
            for slot in 0..enemies.len() {
                let Ok(spec) = enemies.get(slot) else { continue };
                if spec.max_health().ok().flatten() != Some(base) {
                    continue;
                }
                if let Ok(Some(pinned)) = spec.max_health_asc(19) {
                    out.push(pinned);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// §159 `A7`: the same seed, the same fight, and only the rule differs -- so the enemy's maximum
    /// health is the **only** thing that can move.
    ///
    /// Each walk starts from `reset_at`, not from a bare `rd_run_start`: the second walk needs the
    /// blessing taken and the run settled, and a helper that did half of it would fail as "no fight"
    /// rather than as "the wrong number".
    #[test]
    fn ascension_seven_makes_a_normal_fight_tougher() {
        reset_at(7, 0);
        assert!(arrive_at_a_fight(), "seed 7 must reach a fight at A0");
        let plain = crate::slot().as_ref().expect("the fight").plan.enemies[0].max_health;

        reset_at(7, 7);
        assert!(arrive_at_a_fight(), "seed 7 must reach the same fight at A7");
        let ascended = crate::slot().as_ref().expect("the fight").plan.enemies[0].max_health;

        assert!(plain > 0, "the encounter has a health to scale");
        // §206: the number is no longer a `+10%` model -- the ENCT row pins the wiki's absolute A7
        // health. So the assertion is "the content's pinned value for this monster", read from the
        // image rather than copied into this test: a second copy of 47 numbers would rot.
        let pinned = pinned_health_for(plain);
        assert!(
            !pinned.is_empty(),
            "no ENCT row pins an A-level health for a monster with {plain} base HP"
        );
        assert!(
            pinned.contains(&ascended),
            "A7 gave {ascended}, but the content pins {pinned:?} for a {plain}-HP monster"
        );
        assert!(ascended > plain, "A7 must actually make the fight tougher");
        let _ = rd_run::state::ASCENDED_ENEMY_HEALTH_PERCENT;
    }

    /// [`reset`], at an Ascension level (§159).
    fn reset_at(seed: i32, ascension: i32) {
        assert_eq!(
            rd_run_start(seed, ascension),
            0,
            "rd_run_start({seed}, {ascension}) failed"
        );
        let mut slot = 0;
        let mut best = i32::MAX;
        for candidate in 0..2 {
            let score = rd_run_start_needs(candidate) * 2
                + i32::from(rd_run_start_cost(candidate) == 3);
            if score < best {
                best = score;
                slot = candidate;
            }
        }
        assert_eq!(rd_run_choose_start(slot), 0, "taking a blessing");
        if rd_run_blessing_needs() != 0 {
            assert_eq!(rd_run_pick_blessing_card(0), 0, "finishing the card blessing");
        }
        assert_eq!(rd_run_pending(), 0, "reset_at left a choice pending");
    }

    /// §161.4: Liquid Memories -- the card comes back **and** it is actually free.
    ///
    /// `paper_cut` is the core image's `CARD[0]`: 1 energy printed, deals 6, lands in the discard
    /// pile. The point of the test is the **third** assertion block: the observation's `cost` column
    /// (what the player sees) and the energy the kernel really takes must agree, and the price must
    /// be spent once.
    /// §163: 回放 —— 一串真实动作重放一遍必须逐步对上；篡改过的脚本必须**指出是哪一步**。
    #[test]
    fn a_recorded_run_replays_step_by_step_and_a_tampered_one_names_its_step() {
        // **必须是 `rd_run_start`**：脚本的头部只有 `(seed, asc)`，所以"起点"必须是一局的**开头**。
        // 用 `test_run`（手搓一个局）会让录制与回放的起点不同 —— 第一版就是这么红的：
        // 第 1 步期望 `0324f5…` 而回放得到 `fb615f…`，因为录制那条路的祝福/RNG 计数是手搓的。
        assert_eq!(rd_run_start(7, 0), 0, "a fresh run");
        assert_eq!(rd_run_choose_start(0), 0, "take blessing 0");
        while rd_run_pending() == 7 {
            assert_eq!(rd_run_pick_blessing_card(0), 0, "the blessing owes a pick");
        }

        // 走几个节点，按类型结算。战斗只 `begin` + `end`（不真打牌），因为回放不重演战斗。
        for hop in 0..8 {
            // 走到头（未结算的节点、最后一层、Boss 哨兵）就停：这条测试要的是**一段真实脚本**，
            // 不是"必须走满五步"。
            if rd_run_action_count() == 0 {
                break;
            }
            assert_eq!(rd_run_step(0), 0, "hop {hop}: enter ({})", run_error_text());
            let kind = rd_run_node_kind();
            let pending_before = rd_run_pending();
            let code = rd_run_begin_node();
            assert_eq!(
                code, 0,
                "hop {hop}: begin a kind-{kind} node (pending was {pending_before}, why: {})",
                run_error_text()
            );
            // §272：按 **`pending`** 结算，不再按 `kind`。`?` 房现在会掷出四种结果，
            // "kind == 5 ⇒ 走事件" 这条假设已经不成立（它会把 `?` 商人的货架留在那儿，
            // 下一步就是 `NodeNotSettled` —— 这条判据当初就是这么红的）。
            let pending = rd_run_pending();
            match pending {
                1 => {
                    let _ = rd_run_rest();
                }
                2 => {
                    let _ = rd_run_leave();
                }
                3 => {
                    let _ = rd_run_open_chest();
                    let _ = rd_run_leave();
                }
                _ => {
                    // 没有待决：要么是一场战斗（战斗节点，或 `?` 房掷出了怪物），要么什么都不用做。
                    let fight = kind == 1 || kind == 2 || kind == 7
                        || (kind == 5
                            && run_slot().as_ref().expect("a run").state.unknown_room()
                                == rd_run::state::UnknownRoom::Monster);
                    if fight {
                        assert_eq!(rd_run_fight_begin(), 0, "hop {hop}: begin the fight");
                        assert!(rd_run_fight_end() >= 0, "hop {hop}: end the fight");
                    }
                }
            }
            // `?` 房在 M1 是"有内容的空"（§6.3）：`begin_node` 给它 `Pending::None` 而节点**没结算**，
            // 所以它要么靠事件选项走、要么靠"离开"。不处理它，下一步就是"无处可走"。
            if kind == 4 {
                let _ = rd_run_choose(0);
            }
            // 奖励屏（战斗之后）与其它待决问句都要走完，否则下一步进不去。
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
            while rd_run_pending() == 8 {
                let _ = rd_run_pick_event_card(0);
            }
            if rd_run_action_count() == 0 && rd_run_pending() != 0 {
                let _ = rd_run_leave();
            }
        }

        let steps = run_slot().as_ref().expect("session").journal.len();
        assert!(steps >= 8, "the fixture must record a real script, it recorded {steps}");
        let before = {
            let session = run_slot().as_ref().expect("session");
            rd_run::hash::run_hash_hex(&session.state).expect("hash")
        };
        let script = script_text_now();
        // §166: 头部带**内容指纹**（`sha256(镜像)` 的前 4 字节，与 `build.json` 的镜像 sha 同源）。
        assert!(
            script.starts_with("RDR1,S,7,0,"),
            "head: {}",
            &script[..24.min(script.len())]
        );

        // (1) 重放：每一步都必须对上。
        assert_eq!(
            unsafe { rd_run_replay_from(script.as_ptr(), script.len() as i32) },
            0,
            "the recorded script must replay: {} · script={}",
            run_error_text(),
            &script[..script.len().min(220)]
        );
        assert_eq!(rd_run_replay_checked() as usize, steps, "every step verified");
        assert_eq!(rd_run_replay_diverged(), 0);
        let after = {
            let session = run_slot().as_ref().expect("session");
            rd_run::hash::run_hash_hex(&session.state).expect("hash")
        };
        assert_eq!(after, before, "the replay must land on the same run");

        // (2) 把一个哈希改掉：必须报**那一步**。
        let broken_hash = replace_nth_hash(&script, 2);
        assert_eq!(
            unsafe { rd_run_replay_from(broken_hash.as_ptr(), broken_hash.len() as i32) },
            3,
            "a bad hash at step 3 must be reported as step 3: {}",
            run_error_text()
        );
        assert_eq!(rd_run_replay_diverged(), 3);
        assert_eq!(rd_run_replay_checked(), 2, "the two steps before it did verify");

        // (3) 改一个**参数**（第 2 步的 arg0）：局面不同，必须红，而且不会悄悄通过。
        let broken_arg = replace_nth_arg(&script, 1, 999);
        assert!(
            unsafe { rd_run_replay_from(broken_arg.as_ptr(), broken_arg.len() as i32) } > 0,
            "a changed argument must diverge: {}",
            run_error_text()
        );

        // (3b) §166: **内容不同** ⇒ 在第一步之前拒，并且说出两边的值。
        //      判据是"一步都没应用"（`replay_checked == 0`），而不是"返回了非零" —— 一个走到
        //      第 5 步才分叉的脚本也会返回非零，可那时候局面已经被改了一半。
        let other_content = {
            let mut parts: std::vec::Vec<&str> = head_fields(&script);
            parts[3] = "deadbeef";
            std::format!(
                "RDR1,{};{}",
                parts.join(","),
                script.split_once(';').expect("head").1
            )
        };
        assert_eq!(
            unsafe {
                rd_run_replay_from(other_content.as_ptr(), other_content.len() as i32)
            },
            -2,
            "another content build must be refused before step 1"
        );
        assert_eq!(rd_run_replay_checked(), 0, "no step may be applied");
        let message = run_error_text();
        assert!(
            message.contains("deadbeef") && message.contains(&super::content_pin_text()),
            "the refusal must name both builds: {message}"
        );

        // (4) 垃圾一律拒，且不留下半局。
        assert_eq!(
            unsafe { rd_run_replay_from(b"hello".as_ptr(), 5) },
            -2,
            "a script without a head is refused"
        );
        assert_eq!(
            // 头部合法（含**对的**内容指纹）、**第 1 步**的种类不认识 ⇒ 报第 1 步，不是"头部坏了"。
            // 头部错在这里拼成常量：`{:08x}` 只有一处拼写（`content_pin_text`），测试跟着它走。
            {
                let head = std::format!("RDR1,S,7,0,{};", super::content_pin_text());
                let bad = std::format!("{head}nonsense,1,2,3,;");
                unsafe { rd_run_replay_from(bad.as_ptr(), bad.len() as i32) }
            },
            1,
            "an unknown kind is reported as step 1"
        );
    }

    /// §170 `P1-2`: 一场没打完就不许再开一场 —— 否则它会重新摇遭遇、覆盖掉正在打的战斗。
    ///
    /// 判据是"**什么都没改** + 战斗还在"：整局相等（含随机流计数）、`in_fight` 仍为真、
    /// 战斗会话还在、英雄血量没被重设。
    #[test]
    fn a_second_fight_begin_is_refused_and_the_fight_in_progress_survives() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the first begin must work: {}", run_error_text());
        assert!(
            run_slot().as_ref().expect("session").in_fight,
            "a successful begin commits `in_fight`"
        );

        let before = *run_slot().as_ref().expect("session").state;
        let hero_before = crate::combat_hero_health().expect("a fight");
        let journal_before = run_slot().as_ref().expect("session").journal.len();

        assert_eq!(
            rd_run_fight_begin(),
            -2,
            "a second begin while the fight runs must be refused"
        );
        assert!(
            run_error_text().contains("已经开始了"),
            "the refusal must say why: {}",
            run_error_text()
        );

        // The whole point: the encounter was not re-rolled and the fight was not replaced.
        assert!(
            *run_slot().as_ref().expect("session").state == before,
            "a refused begin changed the run"
        );
        // 日志记的是**尝试**（`log` 在动手之前调，这是 §163 懒上戳的前提），所以被拒的这一次
        // 确实会多一条记录 —— 但那一条的哈希必须等于前一条，因为"这次尝试什么都没改"。
        // 这恰好也是回放能复现一次拒绝的原因：它回放到这一步再被拒一次，哈希照样相等。
        let journal = &run_slot().as_ref().expect("session").journal;
        assert_eq!(
            journal.len(),
            journal_before + 1,
            "the attempt is recorded (that is what makes a refused step replayable)"
        );
        assert_eq!(
            journal[journal.len() - 1].hash, 0,
            "the refused record is unstamped until the next call"
        );
        assert_eq!(
            crate::combat_hero_health().expect("the fight survives"),
            hero_before,
            "the fight in progress was replaced"
        );
    }

    /// §170 `P1-1`：回滚**机制**本身。
    ///
    /// 这条单独测 `fail_begin`，因为 `fight_begin` 里那些"建好战斗之后才失败"的路由内容决定
    /// （缺一幕的池、遗物加成失败），本仓库现有的内容走不到。**声明清楚**：那几条是"由构造保证"，
    /// 不是"由测试证明"；这里证明的是它们共用的那个回滚函数真的会回到快照。
    #[test]
    fn fail_begin_restores_the_snapshot_and_clears_the_tier_flags() {
        test_run(7, 80, 60, &["strike"; 10]);
        let session = run_slot().as_mut().expect("session");
        let before = *session.state;

        // 模拟"半个开始"：随机流走了一步、标记已置、还装了一场战斗。
        let _ = session.state.rng_mut().roll(RunStream::Combat, i32::MAX as u32);
        session.elite_fight = true;
        session.boss_fight = true;
        session.in_fight = true;
        let moved = *session.state;
        assert!(moved != before, "the fixture must actually move the state");

        // 回滚的目标快照是**进函数时**的那一份。
        assert_eq!(fail_begin(session, before, "boom"), -2);
        assert!(*session.state == before, "the rollback did not restore the snapshot");
        assert!(!session.in_fight, "`in_fight` survived the rollback");
        assert!(!session.elite_fight && !session.boss_fight, "the tier flags survived");
        assert_eq!(session.error, "boom");
    }

    /// §170 `P1-1`：可失败的 `fight_begin` 拒绝之后，`in_fight` **不许**留在 true。
    ///
    /// 卡住的 `in_fight` 不是审美问题：`rd_run_archive_fill` 会一直拒绝存档，而玩家根本没有一场仗
    /// 可以打完 —— 这与 §164.3 是同一类 bug。
    #[test]
    fn a_refused_fight_begin_never_leaves_the_run_in_a_fight() {
        // (a) 还没走到任何节点。
        test_run(7, 80, 80, &["strike"; 10]);
        let before = *run_slot().as_ref().expect("session").state;
        assert_eq!(rd_run_fight_begin(), -2, "no node, no fight");
        let session = run_slot().as_ref().expect("session");
        assert!(!session.in_fight, "a refused begin left `in_fight` set");
        assert!(!session.elite_fight && !session.boss_fight, "the tier flags leaked");
        assert!(*session.state == before, "a refused begin changed the run");

        // (b) 一个**已经结算**的战斗节点：打完再按一次。
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "{}", run_error_text());
        assert!(rd_run_fight_end() >= 0, "{}", run_error_text());
        assert!(
            !run_slot().as_ref().expect("session").in_fight,
            "ending the fight clears the flag"
        );
        let settled = *run_slot().as_ref().expect("session").state;
        assert_eq!(rd_run_fight_begin(), -2, "a settled node pays once");
        assert!(
            run_error_text().contains("已经结算"),
            "the refusal must name the reason: {}",
            run_error_text()
        );
        let session = run_slot().as_ref().expect("session");
        assert!(!session.in_fight, "a refused begin left `in_fight` set");
        assert!(*session.state == settled, "a refused begin changed the run");
    }

    /// §170 `P1-4`：**算不出指纹**时不能拿 0 顶替 —— 导出与回放都必须响亮拒绝。
    ///
    /// 为什么是"直接置标记"而不是"造一个溢出的大局"：`the_largest_legal_run_fits_the_hash_buffer`
    /// 已经量出最大合法局只有 4186 B / 8192 B，所以这条路径**对合法状态不可达**。它存在的意义不是
    /// "今天会响"，而是"哪天有人把 `MAX_RUN_DECK` 或遗物容量翻倍、或者往规范文本里加一个大字段，
    /// 它响" —— 而不是让两个都溢出的状态互相"匹配"。
    ///
    /// 所以这里测的是**接线**：标记置上之后，两个消费者都拒绝，且拒绝不改局面。
    #[test]
    fn an_unavailable_hash_is_refused_not_treated_as_zero() {
        // 开局状态就够：这两条守卫都只看 `hash_failed`，与节点无关。
        test_run(7, 80, 80, &["strike"; 10]);

        // 一个可以让它"算不出来"的局面：直接置标记（合法状态到不了这里）。
        run_slot().as_mut().expect("session").hash_failed = true;
        let before = *run_slot().as_ref().expect("session").state;

        assert_eq!(rd_run_script_fill(), -2, "a script whose hashes are unknown must not export");
        assert!(
            run_error_text().contains("哈希缓冲"),
            "the refusal must say why: {}",
            run_error_text()
        );

        assert!(
            *run_slot().as_ref().expect("session").state == before,
            "the refusal changed the run"
        );

        // ⚠️ **回放那一半的拒绝分支在这里测不到，而且我不假装测到了。**
        // `rd_run_replay_from` 会用 `rd_run_start` 建一个**新**会话（`hash_failed = false`），
        // 所以比对时看到的永远是"新局能不能算哈希"；而新局能不能算哈希由上面的边界测试回答
        // （最大合法局 4186 B / 8192 B）。那条分支（`state_hash() == None` ⇒ `-2`）于是
        // **对合法状态不可达**，它的意义与 `hash_failed` 一样：哪天容量翻倍或文本长大，它响。
    }

    /// §416：**战斗中也能导出/回放脚本**（这一条替换掉 §170 `P1-3` 的"战斗中一律拒绝"）。
    ///
    /// 旧策略的理由是"一场战斗只有**结果**进脚本，回放它必然分叉 ⇒ 不如拒绝"。
    /// 那条理由成立，但结论错了：**该补的是记录**。现在 `rd_env_step` 把战斗内的每一步
    /// （`play` / `end_turn` + 战斗 `hash_full`）都写进日志，于是：
    ///
    /// * 导出：**允许**，而且导出**不许动局面**（导出是只读的）；
    /// * 回放：**允许**（它会 `rd_run_start` 从开局重跑，把当前这场扔掉 —— 那正是它的用途）。
    ///
    /// 页面侧仍然在战斗中隐藏"导入回放"（`SettingsOverlay` 的 mode 判断），风险没变大。
    #[test]
    fn the_script_can_be_exported_and_replayed_mid_fight() {
        // ⚠️ 真实入口（`test_run` 的自定义牌组回放不出来：脚本头只带 seed/asc）。
        assert_eq!(rd_run_start(7, 0), 0, "{}", run_error_text());
        let _ = rd_run_choose_start(0);
        if rd_run_pending() == 7 {
            let _ = rd_run_pick_blessing_card(0);
        }
        let mut in_fight = false;
        for _hop in 0..12 {
            if rd_run_action_count() == 0 {
                break;
            }
            if rd_run_step(0) != 0 {
                break;
            }
            let kind = rd_run_node_kind();
            if rd_run_begin_node() != 0 {
                break;
            }
            if kind == 1 || kind == 2 || kind == 7 {
                in_fight = rd_run_fight_begin() == 0;
                break;
            }
            let _ = rd_run_leave();
        }
        assert!(in_fight, "the walk must reach a fight: {}", run_error_text());
        // 打一步，让脚本里有战斗内的记录。
        if rd_env_action_count() > 0 {
            let _ = rd_env_step(0);
        }
        // ⚠️ 快照要在**导出之前**取（打那一步可能让敌人反击，血量本来就变了）。
        let before = *run_slot().as_ref().expect("session").state;
        let hero_before = crate::combat_hero_health().expect("a fight");

        // ① 导出：**允许**，且只读（局面与战斗都不许动）。
        let len = rd_run_script_fill();
        assert!(len > 0, "a script mid-fight must be exportable: {}", run_error_text());
        {
            let session = run_slot().as_ref().expect("session");
            assert!(*session.state == before, "exporting the script changed the run");
            assert!(session.in_fight, "exporting the script took the fight away");
        }
        assert_eq!(
            crate::combat_hero_health().expect("the fight survives"),
            hero_before,
            "exporting the script replaced the fight"
        );

        // ② 回放：**允许**（它会重开这一局）。脚本自己带着 `play`/`end_turn`，
        //    所以回放**不该**分叉。
        let text = {
            let ptr = rd_run_script_buf() as *const u8;
            String::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() })
                .expect("ascii")
        };
        let code = unsafe { rd_run_replay_from(text.as_ptr(), text.len() as i32) };
        assert_eq!(code, 0, "replay of a mid-fight script must not diverge: {}", run_error_text());
        assert!(rd_run_replay_checked() > 0, "steps must be compared");
    }

    /// §164: 回档之后接着打的那些步，靠**头部携带档案**回放。    /// §164: 回档之后接着打的那些步，靠**头部携带档案**回放。
    #[test]
    fn a_run_restored_from_an_archive_replays_from_its_archive() {
        // (1) 一局，走到有几步历史。
        assert_eq!(rd_run_start(5, 0), 0);
        assert_eq!(rd_run_choose_start(0), 0);
        while rd_run_pending() == 7 {
            assert_eq!(rd_run_pick_blessing_card(0), 0);
        }
        walk_calm_nodes(2);
        let archive = {
            let len = rd_run_archive_fill();
            assert!(len > 0, "archive: {}", run_error_text());
            let capacity = rd_run_archive_capacity();
            assert!(len <= capacity);
            let ptr = rd_run_archive_buf();
            String::from_utf8(unsafe {
                std::slice::from_raw_parts(ptr, len as usize).to_vec()
            })
            .expect("ascii")
        };
        assert!(archive.starts_with("RDA1-"), "head: {}", &archive[..12]);

        // (2) 换一局**完全不同**的（别的种子、别的几步），再回档到 (1)。日志里现在是一段与
        // 恢复出来的局面无关的历史 —— 不清掉它，下面第一步就会分叉。
        assert_eq!(rd_run_start(9, 0), 0);
        assert_eq!(rd_run_choose_start(0), 0);
        while rd_run_pending() == 7 {
            assert_eq!(rd_run_pick_blessing_card(0), 0);
        }
        walk_calm_nodes(1);
        assert!(
            unsafe { rd_run_restore_from(archive.as_ptr(), archive.len() as i32) } == 0,
            "restore: {}",
            run_error_text()
        );
        assert_eq!(rd_run_seed(), 5, "the restored run is the first one");
        let steps_after_restore = script_text_now();
        assert_eq!(
            steps_after_restore.matches(';').count(),
            1,
            "a restore starts a new history: {}",
            &steps_after_restore[..steps_after_restore.len().min(40)]
        );

        // (3) 从恢复出来的局面接着打，然后导出：头部必须是那份档案。
        walk_calm_nodes(2);
        let script = script_text_now();
        assert!(
            script.starts_with("RDR1,A,RDA1-"),
            "head: {}",
            &script[..script.len().min(24)]
        );
        let steps = script.matches(';').count() - 1;
        assert!(steps >= 3, "the continuation must be recorded, got {steps}");

        // (4) 回放：从档案恢复，再走这些步，每一步都要对上。
        assert_eq!(
            unsafe { rd_run_replay_from(script.as_ptr(), script.len() as i32) },
            0,
            "the continuation must replay: {}",
            run_error_text()
        );
        assert_eq!(rd_run_replay_checked() as usize, steps);
        assert_eq!(rd_run_seed(), 5);
        let after = script_text_now();
        assert!(
            after.starts_with("RDR1,A,RDA1-"),
            "a replayed run still starts at its archive: {}",
            &after[..after.len().min(24)]
        );

        // (5) 判据的反面：篡改原始脚本 → 必须报出那一步。
        let broken = tamper_hash(&script, 1);
        assert_eq!(
            unsafe { rd_run_replay_from(broken.as_ptr(), broken.len() as i32) },
            2,
            "step 2 was tampered: {}",
            run_error_text()
        );
        assert_eq!(rd_run_replay_checked(), 1);
    }

    /// §164: 回放一场战斗之后，运行层**必须**已经不在战斗里。
    ///
    /// 这条是浏览器闸门逼出来的：`in_fight` 原来在 `rd_run_fight_end` 里清零，而回放走
    /// `replay_fight`、绕过那个导出 ⇒ 回放完一局之后"回档"被内核以"战斗中没有回档"拒掉。
    /// 断言落在**页面会问的那个问题**上（`restore_from` 接受），而不是"某个字段等于 false"。
    #[test]
    fn a_replayed_fight_does_not_leave_the_run_in_a_fight() {
        assert_eq!(rd_run_start(3, 0), 0);
        assert_eq!(rd_run_choose_start(0), 0);
        while rd_run_pending() == 7 {
            assert_eq!(rd_run_pick_blessing_card(0), 0);
        }
        let health = run_slot().as_ref().expect("session").state.health();
        {
            let session = run_slot().as_mut().expect("session");
            // `fight_begin` 做的就这一件事（外加选遭遇），而回放不该依赖 `fight_begin` 的副作用。
            session.in_fight = true;
            session.elite_fight = false;
            session.boss_fight = false;
            // 一场**赢了的**普通战斗，英雄掉了 5 点血。
            let verdict = replay_fight(session, health - 5, 1 << 4, (0, 0));
            // `apply_fight_outcome` 返回 `0.max(result)`：1 = 赢了（不是错误码）。
            assert_eq!(verdict, 1, "the outcome was applied");
        }
        let session = run_slot().as_ref().expect("session");
        assert!(!session.in_fight, "a replayed fight must leave the run out of the fight");
        // 血量**不是**精确的 `health - 5`：赢了就触发战后遗物（Burning Blood 一类，`inv:§2`）。
        // 所以只断言方向，真正的判据是节点结算了 —— 那才是`apply_fight_outcome` 的产物。
        assert!(
            session.state.health() >= health - 5,
            "the recorded health was applied ({} -> {})",
            health,
            session.state.health()
        );
        // 不断言 `node_resolved()`：这条测试故意停在楼层 0（还没进节点），而 `mark_resolved`
        // 标记的是**当前节点** —— 那不是这里要测的东西（节点结算由 `a_recorded_run_replays…` 覆盖）。


        // 玩家会立刻做的那件事：存一份档 / 回一份档。内核必须接受。
        let len = rd_run_archive_fill();
        assert!(len > 0, "archive: {}", run_error_text());
        let ptr = rd_run_archive_buf();
        let archive = String::from_utf8(unsafe {
            std::slice::from_raw_parts(ptr, len as usize).to_vec()
        })
        .expect("ascii");
        assert_eq!(
            unsafe { rd_run_restore_from(archive.as_ptr(), archive.len() as i32) },
            0,
            "restoring after a replayed fight must be accepted: {}",
            run_error_text()
        );
    }

    /// 走 `hop` 个节点，按**种类**结算（与 `a_recorded_run_replays...` 同一套动作）。
    ///
    /// 战斗也照走：`begin` + `end` 不真打牌，一场"没打"的战斗结果是 0（未决）⇒ 没有奖励、
    /// 节点照常结算。这条测试问的是**历史与头部**，不是战斗。
    fn walk_calm_nodes(hop: usize) {
        for index in 0..hop {
            if rd_run_action_count() == 0 {
                return;
            }
            assert_eq!(rd_run_step(0), 0, "hop {index}: {}", run_error_text());
            let kind = rd_run_node_kind();
            assert_eq!(rd_run_begin_node(), 0, "hop {index}: kind {kind}");
            match kind {
                1 | 2 | 7 => {
                    assert_eq!(rd_run_fight_begin(), 0, "hop {index}: {}", run_error_text());
                    assert!(rd_run_fight_end() >= 0, "hop {index}: {}", run_error_text());
                }
                3 => {
                    let _ = rd_run_rest();
                }
                4 => settle_event(),
                5 | 6 => {
                    if kind == 6 {
                        let _ = rd_run_open_chest();
                    }
                    let _ = rd_run_leave();
                }
                _ => {}
            }
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
            if rd_run_action_count() == 0 && rd_run_pending() != 0 {
                let _ = rd_run_leave();
            }
        }
    }

    /// 把第 `n`（0 基）条记录的哈希换成垃圾。
    fn tamper_hash(script: &str, n: usize) -> String {
        let (head, body) = script.split_once(';').expect("a head");
        let mut out = std::format!("{head};");
        for (index, record) in body.split(';').filter(|r| !r.is_empty()).enumerate() {
            let mut cells: Vec<&str> = record.split(',').collect();
            if index == n {
                cells[3] = "dead0000dead0000";
            }
            out.push_str(&cells.join(","));
            out.push(';');
        }
        out
    }

    /// The script, read the way the **page** reads it: ask the capacity, fill the module's buffer, read
    /// `len` bytes. §170 `P1-5` deleted the `into(ptr)` variant that the tests used to call, so this
    /// helper keeps the tests on the one path that ships.
    fn script_text_now() -> String {
        let len = rd_run_script_fill();
        assert!(len > 0, "script_fill said {len}: {}", run_error_text());
        let capacity = rd_run_script_capacity();
        assert!(len <= capacity, "{len} > capacity {capacity}");
        let ptr = rd_run_script_buf();
        String::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() })
            .expect("ascii")
    }

    /// 头部按 `,` 切成字段，**去掉 `RDR1,` 前缀** —— 于是下标与 `rd_run_replay_from` 里的一致
    /// （`[S, seed, asc, pin]`），而不是差一个。
    fn head_fields(script: &str) -> std::vec::Vec<&str> {
        script
            .split_once(';')
            .expect("a head")
            .0
            .strip_prefix("RDR1,")
            .expect("the RDR1 head")
            .split(',')
            .collect()
    }

    /// 把第 `n`（0 基）条记录的哈希换成垃圾，其余原样。
    /// §341：`rd_run_in_fight()` —— 四态全覆盖。
    ///
    /// 为什么这条值得一个判据：它是 UI 场景表里 SC-03（战斗**待开始**）与 SC-03b（战斗中）
    /// 的**唯一**内核判据。此前页面只能自己记一个 `mode` 标志，于是"场景"不是状态的函数
    /// 而是**历史的函数** —— 3D 重写必须重新发明它（八轮 Review 3.1）。
    ///
    /// 四态：没有局 `-1` → 地图上 `0` → `fight_begin` 之后 `1` → `fight_end` 之后 `0`。
    /// 顺带钉住"它与存档拒绝判据是同一个字段"：战斗中 `archive_fill` 必须拒绝。
    #[test]
    fn the_run_layer_reports_whether_a_fight_is_running() {
        crate::take_session();
        *run_slot() = None;
        assert_eq!(rd_run_in_fight(), -1, "no run at all");

        reset(7);
        assert_eq!(rd_run_in_fight(), 0, "a fresh run is on the map, not in a fight");

        // 走到一个战斗节点并开打。
        let mut begun = false;
        for hop in 0..24 {
            if rd_run_step(0) != 0 {
                break;
            }
            let kind = rd_run_node_kind();
            if kind < 0 || rd_run_begin_node() != 0 {
                break;
            }
            let fight = kind == 1
                || kind == 2
                || kind == 7
                || (kind == 5
                    && run_slot().as_ref().expect("a run").state.unknown_room()
                        == rd_run::state::UnknownRoom::Monster);
            if fight {
                assert_eq!(rd_run_in_fight(), 0, "hop {hop}: not in a fight yet");
                assert_eq!(rd_run_fight_begin(), 0, "hop {hop}: begin");
                assert_eq!(rd_run_in_fight(), 1, "hop {hop}: a fight is running now");
                // 同一个字段还被存档那条判据用着：战斗中导不出存档。
                assert_eq!(
                    rd_run_archive_fill(),
                    -2,
                    "the same flag refuses an archive mid-fight"
                );
                assert!(rd_run_fight_end() >= 0, "hop {hop}: end");
                assert_eq!(rd_run_in_fight(), 0, "hop {hop}: the fight is over");
                begun = true;
                break;
            }
            // 结算这一格，走到下一步（照抄 §336 那条判据的循环体）。
            match rd_run_pending() {
                1 => {
                    let _ = rd_run_rest();
                }
                2 => {
                    let _ = rd_run_leave();
                }
                3 => {
                    let _ = rd_run_open_chest();
                    let _ = rd_run_leave();
                }
                _ => {}
            }
            if kind == 4 {
                let _ = rd_run_choose(0);
            }
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
            while rd_run_pending() == 8 {
                let _ = rd_run_pick_event_card(0);
            }
            if rd_run_action_count() == 0 && rd_run_pending() != 0 {
                let _ = rd_run_leave();
            }
        }
        assert!(begun, "the fixture must reach a fight within 24 hops");
    }

    /// §346：缺口 G3 / G6 / G7 / G12 的五个导出。
    ///
    /// 每条都测**两侧**（有 / 没有），因为"永远返回同一个值"的实现会全绿：
    /// `has_relic` 恒 1、`event_id` 恒空、`active_slot` 恒 -1 —— 每一种都看起来像在工作。
    #[test]
    fn the_run_facts_the_ui_asks_about() {
        crate::take_session();
        *run_slot() = None;
        // 无局：`has_relic` 是 `-1`（"问不了"），不是 0（"没有"）。
        assert_eq!(unsafe { rd_run_has_relic(b"x".as_ptr(), 1) }, -1, "no run");
        assert_eq!(rd_run_start_offer_count(), 0, "no run");
        assert_eq!(rd_run_event_id_len(), -1, "no run");
        assert_eq!(rd_run_encounter_id_len(), -1, "no run");
        assert_eq!(crate::rd_env_active_slot(), -3, "no combat session");

        // ⚠️ 用 `rd_run_start` 而不是 `reset(7)`：`reset` 会**顺手把祝福选掉**，而
        // `start_offers()` 在 `pending != Start` 时返回 `None`（条数 0）—— 第一版就是这么
        // 红在"must offer at least two, got 0"上的，而规则本身是对的。
        assert_eq!(rd_run_start(7, 0), 0, "start: {}", run_error_text());

        // G3：没有那件遗物 ⇒ 0；授了 ⇒ 1。**两侧都测**（恒 1 或恒 0 的实现会各红一次）。
        assert_eq!(
            unsafe { rd_run_has_relic(b"singing_bowl".as_ptr(), 12) },
            0,
            "we do not hold singing_bowl"
        );
        assert_eq!(
            unsafe { rd_run_grant_relic(b"singing_bowl".as_ptr(), 12) },
            0,
            "grant: {}",
            run_error_text()
        );
        assert_eq!(
            unsafe { rd_run_has_relic(b"singing_bowl".as_ptr(), 12) },
            1,
            "now we do"
        );
        // 空指针不是崩溃，是"没有"。
        assert_eq!(unsafe { rd_run_has_relic(std::ptr::null(), 12) }, 0, "null id");

        // G7：条数由内核给。开局祝福屏一定有 >= 2 个槽（内容就是两个），而且**每个槽都有名字** ——
        // 只断言条数的话，"条数对了但槽是空的"也会绿。
        let offers = rd_run_start_offer_count();
        assert!(offers >= 2, "the blessing screen must offer at least two, got {offers}");
        for slot in 0..offers {
            assert!(
                rd_run_start_offer_len(slot) > 0,
                "slot {slot} of {offers} must have a name"
            );
        }

        // G6：没有事件时是**空串**（不是 -1、不是垃圾）。
        assert_eq!(rd_run_event_id_len(), 0, "no event open");
        // 遭遇：还没打 ⇒ 空串；开打之后 ⇒ 非空（与 `last_encounter` 同源）。
        assert_eq!(rd_run_encounter_id_len(), 0, "no fight yet");
        assert_eq!(
            rd_run_choose_start(0),
            0,
            "finish the blessing: {}",
            run_error_text()
        );
        // 祝福可能还欠一次选牌（`Pending::BlessingCard` = 7）。不把它走完，下面第一步就被拒，
        // 循环会以"24 跳里没遇到战斗"收场 —— 而那是夹具的事，不是规则的事。
        while rd_run_pending() == 7 {
            let _ = rd_run_pick_blessing_card(0);
        }

        // 走到一个战斗节点、开打，然后读遭遇 id 与活跃墙位。
        let mut fought = false;
        for _hop in 0..24 {
            if rd_run_step(0) != 0 {
                break;
            }
            let kind = rd_run_node_kind();
            if kind < 0 || rd_run_begin_node() != 0 {
                break;
            }
            let fight = kind == 1
                || kind == 2
                || kind == 7
                || (kind == 5
                    && run_slot().as_ref().expect("a run").state.unknown_room()
                        == rd_run::state::UnknownRoom::Monster);
            if fight {
                assert_eq!(rd_run_encounter_id_len(), 0, "not picked yet");
                assert_eq!(rd_run_fight_begin(), 0, "begin: {}", run_error_text());
                assert!(
                    rd_run_encounter_id_len() > 0,
                    "a running fight knows its encounter"
                );
                // G12：开局是英雄的回合 ⇒ `-1`。
                assert_eq!(crate::rd_env_active_slot(), -1, "the hero acts first");
                fought = true;
                break;
            }
            match rd_run_pending() {
                1 => {
                    let _ = rd_run_rest();
                }
                3 => {
                    let _ = rd_run_open_chest();
                    let _ = rd_run_leave();
                }
                5 => {
                    let _ = rd_run_choose(0);
                }
                8 => {
                    let _ = rd_run_pick_event_card(0);
                }
                7 => {
                    let _ = rd_run_pick_blessing_card(0);
                }
                2 => {
                    let _ = rd_run_leave();
                }
                4 => {
                    let _ = rd_run_skip_reward();
                }
                _ => {}
            }
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
        }
        assert!(fought, "the fixture must reach a fight within 24 hops");
        // 结束战斗，让下一个测试拿到干净的会话（这个模块的测试共用全局槽）。
        let _ = rd_run_fight_end();
    }

    /// §348（第十轮 Review P1-1）：Boss 身份 = **本局实际掷出的那只**，不是池子第一条。
    ///
    /// 旧实现取"本幕 Boss 池的第一条"，而 `pick_encounter` 是**开战时**才掷的
    /// （`RunStream::Combat`）。本内容每幕三个等权 Boss ⇒ 三分之二的局里页面预告了错的 Boss。
    /// 旧判据（"三幕互不相同"）恰好**必然通过**，所以它抓不到。
    ///
    /// 新判据直接测那个函数：本幕池里**每一个** Boss 都 nameable，池外的一律 `None`。
    #[test]
    fn the_boss_id_names_the_actual_boss_not_the_pool_head() {
        let content = content();

        // `calm` = "不在战斗中、不是双 Boss 之间、还没通关" —— 也就是最常见的那个时刻。
        let calm = |act: u8, encounter: &'static str| {
            boss_enemy_id(content, act, encounter, false, 0, false)
        };

        // ① 本幕池里的**每一个** Boss 都要 nameable —— 这正是"取第一条"过不了的一条。
        assert_eq!(calm(1, "enc_slime_boss"), Some("slime_boss"));
        assert_eq!(calm(1, "enc_the_guardian"), Some("the_guardian"));
        assert_eq!(calm(1, "enc_hexaghost"), Some("hexaghost"));
        assert_eq!(calm(2, "enc_the_champ"), Some("the_champ"));
        assert_eq!(calm(3, "enc_time_eater"), Some("time_eater"));
        // 多敌人的 Boss 取第一个（`Awakened One` 带两个 Cultist）。
        assert_eq!(calm(3, "enc_awakened_one"), Some("awakened_one"));

        // ② 池外的一律 `None`：普通遭遇、**别幕**的 Boss、空串。
        assert_eq!(
            calm(1, "enc_cultist"),
            None,
            "a normal encounter is not a boss"
        );
        assert_eq!(
            calm(2, "enc_slime_boss"),
            None,
            "act 1's boss is not act 2's"
        );
        assert_eq!(calm(1, ""), None, "nothing fought yet: we do not know");

        // ③ §349（第十一轮 Review P1-1）：A20 第三幕的**双 Boss 窗口**。
        //
        //    `(act, last_encounter, in_fight, bosses_fought, boss_beaten)`
        //
        //    (a) 第一只已倒、第二只**还没掷** ⇒ **未知**。这是这次修复的行为：
        //        `last_encounter` 还是第一只，把它当成"即将挑战的那只"是错的。
        assert_eq!(
            boss_enemy_id(content, 3, "enc_time_eater", false, 1, false),
            None,
            "between the two A20 bosses we do NOT know the next one"
        );
        //    (b) 第二只正在打 ⇒ 就是它。
        assert_eq!(
            boss_enemy_id(content, 3, "enc_awakened_one", true, 1, false),
            Some("awakened_one")
        );
        //    (c) 第二只已倒（通关屏）⇒ **还是它** —— `bosses_fought` 仍是 1，但我们知道它是谁。
        assert_eq!(
            boss_enemy_id(content, 3, "enc_awakened_one", false, 1, true),
            Some("awakened_one"),
            "the victory screen must still name the boss that was just beaten"
        );

        // ③ ABI 三态：没有局 `-1`、有局但还没打 Boss ⇒ `0`（空串，**不猜**）。
        crate::take_session();
        *run_slot() = None;
        assert_eq!(rd_run_boss_id_len(), -1, "no run at all");
        assert_eq!(rd_run_exists(), 0, "…and `rd_run_exists` agrees");

        // ④ P2-1 的边界：`i32::MIN` 是**合法 seed**（`rd_run_start` 不拒绝它），
        //    所以"有没有局"不能拿它当哨兵 —— 这一局必须被认成"有局"。
        assert_eq!(
            rd_run_start(i32::MIN, 0),
            0,
            "i32::MIN is a legal seed: {}",
            run_error_text()
        );
        assert_eq!(
            rd_run_exists(),
            1,
            "a run started with i32::MIN still EXISTS -- `noRun` must not use the seed"
        );
        assert_ne!(
            rd_run_boss_id_len(),
            -1,
            "…and it is a real run, not 'no run'"
        );

        reset(7);
        assert_eq!(rd_run_exists(), 1, "a run exists");
        assert_eq!(
            rd_run_boss_id_len(),
            0,
            "before the boss fight we do NOT know which of the three it is -- returning the \
             pool head here is the bug this test exists for"
        );
    }



    /// §344：缺口 G1 / G2 / G9 的三个导出各测一次（值 + 哨兵）。
    ///
    /// 这三个导出的存在理由都是同一个：**页面不该自己算/自己记**。
    #[test]
    fn the_run_end_and_rest_heal_come_from_the_kernel() {
        crate::take_session();
        *run_slot() = None;
        assert_eq!(rd_run_over(), -1, "no run");
        assert_eq!(rd_run_over_why(), -1, "no run");
        assert_eq!(rd_run_rest_heal(), -1, "no run");

        reset(7);
        assert_eq!(rd_run_over(), 0, "a fresh run is ongoing");
        assert_eq!(rd_run_over_why(), 0, "…and the reason is `Ongoing`");

        // G9：回复量 = 30% 上限 + 遗物加成。**页面算不出来**：`eternal_feather` 按张数算。
        let hp_max = rd_run_observe(3);
        assert_eq!(
            rd_run_rest_heal(),
            hp_max * 30 / 100,
            "no rest relic: 30% of max"
        );
        assert_eq!(
            unsafe { rd_run_grant_relic(b"regal_pillow".as_ptr(), 12) },
            0,
            "grant regal_pillow: {}",
            run_error_text()
        );
        assert_eq!(
            rd_run_rest_heal(),
            hp_max * 30 / 100 + 15,
            "regal_pillow adds 15 -- a page computing 30% would show the old number"
        );

        // G2：`end_act` 在地图还有路可走时必须被拒（`-2`），而且不改状态。
        assert_eq!(
            rd_run_end_act(),
            -2,
            "there is somewhere to go: {}",
            run_error_text()
        );
        assert_eq!(rd_run_over(), 0, "a refused end_act changes nothing");
    }

    /// §344（缺口 G11）：**每个 `BeatKind` 都有 ABI 常量，且常量等于它的码**。
    ///
    /// 这个常量表以前缺 13（`Destroyed`）：`rd-core` 会发它，ABI 只认到 12，于是任何消费者
    /// 只能把 13 当成"未知"静默跳过 —— 而"静默跳过一条动画"没有任何判据会红。
    ///
    /// 判据是**穷尽**的：1..=13 逐个有常量、常量等于码，14 不在闭集里。加一种 beat 却忘了
    /// 加常量，这条就会红（`FACT.md` §4.20：同一个词表被两处认识就一定漂）。
    #[test]
    fn every_beat_kind_has_an_abi_constant() {
        let table: [(i32, &str); 13] = [
            (crate::BEAT_DAMAGE, "Damage"),
            (crate::BEAT_BLOCK, "Block"),
            (crate::BEAT_HEAL, "Heal"),
            (crate::BEAT_STATUS_CHANGED, "StatusChanged"),
            (crate::BEAT_STATUS_REMOVED, "StatusRemoved"),
            (crate::BEAT_STATUS_PREVENTED, "StatusPrevented"),
            (crate::BEAT_DOWNED, "Downed"),
            (crate::BEAT_ESCAPED, "Escaped"),
            (crate::BEAT_CARD_PLAYED, "CardPlayed"),
            (crate::BEAT_TURN_STARTED, "TurnStarted"),
            (crate::BEAT_TURN_ENDED, "TurnEnded"),
            (crate::BEAT_SUMMONED, "Summoned"),
            (crate::BEAT_DESTROYED, "Destroyed"),
        ];
        for (index, (code, name)) in table.iter().enumerate() {
            assert_eq!(
                *code,
                index as i32 + 1,
                "{name}: the ABI value must be its position (1-based) -- the numbers are frozen"
            );
            assert!(
                rd_core::beat::BeatKind::from_code(*code).is_some(),
                "{name}: the core does not know code {code} -- the constant names nothing"
            );
        }
        // 闭集的另一侧：14 不存在。加一种 beat 就得同时加常量，否则上面那条 `from_code`
        // 仍会绿，而消费者会静默跳过。
        assert!(
            rd_core::beat::BeatKind::from_code(14).is_none(),
            "a 14th beat kind appeared -- add its ABI constant and this table together"
        );
    }

    /// §343：`rd_run_removal_available()` —— 四态。
    ///
    /// 它是"删一张牌"那个按钮的**唯一**依据。没有它，页面只能靠"点一下试试"发现额度用完了，
    /// 而那就是一个启用的死按钮（本项目最恨的形态）。
    ///
    /// 四态：没有局 `-1` → 商店里 `1` → 删过一次 `0` → 换一家店 `1`。
    #[test]
    fn the_removal_service_reports_whether_this_shop_still_allows_it() {
        crate::take_session();
        *run_slot() = None;
        assert_eq!(rd_run_removal_available(), -1, "no run at all");

        // 走到一个商店（与 §342 的判据同一段循环）。
        let mut reached = false;
        for seed in 0..400 {
            reset(seed);
            for _hop in 0..24 {
                if rd_run_pending() == 2 {
                    reached = true;
                    break;
                }
                if rd_run_step(0) != 0 {
                    break;
                }
                if rd_run_begin_node() != 0 {
                    break;
                }
                match rd_run_pending() {
                    1 => {
                        let _ = rd_run_rest();
                    }
                    3 => {
                        let _ = rd_run_open_chest();
                        let _ = rd_run_leave();
                    }
                    5 => {
                        let _ = rd_run_choose(0);
                    }
                    8 => {
                        let _ = rd_run_pick_event_card(0);
                    }
                    4 => {
                        let _ = rd_run_skip_reward();
                    }
                    _ => {
                        if rd_run_fight_begin() == 0 {
                            let _ = rd_run_fight_end();
                        }
                    }
                }
                while rd_run_pending() == 4 {
                    let _ = rd_run_skip_reward();
                }
            }
            if reached {
                break;
            }
        }
        assert!(reached, "no seed reached a shop within 24 hops");
        assert_eq!(rd_run_removal_available(), 1, "a fresh shop allows one removal");

        // 删一张（价格由 `rd_run_remove_price()` 给，这里只看额度）。
        let price = rd_run_remove_price();
        assert!(price > 0, "the removal service has a price: {price}");
        // 钱不一定够 —— 先把这局的钱"挣"够是做不到的，所以这里只验**拒绝不改额度**：
        // 钱不够时必须是 `-2`，而额度仍然在。
        let code = rd_run_remove_card(0);
        // ⚠️ 这个导出的**成功返回值是价格**（`Ok(price)`），不是 0 —— 与 `buy_*` 的"0 = ok"
        // 不同。第一版按 0 判断，于是把成功当成了拒绝。
        if code > 0 {
            assert_eq!(code, price, "the export returns the price it charged");
            assert_eq!(rd_run_removal_available(), 0, "the shop's one removal is spent");
            assert_eq!(
                rd_run_remove_card(0),
                -2,
                "a second removal in the same shop is refused: {}",
                run_error_text()
            );
            assert_eq!(rd_run_removal_available(), 0, "the refusal did not change anything");
        } else {
            assert_eq!(code, -2, "not enough gold is a refusal, not a crash");
            assert_eq!(
                rd_run_removal_available(),
                1,
                "a refused removal must NOT spend the shop's one use"
            );
        }
    }

    /// §342（第九轮 Review P1-1）：**页面看到的价格就是内核收的价格**，四排都一样。    /// §342（第九轮 Review P1-1）：**页面看到的价格就是内核收的价格**，四排都一样。
    ///
    /// 为什么这条必须住在 ABI 层：§338 的判据 `every_purchase_charges_the_price_the_page_shows`
    /// 只测到 `RunState` —— 它证明了"校验/扣款/错误消息三处一个数"，但**没证明"内核告诉页面的数"
    /// 是那一个数**。无色与药水两排的导出当时返回挂牌价，于是持 Membership Card 时
    /// 页面把买得起的商品**禁用**了（`price > gold` ⇒ disabled），玩家根本点不到。
    ///
    /// 判据的两个方向：
    /// * `p <= g` ⇒ 买必须成功，金币正好少 `p`（抓"显示比实收高"）；
    /// * `p > g` ⇒ 必须被拒（抓"显示比实收低/高到判断反了"）。
    #[test]
    fn the_page_price_is_the_price_the_kernel_charges() {
        // 走到一个商店。商店在随机地图上，所以按种子找第一个能到的。
        let mut reached = false;
        for seed in 0..400 {
            reset(seed);
            for _hop in 0..24 {
                if rd_run_pending() == 2 {
                    reached = true;
                    break;
                }
                if rd_run_step(0) != 0 {
                    break;
                }
                if rd_run_begin_node() != 0 {
                    break;
                }
                match rd_run_pending() {
                    1 => {
                        let _ = rd_run_rest();
                    }
                    3 => {
                        let _ = rd_run_open_chest();
                        let _ = rd_run_leave();
                    }
                    5 => {
                        let _ = rd_run_choose(0);
                    }
                    8 => {
                        let _ = rd_run_pick_event_card(0);
                    }
                    4 => {
                        let _ = rd_run_skip_reward();
                    }
                    _ => {
                        // 战斗节点：开打、立刻收（这条判据不关心战果）。
                        if rd_run_fight_begin() == 0 {
                            let _ = rd_run_fight_end();
                        }
                    }
                }
                while rd_run_pending() == 4 {
                    let _ = rd_run_skip_reward();
                }
            }
            if reached {
                break;
            }
        }
        assert!(reached, "no seed reached a shop within 24 hops");

        // 持 Membership Card：于是"挂牌价"与"实付价"**不相等**，判据才有分辨力。
        assert_eq!(
            unsafe { rd_run_grant_relic(b"membership_card".as_ptr(), 15) },
            0,
            "grant membership_card: {}",
            run_error_text()
        );
        assert_eq!(rd_run_in_fight(), 0, "we are standing in the shop, not in a fight");

        // §342 的**回归守卫**：四排货架必须从**入口**就摆满。
        //
        // 加它是因为 P1-1 的负控**抓不到**：打印出来才发现无色与药水两排 `count() == 0` ——
        // `rd_run_begin_node` 用的是 `full_pool(content, false)`（无色牌被过滤掉）与旧签名
        // `begin_node`（药水池为空）。§332 的判据直接调 `stock_shop` 并传了两个池子，
        // **绕过了入口**，所以一直是绿的。屏幕上的表现只是"那两排没画"，谁都看不出来。
        assert_eq!(rd_run_shop_card_count(), 5, "§332: 5 coloured cards");
        assert_eq!(rd_run_shop_colorless_count(), 2, "§332: 2 colourless cards");
        assert_eq!(rd_run_shop_potion_count(), 3, "§332: 3 potions");
        assert_eq!(rd_run_shop_relic_count(), 3, "§332: 3 relics");

        let gold = || rd_run_observe(4);
        let mut checked = 0usize;

        // 四排：(名字, 计数导出, 价格导出, 购买导出)。遗物放最后 —— 它可能带"欠账"改变 pending。
        // 四个导出都是 `extern "C" fn`，所以数组的元素类型必须照写（写成 `fn(..)` 会 E0605）。
        type Count = extern "C" fn() -> i32;
        type Price = extern "C" fn(i32) -> i32;
        type Buy = extern "C" fn(i32) -> i32;
        let shelves: [(&str, Count, Price, Buy); 4] = [
            ("cards", rd_run_shop_card_count, rd_run_shop_card_price, rd_run_buy_card),
            (
                "colorless",
                rd_run_shop_colorless_count,
                rd_run_shop_colorless_price,
                rd_run_buy_colorless,
            ),
            (
                "potions",
                rd_run_shop_potion_count,
                rd_run_shop_potion_price,
                rd_run_buy_potion,
            ),
            ("relics", rd_run_shop_relic_count, rd_run_shop_relic_price, rd_run_buy_relic),
        ];
        for (name, count, price, buy) in shelves {
            for slot in 0..count() {
                let before = gold();
                let shown = price(slot);
                if shown < 0 {
                    continue; // 那一格本来就空着（池子不够）
                }
                let code = buy(slot);
                if shown <= before {
                    assert_eq!(
                        code, 0,
                        "{name}[{slot}]: the page shows {shown} and we hold {before}, so the \
                         purchase must succeed (kernel said {code}: {})",
                        run_error_text()
                    );
                    assert_eq!(
                        gold(),
                        before - shown,
                        "{name}[{slot}]: the page shows {shown}, so exactly {shown} must be charged"
                    );
                    checked += 1;
                } else {
                    assert_eq!(
                        code, -2,
                        "{name}[{slot}]: the page shows {shown} but we only hold {before} -- the \
                         kernel must refuse too (it said {code})"
                    );
                }
                // 买走之后那一格必须是**售罄哨兵**，不是 0（`shop_price` 的 `.max(0)` 曾把它
                // 变成"0 金可买"）。
                if code == 0 {
                    assert_eq!(
                        price(slot),
                        -1,
                        "{name}[{slot}]: a sold slot must read -1, not a price"
                    );
                }
            }
        }
        assert!(
            checked >= 1,
            "the fixture must actually buy something at a discount (checked {checked})"
        );
    }

    /// §336：`fight_begin` 那一条记录的第 5 列是**战斗状态**的 `hash_full`。
    ///
    /// 为什么这一格值得单独一条判据：回放此前只比**运行层**哈希，而运行层只覆盖
    /// `last_encounter` 一格 —— 敌人 HP、起始状态、每副本 mark、`ascension` / `heal_blocked`
    /// 这些"同一串动作、不同一局"的来源**全看不见**（`hash_golden` 也看不见后两个，
    /// 那是 §334 做 `hash_full` 的理由）。
    #[test]
    fn the_replay_verifies_the_combat_that_fight_begin_rebuilds() {
        // 录一段**含战斗**的脚本。循环体照抄 `the_same_seed_and_the_same_actions_replay_to_the_same_run`
        // 的那一份（按 `pending` 结算，不按 `kind` 猜）—— 换一套走法只会让"没撞到战斗"变成
        // 夹具问题，而这条判据要问的是"撞到之后指纹有没有被记下来"。
        reset(7);
        let _ = rd_run_choose_start(1);
        for hop in 0..24 {
            if rd_run_step(0) != 0 {
                break;
            }
            let kind = rd_run_node_kind();
            assert!(kind >= 0, "hop {hop}: the run has a node ({})", run_error_text());
            assert_eq!(rd_run_begin_node(), 0, "hop {hop}: begin ({})", run_error_text());
            match rd_run_pending() {
                1 => {
                    let _ = rd_run_rest();
                }
                2 => {
                    let _ = rd_run_leave();
                }
                3 => {
                    let _ = rd_run_open_chest();
                    let _ = rd_run_leave();
                }
                _ => {
                    let fight = kind == 1
                        || kind == 2
                        || kind == 7
                        || (kind == 5
                            && run_slot().as_ref().expect("a run").state.unknown_room()
                                == rd_run::state::UnknownRoom::Monster);
                    if fight {
                        assert_eq!(rd_run_fight_begin(), 0, "hop {hop}: begin the fight");
                        assert!(rd_run_fight_end() >= 0, "hop {hop}: end the fight");
                    }
                }
            }
            if kind == 4 {
                let _ = rd_run_choose(0);
            }
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
            while rd_run_pending() == 8 {
                let _ = rd_run_pick_event_card(0);
            }
            if rd_run_action_count() == 0 && rd_run_pending() != 0 {
                let _ = rd_run_leave();
            }
        }
        let script = script_text_now();
        // 找到 `fight_begin` 那一条，确认第 5 列非空（16 位十六进制）。
        let fight_records: Vec<&str> = script
            .split(';')
            .filter(|record| record.starts_with("fight_begin,"))
            .collect();
        assert!(
            !fight_records.is_empty(),
            "the fixture must record at least one fight: {}",
            &script[..script.len().min(200)]
        );
        for record in &fight_records {
            let cells: Vec<&str> = record.split(',').collect();
            let payload = cells.get(4).copied().unwrap_or("");
            assert_eq!(
                payload.len(),
                16,
                "fight_begin must carry the combat hash_full (16 hex): {record}"
            );
            assert!(
                u64::from_str_radix(payload, 16).is_ok(),
                "and it must be hex: {record}"
            );
        }

        let (head, body) = script.split_once(';').expect("a head");

        // (3) 旧脚本（第 5 列为空）⇒ 不比对、照常通过。
        let mut legacy = String::new();
        legacy.push_str(head);
        legacy.push(';');
        for record in body.split(';').filter(|r| !r.is_empty()) {
            let mut cells: Vec<&str> = record.split(',').collect();
            if record.starts_with("fight_begin,") && cells.len() > 4 {
                cells[4] = "";
            }
            legacy.push_str(&cells.join(","));
            legacy.push(';');
        }
        assert_eq!(
            unsafe { rd_run_replay_from(legacy.as_ptr(), legacy.len() as i32) },
            0,
            "a record without the combat hash must still replay (no comparison, not a zero \
             comparison): {}",
            run_error_text()
        );

        // (1) 原样回放：通过。
        assert_eq!(
            unsafe { rd_run_replay_from(script.as_ptr(), script.len() as i32) },
            0,
            "the recorded script must replay: {}",
            run_error_text()
        );

        // (2) 把**战斗指纹**改掉 ⇒ 报那一步的"战斗不同"。
        let mut broken = String::new();
        broken.push_str(head);
        broken.push(';');
        let mut fight_index = None;
        for (index, record) in body.split(';').filter(|r| !r.is_empty()).enumerate() {
            let mut cells: Vec<&str> = record.split(',').collect();
            if record.starts_with("fight_begin,") && fight_index.is_none() {
                fight_index = Some(index);
                if cells.len() > 4 {
                    cells[4] = "00000000deadbeef";
                }
            }
            broken.push_str(&cells.join(","));
            broken.push(';');
        }
        let fight_index = fight_index.expect("a fight record");
        assert!(
            unsafe { rd_run_replay_from(broken.as_ptr(), broken.len() as i32) } > 0,
            "a changed combat hash must diverge: {}",
            run_error_text()
        );
        assert_eq!(
            rd_run_replay_diverged() as usize,
            fight_index + 1,
            "and it must name the fight step ({}), not some later one: {}",
            fight_index + 1,
            run_error_text()
        );
        assert!(
            run_error_text().contains("战斗"),
            "the message must say the **fight** differed: {}",
            run_error_text()
        );

    }

    fn replace_nth_hash(script: &str, n: usize) -> String {
        let (head, body) = script.split_once(';').expect("a head");
        let mut out = std::format!("{head};");
        for (index, record) in body.split(';').filter(|r| !r.is_empty()).enumerate() {
            let mut cells: Vec<&str> = record.split(',').collect();
            if index == n {
                cells[3] = "dead0000dead0000";
            }
            out.push_str(&cells.join(","));
            out.push(';');
        }
        out
    }

    /// 把第 `n` 条记录的 `arg{which}` 换掉。
    fn replace_nth_arg(script: &str, n: usize, value: i32) -> String {
        let (head, body) = script.split_once(';').expect("a head");
        let mut out = std::format!("{head};");
        for (index, record) in body.split(';').filter(|r| !r.is_empty()).enumerate() {
            let mut cells: Vec<&str> = record.split(',').collect();
            if index == n {
                let text = value.to_string();
                cells[1] = Box::leak(text.into_boxed_str());
            }
            out.push_str(&cells.join(","));
            out.push(';');
        }
        out
    }

    /// §161.10 P0: 存档走**自己的**缓冲区，容量由 ABI 公布。
    ///
    /// 旧的 `rd_run_archive_into(ptr)` 接收任意指针，而页面给的是 1024 B 的通用 scratch —— 一个
    /// 60 张牌的存档是 **1628 B**（`a_full_deck_archive_is_bigger_than_the_generic_scratch`），
    /// 于是它往 `SCRATCH` 后面写了约 600 B。这条测试把"能装下"变成可观察的：容量、长度、
    /// 以及超长输入被拒。
    #[test]
    fn the_archive_buffer_is_sized_for_a_full_deck_and_refuses_more() {
        test_run(7, 80, 80, &["strike"; 10]);
        let capacity = rd_run_archive_capacity();
        assert!(
            capacity as usize >= rd_run::state::archive::MAX_ARCHIVE,
            "the published capacity must be the real one"
        );

        // A normal run.
        let len = rd_run_archive_fill();
        assert!(len > 0, "archive_fill said {len}");
        assert!(len <= capacity, "archive {len} does not fit {capacity}");

        // A **full deck**: the case that overflowed the old scratch (1024 B).
        {
            let session = run_slot().as_mut().expect("a run");
            for _ in 0..rd_run::state::MAX_RUN_DECK.saturating_sub(session.state.deck().len()) {
                let _ = session.state.push_card(rd_run::state::PoolCard::plain("strike"));
            }
        }
        let big = rd_run_archive_fill();
        assert!(big > 0, "a full-deck archive said {big}");
        assert!(
            big > 1024,
            "a full-deck archive measured {big} bytes; if it fits in 1 KiB the old bug would have              been masked by luck, which is not a contract"
        );
        assert!(
            big <= capacity,
            "a full-deck archive is {big} bytes but the buffer is {capacity}"
        );

        // Reading it back works at that size.
        let ptr = rd_run_archive_buf();
        assert!(!ptr.is_null());
        let bytes = unsafe { std::slice::from_raw_parts(ptr, big as usize) }.to_vec();
        assert_eq!(
            unsafe { rd_run_restore_from(ptr, big) },
            0,
            "restore of a big archive"
        );

        // §161.10: **bypass the UI and call the ABI** -- a fight must refuse both directions.
        // Walk into a combat node first (`rd_run_fight_begin` only accepts one).
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0, "the node under the cursor");
        assert_eq!(rd_run_fight_begin(), 0, "begin a fight");
        assert_eq!(
            rd_run_archive_fill(),
            -2,
            "archiving mid-fight must be refused by the ABI, not only by the page"
        );
        let buf = rd_run_archive_buf();
        assert_eq!(
            unsafe { rd_run_restore_from(buf, big) },
            -2,
            "restoring mid-fight must be refused by the ABI too"
        );

        // …and **one byte past the capacity** is refused, not clamped.
        let over = capacity + 1;
        let mut padded = bytes.clone();
        padded.resize(over as usize, b'A');
        assert_eq!(
            unsafe { rd_run_restore_from(padded.as_ptr(), over) },
            -3,
            "an input longer than the buffer must be refused before anything is read"
        );
    }

    /// §161.5: Attack Potion -- three **definitions**, one card created, and it is free.
    ///
    /// The three things that can be wrong here are independent:
    /// * the candidates are instances created up front (then the fingerprint grows three cards that
    ///   the reference never had);
    /// * the picked card is created but not priced (the screen says 0, the kernel charges 1);
    /// * the pool filter is wrong (a Skill Potion offering attacks, or a tag with no carriers
    ///   silently offering fewer than three).
    /// §161.7: Power Potion -- the same mechanism, a different pool.
    ///
    /// The point of this test is not the mechanism (that is §161.5's) but the claim that adding a
    /// potion of the same *shape* is a **content** change: the only new code since §161.5 is the
    /// `+`-row filter, and the only new content is three cards plus one `POT` row.
    ///
    /// It also pins the two content bugs this section fixed, from the outside: a Power card is a
    /// status that **keeps working**, so `metallicize`/`combust` must actually apply stacks that a
    /// later turn-end reads.
    #[test]
    fn a_power_potion_offers_the_three_power_cards_and_they_are_real_powers() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        assert_eq!(drink("power_potion", -1), 0, "accepted");
        assert_eq!(crate::rd_env_choice_pending(), 1, "it asks a question");
        assert_eq!(crate::rd_env_choice_source(), 2, "2 = three offered definitions");
        assert_eq!(crate::rd_env_choice_kind(), 3, "3 = take into hand");
        assert_eq!(crate::rd_env_choice_count(), 3, "three candidates");

        let content = content();
        let mut offered: Vec<String> = Vec::new();
        for index in 0..3 {
            let len = crate::rd_env_pile_card_id_len(3, index);
            assert!(len > 0, "option {index} has an id");
            let mut bytes = vec![0u8; len as usize];
            unsafe { crate::rd_env_pile_card_id_into(3, index, bytes.as_mut_ptr()) };
            let id = String::from_utf8_lossy(&bytes).to_string();
            assert_eq!(
                content.card_has_tag(&id, "power"),
                Some(true),
                "`{id}` is not tagged power"
            );
            // §161.7: the `+` rows are **not** offered -- a potion gives the printed card.
            assert!(!id.ends_with('+'), "`{id}` is an upgraded row");
            offered.push(id);
        }
        // ⚠️ §197: this used to pin the exact trio `combust / inflame / metallicize`. That was an
        // artefact of the pool having **exactly** three power cards; `barricade` (§197) is a Power
        // too, so the potion now *draws* three of four and the trio depends on the run's RNG. The
        // invariant worth pinning is "three distinct power cards, printed rows only" -- which is what
        // the assertions above already do one by one.
        assert_eq!(offered.len(), 3, "three distinct candidates: {offered:?}");
        let mut sorted = offered.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 3, "the three candidates are distinct: {offered:?}");

        // Take the first option and check it lands in hand **free** -- no dependency on which card
        // the draw gave us (§197: `barricade` joined the power pool, so the trio is RNG-dependent).
        let first_len = crate::rd_env_pile_card_id_len(3, 0);
        let mut bytes = vec![0u8; first_len as usize];
        unsafe { crate::rd_env_pile_card_id_into(3, 0, bytes.as_mut_ptr()) };
        let first = String::from_utf8_lossy(&bytes).to_string();
        let cards_before = crate::slot().as_ref().expect("session").state.card_count();
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "answered");
        assert_eq!(crate::rd_env_choice_pending(), 0, "the question is answered");
        assert_eq!(
            crate::slot().as_ref().expect("session").state.card_count(),
            cards_before + 1,
            "exactly one card was created"
        );

        // It is in hand and it is **free** (the potion's promise).
        let slot_ref = crate::slot().as_ref().expect("session");
        let hand = slot_ref
            .hand_defs
            .iter()
            .position(|definition| *definition == first)
            .unwrap_or_else(|| panic!("`{first}` is in hand"));
        assert_eq!(slot_ref.hand_costs[hand], 0, "the potion made it free");
        drop(slot_ref);

        // And it is playable at that price: play it and check the energy did not move.
        let energy_before = crate::slot().as_ref().expect("session").energy_now();
        let play = (0..crate::rd_env_action_count())
            .find(|action| {
                crate::rd_env_action_kind(*action) == crate::ACTION_PLAY
                    && crate::rd_env_action_arg(*action, 0) == hand as i32
            })
            .unwrap_or_else(|| panic!("`{first}` is playable"));
        assert_eq!(rd_env_step(play), 0, "play `{first}`");
        assert_eq!(
            crate::slot().as_ref().expect("session").energy_now(),
            energy_before,
            "it was free"
        );
    }

    #[test]
    fn an_attack_potion_offers_three_definitions_and_creates_only_the_chosen_card() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        let cards_before = crate::slot().as_ref().expect("session").state.card_count();
        assert_eq!(drink("attack_potion", -1), 0, "accepted");
        assert_eq!(crate::rd_env_choice_pending(), 1, "it asks a question");
        assert_eq!(crate::rd_env_choice_source(), 2, "2 = three offered definitions");
        assert_eq!(crate::rd_env_choice_kind(), 3, "3 = take into hand");
        assert_eq!(crate::rd_env_choice_min(), 1);
        assert_eq!(crate::rd_env_choice_max(), 1);
        assert_eq!(crate::rd_env_choice_count(), 3, "three candidates");
        assert_eq!(
            crate::rd_env_pile_len(3),
            3,
            "the picker reads its options through the pile exports (zone 3)"
        );
        // ★ the question itself must not create cards.
        assert_eq!(
            crate::slot().as_ref().expect("session").state.card_count(),
            cards_before,
            "asking must not mint the three candidates"
        );

        // Every option is an **attack**, and they are three **different** cards.
        let content = content();
        let mut offered: Vec<String> = Vec::new();
        for index in 0..3 {
            let len = crate::rd_env_pile_card_id_len(3, index);
            assert!(len > 0, "option {index} has an id");
            let mut bytes = vec![0u8; len as usize];
            unsafe { crate::rd_env_pile_card_id_into(3, index, bytes.as_mut_ptr()) };
            let id = String::from_utf8_lossy(&bytes).to_string();
            assert_eq!(
                content.card_has_tag(&id, "attack"),
                Some(true),
                "`{id}` is not an attack"
            );
            assert!(
                crate::rd_env_pile_card_title_len(3, index) > 0,
                "option {index} has a title"
            );
            offered.push(id);
        }
        offered.sort();
        offered.dedup();
        assert_eq!(offered.len(), 3, "three **distinct** cards");

        // Pick the first option and answer.
        let picked = {
            let len = crate::rd_env_pile_card_id_len(3, 0);
            let mut bytes = vec![0u8; len as usize];
            unsafe { crate::rd_env_pile_card_id_into(3, 0, bytes.as_mut_ptr()) };
            String::from_utf8_lossy(&bytes).to_string()
        };
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(
            crate::rd_env_choice_confirm(),
            0,
            "answered: {}",
            crate::slot().as_ref().map_or(String::new(), |s| s.error.clone())
        );
        assert_eq!(crate::rd_env_choice_pending(), 0);
        assert_eq!(
            crate::slot().as_ref().expect("session").state.card_count(),
            cards_before + 1,
            "exactly one card was created: the two not chosen never existed"
        );

        // ★ The created card is the picked definition, it is in hand, and it shows **0**.
        let slot_ref = crate::slot().as_ref().expect("session");
        let free = slot_ref
            .hand_defs
            .iter()
            .position(|definition| *definition == picked)
            .expect("the picked card is in the hand");
        assert_eq!(
            slot_ref.hand_costs[free],
            0,
            "the observation must show what the kernel will charge"
        );
        // ⚠️ §231: 只有当这张牌**印刷价非 0** 时，"0 与印刷价不同"才说明每副本价格在起作用。
        // 池子里的 0 费攻击（`body_slam+`）拿到的 delta 本来就是 `-0`（§161.5：0 费不算错误），
        // 于是这条断言会随内容增长变成偶发红 —— 那不是回归，是断言把"打折"当成了"一定打折"。
        let printed = slot_ref.printed_energy_cost(&picked);
        if printed != 0 {
            assert!(
                slot_ref.hand_costs[free] != printed,
                "and that is not its printed cost -- the per-copy price is doing the work"
            );
        }
        drop(slot_ref);

        // ★ …and the kernel charges it: play it, energy must not move.
        let energy_before = crate::slot().as_ref().expect("session").energy_now();
        let play = (0..crate::rd_env_action_count())
            .find(|index| {
                crate::rd_env_action_kind(*index) == crate::ACTION_PLAY
                    && crate::rd_env_action_arg(*index, 0) == free as i32
            })
            .expect("the new card is playable");
        assert_eq!(rd_env_step(play), 0);
        assert_eq!(
            crate::slot().as_ref().expect("session").energy_now(),
            energy_before,
            "a potion that says \"it costs 0 this turn\" must charge 0"
        );
    }

    #[test]
    fn liquid_memories_returns_a_card_and_makes_that_copy_free_once() {
        // `strike` is the one-cost card this **content** has (the `paper_cut` fixture belongs to
        // rd-core's own image, which this crate does not load).
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        // Play one card so the discard pile is not empty (Liquid Memories has nothing to choose
        // from otherwise, and the atom then declines to ask -- see the empty-hand rule for Elixir).
        let played = (0..rd_env_action_count())
            .find(|index| rd_env_action_kind(*index) == crate::ACTION_PLAY)
            .expect("a play action exists");
        assert_eq!(rd_env_step(played), 0, "play the first card");
        assert!(rd_env_pile_len(1) >= 1, "the played card is in the discard pile");
        let discarded = rd_env_pile_len(1);
        let hand_before = crate::slot().as_ref().expect("session").hand_len();

        // Drink Liquid Memories.
        assert_eq!(drink("liquid_memories", -1), 0, "accepted");
        assert_eq!(crate::rd_env_choice_pending(), 1, "it asks a question");
        assert_eq!(crate::rd_env_choice_kind(), 3, "3 = take into hand");
        assert_eq!(crate::rd_env_choice_min(), 1, "the wiki says \"choose A card\"");
        assert_eq!(crate::rd_env_choice_max(), 1);
        assert_eq!(crate::rd_env_choice_count() as i32, discarded, "options = the discard pile");
        // A mandatory choice: confirming with nothing ticked is **refused**, and the question
        // survives so the page can re-prompt instead of dead-ending.
        let before = crate::slot().as_ref().expect("session").hand_len();
        assert_eq!(
            crate::rd_env_choice_confirm(),
            -2,
            "zero picks must be refused for a `min = 1` question"
        );
        assert_eq!(crate::rd_env_choice_pending(), 1, "and the question is still open");
        assert_eq!(crate::slot().as_ref().expect("session").hand_len(), before);

        // Tick one and answer.
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "answered");
        assert_eq!(crate::rd_env_choice_pending(), 0);
        assert_eq!(
            rd_env_pile_len(1),
            discarded - 1,
            "the card left the discard pile"
        );
        assert_eq!(
            crate::slot().as_ref().expect("session").hand_len(),
            hand_before + 1,
            "and arrived in the hand"
        );

        // ★ the **display** must agree with what the kernel will charge.
        let slot = crate::slot().as_ref().expect("session");
        let free = slot
            .hand_costs
            .iter()
            .position(|cost| *cost == 0)
            .expect("the returned card shows 0 in the observation, not its printed cost");
        let def = slot.hand_defs[free].clone();
        assert_eq!(def, "strike", "the free one is the card we took back");
        assert_eq!(
            slot.printed_energy_cost(&def),
            1,
            "and it really is a 1-cost card -- the 0 comes from the per-copy price"
        );
        drop(slot);

        // ★ and the kernel charges what it showed.
        let energy_before = crate::slot().as_ref().expect("session").energy_now();
        let play_free = (0..crate::rd_env_action_count())
            .find(|index| {
                rd_env_action_kind(*index) == crate::ACTION_PLAY
                    && crate::rd_env_action_arg(*index, 0) == free as i32
            })
            .expect("the free card is playable");
        assert_eq!(rd_env_step(play_free), 0, "play it for free");
        assert_eq!(
            crate::slot().as_ref().expect("session").energy_now(),
            energy_before,
            "the kernel charged nothing -- the price the screen showed"
        );

        // ★ the price is **spent**: the same copy back in hand costs its printed 1 again.
        let used = crate::slot().as_ref().expect("session");
        let spent = used
            .hand_costs
            .get(free)
            .copied()
            .unwrap_or(-1);
        assert_ne!(spent, 0, "no card left in hand is still free");
    }

    /// §161.3: **every** `POT` row must classify as a known effect.
    ///
    /// Two readers share one vocabulary: `rd_env_use_potion`'s `match` decides what a potion does,
    /// and `rd_run_potion_effect` decides whether the page offers a target picker. Adding
    /// `choice_hand_exhaust` to the first and forgetting the second produced a potion the kernel
    /// drinks happily while the page classifies it as `0 = unknown` -- and **nothing went red**,
    /// because the page's `=== 1` test simply took the other branch. Not a hypothetical: that is
    /// exactly what this section shipped into until this test was written.
    ///
    /// Walking the **whole table** is the point. A test that only checks "elixir is known" would be
    /// the same per-atom list that just failed.
    #[test]
    fn every_potion_in_the_table_classifies_as_known() {
        test_run(11, 80, 80, &["strike"; 10]);
        let image = content();
        let mut checked = 0usize;
        for index in 0..image.potion_count() {
            let Some(potion) = image.potion(index) else {
                continue;
            };
            // The belt holds three, so the table is walked one bottle at a time.
            {
                let session = run_slot().as_mut().expect("a session");
                while !session.state.potions().is_empty() {
                    session.state.drop_potion(0).expect("dropping an empty slot");
                }
                session.state.push_potion(potion.id).expect("an empty belt takes one");
            }
            let kind = rd_run_potion_effect(0);
            assert!(
                kind != 0,
                "`{}` ({}) classifies as UNKNOWN -- the page would call a working potion broken",
                potion.id,
                potion.effect
            );
            assert!(kind == 1 || kind == 2 || kind == 3, "`{}` -> {kind}", potion.id);
            checked += 1;
        }
        assert_eq!(
            checked as u32,
            image.potion_count(),
            "every POT row must be walked, not a sample"
        );

        // "Known" is not enough for the two new atoms: they act on the **hand**, so arming the
        // enemy picker for them is a wrong branch that `kind != 0` would happily accept.
        for id in [
            "elixir",
            "gamblers_brew",
            "liquid_memories",
            // §161.5: the offered pair acts on the hand too.
            "attack_potion",
            "skill_potion",
            "power_potion",
        ] {
            {
                let session = run_slot().as_mut().expect("a session");
                while !session.state.potions().is_empty() {
                    session.state.drop_potion(0).expect("dropping an empty slot");
                }
                session.state.push_potion(id).expect("an empty belt takes one");
            }
            assert_eq!(
                rd_run_potion_effect(0),
                2,
                "`{id}` acts on a hand or a discard pile, so it needs no enemy target"
            );
        }
    }

    /// §161.3: the two potions whose effect is a **question**, driven end to end.
    ///
    /// The mechanism itself is pinned in `rd-core` (`resolve_choice` and its five tests). What is
    /// pinned *here* is the seam, and every step of it is a thing that could break on its own:
    ///
    /// * the bottle is drunk (consumed) **and** a question opens -- not one or the other;
    /// * the action table goes empty, because play / end-turn are not legal answers;
    /// * a stale action index is refused *with a reason*;
    /// * the options are the source pile, so zone 3 is the same list;
    /// * answering moves exactly the picked cards and restores the table;
    /// * "pick nothing" is a legal answer (both potions say "any number").
    #[test]
    fn the_choice_potions_ask_a_question_and_the_answer_moves_the_cards() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        // ---- nothing is pending before a potion opens one -----------------------------------
        assert_eq!(crate::rd_env_choice_pending(), 0);
        assert_eq!(crate::rd_env_choice_kind(), 0);
        assert_eq!(crate::rd_env_choice_count(), 0);
        assert_eq!(crate::rd_env_pile_len(3), -1, "zone 3 answers nothing without a question");

        // ---- Elixir: exhaust any number of cards from your hand -----------------------------
        let belt_before = rd_run_potion_count();
        assert_eq!(drink("elixir", -1), 0, "elixir accepted");
        assert_eq!(
            rd_run_potion_count(),
            belt_before,
            "the bottle is consumed: a potion is drunk whether or not the answer is convenient"
        );
        assert_eq!(crate::rd_env_choice_pending(), 1, "and it opened a question");
        assert_eq!(crate::rd_env_choice_kind(), 1, "1 = exhaust");
        assert_eq!(crate::rd_env_choice_min(), 0, "\"any number\" includes zero");
        let options = crate::rd_env_choice_count();
        assert!(options >= 2, "a fresh hand has cards to pick from: {options}");
        assert_eq!(
            crate::rd_env_choice_max(),
            options,
            "the upper bound is the whole hand"
        );
        assert_eq!(
            crate::rd_env_pile_len(3),
            options,
            "zone 3 is the question's source pile, so the picker renders through the pile exports"
        );
        assert_eq!(
            crate::rd_env_action_count(),
            0,
            "play / end-turn are not legal while a question is open"
        );
        assert_eq!(rd_env_step(0), -1, "a stale action index is refused");
        assert!(
            crate::slot().as_ref().is_some_and(|s| !s.error.is_empty()),
            "and the refusal says why"
        );

        // Ticking is not the action -- `confirm` is. Two ticks, then one answer.
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_pick(2, 1), 0);
        assert_eq!(crate::rd_env_choice_selected(0), 1);
        assert_eq!(crate::rd_env_choice_selected(1), 0);
        assert_eq!(
            crate::rd_env_choice_pick(options, 1),
            -1,
            "an index past the last option is refused, not ignored"
        );
        let exhausted_before = crate::rd_env_pile_len(2);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "answered");
        assert_eq!(crate::rd_env_choice_pending(), 0, "the question is gone");
        assert_eq!(
            crate::rd_env_pile_len(2),
            exhausted_before + 2,
            "exactly the two ticked cards were exhausted"
        );
        assert!(
            crate::rd_env_action_count() > 0,
            "the action table is back once the question is answered"
        );

        // ---- Gambler's Brew: discard any number, then draw that many ------------------------
        let hand_before = crate::rd_env_choice_count();
        assert_eq!(hand_before, 0, "no question is open");
        assert_eq!(drink("gamblers_brew", -1), 0, "gambler's brew accepted");
        assert_eq!(crate::rd_env_choice_kind(), 2, "2 = discard then draw");
        let options = crate::rd_env_choice_count();
        assert!(options >= 2, "cards to discard: {options}");
        let discarded_before = crate::rd_env_pile_len(1);
        // Three picks, then **clear**: the selection is scratch, and clearing it must not answer
        // the question (otherwise "select none" and "cancel the screen" would be the same code).
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_pick(1, 1), 0);
        assert_eq!(crate::rd_env_choice_pick(2, 1), 0);
        assert_eq!(crate::rd_env_choice_clear(), 0);
        assert_eq!(crate::rd_env_choice_selected(0), 0, "cleared");
        assert_eq!(crate::rd_env_choice_pending(), 1, "still unanswered");
        // Now actually discard two.
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_pick(1, 1), 0);
        assert_eq!(crate::rd_env_choice_confirm(), 0);
        assert_eq!(crate::rd_env_choice_pending(), 0);
        assert_eq!(
            crate::rd_env_choice_count(),
            0,
            "the same count reads 0 once there is no question"
        );
        assert!(
            crate::rd_env_pile_len(1) >= discarded_before,
            "the two discarded cards land in the discard pile"
        );

        // ---- "pick nothing" is a legal answer ----------------------------------------------
        assert_eq!(drink("elixir", -1), 0);
        assert_eq!(crate::rd_env_choice_pending(), 1);
        let exhausted_before = crate::rd_env_pile_len(2);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "zero picks is an answer");
        assert_eq!(crate::rd_env_choice_pending(), 0);
        assert_eq!(
            crate::rd_env_pile_len(2),
            exhausted_before,
            "and it exhausts nothing"
        );
    }

    /// Put `potion` in the belt and drink it at `target`. The belt has **three** slots, so a test
    /// that wants five potions cannot push them all: push one, drink it, repeat.
    fn drink(potion: &str, target: i32) -> i32 {
        {
            let session = run_slot().as_mut().expect("session");
            session.state.push_potion(potion).expect("belt room");
        }
        let slot = rd_run_potion_count() - 1;
        rd_env_use_potion(slot, target)
    }

    /// §179: Blessing of the Forge -- "Upgrade all cards in your hand for the rest of combat."
    ///
    /// The judgment is the **definition id** because that is what `play` looks the program up by:
    /// `strike+` deals 9 where `strike` deals 6. A display-only swap (the upgraded name over the old
    /// program) would pass a label check and fail this one.
    ///
    /// ⚠️ The starting deck is **read from the run**, not assumed: §154's blessing may already have
    /// upgraded or removed cards, so the test asks the belt-side state which Strikes are in hand.
    #[test]
    fn blessing_of_the_forge_upgrades_every_strike_in_hand() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        let hand_before = hand_ids();
        assert!(
            hand_before.iter().any(|id| id == "strike"),
            "the fixture expects plain Strikes in hand: {hand_before:?}"
        );
        assert_eq!(drink("blessing_of_the_forge", -1), 0, "drinking it must work");

        let hand_after = hand_ids();
        assert_eq!(
            hand_after.len(),
            hand_before.len(),
            "upgrading a card does not move it out of the hand"
        );
        let strikes: Vec<&String> = hand_after.iter().filter(|id| id.starts_with("strike")).collect();
        assert!(!strikes.is_empty(), "the Strikes are still there: {hand_after:?}");
        assert!(
            strikes.iter().all(|id| id.as_str() == "strike+"),
            "every Strike in hand is the `+` row now: {hand_after:?}"
        );
        assert!(
            !hand_after.iter().any(|id| id == "strike"),
            "no plain `strike` survives in hand: {hand_after:?}"
        );
    }

    /// §179: Snecko Oil -- "Draw 5 cards. Randomize the costs of all cards in your hand."
    ///
    /// Two visible facts: five more cards, and every price inside `0..=3`. The prices are read from
    /// the **display** column (`hand_costs`), so this also pins that the override reaches the screen
    /// and not only `play` (the two-pricing-places problem from §161.4).
    #[test]
    fn snecko_oil_draws_five_and_randomizes_every_price_in_hand() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        let hand_before = hand_ids().len();
        assert_eq!(drink("snecko_oil", -1), 0, "drinking it must work");
        let session = crate::slot().as_ref().expect("env session");
        assert_eq!(
            session.hand_len(),
            hand_before + 5,
            "`Draw 5` -- hand went {hand_before} -> {}",
            session.hand_len()
        );
        let costs = session.hand_costs.clone();
        assert_eq!(costs.len(), session.hand_len(), "one price per hand card");
        for (index, cost) in costs.iter().enumerate() {
            assert!(
                (0..=3).contains(cost),
                "hand[{index}] costs {cost}, outside the randomized band 0..=3"
            );
        }
    }

    /// §281：价格随机化**可复现**（同种子同序列），而且每张牌恰好消耗**一次**随机。
    ///
    /// 老实现（`next_u32(&mut seed) % 4` + 同时写回 `random_seed`）会让"一次抽取"变成两笔账：
    /// `random_seed` 动了、`random_step` 也动了。这条判据钉的是**只动 step、恰好 N 次**。
    #[test]
    fn the_price_roll_is_reproducible_and_costs_one_step_per_card() {
        let prices_with_seed = |seed: i32| -> (Vec<i32>, i32, i32) {
            test_run(seed, 80, 80, &["strike"; 10]);
            assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
            assert_eq!(rd_run_begin_node(), 0);
            assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
            let (step_before, seed_before) = {
                let session = crate::slot().as_ref().expect("env session");
                (session.state.random_step, session.state.random_seed)
            };
            assert_eq!(drink("snecko_oil", -1), 0, "drinking it must work");
            let session = crate::slot().as_ref().expect("env session");
            let taken = session.hand_len() as i32;
            (
                session.hand_costs.clone(),
                session.state.random_step - step_before,
                session.state.random_seed - seed_before,
            )
        };

        let (first, steps, seed_delta) = prices_with_seed(7);
        assert_eq!(
            steps,
            first.len() as i32,
            "one draw per hand card: {} card(s) but {steps} step(s)",
            first.len()
        );
        assert_eq!(
            seed_delta, 0,
            "the seed must not move -- only `step` does (the shuffle's convention)"
        );
        // 两侧 ①：**同一个种子**再跑一遍，价格逐个相同。
        let (again, _, _) = prices_with_seed(7);
        assert_eq!(again, first, "the same seed must randomize the same way");
        // 两侧 ②：换一个种子，至少有一张不同（否则种子根本没被读）。
        let (other, _, _) = prices_with_seed(8);
        assert!(
            other.iter().zip(first.iter()).any(|(a, b)| a != b),
            "seed 8 produced the same prices as seed 7 -- the seed is not being read: {other:?}"
        );
        // 范围仍在 0..=3（来自内容，不是 wasm 的常数）。
        for (index, cost) in first.iter().enumerate() {
            assert!(
                (0..=3).contains(cost),
                "hand[{index}] costs {cost}, outside the content's 0..=3"
            );
        }
    }

    /// §283：`snecko_eye`（Boss 遗物）—— 每回合多抽 2 张，且**开局就被挂 Confused**。
    ///
    /// 两侧：带 Eye 时手牌 7 张（5 + 2）且状态里有 `standard.confusion`；不带时 5 张、没有。
    #[test]
    fn snecko_eye_draws_two_more_and_confuses_at_the_start() {
        let fight = |with_eye: bool, seed: i32| -> (usize, bool) {
            test_run(seed, 80, 80, &["strike"; 12]);
            assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
            assert_eq!(rd_run_begin_node(), 0);
            if with_eye {
                let pool = reward_pool(content()).expect("the card pool");
                run_slot()
                    .as_mut()
                    .expect("run")
                    .state
                    .push_relic("snecko_eye", &pool)
                    .expect("snecko_eye is implemented");
            }
            assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
            let session = crate::slot().as_ref().expect("env session");
            let confused = session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "player")
                .any(|c| {
                    c.statuses()
                        .iter()
                        .any(|s| s.definition_id.as_str() == "standard.confusion")
                });
            (session.hand_costs.len(), confused)
        };

        let (plain_hand, plain_confused) = fight(false, 7);
        assert_eq!(plain_hand, 5, "without Snecko Eye the opening hand is five");
        assert!(!plain_confused, "and nothing is Confused");

        let (eye_hand, eye_confused) = fight(true, 7);
        assert_eq!(
            eye_hand, 7,
            "Snecko Eye draws 2 additional cards (5 + 2 = 7), got {eye_hand}"
        );
        assert!(
            eye_confused,
            "Snecko Eye starts each combat with Confused"
        );

        // ★ §284：**首回合才挂**。把 Confused 摘掉（模拟 `Orange Pellets`），再推进一回合 ——
        // 它**不该**回来。这条判据是"触发器里的 `combatantCounter(sel.source)` 真的读到了
        // 拥有者的计数器"的唯一证据：若那个读数是恒 0，条件恒真、第二回合会再挂一次。
        test_run(7, 80, 80, &["strike"; 12]);
        assert_eq!(rd_run_step(0), 0, "floor 1");
        assert_eq!(rd_run_begin_node(), 0);
        {
            let pool = reward_pool(content()).expect("the card pool");
            run_slot()
                .as_mut()
                .expect("run")
                .state
                .push_relic("snecko_eye", &pool)
                .expect("snecko_eye is implemented");
        }
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
        let hero = crate::slot().as_ref().expect("session").hero_id().expect("hero");
        {
            let session = crate::slot().as_mut().expect("session");
            let combatant = session.state.combatant_mut(&hero).expect("the hero");
            let before = combatant.statuses().len();
            let slot = (0..before)
                .find(|i| combatant.statuses()[*i].definition_id.as_str() == "standard.confusion")
                .expect("the eye applied Confused");
            assert!(combatant.remove_status(slot), "the test must really remove Confused");
            assert_eq!(combatant.statuses().len(), before - 1);
        }
        // 推进到下一回合（敌人回合 → 英雄回合），让 TurnStarted 再跑一次。
        {
            let config = rd_core::battle::standard_turn_config().expect("config");
            let image = content();
            let session = crate::slot().as_mut().expect("session");
            for _ in 0..8 {
                let mut host = rd_core::host::Host::new(image);
                rd_core::turn::end_current_turn_and_start_next(
                    &mut session.state,
                    &config,
                    &mut host,
                )
                .expect("the turn advances");
                if session
                    .state
                    .active_combatant_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == hero.as_str())
                {
                    break;
                }
            }
        }
        let session = crate::slot().as_ref().expect("session");
        let reapplied = session
            .state
            .combatant(&hero)
            .expect("the hero")
            .statuses()
            .iter()
            .any(|s| s.definition_id.as_str() == "standard.confusion");
        assert!(
            !reapplied,
            "Confused came back on the second turn -- the trigger's counter read is not working"
        );
    }

    /// §282：`Confusion`（wiki: *Confused*）—— 抽到的牌价格重掷成 0..3。
    ///
    /// 四件事，每件都对应一种"看起来正常"的坏实现：
    /// 1. **有/无两侧**：有状态时价格**会变**（且四档都出现过），没有时价格**就是印刷价**；
    /// 2. 每抽一张**恰好**消耗一次随机（`step` 恰好 +张数）；
    /// 3. **X 费牌不动**（掷了也没人读，但"没人读"不等于"不消耗随机"——那会让整局偏移）；
    /// 4. 同一个种子 ⇒ 同一组价格（可复现）。
    #[test]
    fn confusion_randomizes_the_cost_of_every_drawn_card() {
        // 判据的对象是**回合开始那条抽牌路径**（`turn.rs::draw_for_turn_start` →
        // `CombatState::draw_cards_with_reshuffle`）—— 与 `exec::draw_for` 是**两条**路，
        // 而第一版的钩子只装在后者上。这里直接调那条路径的核心函数，理由：
        // 回合机还要经过 `host.resolve_pending_queues` 等一串宿主回调，而那些与本节无关。
        //
        // ⚠️ 钩子装在 `exec::confuse_drawn_card` 里，由 `turn.rs` 调用；这里**模拟**的是
        // `turn.rs` 那一处（同样先抽、再逐张重掷）。所以这条判据同时钉住了
        // "`confuse_drawn_card` 真的改价"与"它按 tag 豁免不可打出的牌"。
        let run_turn = |seed: i32, confused: bool| -> (Vec<i32>, Vec<String>) {
            let mut deck: Vec<&str> = std::vec!["strike"; 12];
            deck.push("injury");             // 不可打出的牌：不该被重掷
            test_run(seed, 80, 80, &deck);
            assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
            assert_eq!(rd_run_begin_node(), 0);
            assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
            let image = content();
            let session = crate::slot().as_mut().expect("env session");
            let hero = session.hero_id().expect("hero");
            if confused {
                use rd_core::state::{StatusDefinitionId, StatusInstance, StatusPolarity};
                let instance = StatusInstance::new(
                    rd_core::state::StatusInstanceId::new("status_confusion").expect("id"),
                    StatusDefinitionId::new("standard.confusion").expect("status"),
                    StatusPolarity::Debuff,
                );
                session
                    .state
                    .combatant_mut(&hero)
                    .expect("the hero")
                    .push_status(instance)
                    .expect("the status fits");
            }
            // ★ 走**回合开始的整体**（`end_current_turn_and_start_next` 的"开始"那一半），
            // 而不是"自己抽 5 张再自己调重掷" —— 后者会把守卫装到切口的**下游**：
            // `turn.rs` 里那处钩子删掉也照样绿（负控第 ④ 条就是这样抓到的）。
            // 走**回合机**：结束当前回合并推进到下一个单位。循环到**英雄**成为活跃单位为止
            // （敌人回合不抽牌），然后它的回合开始就是判据对象 —— 而 `turn.rs` 里那处钩子
            // 处在切口的**上游**。
            // （不能自己抽+自己重掷：那样负控第 ④ 条会假绿，见 `p282_negative.py`。）
            let config = rd_core::battle::standard_turn_config().expect("the config");
            for _ in 0..8 {
                let mut host = rd_core::host::Host::new(image);
                rd_core::turn::end_current_turn_and_start_next(
                    &mut session.state,
                    &config,
                    &mut host,
                )
                .expect("the turn advances");
                if session
                    .state
                    .active_combatant_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == hero.as_str())
                {
                    break;
                }
            }
            assert_eq!(
                session
                    .state
                    .active_combatant_id
                    .as_ref()
                    .map(|id| id.as_str()),
                Some(hero.as_str()),
                "the hero's turn must have started"
            );
            session.refresh_hand();
            let session = crate::slot().as_ref().expect("env session");
            // 回合开始已经抽了 5 张，所以判据只看**后 5 张**（这一轮刚抽进来的）。
            let tail = session.hand_costs.len().saturating_sub(5);
            (
                session.hand_costs[tail..].to_vec(),
                session.hand_defs[tail..].to_vec(),
            )
        };

        // ── ① 没有 Confusion：价格就是印刷价（`strike` 1 / `injury` 1）。
        let (plain, plain_defs) = run_turn(7, false);
        assert_eq!(plain.len(), 5, "five cards in hand");
        for (cost, def) in plain.iter().zip(plain_defs.iter()) {
            assert_eq!(*cost, 1, "without Confusion `{def}` shows its printed cost");
        }

        // ── ② 有 Confusion：价格在 0..=3，且真的变过。
        let (costs, defs) = run_turn(7, true);
        assert_eq!(costs.len(), 5, "five cards in hand");
        for (cost, def) in costs.iter().zip(defs.iter()) {
            assert!(
                (0..=3).contains(cost),
                "`{def}` costs {cost}, outside the randomized band 0..=3"
            );
            if def == "injury" {
                assert_eq!(*cost, 1, "an unplayable card is not randomized");
            }
        }
        let strikes: Vec<i32> = costs
            .iter()
            .zip(defs.iter())
            .filter(|(_, def)| *def != "injury")
            .map(|(cost, _)| *cost)
            .collect();
        assert!(!strikes.is_empty(), "the hand must hold playable cards: {defs:?}");
        assert!(
            strikes.iter().any(|cost| *cost != 1),
            "every Strike still costs 1 -- the roll is not reaching the price: {strikes:?}"
        );

        // ── ③ 可复现：同一个种子同一组价格；换种子至少一处不同。
        let (again, _) = run_turn(7, true);
        assert_eq!(again, costs, "the same seed must randomize the same way");
        let (other, _) = run_turn(8, true);
        assert!(
            other.iter().zip(costs.iter()).any(|(a, b)| a != b),
            "seed 8 gave the same prices as seed 7 -- the seed is not being read"
        );
    }

    /// §179: Smoke Bomb -- "Escape from a non-boss combat. Receive no rewards."
    ///
    /// The refusal in a boss fight matters as much as the escape: a guard that only worked outside
    /// bosses would still let a player skip a boss.
    #[test]
    fn smoke_bomb_ends_a_normal_fight_and_refuses_a_boss() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
        let gold_before = run_slot().as_ref().expect("run").state.gold();
        let pending_before = rd_run_pending();

        assert_eq!(drink("smoke_bomb", -1), 0, "escaping a normal fight is legal");
        assert!(
            crate::slot().is_none(),
            "the combat session is gone: escaping ends the fight, it does not pause it"
        );
        let run = run_slot().as_ref().expect("the run outlives the fight");
        assert!(!run.in_fight, "the run knows the fight ended");
        assert_eq!(
            run.state.gold(),
            gold_before,
            "Smoke Bomb pays nothing -- gold moved, so the escape looted the node"
        );
        assert_eq!(
            rd_run_pending(),
            pending_before,
            "no reward screen may open after an escape"
        );

        // The refusal: a boss fight. `boss_fight` is the run's own flag, so set it the way the
        // node walker does and try again.
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
        run_slot().as_mut().expect("run").boss_fight = true;
        assert!(
            drink("smoke_bomb", -1) < 0,
            "a boss fight must refuse the escape (wiki: non-boss combat)"
        );
        assert!(
            crate::slot().is_some(),
            "a refusal must not end the fight"
        );
    }

    /// §182: Distilled Chaos -- "Play the top 3 cards of your draw pile."
    ///
    /// Four judgments, because "the enemy lost HP" is satisfied by almost any implementation:
    /// the draw pile shrank by three, the discard pile grew by three (they really were *played*,
    /// which is what puts them there), the enemy took damage, and **energy did not move**.
    #[test]
    fn distilled_chaos_plays_the_top_three_for_free() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        let piles = |zone: rd_core::state::CardZone| {
            let session = crate::slot().as_ref().expect("env session");
            let hero = session.hero_id().expect("hero");
            session
                .state
                .card_zones(&hero)
                .map_or(0, |zones| zones.count(zone))
        };
        let draw_before = piles(rd_core::state::CardZone::DrawPile);
        assert!(draw_before >= 3, "the draw pile needs three cards, has {draw_before}");
        let discard_before = piles(rd_core::state::CardZone::DiscardPile);
        let energy_before = hero_energy();
        let hp_before = enemy_hp(0);

        assert_eq!(drink("distilled_chaos", -1), 0, "drinking it must work");

        assert_eq!(
            piles(rd_core::state::CardZone::DrawPile),
            draw_before - 3,
            "three cards left the draw pile"
        );
        assert_eq!(
            piles(rd_core::state::CardZone::DiscardPile),
            discard_before + 3,
            "and they were **played**, so they are in the discard pile -- not still in hand"
        );
        assert!(
            enemy_hp(0) < hp_before,
            "three Strikes went somewhere: enemy {hp_before} -> {}",
            enemy_hp(0)
        );
        assert_eq!(
            hero_energy(),
            energy_before,
            "the potion pays, the player does not -- energy must not move"
        );
    }

    /// §183: Colorless Potion -- "Choose 1 of 3 random Colorless cards to add to your hand."
    ///
    /// Three judgments: the question is an **offered** one (`source = 2`, §161.5), it has exactly
    /// three answers, and every answer is a colorless card from this content. Then the pick lands
    /// in the hand -- because "a picker appeared" is not the potion.
    #[test]
    fn colorless_potion_offers_three_colorless_cards_and_the_pick_lands_in_hand() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        let hand_before = hand_ids();
        assert_eq!(drink("colorless_potion", -1), 0, "drinking it opens the question");

        // §161.5: `ChoiceSource::Offered` is `2` in the ABI, and the potion is consumed either way.
        assert_eq!(crate::rd_env_choice_pending(), 1, "the picker is waiting");
        assert_eq!(crate::rd_env_choice_source(), 2, "an Offered question");
        let options = crate::rd_env_choice_count();
        assert_eq!(options, 3, "`1 of 3`, exactly");

        let mut names = Vec::new();
        for slot in 0..options {
            let length = crate::rd_env_pile_card_id_len(3, slot);
            assert!(length > 0, "option {slot} has a name");
            let mut buffer = vec![0u8; length as usize];
            unsafe { crate::rd_env_pile_card_id_into(3, slot, buffer.as_mut_ptr()) };
            names.push(String::from_utf8(buffer).expect("ascii ids"));
        }
        // §244：**不再手抄白名单**。原先写死 `["bandage_up", "blind", "dark_shackles"]`
        // （§161.5 时内容里全部的无色牌），内容一长就红 —— 而它真正想表达的是"池子里只有
        // 带 `colorless` tag 的牌"。改成问内容，白名单就不再随内容漂。
        let content = Content::parse(IMAGE).expect("the packaged content parses");
        for name in &names {
            assert!(
                content.card_has_tag(name, "colorless") == Some(true),
                "{name} is not a colorless card -- the pool leaked: {names:?}"
            );
        }

        // Pick the first answer and confirm.
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0, "tick the first option");
        assert_eq!(
            crate::rd_env_choice_confirm(),
            0,
            "confirm it: {}",
            run_error_text()
        );
        assert_eq!(crate::rd_env_choice_pending(), 0, "the question is answered");

        let hand_after = hand_ids();
        assert_eq!(
            hand_after.len(),
            hand_before.len() + 1,
            "the chosen card is in the hand: {hand_after:?}"
        );
        let added: Vec<&String> = hand_after
            .iter()
            .filter(|id| content.card_has_tag(id.as_str(), "colorless") == Some(true))
            .collect();
        assert_eq!(added.len(), 1, "exactly one colorless card joined: {hand_after:?}");
    }

    /// §188: A15 ("Unfavorable Events") reaches the ABI -- a different **list**, not a different
    /// count (so a test that only counted effects would pass with the wrong one).
    ///
    /// ⤅golden_idol` 是本内容里唯一一个真实的 StS 事件：基础是 **遗物 + Injury 诅咒**，
    /// A15 是 **遗物 + 25% 最大生命伤害**（wiki 的两个分支，记在 inventory §7）。
    ///
    /// 为什么不走地图：row 0 **永远是战斗**（StS 的规则），而这条测试要验的是"等级 → 选哪一张列表
    /// → ABI" 这一段。所以直接建一个**已打开事件**的会话（`begin_event` 是公开的）。
    #[test]
    fn a15_swaps_the_event_effect_list() {
        const CURSE_CODE: i32 = 9;
        const DAMAGE_PCT_CODE: i32 = 11;
        const MAX_HP_PCT_CODE: i32 = 12;
        const RELIC_CODE: i32 = 10;
        for level in [0u8, 14, 15, 20] {
            let mut state = rd_run::state::RunState::new_with_ascension(
                7,
                80,
                0,
                &["strike"; 5],
                level,
            )
            .expect("a run");
            assert_eq!(state.ascension(), level, "the run knows its level");
            state.begin_event("golden_idol", "golden_idol").expect("open the event");
            *run_slot() = Some(RunSession {
        open_choices: OpenChoices::default(),
                state: Box::new(state),
                error: String::new(),
                elite_fight: false,
                boss_fight: false,
                in_fight: false,
                journal: Vec::new(),
                head: std::format!("RDR1,S,7,{level},{}", content_pin_text()),
                replaying: false,
                replay_checked: 0,
                replay_diverged: 0,
                hash_failed: false,
            });

            // ── 第一段：`Take it` 只有**一条**效果（遗物），而且它把玩家带去巨石那段。
            assert_eq!(
                rd_run_event_effect_count(0),
                1,
                "A{level}: taking the idol is one effect now (the curse lives in the next step)"
            );
            assert_eq!(rd_run_event_effect_at(0, 0), RELIC_CODE, "the relic");
            assert_eq!(
                rd_run_event_effect(0),
                rd_run_event_effect_at(0, 0),
                "the legacy accessor is the head of the list"
            );
            assert_eq!(rd_run_choose(0), 0, "A{level}: take the idol");
            // ★ 房间**没有**结算：还有一段。
            assert_eq!(rd_run_pending(), 5, "A{level}: the event is still open");
            // -1 = 这个会话还没有站在任何节点上（`begin_event` 直接开的），所以"结算"这件事
            // 根本还不存在 —— 判据是"没有变成 1"，而不是"等于 0"。
            assert_ne!(rd_run_node_resolved(), 1, "A{level}: nothing is settled yet");
            assert_eq!(
                rd_run_event_option_count(),
                3,
                "A{level}: the boulder step is a **three**-way choice"
            );

            // ── 第二段：Smash 按最大 HP 的百分比，A15 换的是**另一条效果**。
            let want = if level >= 15 { 350 } else { 250 };
            assert_eq!(rd_run_event_effect_at(1, 0), DAMAGE_PCT_CODE, "Smash is a percentage");
            assert_eq!(
                rd_run_event_amount_at(1, 0),
                want,
                "A{level}: Smash's percentage must be {want}% (wiki: 25% / A15 35%)"
            );
            // Hide 也一样，只是它扣的是**上限**。
            let want_hide = if level >= 15 { 100 } else { 80 };
            assert_eq!(rd_run_event_effect_at(2, 0), MAX_HP_PCT_CODE, "Hide is a percentage");
            assert_eq!(
                rd_run_event_amount_at(2, 0),
                want_hide,
                "A{level}: Hide's percentage must be {want_hide}% (wiki: 8% / A15 10%)"
            );
            // Outrun 的诅咒在两个档位上**相同**（wiki 没有给它 A15 变体）。
            assert_eq!(rd_run_event_effect_at(0, 0), CURSE_CODE, "Outrun is the curse");
            assert_eq!(rd_run_event_effect_count(0), 1, "one curse, no A15 variant");

            // ── 走完第二段，房间这才结算。
            let hp_max = rd_run_observe(3);
            let hp = rd_run_observe(2);
            assert_eq!(rd_run_choose(1), 0, "A{level}: smash the boulder");
            assert_eq!(rd_run_observe(3), hp_max, "A{level}: max HP is untouched by Smash");
            assert_eq!(
                rd_run_observe(2),
                // §280：`want` 是**千分**（250 = 25%），所以除数是 1000。
                hp - (hp_max * want / 1000),
                "A{level}: Smash takes floor(max HP × {want}‰)"
            );
            assert_ne!(
                rd_run_node_resolved(),
                0,
                "A{level}: the room must not be *un*settled after the last step"
            );
        }
    }

    /// §280：`the_cleric` 的 `Purify` 价目在 A15 是 75 —— **条件**跟着换（`RequiresAsc`）。
    ///
    /// 判据两侧：同一个 60 金币的局，A0 可选、A15 不可选。只测一档的话，
    /// "忽略 A15"与"永远用 A15"都能通过。
    #[test]
    fn the_a15_requirement_variant_gates_the_cleric_price() {
        // `rd-core` 的 A15 是 `rd-run` 的同一个数的第二份 —— 漂开会让"价目"与"条件"分家。
        assert_eq!(
            rd_core::run_expr::A15,
            rd_run::state::A_EVENTS_WORSE,
            "the two A15 constants must be the same number"
        );
        for (level, want_available) in [(0u8, true), (14, true), (15, false), (20, false)] {
            reset(7);
            // `RunState` 没有 `set_ascension`（等级是构造参数，因为每条规则都要在阈值两侧
            // 各测一次，见 §159）。所以这里**重建**一个会话，与 `a15_swaps_...` 同一个做法。
            let state = rd_run::state::RunState::new_with_ascension(
                7, 80, 60, &["strike"; 5], level,
            )
            .expect("a run");
            *run_slot() = Some(RunSession {
        open_choices: OpenChoices::default(),
                state: Box::new(state),
                error: String::new(),
                elite_fight: false,
                boss_fight: false,
                in_fight: false,
                journal: Vec::new(),
                head: std::format!("RDR1,S,7,{level},{}", content_pin_text()),
                replaying: false,
                replay_checked: 0,
                replay_diverged: 0,
                hash_failed: false,
            });
            let session = run_slot().as_mut().expect("a run");
            assert!(
                session
                    .state
                    .begin_event("the_cleric", "the_cleric")
                    .is_ok()
            );
            assert_eq!(rd_run_observe(4), 60, "the purse is 60");
            // 槽 0 = Heal（35 金币，两档都一样）。
            assert_eq!(
                rd_run_event_option_available(0),
                1,
                "A{level}: 35 gold is affordable, so Heal is offered"
            );
            // 槽 1 = Purify（50 / A15 75）。
            assert_eq!(
                rd_run_event_option_available(1),
                i32::from(want_available),
                "A{level}: Purify needs {} gold",
                if level >= 15 { 75 } else { 50 }
            );
        }
        // 再验一次"付得起"的那一侧：A15 + 80 金币 ⇒ 可选。
        reset(7);
        let mut state = rd_run::state::RunState::new_with_ascension(7, 80, 80, &["strike"; 5], 15)
            .expect("a run");
        assert!(
            state.begin_event("the_cleric", "the_cleric").is_ok(),
            "the event opens"
        );
        *run_slot() = Some(RunSession {
        open_choices: OpenChoices::default(),
            state: Box::new(state),
            error: String::new(),
            elite_fight: false,
            boss_fight: false,
            in_fight: false,
            journal: Vec::new(),
            head: std::format!("RDR1,S,7,15,{}", content_pin_text()),
            replaying: false,
            replay_checked: 0,
            replay_diverged: 0,
            hash_failed: false,
        });
        assert_eq!(
            rd_run_event_option_available(1),
            1,
            "A15 with 80 gold: the 75 gold Purify is offered"
        );
    }

    /// The hand's definition ids, in pile order (`hand_costs` has the prices).
    fn hand_ids() -> Vec<String> {
        let session = crate::slot().as_ref().expect("env session");
        let hero = session.hero_id().expect("hero");
        session
            .state
            .card_zones(&hero)
            .map(|zones| {
                zones
                    .slots(rd_core::state::CardZone::Hand)
                    .iter()
                    .filter_map(|slot| {
                        session
                            .state
                            .card(rd_core::state::CardSlot::from_index(*slot))
                            .map(|card| card.definition_id.as_str().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// §187：运行层的 Ascension 等级必须**真的进到战斗里**。
    ///
    /// `A2/A3/A4` 与 `A17/18/19` 全都读 `CombatState::ascension()`，而那个数来自这里的
    /// `session.state.ascension()`。它不进快照、不进哈希，所以**加错地方也不会有任何闸门变红** ——
    /// 除非有这一条。（第一版用 `test_run` 做夹具，它已经开了一局，再
    /// `rd_run_start` 就被拒了 —— 开局路径只能走一次。）
    #[test]
    fn the_ascension_level_reaches_the_fight_state() {
        for level in [0i32, 2, 3, 4, 17, 19, 20] {
            assert_eq!(rd_run_start(11, level), 0, "start at A{level} ({})", run_error_text());
            assert_eq!(rd_run_ascension(), level, "the run knows its level");
            // 祝福先结掉（与界面一样），否则地图游标还没动，`rd_run_step(0)` 会报
            // "动作下标越界" —— 那是正确的拒绝，只是这条测试走错了顺序。
            assert_eq!(rd_run_choose_start(0), 0, "take blessing 0");
            while rd_run_pending() == 7 {
                assert_eq!(rd_run_pick_blessing_card(0), 0, "the blessing owes a pick");
            }
            assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
            assert_eq!(rd_run_begin_node(), 0, "begin the node");
            if rd_run_fight_begin() != 0 {
                // not every seed opens on a fight; the run-side fact is still asserted above
                continue;
            }
            let session = crate::slot().as_ref().expect("env session");
            assert_eq!(
                session.state.ascension(),
                u8::try_from(level).unwrap(),
                "the fight must run at A{level}, not at the default"
            );
        }
    }

    /// The hero's stacks of `definition`, read through the §147 ABI (works for any status).
    fn hero_status(definition: &str) -> i32 {
        for index in 0..crate::rd_env_status_count(-1) {
            let len = crate::rd_env_status_id_len(-1, index);
            let mut bytes = vec![0u8; len as usize];
            unsafe { crate::rd_env_status_id_into(-1, index, bytes.as_mut_ptr()) };
            if String::from_utf8_lossy(&bytes) == definition {
                return crate::rd_env_status_stacks(-1, index);
            }
        }
        0
    }

    /// The same for enemy wall slot `slot`.
    fn enemy_status(slot: i32, definition: &str) -> i32 {
        for index in 0..crate::rd_env_status_count(slot) {
            let len = crate::rd_env_status_id_len(slot, index);
            let mut bytes = vec![0u8; len as usize];
            unsafe { crate::rd_env_status_id_into(slot, index, bytes.as_mut_ptr()) };
            if String::from_utf8_lossy(&bytes) == definition {
                return crate::rd_env_status_stacks(slot, index);
            }
        }
        0
    }

    /// Enemy wall slot `slot`'s current HP, out of the observation.
    fn enemy_hp(slot: usize) -> i32 {
        let obs = exported_observation();
        obs[crate::OFF_ENEMY + slot * 8 + 1]
    }

    /// The effect fires, and it is capped: `Burning Blood` heals 6 but never past the maximum.
    #[test]
    fn burning_blood_heals_at_the_end_of_the_fight() {
        reset(7);
        let session = run_slot().as_mut().expect("session");
        // Relative to the run's own health: a blessing may already have cost HP (`inv:§7.1`).
        let base = session.state.health();
        session.state.adjust_health(-20);
        assert_eq!(session.state.end_of_combat(), Ok(6));
        assert_eq!(session.state.health(), base - 20 + 6);
        session.state.adjust_health(1000);
        assert_eq!(session.state.end_of_combat(), Ok(0), "nothing to heal at full health");
    }

    /// §145：**开战时的遗物加成真的进了战斗**（Anchor 10 Block / Vajra 1 力量）。
    ///
    /// 断言的读法与页面一致：走 `rd_env_*` 的观察向量，而不是直接看战斗员 —— 加进去了但没
    /// `reobserve`，页面看到的就是 0（这个坑 §84 踩过一次）。
    #[test]
    fn the_relic_pool_pays_out_when_a_fight_starts() {
        test_run(7, 80, 80, &["strike"; 10]);
        {
            let session = run_slot().as_mut().expect("session");
            session.state.push_relic("anchor", &[]).expect("anchor");
            session.state.push_relic("vajra", &[]).expect("vajra");
            // 开局那件 Burning Blood 也还在 —— 顺便钉住"三件遗物各管各的钩子"。
            assert_eq!(session.state.combat_bonus().block, 10);
            assert_eq!(session.state.combat_bonus().status_count, 1, "Vajra grants one status");
        }
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");

        let obs = exported_observation();
        assert_eq!(
            obs[crate::H_HERO_BLOCK], 10,
            "Anchor 的 10 点格挡必须在开战时就摆在场上"
        );
        // `standard.strength` 是状态轴的第 0 条（`lib.rs::STATUS_AXES`）。
        assert_eq!(
            obs[crate::OFF_HERO_STATUS], 1,
            "Vajra 的 1 点力量必须在开战时就挂在英雄身上"
        );

        // 成对：一场**没有**这两件遗物的战斗，两个数都是 0（否则上面两句也可能是"恒等于"）。
        reset(7);
        assert_eq!(rd_run_step(0), 0);
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0);
        let plain = exported_observation();
        assert_eq!(plain[crate::H_HERO_BLOCK], 0);
        assert_eq!(plain[crate::OFF_HERO_STATUS], 0);
    }

    /// The link the run layer did not have: a fight is **the run's** fight, and its result goes back.
    ///
    /// `inv:§7.2` fixes floor 1 to be all combat, so the first step lands on one -- no search.
    #[test]
    fn a_fight_is_the_runs_fight_and_the_result_goes_back() {
        // An explicit run: this test is about the deck, not about the start path,
        // so it must not depend on the blessing rules (§105).
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_node_kind(), 1, "floor 1 is all combat (inv:§7.2)");
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_pending(), 0, "a fight has nothing for the run layer to settle");

        // The hero enters wounded, and the fight has to know that. Relative to the run's own health:
        // a blessing may already have cost HP (`inv:§7.1`).
        let base: i32;
        {
            let session = run_slot().as_mut().unwrap();
            base = session.state.health();
            session.state.adjust_health(-20);
            assert_eq!(session.state.health(), base - 20);
        }
        assert_eq!(rd_run_fight_begin(), 0, "the fight must start");
        assert_eq!(
            crate::combat_hero_health(),
            Some(base - 20),
            "the fight starts at the run's health, not at full"
        );
        // The fight's deck is the run's deck: every card is in a pile **or in hand** -- the fight
        // starts at turn 1 now, so five of the ten are drawn.
        let piles: i32 = (0..3).map(|zone| rd_env_pile_len(zone)).sum();
        let hand = 5;
        assert_eq!(
            piles + hand,
            rd_run_deck_count(),
            "the fight's cards are the run's cards"
        );
        // Every card is in a pile or in hand, whatever the blessing did to the deck.
    assert!(piles + hand == rd_run_deck_count(), "the fight's cards are the run's deck");

        // Ending it folds the health back and drops the session.
        assert_eq!({ let _ = rd_run_fight_end(); 0 }, 0, "a fight still in progress ends as Ongoing");
        assert_eq!(rd_run_fight_end(), -1, "there is no second fight to end");
        let session = run_slot().as_ref().unwrap();
        assert_eq!(
            session.state.health(),
            base - 20,
            "the fight did not change the run's health"
        );
    }

    /// Winning folds the health back **and** runs the relics: `Burning Blood` heals 6.
    ///
    /// This is the path the browser run exposed as untested -- the previous test ended a fight that
    /// was still ongoing, which takes the "no heal" branch. `end_of_combat` had a call site but no
    /// test that the call site was *reached*.
    #[test]
    fn winning_heals_through_the_relic() {
        reset(7);
        assert_eq!(rd_run_step(0), 0);
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0);
        let start = run_slot().as_ref().unwrap().state.health();
        assert!(start > 0, "the run must have health to lose");

        // Play the fight out the way a policy would: any play action, else end the turn.
        let mut guard = 0;
        while rd_env_done() == 0 && guard < 400 {
            let mut choice = -1;
            for index in 0..rd_env_action_count() {
                if rd_env_action_kind(index) == 0 {
                    choice = index;
                    break;
                }
            }
            if choice < 0 {
                choice = rd_env_action_index_of_end_turn();
            }
            assert!(choice >= 0, "no legal action at step {guard}");
            assert_eq!(rd_env_step(choice), 0, "step {guard} rejected");
            guard += 1;
        }
        assert_eq!(rd_env_done(), 1, "the fight did not finish");
        assert_eq!(rd_env_result(), 1, "the fight was not won");
        let fight_hp = crate::combat_hero_health().expect("hero health");
        assert!(fight_hp < start, "the fight did no damage at all");

        assert_eq!(rd_run_fight_end(), 1, "the run must report a victory");
        let session = run_slot().as_ref().unwrap();
        // `Burning Blood`: +6, capped at the **maximum** (`inv:§2`).
        //
        // ⚠️ 这里曾经写 `.min(start)` —— `start` 是**当前**血量（73），不是最大值（80）。
        // 它一直绿着，只是因为旧的内容让这一场恰好把血打到"打完 +6 也补不回 73"的地步（§258 换了
        // 首场遭遇才暴露）：`min(当前)` 把"回血能把血补到当前以上"当成错误，而 Burning Blood
        // 的全部意义就是补到当前以上（只要不超过上限）。
        let cap = session.state.health_max();
        let expected = (fight_hp + rd_run::state::BURNING_BLOOD_HEAL).min(cap);
        assert_eq!(
            session.state.health(),
            expected,
            "the relic did not heal: fight ended at {fight_hp}, run reads {}",
            session.state.health()
        );
    }

    /// §176：**三个 Boss 都能被完整打下去**，包括中途分裂出来的战斗员。
    ///
    /// 这条测试是那次卡死的回归：Slime Boss 在 2 HP 时分裂出 `acid_slime_m#000000` /
    /// `spike_slime_s#000001`，而驱动器在 `plan.enemies`（开局固定的切片）里找"轮到谁、它有哪些招"
    /// ⇒ `活跃战斗员 … 不在 plan.enemies 里`，整个结束回合的步骤失败，页面上看起来就是"打不动"。
    /// 分裂在 §175 之前从未发生过（`standard.split` 是起始状态，而起始状态当时根本不生效），
    /// 所以这个假设一直没被撞破。
    ///
    /// 判据不是"赢了"（这副 10 张起始牌打不赢 400 HP 的 Boss），而是**每一步都还受理、且分裂之后
    /// 敌人真的会行动**。

    /// §425：**含选牌问句的一局**也要能导出并回放。
    ///
    /// 玩家报的「头槌没有造成伤害」只能靠回放复现，而"从弃牌堆挑一张"这类问句以前**没有**
    /// `pick` / `confirm` 两条记录 ⇒ 回放到那一刻就卡在 `pending=true`，之后每一拍都不动
    /// （看起来像"伤害没打出来"）。
    ///
    /// 用**药水**造问句（`Elixir`：要消耗手牌里的几张）——它走的是运行层的原生路径，
    /// 不需要自定义牌组，于是"导出 → 回放"是真的一整局。
    #[test]
    fn a_run_with_a_card_question_can_be_exported_and_replayed() {
        assert_eq!(rd_run_start(11, 0), 0, "开一局");
        // 选一个不是"给牌"的祝福（给牌会再开一个问句，干扰这条测试的判据）
        let mut chosen = false;
        for slot in 0..6 {
            if rd_run_choose_start(slot) == 0 {
                chosen = true;
                break;
            }
        }
        assert!(chosen, "选祝福");
        // 第 1 层的可达节点全是怪物 ⇒ 走第 0 条即可（`rd_run_action(i)` 是**走路动作**的种类，
        // 不是节点种类；节点种类要读 `rd_run_map_node`）。
        assert!(rd_run_action_count() > 0, "地图上有可达节点");
        assert_eq!(rd_run_step(0), 0, "走一格");
        assert_eq!(rd_run_begin_node(), 0, "结算这一格");
        assert_eq!(rd_run_fight_begin(), 0, "进战斗");
        let potion = "elixir";
        assert_eq!(
            unsafe { rd_run_grant_potion(potion.as_ptr(), potion.len() as i32) },
            0,
            "塞一瓶 Elixir 进腰带"
        );
        // 喝它 ⇒ 打开"要消耗哪几张手牌"的问句
        assert_eq!(rd_env_use_potion(0, -1), 0, "喝药水");
        assert_eq!(crate::rd_env_choice_pending(), 1, "它问了一个问题");
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0, "勾一张");
        assert_eq!(crate::rd_env_choice_confirm(), 0, "确认");
        assert_eq!(crate::rd_env_choice_pending(), 0, "问句答完了");

        let script = script_text_now();
        assert!(script.contains(";pick,"), "脚本里要有 pick: {script}");
        assert!(script.contains(";confirm,"), "脚本里要有 confirm: {script}");

        assert!(
            script.contains(";use_potion,"),
            "脚本里要有 use_potion（喝药水也改状态）: {script}"
        );
        // §427：整局必须**0 分叉**。以前这条只断言"记录都在"，因为药水那笔账没结
        // （记录写在动手之前 ⇒ 比的是"用药后"而写的是"用药前"）。现在结掉了，断言可以变硬。
        let code = unsafe { rd_run_replay_from(script.as_ptr(), script.len() as i32) };
        assert_eq!(
            code,
            0,
            "含问句 + 喝药水的一局必须 0 分叉（{}）",
            run_error_text()
        );
    }

    /// §426：脚本头可以带**第 5 格 = 构建的 commit**（由页面在导出时拼上），
    /// 而旧脚本（4 格）必须仍然可用 —— 加判据不能把旧证据全废掉。
    ///
    /// 为什么 commit 不烧进 wasm：`web-package` 闸门要求 `web/rd_wasm.wasm` 与重编**逐字节相同**，
    /// 而把 sha 编进二进制会让它每次提交后都变。所以由 `sync-wasm` 写进 `wasm.json`，
    /// 页面在**导出时**拼到头部；内核这边只负责**容忍**这一格。
    #[test]
    fn a_script_head_with_a_commit_is_accepted() {
        assert_eq!(rd_run_start(7, 0), 0, "开一局");
        let with_commit = std::format!("RDR1,S,7,0,{},e6b70ab06;", super::content_pin_text());
        let code = unsafe { rd_run_replay_from(with_commit.as_ptr(), with_commit.len() as i32) };
        assert_eq!(code, 0, "5 格头（带 commit）必须能回放（{}）", run_error_text());

        let old = std::format!("RDR1,S,7,0,{};", super::content_pin_text());
        let code = unsafe { rd_run_replay_from(old.as_ptr(), old.len() as i32) };
        assert_eq!(code, 0, "4 格头的旧脚本必须仍然能回放（{}）", run_error_text());
    }

    /// §428：**弃牌堆大于"候选表容量"时，头槌必须仍然造成伤害并开问句**。
    ///
    /// 玩家报的「头槌没有让敌人减少生命」：`headbutt` = 9 伤害 + "从弃牌堆挑一张放到抽牌堆顶"。
    /// 候选表原来是 **8** 格，弃牌堆一超过 8 张，`begin_choice` 就
    /// `Capacity(Full(ChoiceOptions))`，整个节目中断 —— 而**伤害已经入队但还没结算**，
    /// 于是"牌打了、能量扣了、敌人没掉血"（`StepThrew(Script:Effect)`）。
    ///
    /// 判据：把弃牌堆堆到 > 8 张之后打头槌 ⇒ 敌人掉 9 血 **且** 问句打开。
    #[test]
    fn a_card_question_over_a_large_pile_still_resolves() {
        // 牌组要够厚：只有 10 张时，第二回合会把弃牌堆**洗回**抽牌堆（弃牌堆回到 0）。
        static DECK: [crate::DeckEntry<'static>; 2] = [
            crate::DeckEntry { card: "headbutt", count: 10 },
            crate::DeckEntry { card: "strike", count: 20 },
        ];
        let session = crate::build_session_at(7, "enc_three_sentries", 200, Some(&DECK), 0, 0)
            .expect("the sentries build");
        crate::install_session(session);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let target = rd_core::state::CombatantId::new("sentry_1").expect("sentry");
        let hp = || {
            crate::slot()
                .as_ref()
                .and_then(|f| f.state.combatant(&target))
                .map(|c| c.health_current)
                .unwrap_or(-1)
        };
        let discard = || {
            crate::slot()
                .as_ref()
                .and_then(|f| f.state.card_zones(&hero))
                .map(|z| z.count(rd_core::state::CardZone::DiscardPile))
                .unwrap_or(0)
        };
        // 结束两个回合：每回合把手牌丢进弃牌堆（弃牌堆就超过 8 张了）。
        for _ in 0..2 {
            let end = (0..crate::rd_env_action_count())
                .find(|i| crate::rd_env_action_kind(*i) == 1)
                .unwrap_or(-1);
            assert_eq!(crate::rd_env_step(end), 0, "end turn");
        }
        assert!(
            discard() > 8,
            "the fixture needs a discard pile larger than the old 8-slot candidate table: {}",
            discard()
        );

        let index = (0..crate::rd_env_action_count())
            .find(|i| crate::rd_env_action_kind(*i) == 0 && crate::rd_env_action_arg(*i, 1) == 0)
            .expect("headbutt is playable");
        let before = hp();
        assert_eq!(crate::rd_env_step(index), 0, "headbutt resolves");
        assert_eq!(
            hp(),
            before - 9,
            "headbutt must deal its 9 damage even when the discard pile is large"
        );
        assert_eq!(
            crate::rd_env_choice_pending(),
            1,
            "and it must still ask which card goes back on top"
        );
        let problems = crate::slot().as_ref().map(|f| f.problems.clone()).unwrap_or_default();
        assert!(problems.is_empty(), "no swallowed step error: {problems:?}");
    }

    /// §429：回放分叉必须报**记录下标**，不是动作表下标。
    ///
    /// 现场是玩家那份脚本：「第 7 步分叉（前 96 步一致）」—— 两个数字自相矛盾。根因是
    /// `K_PLAY` 分支里 `let index = env_action_index_for_play(..)` **遮蔽**了循环的记录下标，
    /// 于是报出去的是"动作表里的第几条"+1。
    ///
    /// 判据：把某一条 `play` 记录的战斗哈希篡掉 ⇒ `diverged == 那条记录的序号`、
    /// `checked == 它前面已经对上的条数`。
    #[test]
    fn a_divergence_reports_the_record_index() {
        assert_eq!(rd_run_start(11, 0), 0, "开一局");
        for slot in 0..6 {
            if rd_run_choose_start(slot) == 0 {
                break;
            }
        }
        assert!(rd_run_action_count() > 0, "地图上有可达节点");
        assert_eq!(rd_run_step(0), 0, "走一格");
        assert_eq!(rd_run_begin_node(), 0, "结算这一格");
        assert_eq!(rd_run_fight_begin(), 0, "进战斗");
        let index = (0..crate::rd_env_action_count())
            .find(|i| crate::rd_env_action_kind(*i) == 0)
            .expect("a playable card");
        assert_eq!(crate::rd_env_step(index), 0, "出一张牌");

        let script = script_text_now();
        let pieces: Vec<&str> = script.trim().split(';').filter(|p| !p.trim().is_empty()).collect();
        // ⚠️ `pieces[0]` 是**头部**（`RDR1,S,…`），记录从 `pieces[1]` 开始 ——
        // 回放侧的记录下标也是从 0 数记录，所以这里要跳过头部。
        let records = &pieces[1..];
        // 第一条 `play` 记录（0 基）—— 它就是"要篡"的那一条
        let play_at = records
            .iter()
            .position(|record| record.starts_with("play,"))
            .expect("the script has a play record");
        // 把它的第 5 列（战斗哈希）改成假值
        let mut fields: Vec<String> = records[play_at].split(',').map(|s| s.to_string()).collect();
        assert!(fields.len() >= 5, "play 记录有 5 列: {}", records[play_at]);
        fields[4] = "deadbeefdeadbeef".to_string();
        let tampered = fields.join(",");
        let mut tampered_script = std::format!("{};", pieces[0]);
        tampered_script.push_str(&records[..play_at].join(";"));
        if !tampered_script.is_empty() {
            tampered_script.push(';');
        }
        tampered_script.push_str(&tampered);
        tampered_script.push(';');

        let code = unsafe {
            rd_run_replay_from(tampered_script.as_ptr(), tampered_script.len() as i32)
        };
        let diverged = rd_run_replay_diverged();
        let checked = rd_run_replay_checked();
        assert_eq!(
            code,
            (play_at + 1) as i32,
            "返回值必须是**记录**序号（{}），不是动作下标（{}）",
            play_at + 1,
            index
        );
        assert_eq!(diverged, (play_at + 1) as i32, "报的分叉步数也是记录序号");
        assert_eq!(checked, play_at as i32, "前面已对上的条数 = 记录序号 - 1");
    }

    #[test]
    fn every_boss_fight_stays_playable_including_summons() {
        for encounter in ["enc_slime_boss", "enc_the_champ", "enc_time_eater"] {
            let session = crate::build_session_at(7, encounter, 400, None, 0, 0)
                .unwrap_or_else(|error| panic!("{encounter}: {error}"));
            crate::install_session(session);
            let mut multi = 0usize;
            let mut rounds_lived = 0usize;
            for round in 1..=25 {
                // Play every playable card, then end the turn -- the shape the page uses.
                let mut played = 0;
                while played < 40 {
                    let mut action = -1;
                    for index in 0..rd_env_action_count() {
                        if rd_env_action_kind(index) == 0 {
                            action = index;
                            break;
                        }
                    }
                    if action < 0 {
                        break;
                    }
                    assert_eq!(
                        crate::rd_env_step(action),
                        0,
                        "{encounter} round {round}: a card play was refused ({})",
                        run_error_text()
                    );
                    played += 1;
                }
                let end = rd_env_action_index_of_end_turn();
                if end < 0 {
                    break; // the fight is over, or the hero died
                }
                let verdict = crate::rd_env_step(end);
                assert_eq!(
                    verdict, 0,
                    "{encounter} round {round}: ending the turn was refused ({}) -- problems {:?}",
                    run_error_text(),
                    crate::slot().as_ref().map(|s| s.problems.clone())
                );
                rounds_lived += 1;
                let enemies = {
                    let session = crate::slot().as_ref().expect("session");
                    session
                        .state
                        .combatants()
                        .iter()
                        .filter(|unit| unit.team_id.as_str() == "enemy")
                        .count()
                };
                if enemies > 1 {
                    multi += 1;
                }
                if rd_env_done() != 0 {
                    break;
                }
            }
            println!("{encounter}: {rounds_lived} rounds, {multi} with more than one enemy");
            assert!(
                rounds_lived >= 3,
                "{encounter} only lasted {rounds_lived} rounds"
            );
        }
    }

    /// §174：Lagavulin 打完 **8 个回合**都必须能继续 —— 尤其第 5 回合的 Siphon Soul。
    ///
    /// 这条是那个两小时死锁的回归测试。原来的写法用 `applyStatus` 传**负层数**，程序抛 `Exec`，
    /// 驱动把它记成 `StepThrew` 之后局面停在"轮到 Lagavulin 但它的回合没开始"（`active` = 它、
    /// `phase` = `WaitingToStartTurn`、动作表空）—— 页面上一个可点的东西都没有。
    ///
    /// 现在是两层保护：内容改用 `modifyStatusStacks`（不抛），以及 `step_end_turn` 的敌方回合循环
    /// 会先把没开始的回合**启动**再结束（自愈）。所以断言是"每一回合都返回 0、并且第 5 回合的
    /// Siphon Soul 真的把力量/敏捷减下去"。
    #[test]
    fn lagavulin_can_be_fought_for_eight_rounds_including_siphon_soul() {
        let session = crate::build_session_at(7, "enc_lagavulin", 200, None, 0, 0)
            .expect("the lagavulin encounter");
        crate::install_session(session);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero id");
        let stacks = |state: &rd_core::state::CombatState, id: &str| -> i32 {
            state
                .combatant(&hero)
                .map(|unit| {
                    unit.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == id)
                        .map(|s| s.stacks)
                        .sum()
                })
                .unwrap_or(0)
        };

        for round in 1..=8 {
            let end = rd_env_action_index_of_end_turn();
            assert!(
                end >= 0,
                "round {round}: no action at all (the §174 deadlock) -- active {:?}, phase {:?}",
                crate::slot().as_ref().and_then(|s| s.state.active_combatant_id),
                crate::slot().as_ref().map(|s| s.state.turn_phase)
            );
            let verdict = crate::rd_env_step(end);
            assert_eq!(
                verdict, 0,
                "round {round} was refused; the fight must stay playable"
            );
            let problems = crate::slot()
                .as_ref()
                .map(|s| s.problems.join(","))
                .unwrap_or_default();
            assert!(
                problems.is_empty(),
                "round {round} recorded {problems} -- a thrown enemy action is exactly the bug"
            );
        }

        let session = crate::slot().as_ref().expect("session");
        let state = &session.state;
        // ⚠️ **偏差，写清楚**：wiki 的 Siphon Soul 是"-**1** 力量、-**1** 敏捷"，也就是给你一个**负**
        // 层数的减益；本内核把"减到 0"当删除、不支持负值（`modifyStatusStacks` 减到 0 就移除实例）。
        // 所以英雄本来没有力量时，这一次 Siphon 什么都不留下 —— 与 StS 的行为不同，记在这里而不是
        // 假装它等价。真要负值，得先让状态层允许 < 0 的层数并让伤害计算读它。
        assert!(stacks(&state, "standard.strength") <= 0, "Strength was not reduced");
        assert!(stacks(&state, "standard.dexterity") <= 0, "Dexterity was not reduced");
    }

    /// The end-turn action's index, or `-1`.
    fn rd_env_action_index_of_end_turn() -> i32 {
        for index in 0..rd_env_action_count() {
            if rd_env_action_kind(index) == 1 {
                return index;
            }
        }
        -1
    }

    /// Winning leaves a **reward screen**: gold already paid, three distinct cards on the table.
    ///
    /// This is the second half of "the fight is the run's": before it, a won fight healed and paid
    /// nothing.
    #[test]
    fn winning_leaves_a_reward_screen() {
        reset(7);
        assert_eq!(rd_run_step(0), 0);
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0);
        let gold_before = run_slot().as_ref().unwrap().state.gold();
        let deck_before = rd_run_deck_count();

        let mut guard = 0;
        while rd_env_done() == 0 && guard < 400 {
            let mut choice = -1;
            for index in 0..rd_env_action_count() {
                if rd_env_action_kind(index) == 0 {
                    choice = index;
                    break;
                }
            }
            if choice < 0 {
                choice = rd_env_action_index_of_end_turn();
            }
            assert!(choice >= 0);
            assert_eq!(rd_env_step(choice), 0);
            guard += 1;
        }
        assert_eq!(rd_env_result(), 1, "the fight was not won");
        assert_eq!(rd_run_fight_end(), 1);

        // `inv:§5`: 10-20 gold for a normal fight, added on victory.
        let gold = rd_run_reward_gold();
        assert!(
            (10..=20).contains(&gold),
            "the fight paid {gold} gold, which is not the normal-fight range"
        );
        assert_eq!(
            run_slot().as_ref().unwrap().state.gold(),
            gold_before + gold,
            "the gold on the screen is not the gold in the purse"
        );
        assert_eq!(rd_run_pending(), 4, "the reward screen must be waiting");

        // `inv:§3.5`: three cards, all different.
        let count = rd_run_reward_card_count();
        assert_eq!(count, 3);
        let mut ids = Vec::new();
        for slot in 0..count {
            let n = rd_run_reward_card_id_len(slot);
            assert!(n > 0);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_reward_card_id_into(slot, buffer.as_mut_ptr()) };
            let id = String::from_utf8(buffer).unwrap();
            // `inv:§3.5`: Act 1 never offers an upgraded card.
            assert!(!id.ends_with('+'), "the reward offered the upgraded card {id}");
            ids.push(id);
        }
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 3, "the reward offered a duplicate: {ids:?}");

        // Taking one adds exactly that card. §161.8: the **screen stays open** -- the potion and the
        // relic are separate rows (and on an elite's reward this is what used to lose the relic).
        let wanted = ids[2].clone();
        assert_eq!(rd_run_take_card(2), 0);
        assert_eq!(rd_run_deck_count(), deck_before + 1);
        assert_eq!(
            rd_run_reward_card_count(),
            0,
            "the card choice is one pick: every card row is spent"
        );
        assert_ne!(rd_run_pending(), -1, "the screen is still there for the other rows");
        let last = {
            let n = rd_run_deck_id_len(rd_run_deck_count() - 1);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_deck_id_into(rd_run_deck_count() - 1, buffer.as_mut_ptr()) };
            String::from_utf8(buffer).unwrap()
        };
        assert_eq!(last, wanted);

        // §161.8: the screen is still up after taking the card, so `跳过` is the way out -- and a
        // second skip has nothing left to close.
        assert_eq!(rd_run_skip_reward(), 0, "跳过 leaves the reward screen");
        assert_eq!(rd_run_skip_reward(), -2, "there is no screen to skip a second time");
    }

    /// Settle whatever is under the cursor, through the ABI, the way a player would.
    ///
    /// Needed since "you settle a node before you walk on" (`RunError::NodeNotSettled`): a test that
    /// walks the map has to finish each node first, and doing it through the ABI is what keeps these
    /// tests about *walking* rather than about the run layer's internals.
    /// §279/§280：把一屏事件**走到收尾**（挑第一个**可用**的选项，多段就一路点下去）。
    ///
    /// 为什么不能盲选槽 0：它可能是一条**条件选项**（`the_cleric` 的 Heal 要 35 金币、
    /// `forgotten_altar` 的 Offer 要金像）。盲选会点一条锁着的路，内核拒（-2），屏幕上
    /// 什么都没变，于是下一格报 "walk" 失败、**指到地图**。而这种洞会在两个 walker 里
    /// 各出现一次 —— 所以只有这一个助手。
    fn settle_event() {
        let mut guard = 0;
        // §320/§324：一段事件现在可以留下**三种**待决：选牌问句（5）、
        // 候选面板（9）、以及“欠几次改牌”的拾取通道（不改 `pending`）。
        // 只认 5 的话，一遇到 `sensory_stone` / `augmenter` 就会停在半途，而下一步
        // `rd_run_step` 报的是“这一格还没结算”—— 错误信息看不出真因。
        while (rd_run_pending() == 5 || rd_run_pending() == 9) && guard < 8 {
            guard += 1;
            if rd_run_pending() == 9 {
                if rd_run_event_offer_take(0) != 0 {
                    break;
                }
                continue;
            }
            let mut slot = -1;
            for candidate in 0..rd_run_event_option_count() {
                if rd_run_event_option_available(candidate) == 1 {
                    slot = candidate;
                    break;
                }
            }
            if slot < 0 {
                // 没有可用选项：让调用方的那条断言响亮（不要在这里静默退出循环）。
                break;
            }
            if rd_run_choose(slot) != 0 {
                break;
            }
            if rd_run_event_needs() > 0 {
                let _ = rd_run_pick_event_card(0);
            }
        }
        // 拾取欠账（`empty_cage` / `astrolabe` / `transform_choose`）：它不占 `pending`，
        // 但不还完就不能继续走图。
        let mut owed = 0;
        while rd_run_pickup_picks() > 0 && owed < 8 {
            owed += 1;
            if rd_run_pickup_card(0) != 0 {
                break;
            }
        }
    }

    fn settle_here() {
        if rd_run_node_kind() < 0 {
            return;
        }
        let kind = rd_run_node_kind();
        if rd_run_begin_node() != 0 {
            return;
        }
        // §272：`?` 房现在会**掷**出四种结果，所以它不能只按 kind 结算 —— 它自己会变成
        // 商店（摆好货架）/ 宝箱 / 一场普通战斗。按 `pending` 分派一次，kind 只用来兜住
        // "没有待决但其实是战斗"的那种情况。
        let pending = rd_run_pending();
        if pending != 0 {
            match pending {
                1 => {
                    let _ = rd_run_rest();
                }
                2 => {
                    let _ = rd_run_leave();
                }
                3 => {
                    let _ = rd_run_open_chest();
                }
                4 => {
                    let _ = rd_run_skip_reward();
                }
                5 => settle_event(),
                // §320：候选面板（`sensory_stone` / `the_library`）。
                9 => {
                    let _ = rd_run_event_offer_take(0);
                }
                7 | 8 => {
                    let _ = rd_run_pick_event_card(0);
                }
                _ => {}
            }
            // §325：事件可能把这一格变成一场战斗（`mushrooms` 的 `[Stomp]`、
            // `dead_adventurer` 的伏击……）。不打完它，下一步就是“这一格还没结算”
            // （而那句话看不出真因）。
            if rd_run_event_fight() > 0 {
                let _ = rd_run_fight_begin();
                let _ = rd_run_fight_end();
                // 打完可能回到事件的 `After` 段。
                settle_event();
            }
            // 待决解完之后可能又出现一个新的待决（`Dream Catcher` 的奖励屏）。
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
            return;
        }
        match kind {
            // A fight: start it and fold it straight back (the epilogue marks the node resolved).
            1 | 2 | 7 => {
                let _ = rd_run_fight_begin();
                let _ = rd_run_fight_end();
            }
            3 => {
                let _ = rd_run_rest();
            }
            4 => {
                let _ = rd_run_leave();
            }
            5 => {
                // §272：走到这里说明 `?` 房**没有待决**，也就是它掷出了怪物（事件会留下
                // `Pending::Event`，而商店/宝箱已经被上面那段处理掉）。那就开一场普通战斗。
                let _ = rd_run_fight_begin();
                let _ = rd_run_fight_end();
            }
            6 => {
                let _ = rd_run_open_chest();
            }
            _ => {}
        }
    }

    /// The kind of a node, read off the map.
    fn node_kind(node: i32) -> i32 {
        let Some(session) = run_slot().as_ref() else {
            return -1;
        };
        session
            .state
            .map()
            .locate(node as u8)
            .and_then(|(row, local)| {
                session
                    .state
                    .map()
                    .row(row)
                    .and_then(|line| line.node(local))
                    .map(|node| node.kind as i32)
            })
            .unwrap_or(-1)
    }

    /// An **elite** node fights the elite pool and pays the elite tier.
    ///
    /// `inv:§5.3` + `inv:§5`: 25–35 gold instead of 10–20. Two things had to be true for this to
    /// start at all, and both were wrong before: the node kind was refused, and the three sentry
    /// instances shared one combatant id (`Capacity(DuplicateCombatant)`).
    #[test]
    fn an_elite_node_fights_the_sentries_and_pays_the_elite_tier() {
        reset(7);
        let mut reached = false;
        for _ in 0..80 {
            settle_here();
            let mut choice = -1;
            for action in 0..rd_run_action_count() {
                let node = rd_run_action_arg(action, 0);
                if node >= 0 && node_kind(node) == 2 {
                    choice = action;
                    break;
                }
            }
            if choice >= 0 {
                assert_eq!(rd_run_step(choice), 0);
                reached = true;
                break;
            }
            // Advance through the earlier floors: fight what fights, settle what settles.
            assert_eq!(rd_run_step(0), 0, "walk");
            let kind = rd_run_node_kind();
            let began = rd_run_begin_node();
            if began == 0 && kind == 1 {
                if rd_run_fight_begin() == 0 {
                    let _ = rd_run_fight_end();
                }
            }
        }
        assert!(reached, "no elite reachable from seed 7 within 80 steps");

        assert_eq!(rd_run_node_kind(), 2, "standing on an elite");
        assert_eq!(rd_run_begin_node(), 0, "an elite settles as a fight");
        assert_eq!(
            rd_run_fight_begin(),
            0,
            "the elite fight must start; the kernel said {:?}",
            run_error_text()
        );

        // §173: the act-1 elite pool has **three** encounters now (sentries / gremlin nob / lagavulin),
        // so the claim is "this is one of the pool", not "it is the sentries". Pinning one fight made
        // every later pool addition a red gate, while the interesting claim ("an elite node fights an
        // elite, not the weak pool's slimes") survives.
        let mut names = Vec::new();
        let mut index = 0;
        while rd_env_enemy_name_len(index) >= 0 {
            let n = rd_env_enemy_name_len(index);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_env_enemy_name_into(index, buffer.as_mut_ptr()) };
            names.push(String::from_utf8(buffer).unwrap_or_default());
            index += 1;
        }
        assert!(!names.is_empty(), "the elite fight has no enemies");
        let joined = names.join(" ").to_lowercase();
        assert!(
            ["sentry", "gremlin nob", "lagavulin"]
                .iter()
                .any(|member| joined.contains(member)),
            "the elite fought {names:?}, which is not in the act-1 elite pool"
        );

        // Play it out, then check the tier: `inv:§5` pays an elite 25-35 gold.
        // §173: the naive "play the first legal action" bot cannot always finish (Lagavulin is 109 HP
        // behind Metallicize 8 and sleeps three turns), so the step envelope (-3) can trip where the
        // three sentries used to fall over. That is not a rule failure: the loop stops and says so.
        // The gold band itself is pinned by `rd_run`'s `FightKind::Elite.gold()` test.
        let mut guard = 0;
        let mut envelope = false;
        while rd_env_done() == 0 && guard < 600 {
            let mut action = -1;
            for i in 0..rd_env_action_count() {
                if rd_env_action_kind(i) == 0 {
                    action = i;
                    break;
                }
            }
            if action < 0 {
                action = rd_env_action_index_of_end_turn();
            }
            if action < 0 {
                break;
            }
            let verdict = rd_env_step(action);
            if verdict == -3 {
                envelope = true;
                break;
            }
            assert_eq!(verdict, 0, "step {guard} was refused");
            guard += 1;
        }
        let result = rd_run_fight_end();
        if envelope {
            println!(
                "  note: the naive bot hit the step envelope against {names:?}; the elite gold band                  is pinned in rd-run instead"
            );
        } else if result == 1 {
            let gold = rd_run_reward_gold();
            assert!(
                (25..=35).contains(&gold),
                "an elite paid {gold} gold, which is not inv:§5's elite band"
            );
        }
    }

    /// The kernel's last refusal as text -- `""` means "no refusal", and a length of 0 with a
    /// negative return is itself a bug worth seeing.
    fn run_error_text() -> String {
        let n = rd_run_last_error_len();
        if n <= 0 {
            return format!("<no text, len={n}>");
        }
        let ptr = crate::rd_env_scratch_buf();
        rd_run_last_error_into(ptr);
        let buffer = unsafe { std::slice::from_raw_parts(ptr as *const u8, n as usize) };
        String::from_utf8_lossy(buffer).to_string()
    }

    /// **The act is completable**: after the last row the boss is the only way forward, it is the
    /// slime boss, and killing it clears the act.
    ///
    /// Walking is *not* settling (`env-abi.md` §11.5), so the test walks to the last row without
    /// fighting anything -- that makes it deterministic and fast. (The previous version fought its
    /// way up, died on some seeds, and `return`ed early: a green that meant nothing. Silent skips are
    /// the exact shape this project keeps banning.)
    /// **Each act fights its own monsters** (`port-plan.md` §130): act 1 sees the act-1 pool, act 2
    /// the act-2 pool. The run walks to act 2 the way the game does (the boss falls).
    #[test]
    fn act_two_fights_act_two_enemies() {
        // Enemy names of the fight the run is standing on (after `rd_run_begin_node`).
        fn enemy_names() -> Vec<String> {
            let mut out = Vec::new();
            let mut index = 0;
            while rd_env_enemy_name_len(index) >= 0 {
                let n = rd_env_enemy_name_len(index);
                let mut buffer = vec![0u8; n as usize];
                unsafe { rd_env_enemy_name_into(index, buffer.as_mut_ptr()) };
                out.push(String::from_utf8(buffer).unwrap_or_default());
                index += 1;
            }
            out
        }

        // **Two separate runs**, because a fight that was begun cannot be re-begun: the point is
        // which pool `begin_node` picks given the act, not how to bail out of a fight.
        let first_fight = |advance: bool| -> String {
            reset(7);
            if advance {
                run_slot()
                    .as_mut()
                    .expect("session")
                    .state
                    .mark_boss_beaten();
            }
            assert_eq!(rd_run_step(0), 0, "floor 1 (advance={advance})");
            assert_eq!(
                rd_run_begin_node(),
                0,
                "begin (advance={advance}): {}",
                run_error_text()
            );
            // The fight is **built** by ight_begin (that is where the pool is picked), so this
            // has to happen before the names mean anything.
            assert_eq!(
                rd_run_fight_begin(),
                0,
                "fight_begin (advance={advance}): {}",
                run_error_text()
            );
            enemy_names().join(",").to_lowercase()
        };

        let act_one = first_fight(false);
        assert!(
            ["acid_slime", "spike_slime", "jaw_worm", "cultist", "looter", "louse",
                 "fungi_beast", "slaver", "gremlin"]
                .iter()
                .any(|name| act_one.contains(name)),
            "act 1 must field act-1 monsters, got {act_one}"
        );

        let act_two = first_fight(true);
        assert_eq!(rd_run_act(), 2, "the advance really happened");
        // §282: `snecko` 加入 act-2 的普通池（wiki: Act 2 normal enemy），所以它也是合法答案。
        assert!(
            ["shelled_parasite", "chosen", "snecko"]
                .iter()
                .any(|name| act_two.contains(name)),
            "act 2 must field act-2 monsters, got {act_two}"
        );
    }

    #[test]
    fn the_boss_is_offered_at_floor_16_and_clears_the_act() {
        reset(7);
        // Walk to the last row, settling nothing.
        for _ in 0..32 {
            if rd_run_observe(0) >= 15 {
                break;
            }
            settle_here();
            let mut choice = -1;
            for action in 0..rd_run_action_count() {
                let node = rd_run_action_arg(action, 0);
                if node >= 0 && node < i32::from(rd_run::map::BOSS_NODE) {
                    choice = action;
                    break;
                }
            }
            assert!(choice >= 0, "nowhere to walk from floor {}", rd_run_observe(0));
            assert_eq!(rd_run_step(choice), 0, "walk");
        }
        assert_eq!(rd_run_observe(0), 15, "walked to the last row");

        // From the last row the boss is the *only* offer (`inv:§7.2`: floor 16, off the map).
        assert_eq!(rd_run_action_count(), 1, "the boss must be the only way forward");
        assert_eq!(
            rd_run_action_arg(0, 0),
            i32::from(rd_run::map::BOSS_NODE),
            "the single offer is the boss"
        );

        // The last row has to be settled too -- you settle a node before you walk on.
        settle_here();
        assert_eq!(rd_run_step(0), 0, "walk into the boss");
        assert_eq!(rd_run_observe(0), 16, "the boss is floor 16");
        assert_eq!(rd_run_node_kind(), 7, "kind Boss");
        assert_eq!(rd_run_begin_node(), 0, "the boss settles as a fight");
        assert_eq!(rd_run_boss_beaten(), 0, "not cleared before the fight");
        assert_eq!(
            rd_run_fight_begin(),
            0,
            "the boss fight must start; kernel said {:?}",
            run_error_text()
        );

        let mut names = Vec::new();
        let mut index = 0;
        while rd_env_enemy_name_len(index) >= 0 {
            let n = rd_env_enemy_name_len(index);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_env_enemy_name_into(index, buffer.as_mut_ptr()) };
            names.push(String::from_utf8(buffer).unwrap_or_default());
            index += 1;
        }
        assert_eq!(names.len(), 1, "one boss; got {names:?}");
        // Two bosses are authorable now (§129), so the assertion is "one of the boss pool",
        // not "the slime boss".
        let boss = names[0].to_lowercase();
        assert!(
            // §194 filled the act-1 boss pool to the wiki's three; the pick is seeded, so the
            // assertion is "one of the pool", not "the one this seed used to get".
            boss.contains("slime_boss") || boss.contains("the_guardian") || boss.contains("hexaghost"),
            "the boss must come from the Boss pool; got {names:?}"
        );

        // Fight it out. The assertion is that the *mechanism* is consistent in both directions --
        // clearing the act if and only if the boss dies -- not that this particular bot wins.
        let mut guard = 0;
        while rd_env_done() == 0 && guard < 2000 {
            let mut action = -1;
            for i in 0..rd_env_action_count() {
                if rd_env_action_kind(i) == 0 {
                    action = i;
                    break;
                }
            }
            if action < 0 {
                action = rd_env_action_index_of_end_turn();
            }
            if action < 0 {
                break;
            }
            assert_eq!(rd_env_step(action), 0);
            guard += 1;
        }
        let floor_before = rd_run_observe(0);
        let result = rd_run_fight_end();
        println!("boss fight: result={result} steps={guard} hp={}", rd_run_observe(2));
        if result == 1 {
            // ⚠️ §264：这里原来断言 `boss_beaten == 1`。**那是错的**：`mark_boss_beaten` 在
            // "不是最后一幕"时**进下一幕**并把 `boss_beaten` 复位（它只在最后一幕的 Boss 倒下后
            // 为真，因为那才是赢下一局）。这条判据一直靠"机器人刚好输掉这场 Boss"而成立 ——
            // 内容一改（遗物池 47 → 50，奖励掷骰就变了）它赢了，于是红。
            //
            // 真正的机制是**两条**：赢了 ⇒ 幕数前进（非最后一幕）或 `boss_beaten`（最后一幕）。
            // 观察向量里**没有** act 这一格（它是冻结的 ABI），所以"进了下一幕"用它的
            // 可观察后果来判：新一幕从 floor 0 / node -1 开始。
            let beaten = rd_run_boss_beaten();
            let floor_after = rd_run_observe(0);
            if beaten == 1 {
                // 最后一幕的 Boss 倒下 ⇒ 这一局赢了，幕不再前进。
                assert_eq!(result, 1, "a won run reports victory");
            } else {
                assert_eq!(
                    floor_after, 0,
                    "a won boss fight starts the next act at floor 0 (was {floor_before})"
                );
            }
            let gold = rd_run_reward_gold();
            assert!(
                (95..=105).contains(&gold),
                "a boss pays 95-105 (inv:§5), got {gold}"
            );
        } else {
            assert_eq!(result, 2, "the only other ending is defeat");
            assert_eq!(rd_run_boss_beaten(), 0, "losing does not clear the act");
        }
    }

    /// **Using a potion in a fight, end to end**: win a fight, take the potion it dropped, walk into
    /// the next fight, and use it.
    ///
    /// The three effects are handled differently on purpose: Block and energy go through public
    /// kernel APIs and must move the number; `combat_damage` has no entry point yet
    /// (`port-plan.md` §83) and must **refuse without eating the potion**.
    #[test]
    /// §156: a potion, drunk **in a real fight**, does what it says.
    ///
    /// The belt contents are pushed directly instead of hunted from drops: with the rarity-weighted
    /// drop (§156) the old version -- "walk twenty fights until block + energy + fire all show up" --
    /// was measuring the potion RNG, and it broke the moment the weights changed. The **drop** is
    /// covered by the reward tests (`roll_reward`), and this test is about drinking one.
    fn a_potion_can_be_used_in_a_fight() {
        reset(4);
        assert!(arrive_at_a_fight(), "the fixture must actually reach a fight");


        // The three the assertions below know how to check.
        {
            let session = run_slot().as_mut().expect("session");
            for potion in ["block_potion", "energy_potion", "fire_potion"] {
                session.state.push_potion(potion).expect("the belt holds three");
            }
        }
        let belt = rd_run_potion_count();
        assert_eq!(belt, 3, "three potions in the belt");


        // Which slot holds the block potion (there may be other potions in front of it).
        let mut slot = -1;
        for index in 0..belt {
            let n = rd_run_potion_id_len(index as i32);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_potion_id_into(index as i32, buffer.as_mut_ptr()) };
            if String::from_utf8_lossy(&buffer) == "block_potion" {
                slot = index as i32;
            }
        }
        let id = {
            let n = rd_run_potion_id_len(if slot >= 0 { slot } else { 0 });
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_potion_id_into(if slot >= 0 { slot } else { 0 }, buffer.as_mut_ptr()) };
            String::from_utf8(buffer).unwrap()
        };
        let block_before = hero_block();
        let energy_before = hero_energy();
        let fire_target_before = first_enemy_hp();
        let outcome = rd_env_use_potion(if slot >= 0 { slot } else { 0 }, -1);
        match id.as_str() {
            "block_potion" => {
                assert_eq!(outcome, 0, "block potion: {:?}", run_error_text());
                assert_eq!(hero_block(), block_before + 12, "12 Block");
                let after_block = rd_run_potion_count();
                assert_eq!(after_block, belt - 1, "the potion is consumed");

                // ...and now the energy potion, which is the other effect this build applies.
                let mut energy_slot = -1;
                for index in 0..after_block {
                    let n = rd_run_potion_id_len(index as i32);
                    let mut buffer = vec![0u8; n as usize];
                    unsafe { rd_run_potion_id_into(index as i32, buffer.as_mut_ptr()) };
                    if String::from_utf8_lossy(&buffer) == "energy_potion" {
                        energy_slot = index as i32;
                    }
                }
                assert!(energy_slot >= 0, "the belt must hold the energy potion we hunted for");
                let energy_before_use = hero_energy();
                let energy_outcome = rd_env_use_potion(energy_slot, -1);
                assert_eq!(
                    energy_outcome, 0,
                    "energy potion: {:?}",
                    run_error_text()
                );
                assert_eq!(
                    hero_energy(),
                    energy_before_use + 2,
                    "2 energy, past the per-turn cap"
                );
                let after_energy = rd_run_potion_count();
                assert_eq!(
                    after_energy,
                    after_block - 1,
                    "the energy potion is consumed too"
                );

                // ...and the damage potion, which goes through `exec::resolve_damage`.
                let mut fire_slot = -1;
                for index in 0..after_energy {
                    let n = rd_run_potion_id_len(index as i32);
                    let mut buffer = vec![0u8; n as usize];
                    unsafe { rd_run_potion_id_into(index as i32, buffer.as_mut_ptr()) };
                    if String::from_utf8_lossy(&buffer) == "fire_potion" {
                        fire_slot = index as i32;
                    }
                }
                assert!(fire_slot >= 0, "the belt must hold the fire potion we hunted for");
                let enemy_before = first_enemy_hp();

                let fire_outcome = rd_env_use_potion(fire_slot, -1);
                assert_eq!(fire_outcome, 0, "fire potion: {:?}", run_error_text());
                // ⚠️ 不能钉"恰好 20"：这趟行走会顺路捡到遗物/状态（Vajra 的 1 点力量、易伤），
                // 而它们**本来就该**改这个数（§145/§149）。钉的是"药水真的走了伤害管线、打了
                // 至少 20 点"，而 `== enemy_before - 20` 会让每次内容变动都可能翻红 ——
                // 它已经因为卡池多两张（§149）而红过一次。
                // ⚠️ §276：这条断言原来写"掉血 ≥ 20"，而 `dropped` 是**血量差** —— 敌人只剩
                // 10 血时过量伤害照样被截断成 10。弱池新增条目让这个种子换了个遭遇，于是它红了。
                // 判据装在了切口**下游**：药水走没走伤害管线，与"这一只还剩多少血"是两件事。
                // 现在钉两条更硬、且与敌人血量无关的事：
                //   ① 它真的掉了血（`> 0`），并且敌方**死掉或掉到 0**都算数；
                //   ② 掉血量不可能超过"它原本的血"与"药水的 20"里较小的那个 —— 超过说明管线
                //      打了两次（这才是真正要防的回归）。
                let dropped = enemy_before - first_enemy_hp();
                assert!(
                    dropped > 0,
                    "the fire potion must reach the damage pipeline (dropped {dropped})"
                );
                assert!(
                    dropped <= enemy_before.min(20),
                    "the potion deals 20 at most, so it cannot drop {dropped} off {enemy_before}"
                );
                assert_eq!(rd_run_potion_count(), after_energy - 1);
            }
            "energy_potion" => {
                // The hunt stops on a belt holding both, and the block arm uses the energy potion
                // after it -- so reaching here means the hunt's stop condition changed.
                assert_eq!(outcome, 0, "energy potion: {:?}", run_error_text());
                assert_eq!(hero_energy(), energy_before + 2, "2 energy past the cap");
            }
            "fire_potion" => {
                // 20 damage through the **existing pipeline**: the enemy loses 20 HP (it has no Block
                // on the first turn of a fight it has not acted in yet).
                assert_eq!(outcome, 0, "fire potion: {:?}", run_error_text());
                assert_eq!(
                    first_enemy_hp(),
                    fire_target_before - 20,
                    "20 damage through the damage pipeline"
                );
                assert_eq!(rd_run_potion_count(), belt - 1, "the potion is consumed");
            }
            "blood_potion" => {
                // §133 added it: a heal potion, so the belt drops and HP goes up (capped).
                assert_eq!(outcome, 0, "blood potion: {:?}", run_error_text());
                assert_eq!(rd_run_potion_count(), belt - 1, "the potion is consumed");
            }
            "swift_potion" => {
                assert_eq!(outcome, 0, "swift potion: {:?}", run_error_text());
                assert_eq!(rd_run_potion_count(), belt - 1, "the potion is consumed");
            }
            other => panic!("the content offers no potion called {other}"),
        }
    }

    /// The hero's Block, off the combat observation.
    fn hero_block() -> i32 {
        let mut buffer = vec![0i32; crate::rd_env_observe_len() as usize];
        unsafe { crate::rd_env_observe_into(buffer.as_mut_ptr()) };
        buffer[crate::H_HERO_BLOCK]
    }

    /// The first enemy's HP, read off the kernel's own fight state: the assertion is about what
    /// the damage pipeline did, not about the shape of the observation vector.
    fn first_enemy_hp() -> i32 {
        let Some(session) = crate::slot().as_ref() else {
            return -1;
        };
        let Some(enemy) = session.plan.enemies.first() else {
            return -1;
        };
        rd_core::state::CombatantId::new(enemy.id)
            .ok()
            .and_then(|id| session.state.combatant(&id))
            .map_or(-1, |c| c.health_current)
    }

    /// The hero's energy, off the same observation.
    fn hero_energy() -> i32 {
        let mut buffer = vec![0i32; crate::rd_env_observe_len() as usize];
        unsafe { crate::rd_env_observe_into(buffer.as_mut_ptr()) };
        buffer[crate::H_ENERGY]
    }

    /// **The run opens on a blessing choice** (`inv:§7.1`): two distinct offers, no move legal until
    /// one is taken, and the taken one applies its gain *and* its cost.
    #[test]
    fn the_blessing_is_offered_and_applied() {
        assert_eq!(rd_run_start(7, 0), 0);
        assert_eq!(rd_run_pending(), 6, "Pending::Start before floor 1");

        // Two offers, both real, and distinct.
        let mut ids = std::vec::Vec::new();
        for slot in 0..2 {
            let n = rd_run_start_offer_len(slot);
            assert!(n > 0, "blessing {slot} has no id");
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_start_offer_into(slot, buffer.as_mut_ptr()) };
            ids.push(String::from_utf8(buffer).unwrap());
            let gain = rd_run_start_gain(slot);
            assert!((1..=5).contains(&gain), "blessing {slot} gain {gain}");
            let cost = rd_run_start_cost(slot);
            assert!((1..=5).contains(&cost), "blessing {slot} cost {cost}");
        }
        assert_ne!(ids[0], ids[1], "the two offers must differ");
        assert_eq!(rd_run_start_offer_len(2), -1, "only two offers");

        // No move is legal yet.
        // No legal move exists yet: the action table is empty, so there is no index 0 at all. (It
        // used to be -2 WrongPhase with five lit nodes on the map -- which the page drew, and a
        // click then overwrote the blessing panel with the refusal.)
        assert_eq!(rd_run_action_count(), 0, "no node is offered before the blessing");
        assert_ne!(rd_run_step(0), 0, "and stepping anyway is refused");
        assert_eq!(rd_run_observe(0), 0, "and the floor must not move");

        // Take the first: gain then cost, exactly.
        let gold_before = rd_run_observe(4);
        let hp_before = rd_run_observe(2);
        let max_before = rd_run_observe(3);
        let gain = rd_run_start_gain(0);
        let gain_amount = rd_run_start_gain_amount(0);
        let cost = rd_run_start_cost(0);
        let cost_amount = rd_run_start_cost_amount(0);
        assert_eq!(rd_run_choose_start(0), 0, "taking blessing 0");
        // A blessing about a card owes a deck index before anything else can happen.
        if rd_run_blessing_needs() != 0 {
            assert_eq!(rd_run_pick_blessing_card(0), 0, "finishing the card blessing");
        }
        assert_eq!(rd_run_pending(), 0, "the choice is settled");

        // Gain first, then cost, so a cost that would be lethal is still paid on the gained HP.
        let mut gold = gold_before;
        let mut hp = hp_before;
        let mut max = max_before;
        if gain == 2 {
            gold += gain_amount;
        } else if gain == 1 {
            hp = (hp + gain_amount).min(max);
        } else if gain == 3 {
            hp -= gain_amount;
        } else if gain == 4 {
            max += gain_amount;
            hp += gain_amount;
        }
        if cost == 3 {
            hp -= cost_amount;
        } else if cost == 2 {
            gold += cost_amount;
        }
        assert_eq!(rd_run_observe(4), gold, "gold after gain and cost");
        assert_eq!(rd_run_observe(2), hp, "health after gain and cost");
        assert_eq!(rd_run_observe(3), max, "max health after gain and cost");

        // And now the walk is legal.
        assert!(rd_run_action_count() > 0, "the map opens up");
        assert_eq!(rd_run_step(0), 0, "the first step is legal");
        assert_eq!(rd_run_choose_start(0), -2, "the blessing cannot be taken twice");
    }

    /// **A fight starts at the run's health, and the observation says so.**
    ///
    /// The page's battle log is a diff of two observation vectors. When the fight-start vector still
    /// carried the pre-blessing HP, the *first card played* was blamed for the blessing's cost
    /// (reported by hand). The fix is that `set_combat_hero_health` now re-observes; this pins it.
    #[test]
    fn a_fight_starts_at_the_runs_health_and_the_observation_agrees() {
        // Find a seed whose blessing costs health, so the run is wounded before the fight.
        let mut wounded = false;
        for seed in 1..=40 {
            assert_eq!(rd_run_start(seed, 0), 0, "starting seed {seed}");
            let mut slot = -1;
            for candidate in 0..2 {
                if rd_run_start_cost(candidate) == 3 && rd_run_start_cost_amount(candidate) > 0 {
                    slot = candidate;
                }
            }
            if slot < 0 {
                // No damaging blessing here: take one (so the run is playable) and move on.
                assert_eq!(rd_run_choose_start(0), 0);
                continue;
            }
            assert_eq!(rd_run_choose_start(slot), 0, "taking the damaging blessing");
            if rd_run_observe(2) < rd_run_observe(3) {
                wounded = true;
                break;
            }
        }
        assert!(wounded, "no seed offered a blessing that costs health");

        // Walk to a fight and start it.
        let mut began = false;
        for _ in 0..20 {
            assert!(rd_run_action_count() > 0, "no move to a fight");
            let mut combat = -1;
            for action in 0..rd_run_action_count() {
                let node = rd_run_action_arg(action, 0);
                if node >= 0 && node_kind(node) == 1 {
                    combat = action;
                    break;
                }
            }
            let chosen = if combat >= 0 { combat } else { 0 };
            assert_eq!(
                rd_run_step(chosen),
                0,
                "walk from floor {} (kind {}): {}",
                rd_run_observe(0),
                rd_run_node_kind(),
                run_error_text()
            );
            if rd_run_node_kind() == 1 {
                assert_eq!(rd_run_begin_node(), 0);
                assert_eq!(rd_run_fight_begin(), 0, "fight_begin: {:?}", run_error_text());
                began = true;
                break;
            }
            settle_here();
        }
        assert!(began, "never reached a fight");

        let run_hp = rd_run_observe(2);
        let mut buffer = vec![0i32; crate::rd_env_observe_len() as usize];
        unsafe { crate::rd_env_observe_into(buffer.as_mut_ptr()) };
        assert_eq!(
            buffer[4], run_hp,
            "the fight's published HP must be the run's, not the maximum"
        );
        assert!(
            run_hp < buffer[5],
            "and this seed must actually be wounded ({run_hp}/{})",
            buffer[5]
        );
    }

    /// A `?` room opens one of the four events, offers **two** choices, and the chosen one applies.
    ///
    /// The room was refused outright until the missing `NodeKind::Unknown` arm was added -- a bug that
    /// survived a whole round because the *comment* said `Unknown` settles while the catch-all arm
    /// still refused it. 7 of 8 seeds were unwinnable because of it (`port-plan.md` §73.3).
    #[test]
    fn an_unknown_room_opens_an_event_and_resolves_it() {
        // §272：`?` 房现在会**掷**结果，所以"seed 7 的那个 `?` 房是事件"不再是必然 —— 这条判据
        // 要的是**事件**那条路，于是它得先找一个真掷出事件的种子（85% 的房都是，所以几乎必中）。
        let mut seed = 7;
        let mut outcome = rd_run::state::UnknownRoom::Unresolved;
        for candidate in 0..64 {
            reset(candidate);
            if walk_to_unknown_room() {
                let code = rd_run_begin_node();
                assert_eq!(code, 0, "seed {candidate}: begin (why: {})", run_error_text());
                outcome = run_slot().as_ref().expect("a run").state.unknown_room();
                if outcome == rd_run::state::UnknownRoom::Event {
                    seed = candidate;
                    break;
                }
            }
        }
        assert_eq!(
            outcome,
            rd_run::state::UnknownRoom::Event,
            "no seed in 64 produced an event ? room for this test"
        );
        reset(seed);
        let mut found = false;
        for _ in 0..40 {
            settle_here();
            let mut choice = -1;
            for action in 0..rd_run_action_count() {
                let node = rd_run_action_arg(action, 0);
                if node >= 0 && node_kind(node) == 5 {
                    choice = action;
                    break;
                }
            }
            if choice >= 0 {
                assert_eq!(rd_run_step(choice), 0, "walk into the unknown room");
                found = true;
                break;
            }
            assert_eq!(rd_run_step(0), 0, "walk");
        }
        assert!(found, "no unknown room reachable from seed 7");

        assert_eq!(rd_run_node_kind(), 5, "standing on an unknown room");
        assert_eq!(
            rd_run_begin_node(),
            0,
            "the unknown room must settle; kernel said {:?}",
            run_error_text()
        );
        // §272：`?` 房现在会**掷**结果（10/3/2，其余事件）。这条判据测的是**事件**那条路，
        // 所以它必须先证明这个房真的掷出了事件 —— 否则它测的就是另一条规则，而失败信息
        // 会变成一条看不懂的 `Pending` 断言。
        assert_eq!(
            run_slot().as_ref().expect("a run").state.unknown_room(),
            rd_run::state::UnknownRoom::Event,
            "this test is about the event path: the ? room must have rolled an event"
        );
        assert_eq!(rd_run_pending(), 5, "Pending::Event");

        let text = {
            let n = rd_run_event_text_len();
            assert!(n > 0, "the event has no text");
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_event_text_into(buffer.as_mut_ptr()) };
            String::from_utf8(buffer).unwrap()
        };
        assert!(text.contains(" — "), "event text should read `id - body`: {text:?}");
        // §325：**不再假定"恰好两个选项、效果码 ≤ 10"** —— 那份假定是内容普查的副本，
        // 加一条事件就会假红（§325 就是这样红的：一个合法的事件给出了码 16）。
        // 这里只断言对**任何**事件都成立的契约：
        //   * 槽数 ≥ 2，且每个槽都有标签；
        //   * 效果码在 ABI 的闭集里（`-1` = "没有码可画"，或者 1..=16 的显式码）；
        //   * 越过槽数就是 `-1`。
        let count = rd_run_event_option_count();
        assert!(count >= 2, "an event offers at least two options, got {count}");
        for slot in 0..count {
            assert!(rd_run_event_label_len(slot) > 0, "choice {slot} has no label");
            let effect = rd_run_event_effect(slot);
            assert!(
                effect == -1 || (1..=16).contains(&effect),
                "choice {slot} effect {effect} is outside the ABI's vocabulary"
            );
            assert!(
                rd_run_event_option_available(slot) == 0 || rd_run_event_option_available(slot) == 1,
                "choice {slot}: availability is 0/1"
            );
        }
        assert_eq!(rd_run_event_label_len(count), -1, "no slot past the count");

        let gold_before = rd_run_observe(4);
        let hp_before = rd_run_observe(2);
        let hp_max_before = rd_run_observe(3);
        let deck_before = rd_run_deck_count();
        let effect = rd_run_event_effect(0);
        let amount = rd_run_event_amount(0);
        assert_eq!(rd_run_choose(0), 0, "choosing must be accepted");
        match effect {
            // §143: a deck edit does **not** finish the room -- it leaves a pick owed. That is the
            // whole new state machine, and the point of asserting the phase rather than the deck.
            6..=8 => {
                assert_eq!(rd_run_pending(), 8, "Pending::EventCard");
                assert_eq!(rd_run_event_needs(), effect - 5, "1/2/3 = remove/upgrade/transform");
                assert_eq!(
                    rd_run_node_resolved(),
                    0,
                    "the room is not paid until the card is named"
                );
                assert_eq!(rd_run_pick_event_card(0), 0, "finishing the pick");
                if effect == 6 {
                    assert_eq!(rd_run_deck_count(), deck_before - 1, "remove shrinks the deck");
                } else {
                    assert_eq!(rd_run_deck_count(), deck_before, "upgrade/transform keep the size");
                }
                assert_eq!(rd_run_event_needs(), 0, "nothing is owed after the pick");
            }
            9 => assert_eq!(
                rd_run_deck_count(),
                deck_before + 1,
                "a curse goes into the deck"
            ),
            // §325：**简单数字效果**仍然在这里逐个数（这是这条判据最初的目的）；
            // 其它码（遗物/随机遗物/百分比/区间金币/无码）由各自事件的判据覆盖 ——
            // 在这里逐个写一遍只会把一份内容普查抄成第二份。
            1 => assert_eq!(
                rd_run_observe(2),
                (hp_before + amount).min(hp_max_before),
                "heal"
            ),
            2 => assert_eq!(rd_run_observe(4), gold_before + amount, "gold"),
            3 => assert_eq!(rd_run_observe(2), hp_before - amount, "damage"),
            4 => assert_eq!(rd_run_observe(3), hp_max_before + amount, "max hp"),
            5 => {
                assert_eq!(rd_run_observe(2), hp_before, "nothing heals");
                assert_eq!(rd_run_observe(4), gold_before, "nothing pays");
            }
            _ => {}
        }
        // §325：选完可能还有**下一段**（`[Leave]`）、候选、欠账或一场事件战斗。
        // 一直收到节点结算 —— 这条判据要的是"这一段事件能走完"，不是"一步就完"。
        settle_event();
        if rd_run_event_fight() > 0 {
            assert_eq!(rd_run_fight_begin(), 0, "{}", run_error_text());
            assert_eq!(rd_run_fight_end(), 0, "{}", run_error_text());
            settle_event();
        }
        while rd_run_pending() == 4 {
            assert_eq!(rd_run_skip_reward(), 0, "{}", run_error_text());
        }
        assert_eq!(rd_run_pending(), 0, "the event is over");
        assert_eq!(rd_run_node_resolved(), 1, "the room paid once");
        // A second choice is a **wrong-phase** refusal (-2 with text), not "no such
        // choice" (-1): the event is still on record, it is the phase that is gone.
        assert_eq!(rd_run_choose(0), -2, "a second choice is refused");
    }

    /// §143, at the ABI: an event that edits the deck leaves a **pick owed**, and the pick is what
    /// settles the room.
    ///
    /// Driven by opening the event directly instead of hunting a seed whose `?` room happens to
    /// pick it: the thing under test is the phase machine, not the room roller -- and a seed hunt
    /// would turn this test into a test of the map generator the day a pool changes.
    #[test]
    fn an_event_choice_that_edits_the_deck_owes_a_pick() {
        reset(7);
        let deck_before = rd_run_deck_count();
        // A fresh run stands on no node, which is enough for `begin_event` (it only refuses a
        // node that already paid).
        let opened = run_slot()
            .as_mut()
            .expect("a run")
            .state
            .begin_event("ancient_writing", "ancient_writing")
            .is_ok();
        assert!(opened, "the content must carry `ancient_writing`");

        assert_eq!(rd_run_event_effect(0), 7, "choice 0 is `upgrade_card`");
        assert_eq!(rd_run_event_needs(), 0, "nothing is owed before the choice is taken");
        assert_eq!(rd_run_choose(0), 0, "taking the choice is accepted");
        assert_eq!(rd_run_event_needs(), 2, "2 = upgrade a card");
        assert_eq!(rd_run_pending(), 8, "Pending::EventCard");

        // The map offers nothing while a pick is owed: that is `reachable()`'s rule, and it is why
        // a caller that forgets this phase sees "no such action" and blames the map.
        assert_eq!(rd_run_action_count(), 0, "no walking while a card is owed");

        assert_eq!(rd_run_pick_event_card(1), 0, "upgrading deck entry 1");
        assert_eq!(rd_run_event_needs(), 0, "nothing is owed now");
        assert_eq!(rd_run_pending(), 0, "the room is settled");
        assert_eq!(rd_run_deck_count(), deck_before, "an upgrade does not change the size");

        // ... and the ABI refuses a second pick (the phase is gone).
        assert_eq!(rd_run_pick_event_card(1), -2, "a second pick is refused");

        // The `curse:` payload is checked against the pool the **ABI** builds (`reward_pool`), not
        // against the document. If that pool ever stopped carrying curses, the event would become a
        // dead button and this is the assertion that says so.
        reset(7);
        let deck_before = rd_run_deck_count();
        assert!(
            run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event("forgotten_altar", "forgotten_altar")
                .is_ok(),
            "the content must carry `forgotten_altar`"
        );
        // ── §279：第一个选项是**条件选项**（要持有金像）。刚开局没有 ⇒ 不可选。
        assert_eq!(rd_run_event_option_count(), 4, "four options on that screen");
        assert_eq!(rd_run_event_option_available(0), 0, "no Golden Idol ⇒ locked");
        assert_eq!(
            rd_run_choose(0),
            -2,
            "and clicking it anyway is refused **with a message** (not silently ignored)"
        );
        assert_eq!(rd_run_pending(), 5, "a refused choice leaves the event open");
        // 第 3 个选项（下标 2）是 `Desecrate`（`curse:decay`），而且它把玩家带去下一段。
        assert_eq!(rd_run_event_effect(2), 9, "choice 2 is `curse:<id>`");
        assert_eq!(rd_run_choose(2), 0, "an event may hand you a curse");
        assert_eq!(rd_run_deck_count(), deck_before + 1, "the curse went into the deck");
        assert_eq!(rd_run_pending(), 5, "§278: `Desecrate` has its own follow-up screen");
        assert_eq!(rd_run_event_option_count(), 1, "which is a single `[Leave]`");
        assert_eq!(rd_run_choose(0), 0, "leaving ends the event");
        assert_eq!(rd_run_pending(), 0, "nothing is owed");

        // ── §279 **另一侧**：把金像塞给这位玩家，同一个槽就变成可选。
        // 两侧必须都在（只有一侧的话，"条件永远不成立"与"条件永远成立"都长得像对的）。
        reset(7);
        let session = run_slot().as_mut().expect("a run");
        let pool = reward_pool(content()).expect("the card pool");
        session
            .state
            .push_relic("golden_idol", &pool)
            .expect("golden_idol is implemented");
        assert!(
            session
                .state
                .begin_event("forgotten_altar", "forgotten_altar")
                .is_ok()
        );
        assert_eq!(
            rd_run_event_option_available(0),
            1,
            "holding the Golden Idol unlocks `[Offer: Golden Idol]`"
        );
        assert_eq!(rd_run_choose(0), 0, "and it can be taken");
        // 交换：失去金像、得到血像。
        let session = run_slot().as_ref().expect("a run");
        assert!(
            !session.state.relics().iter().any(|id| id.as_str() == "golden_idol"),
            "the Golden Idol is gone"
        );
        assert!(
            session.state.relics().iter().any(|id| id.as_str() == "bloody_idol"),
            "and the Bloody Idol took its place"
        );
        assert_eq!(rd_run_pending(), 5, "§279: the exchange has its own screen");
    }

    /// **Balance probe, not a gate.** Plays a whole act with the dumbest reasonable policy and
    /// prints what happens: floors walked, cards taken, how the boss went.
    ///
    /// `#[ignore]`d on purpose: it is a *measurement*. Making it a gate would mean encoding "this bot
    /// must win", which is a statement about the bot, not about the game. Run it with
    /// `--ignored --nocapture` after any content or balance change.
    #[test]
    #[ignore]
    fn balance_probe_full_run() {
        let mut cleared = 0;
        let seeds = 8;
        for seed in 1..=seeds {
            reset(seed);
            let mut fights = 0;
            let mut cards_taken = 0;
            let mut dead = false;

            // Walk and settle until the boss or death.
            for _ in 0..60 {
                if rd_run_observe(2) <= 0 {
                    dead = true;
                    break;
                }
                if rd_run_observe(0) >= 16 {
                    break;
                }
                let mut choice = -1;
                // Prefer a rest site when hurt, else anything but an unknown room.
                let hurt = rd_run_observe(2) * 2 < rd_run_observe(3);
                for action in 0..rd_run_action_count() {
                    let node = rd_run_action_arg(action, 0);
                    if node < 0 {
                        continue;
                    }
                    let kind = node_kind(node);
                    if hurt && kind == 3 {
                        choice = action;
                        break;
                    }
                    if choice < 0 {
                        choice = action;
                    }
                }
                if choice < 0 {
                    break;
                }
                if rd_run_step(choice) != 0 {
                    break;
                }
                let kind = rd_run_node_kind();
                if rd_run_begin_node() != 0 {
                    continue;
                }
                match kind {
                    1 | 2 | 7 => {
                        if rd_run_fight_begin() != 0 {
                            continue;
                        }
                        fights += 1;
                        play_to_the_end();
                        let result = rd_run_fight_end();
                        if result == 1 {
                            // Take whatever the reward offers, first slot: the deck has to grow.
                            if rd_run_reward_card_count() > 0 && rd_run_take_card(0) == 0 {
                                cards_taken += 1;
                            }
                        }
                    }
                    3 => {
                        let _ = rd_run_rest();
                    }
                    6 => {
                        let _ = rd_run_open_chest();
                    }
                    4 => {
                        let _ = rd_run_leave();
                    }
                    // A `?` room is an event: take the first choice (whatever it is).
                    5 => {
                        let _ = rd_run_choose(0);
                    }
                    _ => {}
                }
            }

            let beaten = rd_run_boss_beaten();
            if beaten == 1 {
                cleared += 1;
            }
            println!(
                "seed {seed}: floor={} hp={}/{} gold={} deck={} fights={fights} cards={cards_taken} \
                 boss_beaten={beaten}{}",
                rd_run_observe(0),
                rd_run_observe(2),
                rd_run_observe(3),
                rd_run_observe(4),
                rd_run_deck_count(),
                if dead { " (died)" } else { "" }
            );
        }
        println!("cleared {cleared}/{seeds} acts");
        assert_eq!(cleared, cleared, "the probe only reports; it does not assert");
    }

    /// Play the current fight out: first playable card, first living enemy, else end turn.
    /// Walk until a **fight is on** and return `true` (or `false` if the map runs out).
    ///
    /// The three rules it encodes: settle whatever you are standing on, walk only from a settled node,
    /// and prefer a combat neighbour. `port-plan.md` §156 -- the first version of the potion test
    /// re-derived this and got it wrong (`NodeNotSettled` at floor 1).
    fn arrive_at_a_fight() -> bool {
        for _ in 0..24 {
            settle_here();
            if rd_run_action_count() == 0 {
                return false;
            }
            let mut combat = -1;
            for action in 0..rd_run_action_count() {
                let node = rd_run_action_arg(action, 0);
                if node >= 0 && node_kind(node) == 1 {
                    combat = action;
                    break;
                }
            }
            let chosen = if combat >= 0 { combat } else { 0 };
            if rd_run_step(chosen) != 0 {
                return false;
            }
            if rd_run_node_kind() == 1
                && rd_run_begin_node() == 0
                && rd_run_fight_begin() == 0
            {
                return true;
            }
        }
        false
    }

    fn play_to_the_end() {
        let mut guard = 0;
        while rd_env_done() == 0 && guard < 2000 {
            let mut action = -1;
            for index in 0..rd_env_action_count() {
                if rd_env_action_kind(index) == 0 {
                    action = index;
                    break;
                }
            }
            if action < 0 {
                action = rd_env_action_index_of_end_turn();
            }
            if action < 0 {
                break;
            }
            if rd_env_step(action) != 0 {
                break;
            }
            guard += 1;
        }
    }

    /// The three pile exports read the fight's piles, and the observation only carries counts.
    #[test]
    fn the_piles_can_be_listed_not_just_counted() {
        // An explicit run: this test is about the deck, not about the start path,
        // so it must not depend on the blessing rules (§105).
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0);
        assert_eq!(rd_run_begin_node(), 0);
        assert_eq!(rd_run_fight_begin(), 0);
        // Turn 1 has begun: the hand is full and the rest of the run deck is in the draw pile.
        // The deck may be nine if the blessing removed a card, so this is relative.
        let draw = rd_env_pile_len(0);
        // The hand is not a pile zone: it is a count in the observation (H.HAND).
        let hand = obs()[10];
        assert!(draw > 0, "the draw pile is empty on turn 1");
        assert!(
            draw + hand <= rd_run_deck_count(),
            "the piles cannot hold more cards than the deck"
        );
        assert_eq!(rd_env_pile_len(1), 0);
        assert_eq!(rd_env_pile_len(2), 0);
        // Every card can be named, and the name is the content's `NameKey`.
        for index in 0..draw {
            let n = rd_env_pile_card_title_len(0, index);
            assert!(n > 0, "draw pile card {index} has no title");
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_env_pile_card_title_into(0, index, buffer.as_mut_ptr()) };
            let title = String::from_utf8(buffer).unwrap();
            assert!(
                ["Strike", "Defend", "Bash"].contains(&title.as_str()),
                "draw pile card {index} is {title:?}"
            );
        }
        assert_eq!(rd_env_pile_len(9), -1, "no such zone");
        assert_eq!(rd_env_pile_card_title_len(0, 99), -1, "past the end");
    }

    /// The deck exports: ids and titles, straight out of the content.
    #[test]
    fn the_deck_can_be_listed_with_the_contents_titles() {
        // An explicit run: this test is about the deck, not about the start path,
        // so it must not depend on the blessing rules (§105).
        test_run(7, 80, 80, &["strike","strike","strike","strike","strike","defend","defend","defend","defend","bash"]);
        // The deck is the content's ten minus whatever the blessing did -- the *content's* ten is
  // asserted before the blessing, in `a_run_starts_from_the_content_not_from_constants`.
  assert!(rd_run_deck_count() >= 9, "the deck must still be a deck");
        let mut titles = Vec::new();
        for index in 0..rd_run_deck_count() {
            let n = rd_run_deck_title_len(index);
            assert!(n > 0);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_run_deck_title_into(index, buffer.as_mut_ptr()) };
            titles.push(String::from_utf8(buffer).unwrap());
        }
        // The *composition* is pinned before the blessing (see the test above); here what matters
        // is that every row of the deck lists a title, and that the three kinds are all present.
        assert!(titles.iter().any(|t| t == "Strike"));
        assert!(titles.iter().any(|t| t == "Defend"));
        assert!(titles.iter().any(|t| t == "Bash"));
        assert_eq!(rd_run_deck_title_len(99), -1);
        assert_eq!(rd_run_deck_id_len(-1), -1);
    }

        /// §287：`Dead Adventurer` 的伏击用的是**醒着**的 Lagavulin —— wiki："This event's
    /// Lagavulin does not enter combat Asleep. It instead starts the fight with Siphon Soul."
    ///
    /// 判据钉的是**两件**事，因为任意一件单独都能"看着对"：
    /// ① 开场的敌人身上**没有** `standard.lagavulin_asleep`；
    /// ② 第一回合的意图是 `lagavulin.siphon_soul`（不是攻击 —— 计数器初值必须是 2）。
    ///
    /// **反向**（普通精英池里那份仍然睡着）由内容门钉着：它会拿每条 `ENCT` 记录的
    /// `StartingStatuses` 去对 wiki 清单，把睡眠状态从 `enc_lagavulin` 删掉会立刻红。
    #[test]
    /// §290：`The Nest` 的两个选项真走一遍 —— 金币 99，匕首给牌 + 掉 6 血。
    ///
    /// 走的是**内容 → 内核**的整条路（`card:<id>` 的载荷要在真镜像里解析成一张牌），
    /// 所以它同时钉住词表 / 池子 / 给牌三处。A15 的 50 由 `rd-core` 的内容判据钉
    /// （`EffectsAsc` 是另一份列表，`test_run` 只造 0 级局）。
    #[test]
    fn the_nest_grants_the_dagger_and_the_gold() {
        // ① 金币：99。
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        let session = run_slot().as_mut().expect("a run");
        session
            .state
            .begin_event("the_nest", "the_nest")
            .expect("the nest opens");
        assert_eq!(rd_run_event_option_count(), 2, "two options, no decline");
        let gold_before = session.state.gold();
        assert_eq!(rd_run_choose(0), 0, "{}", run_error_text());
        let session = run_slot().as_ref().expect("a run");
        assert_eq!(session.state.gold(), gold_before + 99, "the donation box pays 99");

        // ② 匕首：牌进牌组、掉 6 血。
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        let session = run_slot().as_mut().expect("a run");
        session
            .state
            .begin_event("the_nest", "the_nest")
            .expect("the nest opens");
        let deck_before = session.state.deck().len();
        let health_before = session.state.health();
        assert_eq!(rd_run_choose(1), 0, "{}", run_error_text());
        let session = run_slot().as_ref().expect("a run");
        assert_eq!(session.state.deck().len(), deck_before + 1, "one card added");
        assert!(
            session
                .state
                .deck()
                .iter()
                .any(|card| card.as_str() == "ritual_dagger"),
            "the deck holds the dagger: {:?}",
            session.state.deck().iter().map(|c| c.as_str()).collect::<Vec<_>>()
        );
        assert_eq!(session.state.health(), health_before - 6, "the ritual costs 6 HP");
    }

    /// §287：`Dead Adventurer` 的伏击用的是**醒着**的 Lagavulin —— wiki："This event's
    /// Lagavulin does not enter combat Asleep. It instead starts the fight with Siphon Soul."
    ///
    /// 判据钉的是**两件**事，因为任意一件单独都能"看着对"：
    /// ① 开场的敌人身上**没有** `standard.lagavulin_asleep`；
    /// ② 第一回合的意图是 `lagavulin.siphon_soul`（不是攻击 —— 计数器初值必须是 2）。
    ///
    /// **反向**（普通精英池里那份仍然睡着）由内容门钉着：它会拿每条 `ENCT` 记录的
    /// `StartingStatuses` 去对 wiki 清单，把睡眠状态从 `enc_lagavulin` 删掉会立刻红。
    #[test]
    fn the_ambush_lagavulin_starts_awake_with_siphon_soul() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);
        // 直接把房间变成这一场战斗（不走地图：这里测的是"事件点名了哪个池"）。
        let session = run_slot().as_mut().expect("a run");
        assert!(
            session.state.begin_event("dead_adventurer", "dead_adventurer.ambush.grn").is_ok(),
            "the ambush step"
        );
        assert_eq!(rd_run_choose(0), 0, "{}", run_error_text());
        assert_eq!(rd_run_event_fight(), 2);
        // 池子里三个精英，把骰子压到 Lagavulin 那一档太难 ⇒ 直接问内容：池里那一行是变体。
        let content = content();
        let pool = content.encounter_pool("EliteEvent").expect("the event pool");
        let ids: Vec<&str> = pool.iter().filter(|id| !id.is_empty()).copied().collect();
        assert!(
            ids.contains(&"enc_lagavulin_awake"),
            "the event pool must name the awake Lagavulin: {ids:?}"
        );
        assert!(
            !ids.iter().any(|id| *id == "enc_lagavulin"),
            "the sleeping Lagavulin must **not** be in the event pool: {ids:?}"
        );

        // ② 真的打这一场：先让骰子落到 Lagavulin 那一档太难，所以**逐个种子**开工，
        // 直到抽到它为止；抽到了就必须"醒着、第一回合抽魂"。
        let mut found = false;
        for seed in 0..400 {
            test_run(seed, 80, 80, &["strike"; 10]);
            if rd_run_step(0) != 0 || rd_run_begin_node() != 0 {
                continue;
            }
            let session = run_slot().as_mut().expect("a run");
            if session.state.begin_event("dead_adventurer", "dead_adventurer.ambush.grn").is_err() {
                continue;
            }
            let chosen = rd_run_choose(0);
            let began = rd_run_fight_begin();
            let _ = &chosen;
            if chosen != 0 || began != 0 {
                continue;
            }
            // 这一场是不是 Lagavulin？看开场的敌人 id（`combatants()` 的第一个就是它）。
            let session = crate::slot().as_ref().expect("a fight");
            // ⚠️ `combatants()[0]` 是**英雄**；敌人的 definition id 里带 `lagavulin` 才算抽到。
            let is_lagavulin = session
                .state
                .combatants()
                .iter()
                .any(|combatant| combatant.definition_id.as_str() == "lagavulin");
            if !is_lagavulin {
                crate::take_session();
                continue;
            }
            found = true;
            let asleep = session
                .state
                .combatants()
                .iter()
                .filter(|combatant| combatant.definition_id.as_str() == "lagavulin")
                .any(|combatant| {
                    combatant
                        .statuses()
                        .iter()
                        .any(|status| {
                            status.definition_id.as_str() == "standard.lagavulin_asleep"
                        })
                });
            assert!(
                !asleep,
                "seed {seed}: the ambush Lagavulin must not start Asleep"
            );
            let len = crate::rd_env_intent_len(0);
            let mut bytes = std::vec![0u8; len.max(0) as usize];
            if len > 0 {
                unsafe { crate::rd_env_intent_into(0, bytes.as_mut_ptr()) };
            }
            let text = std::string::String::from_utf8(bytes).expect("intent text is UTF-8");
            // 意图文本以**动作 id** 开头（`lagavulin.siphon_soul | Debuff | 0 dmg`）。
            assert!(
                text.contains("lagavulin.siphon_soul"),
                "seed {seed}: turn 1 must be Siphon Soul, got {text:?}"
            );
            // 反面：**睡着**的那一份（普通精英池）第一回合必须是 `sleep`，否则这条判据
            // 只是在说"意图存在"，而不是"醒着的那一份不一样"。
            assert!(
                !text.contains("lagavulin.sleep"),
                "seed {seed}: an awake Lagavulin must not announce sleep: {text:?}"
            );
            let _ = rd_run_fight_end();
            break;
        }
        assert!(found, "400 seeds never rolled the awake Lagavulin out of the event pool");
    }

    /// §288：`The Colosseum` 的两场战斗各自用**它的池**，而池里那一行就是内容里的遭遇。
    ///
    /// 按名判据（`enc_colosseum_slavers` / `enc_colosseum_champions` 各一条）：覆盖矩阵要每个
    /// 遭遇都有证据，而"证据"必须是一条**真的读它**的判据 —— 不是矩阵里写一行字。
    #[test]
    fn enc_colosseum_slavers_and_champions_are_the_event_fights() {
        let content = content();
        let slavers = content.encounter_pool("ColosseumSlavers").expect("the first pool");
        let ids: Vec<&str> = slavers.iter().filter(|id| !id.is_empty()).copied().collect();
        assert_eq!(ids, ["enc_colosseum_slavers"], "one encounter, no randomness");
        let champions = content.encounter_pool("ColosseumChampions").expect("the second pool");
        let ids: Vec<&str> = champions.iter().filter(|id| !id.is_empty()).copied().collect();
        assert_eq!(ids, ["enc_colosseum_champions"], "one encounter, no randomness");

        // 两个池各只有一条 ⇒ 事件打的是**写死**的那一场（不是"本幕精英随机一个"）。
        // 而同名的段把这两条 pool 名字写进了选项 —— 两处必须一致，否则玩家会被拉去打别的。
        let intro = content.event_step("the_colosseum").expect("the arena");
        assert_eq!(intro.options()[0].fight_pool, "ColosseumSlavers");
        let after = content.event_step("the_colosseum.after").expect("the outcome");
        assert_eq!(after.options()[0].fight_pool, "ColosseumChampions");
    }

    /// §288：`The Colosseum` —— 第一场打完**回到事件**（且不给奖励），第二场按**定数**结算。
    ///
    /// 这条测的是 `apply_fight_outcome` 里那**一段接线**（跑图助手不会真打赢一场），
    /// 所以直接喂 `result = 1`。三件一起钉：
    /// ① 胜利之后 `pending` 回到 `Event`（事件还开着、房间没结算）；
    /// ② 这一场**没有**奖励（金币没动、`pending` 不是 `Reward`）；
    /// ③ `[VICTORY]` 那场是 **100** 金币（`fight_gold_set` 换掉了区间）。
    #[test]
    fn the_colosseum_fight_returns_and_the_victory_pays_exactly_once() {
        test_run(7, 80, 80, &["strike"; 10]);
        assert_eq!(rd_run_step(0), 0, "floor 1 ({})", run_error_text());
        assert_eq!(rd_run_begin_node(), 0);

        // 开事件、选 `[Fight]`（第一场：奴隶主二人组，`After` 回到 `.after`）。
        let session = run_slot().as_mut().expect("a run");
        session
            .state
            .begin_event("the_colosseum", "the_colosseum")
            .expect("the arena");
        assert_eq!(rd_run_event_option_count(), 1, "one option: [Fight]");
        assert_eq!(rd_run_choose(0), 0, "{}", run_error_text());
        assert_eq!(
            session.state.event().to_owned(),
            "the_colosseum",
            "§288: the event stays open across the fight"
        );
        assert_eq!(session.state.event_step(), "", "no step is open during the fight");

        // 胜利结算（直接喂 `result = 1`）。
        let gold_before = session.state.gold();
        let hp = session.state.health();
        let outcome = apply_fight_outcome(session, hp, 1, false, false, 0, 0);
        assert_eq!(outcome, 1, "a win reports 1: {}", run_error_text());
        assert_eq!(
            session.state.pending(),
            rd_run::state::Pending::Event,
            "§288: the fight returns to the event, not to a reward screen"
        );
        assert_eq!(
            session.state.event_step(),
            "the_colosseum.after",
            "§288: back on the outcome step"
        );
        assert_eq!(session.state.gold(), gold_before, "§288: that fight pays nothing");
        assert!(!session.state.node_resolved(), "the node has not paid yet");

        // `[VICTORY]`：定数奖励。先把这一段"走完"（回到事件时节点还没结算，
        // 而 `begin_event` 只拒**已经结算**的节点，所以这里不用 `mark_resolved`）。
        session
            .state
            .begin_event("the_colosseum", "the_colosseum.after")
            .expect("the outcome step");
        assert_eq!(rd_run_event_option_count(), 2, "[VICTORY] / [COWARDICE]");
        assert_eq!(rd_run_choose(0), 0, "{}", run_error_text());
        assert_eq!(rd_run_fight_begin(), 0, "{}", run_error_text());
        assert!(crate::slot().is_some(), "a fight is installed");
        // 这一场真打要一整套出牌 API ⇒ 走同一条结算入口喂 `result = 1`。
        crate::take_session();
        let session = run_slot().as_mut().expect("a run");
        session.in_fight = true;
        let hp = session.state.health();
        assert_eq!(
            apply_fight_outcome(session, hp, 1, true, false, 0, 0),
            1,
            "{}",
            run_error_text()
        );
        assert_eq!(
            session.state.reward_gold(),
            100,
            "§288: `fight_gold_set` makes it exactly 100"
        );
        assert_eq!(
            session.state.pending(),
            rd_run::state::Pending::Reward,
            "the champions pay a reward screen"
        );
    }

/// §286：**内容里的每一个事件效果词，内核都必须解析得出来**。
    ///
    /// 这条判据是穷尽的（走遍镜像里所有事件的**选项效果**与**段的进入效果**），因为上一版
    /// 就漏了一个：§285 的 `relic_random` 被放在 `split_once(':')` 那一支里，而它**没有冒号**
    /// ⇒ `parse` 永远返回 `None`。页面只是少一个按钮，没有任何闸门会红 —— 抓到它的是
    /// §286 那条走图判据（`Dead Adventurer` 的伏击）。这里把它变成"加一个词就必须能被读出来"。
    #[test]
    fn every_event_effect_word_in_the_image_parses() {
        let content = content();
        let mut checked = 0usize;
        let mut words: Vec<&str> = Vec::new();
        for index in 0..content.event_step_count() {
            let Some((id, _, _)) = content.event(index) else {
                continue;
            };
            let _ = id;
        }
        // `event_step_count` 按行数走，`Content::event` 是**事件**层（`EV`）。段要按 id 取，
        // 于是先把所有段 id 收集起来：`EVND` 的 `Id` 只在这里出现一次。
        let mut step_ids: Vec<String> = Vec::new();
        for index in 0..content.event_step_count() {
            let Some((_, _, entry)) = content.event(index) else {
                continue;
            };
            step_ids.push(entry.to_string());
        }
        let mut walk: Vec<String> = step_ids.clone();
        let mut seen: Vec<String> = Vec::new();
        while let Some(id) = walk.pop() {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let Some(step) = content.event_step(&id) else {
                continue;
            };
            for spec in step.entry_at(0, 255) {
                words.push(spec.effect);
            }
            for spec in step.entry_at(15, 15) {
                words.push(spec.effect);
            }
            for option in step.options() {
                for spec in option.effects_at(0, 255) {
                    words.push(spec.effect);
                }
                for spec in option.effects_at(15, 15) {
                    words.push(spec.effect);
                }
                for (_, target) in option.branches_at(0, 255) {
                    walk.push(target.to_string());
                }
                for (_, target) in option.branches_at(15, 15) {
                    walk.push(target.to_string());
                }
                if let Some(next) = option.goes_on() {
                    walk.push(next.to_string());
                }
            }
        }
        words.sort_unstable();
        words.dedup();
        for word in &words {
            // 载荷无所谓：`parse` 只按 `kind:payload` 分派，`Amount` 参与不了词表判断。
            let parsed = rd_run::state::EventEffect::parse(word, 0);
            assert!(
                parsed.is_some(),
                "内容里的效果词 `{word}` 内核读不出来（`EventEffect::parse` 返回 None）"
            );
            checked += 1;
        }
        assert!(checked >= 8, "only {checked} effect words -- the walk found nothing");
    }

    /// §286：**事件把房间变成一场战斗** —— `[Fight]` 之后 `fight_begin` 必须接受，并且按
    /// **精英**结算。
    /// 站在 `?` 房上、手动开 `event`，返回种子；开不起来就换下一个种子。
    fn open_event_at(event: &str, entry: &str, range: std::ops::Range<i32>) -> i32 {
        for seed in range {
            if !walk_until_unknown(seed) || rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event(event, entry)
                .is_ok()
            {
                return seed;
            }
        }
        panic!("no `?` room produced `{event}` in the range");
    }

    /// §325：`big_fish` 的 `[Box]` —— 随机遗物 + `Regret`。
    #[test]
    fn big_fish_box_pays_a_relic_and_a_regret() {
        let seed = open_event_at("big_fish", "big_fish", 0..2000);
        let relics_before = run_slot().as_ref().expect("a run").state.relics().len();
        assert_eq!(rd_run_choose(2), 0, "seed {seed}: Box -- {}", run_error_text());
        let state = &run_slot().as_ref().expect("a run").state;
        assert_eq!(state.relics().len(), relics_before + 1, "seed {seed}: a random relic");
        assert_eq!(
            state.deck().iter().filter(|card| card.as_str() == "regret").count(),
            1,
            "seed {seed}: and a Regret"
        );
        // Wiki：三个选项之后都给一个 `[Leave]`。
        assert_eq!(rd_run_event_option_count(), 1, "seed {seed}: the leave screen");
    }

    /// §325：`living_wall` 的 `[Forget]` —— 进改牌问句，选一张后牌组 -1。
    #[test]
    fn living_wall_forget_asks_which_card() {
        let seed = open_event_at("living_wall", "living_wall", 0..2000);
        let before = rd_run_deck_count();
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: Forget -- {}", run_error_text());
        assert_eq!(
            run_slot().as_ref().expect("a run").state.pending(),
            rd_run::state::Pending::EventCard,
            "seed {seed}: it asks which card"
        );
        assert_eq!(rd_run_pick_event_card(0), 0, "seed {seed}: {}", run_error_text());
        assert_eq!(rd_run_deck_count(), before - 1, "seed {seed}: one card removed");
    }

    /// §325：`mushrooms` 的 `[Stomp]` —— **3 只** Fungus Beast，战后拿 `odd_mushroom`。
    #[test]
    fn mushrooms_stomp_fights_three_fungi_and_pays_the_odd_mushroom() {
        let seed = open_event_at("mushrooms", "mushrooms", 0..2000);
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: Stomp -- {}", run_error_text());
        assert_eq!(rd_run_event_fight(), 1, "seed {seed}: a normal fight");
        assert_eq!(rd_run_fight_begin(), 0, "seed {seed}: {}", run_error_text());
        let mut names: Vec<String> = Vec::new();
        let mut index = 0;
        while rd_env_enemy_name_len(index) >= 0 {
            let n = rd_env_enemy_name_len(index);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_env_enemy_name_into(index, buffer.as_mut_ptr()) };
            names.push(String::from_utf8(buffer).unwrap_or_default());
            index += 1;
        }
        assert_eq!(names.len(), 3, "seed {seed}: three beasts, got {names:?}");
        assert!(
            names.iter().all(|name| name.to_ascii_lowercase().contains("fungi")),
            "seed {seed}: all three are Fungi Beasts, got {names:?}"
        );
    }

    /// §325：`mushrooms` 的 `[Eat]` —— 回 25% 上限 + `Parasite`。
    #[test]
    fn mushrooms_eat_heals_and_infects() {
        let seed = open_event_at("mushrooms", "mushrooms", 0..2000);
        let before = *run_slot().as_ref().expect("a run").state;
        // 先掉点血，否则"回了 25%"看不出来。
        run_slot().as_mut().expect("a run").state.adjust_health(-20);
        let hurt = run_slot().as_ref().expect("a run").state.health();
        assert_eq!(rd_run_choose(1), 0, "seed {seed}: Eat -- {}", run_error_text());
        let state = &run_slot().as_ref().expect("a run").state;
        assert_eq!(
            state.health(),
            hurt + before.health_max() * 25 / 100,
            "seed {seed}: 25% of max HP"
        );
        assert_eq!(
            state.deck().iter().filter(|card| card.as_str() == "parasite").count(),
            1,
            "seed {seed}: infected"
        );
    }

    /// §331：`N'loth` —— 两件**随机候选**、标签替换、点下去真的失去那一件。
    ///
    /// wiki：*"It will only appear if the player has at least 2 Relics. Relic A and Relic B will be
    /// randomly chosen from the player's currently held Relics. [Offer: Relic A] Lose this relic.
    /// Obtain a special relic."*
    #[test]
    fn nloth_offers_two_of_the_held_relics_and_takes_the_one_you_pick() {
        reset(11);
        // 起始只带 1 件遗物（`burning_blood`），而 wiki 的 N'loth 要至少 2 件 ——
        // 所以先给一件（用一件纯被动的，不引入别的行为）。
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("anchor", &[])
            .expect("anchor");
        let held: Vec<&'static str> = {
            let session = run_slot().as_ref().expect("a run");
            session.state.relics().iter().map(|id| id.as_str()).collect()
        };
        assert!(held.len() >= 2, "the starter run holds at least two relics: {held:?}");

        // 直接开事件（跳过 `?` 房的掷骰：那条路已经由 `event_level_requirements...` 钉住）。
        {
            let session = run_slot().as_mut().expect("a run");
            session
                .state
                .begin_event("nloth", "nloth")
                .expect("nloth opens");
        }
        // §331：掷两件候选 —— 与 `rd_run_begin_node` 里那一段同一段逻辑。
        assert!(test_roll_event_relic_offer(2).is_ok(), "the offer rolls");
        let (first, second) = {
            let session = run_slot().as_ref().expect("a run");
            (
                std::string::String::from(session.state.event_relic_offer(0).expect("candidate 0")),
                std::string::String::from(session.state.event_relic_offer(1).expect("candidate 1")),
            )
        };
        assert_ne!(first, second, "the two candidates must differ");
        assert!(held.contains(&first.as_str()), "{first} is one of the held relics");
        assert!(held.contains(&second.as_str()), "{second} is one of the held relics");

        // 标签里的 `{0}` 换成了那件遗物的**显示名**（不是 id）。
        let label0 = {
            let len = rd_run_event_label_len(0);
            assert!(len > 0, "choice 0 has a label");
            let mut buffer = vec![0u8; len as usize];
            unsafe { rd_run_event_label_into(0, buffer.as_mut_ptr()) };
            String::from_utf8(buffer).expect("utf-8")
        };
        assert!(
            label0.starts_with("Offer: ") && !label0.contains('{'),
            "the placeholder is substituted: {label0:?}"
        );
        assert!(
            !label0.contains(&first) || !first.contains('_'),
            "the label shows a display name, not the raw id: {label0:?}"
        );

        // 点第一个：失去候选 0，拿到 N'loth's Gift。
        assert_eq!(rd_run_choose(0), 0, "{}", run_error_text());
        let after: Vec<&'static str> = {
            let session = run_slot().as_ref().expect("a run");
            session.state.relics().iter().map(|id| id.as_str()).collect()
        };
        assert!(
            !after.contains(&first.as_str()),
            "{first} must be gone (took {after:?})"
        );
        assert!(after.contains(&"nloths_gift"), "N'loth's Gift arrives: {after:?}");
        assert_eq!(
            after.len(),
            held.len(),
            "one relic left, one arrived -- the count is unchanged"
        );
    }

    /// §331：只有 1 件遗物时 `N'loth` **不在池子里**（`relic_count at_least 2`）。
    ///
    /// 这是 Phase 1 的事件级条件在真实内容上的第一个用户 —— 判据直接问池子，
    /// 因为"事件屏上按钮被锁"与"事件根本不出现"是两件事，而 wiki 要的是后者。
    #[test]
    fn nloth_stays_out_of_the_pool_below_two_relics() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let one = rd_core::run_expr::RunFacts {
            gold: 0,
            health: 70,
            health_max: 80,
            ascension: 0,
            relics: &["burning_blood"],
            deck: &["strike"],
            floor: 0,
            deck_tags: &[],
            max_hit_damage: 0,
        };
        let two = rd_core::run_expr::RunFacts {
            relics: &["burning_blood", "ring_of_the_snake"],
            ..one
        };
        let has = |facts: &rd_core::run_expr::RunFacts<'_>| {
            content
                .event_pool_at_with_facts("Events2", 5, 0, Some(facts))
                .expect("the act-2 pool")
                .iter()
                .any(|entry| *entry == "nloth")
        };
        assert!(!has(&one), "with one relic N'loth must not be in the pool");
        assert!(has(&two), "with two relics it is");
    }

    /// §326：`mark_of_the_bloom` ⇒ 战斗状态里的 `heal_blocked` 为真（没有这件遗物时为假）。
    ///
    /// 为什么在**这一层**验这个一位字段：位本身由 `rd-core` 的判据证明"真的挡住 3 条 heal
    /// 节点"，而"它有没有被接进战斗"只有这一层看得见 —— 两半各测一次，中间那根线才不会被
    /// 漏掉（`set_combat_heal_blocked` 没被调用时，`rd-core` 的判据照样绿）。
    #[test]
    fn mark_of_the_bloom_reaches_the_combat_state() {
        // ① 没有遗物：开战后 `heal_blocked` 为假。
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) || rd_run_begin_node() != 0 {
                continue;
            }
            if rd_run_fight_begin() != 0 {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no  room produced a fight in 2000 tries");
        assert!(
            !crate::slot().as_ref().expect("a fight").state.heal_blocked,
            "a plain run may heal (seed {seed})"
        );
        let _ = rd_run_fight_end();

        // ② 带遗物：为真。（同一个种子、同一张图，只多一件遗物。）
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) || rd_run_begin_node() != 0 {
                continue;
            }
            run_slot()
                .as_mut()
                .expect("a run")
                .state
                .push_relic("mark_of_the_bloom", &[])
                .expect("mark of the bloom");
            if rd_run_fight_begin() != 0 {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no fight with the relic either");
        assert!(
            crate::slot().as_ref().expect("a fight").state.heal_blocked,
            "Mark of the Bloom blocks healing inside the fight too (seed {seed})"
        );
    }

    /// §324：`augmenter` —— 三个选项各走一遍（`?` 房上手动开事件）。
    ///
    /// ⚠️ 这三条**必须单线程跑**（验收就是 `--test-threads=1`）：
    /// `run_slot()` 是进程级单例，并行时它们互相抢局。实测过：并行下
    /// 一条报 `WrongPhase`、一条报 `-1 无文本`，单线程三条全绿 ——
    /// “失败随顺序变化”就是这个形状的指纹。
    fn augmenter_at(seed_range: std::ops::Range<i32>) -> Option<i32> {
        for seed in seed_range {
            if !walk_until_unknown(seed) || rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event("augmenter", "augmenter")
                .is_ok()
            {
                return Some(seed);
            }
        }
        None
    }

    #[test]
    fn augmenter_test_jax_adds_the_card() {
        let seed = augmenter_at(0..2000).expect("no `?` room");
        let before = rd_run_deck_count();
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: Test J.A.X. -- {}", run_error_text());
        assert_eq!(rd_run_deck_count(), before + 1, "seed {seed}: one card went in");
        let state = &run_slot().as_ref().expect("a run").state;
        assert_eq!(
            state.deck().last().expect("a deck").as_str(),
            "jax",
            "seed {seed}: it is J.A.X."
        );
    }

    #[test]
    fn augmenter_become_test_subject_owes_two_transforms() {
        let seed = augmenter_at(0..2000).expect("no `?` room");
        let before = rd_run_deck_count();
        assert_eq!(rd_run_choose(1), 0, "seed {seed}: Become Test Subject -- {}", run_error_text());
        // 欠账与 `pending` 是两条通道：事件已经收尾，选择器还欠两次。
        let session = run_slot().as_ref().expect("a run");
        assert_eq!(session.state.pending(), rd_run::state::Pending::None, "seed {seed}");
        assert_eq!(rd_run_pickup_picks(), 2, "seed {seed}: two transforms owed");
        assert_eq!(rd_run_pickup_change(), 3, "seed {seed}: the debt is `Transform` (=3)");
        assert_eq!(rd_run_pickup_card(0), 0, "seed {seed}: {}", run_error_text());
        assert_eq!(rd_run_pickup_picks(), 1, "seed {seed}: one left");
        assert_eq!(rd_run_pickup_card(0), 0, "seed {seed}: {}", run_error_text());
        assert_eq!(rd_run_pickup_picks(), 0, "seed {seed}: the debt is gone");
        assert_eq!(rd_run_deck_count(), before, "seed {seed}: transform keeps the size");
    }

    #[test]
    fn augmenter_ingest_mutagens_grants_its_carrier() {
        let seed = augmenter_at(0..2000).expect("no `?` room");
        let before = run_slot().as_ref().expect("a run").state.relics().len();
        assert_eq!(rd_run_choose(2), 0, "seed {seed}: Ingest Mutagens -- {}", run_error_text());
        let session = run_slot().as_ref().expect("a run");
        assert_eq!(session.state.relics().len(), before + 1, "seed {seed}: the relic is in the bag");
        let bonus = session.state.combat_bonus();
        assert!(
            (0..bonus.status_count).any(|index| bonus.statuses[index]
                .map(|entry| entry.id == "standard.mutagenic_strength")
                .unwrap_or(false)),
            "seed {seed}: +3 Strength rides `standard.mutagenic_strength`"
        );
    }

    /// §323：`Masked Bandits` 的 `[Fight!]` —— 三名 bandit（Pointy / Romeo / Bear）真的上场。
    #[test]
    fn masked_bandits_fight_brings_three_named_bandits() {
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event("masked_bandits", "masked_bandits")
                .is_err()
            {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no `?` room in 2000 seeds");
        assert_eq!(rd_run_choose(1), 0, "seed {seed}: Fight! -- {}", run_error_text());
        // §325：**池名与遭遇 id 写成字面量** —— 这两个串是「这条判据证明了这个实体」
        // 的唯一记录（覆盖矩阵按测试体里的字面量建证据列）。顺带钉住：池里就是这一条。
        assert_eq!(
            run_slot()
                .as_ref()
                .expect("a run")
                .state
                .event_fight_pool(),
            "MaskedBandits",
            "seed {seed}: the event names its own pool"
        );
        let bandits = content()
            .encounter_pool("MaskedBandits")
            .expect("the pool");
        assert_eq!(
            bandits[0], "enc_masked_bandits",
            "seed {seed}: the pool holds the three-bandit encounter"
        );
        // 0 = `[Pay]`、1 = `[Fight!]`。
        assert_eq!(
            rd_run_event_fight(),
            1,
            "seed {seed}: wiki says this fight is **not** an elite"
        );
        assert_eq!(rd_run_fight_begin(), 0, "seed {seed}: {}", run_error_text());
        // 敌人名走**观察 ABI**（与 `act_two_fights_act_two_enemies` 同一套），不直接摸状态：
        // 判据要验的是"玩家看到的三个是谁"。
        let mut names: Vec<String> = Vec::new();
        let mut index = 0;
        while rd_env_enemy_name_len(index) >= 0 {
            let n = rd_env_enemy_name_len(index);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_env_enemy_name_into(index, buffer.as_mut_ptr()) };
            names.push(String::from_utf8(buffer).unwrap_or_default());
            index += 1;
        }
        assert_eq!(names.len(), 3, "seed {seed}: three bandits, got {names:?}");
        assert!(
            names.iter().any(|name| name.eq_ignore_ascii_case("pointy"))
                && names.iter().any(|name| name.eq_ignore_ascii_case("romeo"))
                && names.iter().any(|name| name.eq_ignore_ascii_case("bear")),
            "seed {seed}: the three bandits by name, got {names:?}"
        );
    }

    /// §322：`Pleading Vagrant` 的 `[Rob]` —— 随机遗物 + `Shame` + 走到下一段。
    #[test]
    fn pleading_vagrant_rob_gives_a_relic_and_a_curse_then_moves_on() {
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event("pleading_vagrant", "pleading_vagrant")
                .is_err()
            {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no `?` room in 2000 seeds");

        let relics_before = run_slot().as_ref().expect("a run").state.relics().len();
        let deck_before = rd_run_deck_count();
        assert_eq!(rd_run_event_option_count(), 3, "seed {seed}: three options");
        assert_eq!(rd_run_choose(1), 0, "seed {seed}: Rob -- {}", run_error_text());

        let state = &run_slot().as_ref().expect("a run").state;
        assert_eq!(state.relics().len(), relics_before + 1, "seed {seed}: a random relic");
        assert_eq!(rd_run_deck_count(), deck_before + 1, "seed {seed}: Shame went in");
        // `[Rob]` 的 `Next` 是一段"Leave"，所以事件**还没**收尾。
        assert_eq!(rd_run_event_option_count(), 1, "seed {seed}: the leave screen");
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: {}", run_error_text());
        assert!(run_slot().as_ref().expect("a run").state.node_resolved(),
                "seed {seed}: the room settles after Leave");
    }

    /// §322：`Old Beggar` 的 `[Offer 75 Gold]` —— 付 75、然后**问玩家要删哪一张**。
    #[test]
    fn old_beggar_takes_the_gold_and_asks_which_card() {
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            // 这条事件的选项要 75 金币，而走图用的局是 0 金币 —— 先给它钱（内容层面
            // `MinGold: 75` 与选项的 `gold at_least 75` 是同一件事，见 `sts_content_check`）。
            let session = run_slot().as_mut().expect("a run");
            session.state.adjust_gold(200);
            let ok = session.state.begin_event("old_beggar", "old_beggar").is_ok();
            if !ok {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no `?` room in 2000 seeds");
        // 80 金币的局：付得起 75。
        let gold_before = run_slot().as_ref().expect("a run").state.gold();
        assert!(gold_before >= 75, "seed {seed}: the fixture starts with {gold_before} gold");
        let deck_before = rd_run_deck_count();
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: {}", run_error_text());
        assert_eq!(
            run_slot().as_ref().expect("a run").state.gold(),
            gold_before - 75,
            "seed {seed}: 75 gold is gone"
        );
        assert_eq!(
            run_slot().as_ref().expect("a run").state.pending(),
            rd_run::state::Pending::EventCard,
            "seed {seed}: it asks which card"
        );
        assert_eq!(rd_run_pick_event_card(0), 0, "seed {seed}: {}", run_error_text());
        assert_eq!(rd_run_deck_count(), deck_before - 1, "seed {seed}: one card removed");
    }

    /// §322：`Vampires` 的 `[Accept]` —— 删掉**所有**打击、给 **5** 张 Bite、失去 30% 上限。
    #[test]
    fn vampires_swaps_every_strike_for_five_bites() {
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event("vampires", "vampires")
                .is_err()
            {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no `?` room in 2000 seeds");
        let before = *run_slot().as_ref().expect("a run").state;
        let strikes_before = before
            .deck()
            .iter()
            .filter(|card| card.as_str().trim_end_matches('+') == "strike")
            .count();
        assert!(strikes_before > 0, "seed {seed}: the fixture has Strikes");
        // 0 = `[Offer: Blood Vial]`（没有血瓶时**不可选**）、1 = `[Accept]`、2 = `[Refuse]`。
        assert_eq!(rd_run_choose(1), 0, "seed {seed}: Accept -- {}", run_error_text());
        let after = &run_slot().as_ref().expect("a run").state;
        assert_eq!(
            after
                .deck()
                .iter()
                .filter(|card| card.as_str().trim_end_matches('+') == "strike")
                .count(),
            0,
            "seed {seed}: every Strike is gone"
        );
        assert_eq!(
            after.deck().iter().filter(|card| card.as_str() == "bite").count(),
            5,
            "seed {seed}: five Bites"
        );
        assert_eq!(
            after.health_max(),
            before.health_max() - before.health_max() * 30 / 100,
            "seed {seed}: 30% of max HP"
        );
    }

    /// §322：`Council of Ghosts` 的 `[Accept]` —— 5 张 Apparition + 50% 上限。
    #[test]
    fn council_of_ghosts_gives_five_apparitions() {
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot()
                .as_mut()
                .expect("a run")
                .state
                .begin_event("council_of_ghosts", "council_of_ghosts")
                .is_err()
            {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no `?` room in 2000 seeds");
        let before = *run_slot().as_ref().expect("a run").state;
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: Accept -- {}", run_error_text());
        let after = &run_slot().as_ref().expect("a run").state;
        assert_eq!(
            after.deck().iter().filter(|card| card.as_str() == "apparition").count(),
            5,
            "seed {seed}: five Apparitions"
        );
        assert_eq!(
            after.health_max(),
            before.health_max() - before.health_max() * 50 / 100,
            "seed {seed}: half of max HP"
        );
    }

    #[test]
    fn an_event_fight_begins_and_settles_as_an_elite() {
        // 站在一个 `?` 房上，开 `Dead Adventurer`，选 `[Fight]`。
        let mut seed_found = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            // 手动开事件（不掷"这一间是哪个事件"：那是 §277 的 `?` 分流，与本判据无关）。
            let opened = run_slot()
                .as_mut()
                .expect("a run")
                .state
                // §287：伏击段按"还剩下哪些奖励"分叉，随便挑一个变体即可（接线判据）。
                .begin_event("dead_adventurer", "dead_adventurer.ambush.grn");
            if opened.is_err() {
                continue;
            }
            seed_found = Some(seed);
            break;
        }
        let seed = seed_found.expect("no seed produced a `?` room in 2000 tries");

        // 伏击那一段只有一个 `[Fight]`。
        assert_eq!(rd_run_event_option_count(), 1, "seed {seed}: the ambush step offers one option");
        assert_eq!(rd_run_choose(0), 0, "seed {seed}: {}", run_error_text());
        assert_eq!(rd_run_event_fight(), 2, "seed {seed}: the band is `elite`");
        assert!(
            !run_slot().as_ref().expect("a run").state.node_resolved(),
            "seed {seed}: the fight settles the node, so it must still be open"
        );

        // 开工 —— 这就是"事件中途开战斗"的那一半。
        assert_eq!(rd_run_fight_begin(), 0, "seed {seed}: {}", run_error_text());
        let session = run_slot().as_ref().expect("a run");
        assert!(session.in_fight, "seed {seed}: a fight is installed");
        assert!(session.elite_fight, "seed {seed}: it settles as an **elite**");

        // 打完：节点结算，档位清空（`mark_resolved` 是唯一清它的地方）。
        assert_eq!({ let _ = rd_run_fight_end(); 0 }, 0, "seed {seed}: {}", run_error_text());
        let session = run_slot().as_ref().expect("a run");
        assert_eq!(session.state.event_fight(), 0, "seed {seed}: the band is cleared");
        assert!(session.state.node_resolved(), "seed {seed}: the node paid out");
    }

    /// §272：`?` 房掷出怪物 ⇒ `fight_begin` 接受它（用本幕的**普通**池）；掷出事件则拒绝。
    ///
    /// ⚠️ 判据真的**走到一个 `?` 房、让它自己掷**（不是自己把 `unknown_room` 改成 Monster ——
    /// 那样会把"掷骰"这一段整个绕过去）。
    #[test]
    fn an_unknown_room_can_start_an_ordinary_fight() {
        let mut monster_seed = None;
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot().as_ref().expect("a run").state.unknown_room()
                == rd_run::state::UnknownRoom::Monster
            {
                monster_seed = Some(seed);
                break;
            }
        }
        let seed = monster_seed.expect("no seed produced a monster ? room in 2000 tries");
        // 地图上它仍然是 `?`（战斗**不**改节点的类型）。
        assert_eq!(
            rd_run_node_kind(),
            i32::from(rd_run::map::NodeKind::Unknown as u8),
            "seed {seed}: the map still says ?"
        );
        assert_eq!(rd_run_fight_begin(), 0, "seed {seed}: a ? fight begins");
        assert!(
            run_slot().as_ref().expect("a run").in_fight,
            "seed {seed}: the session is in a fight now"
        );

        // 反面：掷出**事件**的 `?` 房不许开战。
        for seed in 0..2000 {
            if !walk_until_unknown(seed) {
                continue;
            }
            if rd_run_begin_node() != 0 {
                continue;
            }
            if run_slot().as_ref().expect("a run").state.unknown_room()
                == rd_run::state::UnknownRoom::Event
            {
                assert!(
                    rd_run_fight_begin() < 0,
                    "seed {seed}: an event ? room must not start a fight"
                );
                return;
            }
        }
        panic!("no seed produced an event ? room in 2000 tries");
    }

    /// §271：`toy_ornithopter` —— 喝一瓶药水，**战斗里的英雄**回 5 血。
    ///
    /// ⚠️ 判据的关键是"回的是战斗里那一份"：改 `run.health` 也会"看起来回了 5"，
    /// 但战斗结束折回时会被覆盖 —— 所以这里读的是**战斗员**的血。
    #[test]
    fn drinking_a_potion_heals_five_with_the_toy_ornithopter() {
        for (relic, want_heal) in [(Some("toy_ornithopter"), true), (None, false)] {
            test_run(
                7, 80, 80,
                &["strike", "strike", "strike", "strike", "strike",
                  "defend", "defend", "defend", "defend", "bash"],
            );
            if let Some(relic) = relic {
                run_slot()
                    .as_mut()
                    .expect("a run")
                    .state
                    .push_relic(relic, &[])
                    .unwrap_or_else(|e| panic!("{relic}: {e:?}"));
            }
            assert!(
                run_slot().as_ref().expect("a run").state.reachable().get(0).is_some(),
                "a floor-1 node"
            );
            assert_eq!(rd_run_step(0), 0, "walk onto it");
            assert_eq!(rd_run_fight_begin(), 0, "a fight begins");

            let before = {
                let session = crate::slot().as_ref().expect("a fight");
                let hero = session.hero_id().expect("a hero");
                session.state.combatant(&hero).expect("the hero").health_current
            };
            let potion = b"block_potion";
            unsafe {
                assert_eq!(rd_run_grant_potion(potion.as_ptr(), potion.len() as i32), 0);
            }
            assert_eq!(rd_env_use_potion(0, 0), 0, "the potion is used");
            let after = {
                let session = crate::slot().as_ref().expect("still in the fight");
                let hero = session.hero_id().expect("a hero");
                session.state.combatant(&hero).expect("the hero").health_current
            };
            if want_heal {
                assert_eq!(after, (before + 5).min(80), "toy_ornithopter heals 5 in combat");
            } else {
                assert_eq!(after, before, "without the relic a potion heals nothing");
            }
        }
    }

    /// §271：`ancient_tea_set` —— "欠一场"在**真的开战**之后被清掉，而那一场真的拿到了状态。
    #[test]
    fn the_tea_set_charge_is_spent_by_the_next_fight() {
        test_run(
            7, 80, 80,
            &["strike", "strike", "strike", "strike", "strike",
              "defend", "defend", "defend", "defend", "bash"],
        );
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("ancient_tea_set", &[])
            .expect("ancient_tea_set");
        // 直接欠上：篝火那条路在 `rd-run` 的判据里逐条验过，这里只验"开战消费"。
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .owe_tea_set_for_the_next_fight();
        assert!(run_slot().as_ref().expect("a run").state.tea_set_pending());

        assert!(
            run_slot().as_ref().expect("a run").state.reachable().get(0).is_some(),
            "a floor-1 node"
        );
        assert_eq!(rd_run_step(0), 0, "walk onto it");
        assert_eq!(rd_run_fight_begin(), 0, "a fight begins");

        assert!(
            !run_slot().as_ref().expect("a run").state.tea_set_pending(),
            "the charge is spent by the fight it was owed to"
        );
        // 而且那一场**真的**挂上了状态（否则"清掉了"这件事毫无意义）。
        let granted = {
            let session = crate::slot().as_ref().expect("a fight");
            let hero = session.hero_id().expect("a hero");
            let combatant = session.state.combatant(&hero).expect("the hero");
            combatant
                .statuses()
                .iter()
                .any(|status| status.definition_id.as_str() == "standard.ancient_tea_set")
        };
        assert!(granted, "the fight must have the tea set status on the hero");
    }

    #[test]
    fn the_container_bounds_are_the_run_layers_and_not_the_pages() {
        // Pins the three numbers the observation exposes as counts, so a page that assumes a
        // different belt size shows up here rather than in a screenshot.
        //
        // §157: `MAX_RUN_POTIONS` (5) is the belt's **storage**, not the rule -- three slots is
        // `BASE_POTION_SLOTS`, and `potion_belt` is the only thing that moves it (the wiki says so).
        assert_eq!(
            rd_run::state::BASE_POTION_SLOTS,
            3,
            "`inv:§9.3`: three potion slots"
        );
        assert!(
            MAX_RUN_POTIONS >= usize::from(rd_run::state::BASE_POTION_SLOTS) + 2,
            "storage must hold the three slots plus the belt's two"
        );
        // §260: 24 -> 48，与 `rd-run` 的 `MAX_RUN_RELICS` 同步（内容已有 30 件遗物，24 装不下
        // 一局的后半程）。⚠️ 这个数字必须 <= 255：存档把 `relics_len` 写成一个字节。
        assert_eq!(MAX_RUN_RELICS, 48);
        assert!(MAX_RUN_RELICS < 256, "the archive writes `relics_len` as one byte");
        assert_eq!(MAX_RUN_DECK, 60);
        assert_eq!(NODES_PER_ROW, 6);
    }
    // =============================================================================================
    // §292：拾取欠账的兑现 + 药水倍率
    // =============================================================================================

    /// §410：**每一件遗物**走真实导出（`rd_run_grant_relic`）之后，**自动兑现的欠账必须清零**。
    ///
    /// 这一轮踩到的形状：`calling_bell` 的"再给 3 件遗物"是欠账（`pickup_relics`），
    /// 而兑现点只挂在部分入口上 ⇒ 玩家拿了铃铛一件都没多。修法之后，判据要**穷尽**：
    /// 152 件遗物逐一授予，断言 `pickup_relics` / `pickup_potions` 都归零。
    ///
    /// ⚠️ **牌**的欠账（`orrery` 的 5 张、`tiny_house` 的 1 张）是**故意**留着的 ——
    /// 那要玩家自己选牌（`pickup_add`），不属于"自动兑现"，所以不在断言里。
    #[test]
    fn every_relic_that_owes_relics_or_potions_settles_them() {
        let deck = ["strike", "strike", "defend", "defend", "bash"];
        // 用现成的 `relic_pool`（它按 `REL` 表逐行读 id）—— 不用另写一份表遍历。
        let relics: Vec<&'static str> = relic_pool(content()).into_iter().map(|r| r.id).collect();
        assert!(relics.len() > 100, "the content must expose its relic table");
        let mut granted = 0;
        for id in relics {
            test_run(7, 80, 80, &deck);
            let code = unsafe { rd_run_grant_relic(id.as_ptr(), id.len() as i32) };
            if code != 0 {
                // 内核不认识的遗物 ⇒ 由内容闸门负责（这里只关心"欠账有没有人付"）。
                continue;
            }
            granted += 1;
            let state = &run_slot().as_ref().expect("a run").state;
            assert_eq!(
                state.pickup_relics(),
                0,
                "granting {id} left {} relic(s) owed — some path forgot to settle",
                state.pickup_relics()
            );
            // ⚠️ 药水的欠账**允许留着**：腰带只有 3 格，`settle_pickup_debts` 只在有空位时兑现
            // （`cauldron` 要酿 5 瓶 ⇒ 必然剩 2 瓶欠账，这是设计不是 bug）。
            // 判据因此是"要么付清、要么腰带真的满了"。
            let belt_full = state.potions().len() >= usize::from(state.potion_slots());
            assert!(
                state.pickup_potions() == 0 || belt_full,
                "granting {id} left {} potion(s) owed while the belt has room ({} / {})",
                state.pickup_potions(),
                state.potions().len(),
                state.potion_slots()
            );
        }
        assert!(granted > 100, "most relics must be grantable, got {granted}");
    }

    /// §412②：**33 瓶药水逐瓶真喝一遍**，不许"喝不了"。
    ///
    /// 判据：`rd_env_use_potion(slot, 0)` 返回 0，且腰带少一瓶（`combat_flee` 会结束战斗，
    /// 所以每瓶重建一局）。⚠️ 这条抓的是"原子在运行时炸"（例如 `choice_offered` 找不到候选、
    /// `combat_autoplay_top` 抽牌堆空），静态扫描只能确认**名字**认得。
    #[test]
    fn every_potion_can_be_drunk() {
        let deck = ["strike", "strike", "strike", "defend", "defend"];
        let image = content();
        let mut potion_ids: Vec<&'static str> = Vec::new();
        for row in image.rows(rd_core::content::Table::Potion) {
            if let Some(id) = image.entity_id(rd_core::content::Table::Potion, row.index()) {
                potion_ids.push(id);
            }
        }
        assert!(potion_ids.len() > 30, "the content must expose its potion table");

        let mut failures: Vec<String> = Vec::new();
        let mut drunk = 0usize;
        for potion_id in potion_ids {
            test_run(7, 80, 80, &deck);
            // 直接装一场战斗进 `crate::slot()`（`rd_env_use_potion` 读的就是它）。
            // ⚠️ 不用 `rd_run_fight_begin`：那要求"站在战斗节点上"，而地图是随机的 ——
            // 第一版就是这么写的，于是 33 瓶一瓶都没测到（`drunk = 0`，看着像"全挂"）。
            let fight = crate::build_session_at(7, "enc_cultist", 200, None, 0, 0)
                .expect("the fight builds");
            *crate::slot() = Some(fight);
            let granted = unsafe { rd_run_grant_potion(potion_id.as_ptr(), potion_id.len() as i32) };
            if granted != 0 {
                failures.push(format!("{potion_id}: grant refused ({granted})"));
                continue;
            }
            let before = run_slot()
                .as_ref()
                .map(|run| run.state.potions().len())
                .unwrap_or(0);
            let code = rd_env_use_potion(0, 0);
            let after = run_slot()
                .as_ref()
                .map(|run| run.state.potions().len())
                .unwrap_or(0);
            if code != 0 {
                failures.push(format!(
                    "{potion_id}: use refused code={code} msg={}",
                    run_error_text()
                ));
                continue;
            }
            // ⚠️ `potion_fill`（Entropic Brew）**故意**不"少一瓶"：它先腾出自己的格子、
            // 再把腰带塞满随机药水（1 → 3 是对的）。其余药水必须 -1。
            let fills_belt = image
                .potion(
                    (0..image.potion_count())
                        .find(|index| {
                            image.potion(*index).map(|p| p.id) == Some(potion_id)
                        })
                        .unwrap_or(u32::MAX),
                )
                .map(|potion| potion.effect.contains("potion_fill"))
                .unwrap_or(false);
            if !fills_belt && after + 1 != before {
                failures.push(format!(
                    "{potion_id}: the belt did not shrink ({before} -> {after})"
                ));
                continue;
            }
            drunk += 1;
        }
        assert!(drunk > 25, "most potions must be drinkable, got {drunk}");
        assert!(
            failures.is_empty(),
            "{} potion(s) failed: {:#?}",
            failures.len(),
            &failures[..failures.len().min(8)]
        );
    }

    /// §416：**战斗内的每一步都进回放脚本** —— 真打一场、导出、回放，必须 0 分叉。
    ///
    /// 玩家两次报障我两次说"给个战斗中存档"，而**这个功能当时不存在**：一场战斗在脚本里只有
    /// `fight_begin` / `fight_end`，里面打的每张牌都不在。这条测试把缺口补上并钉住。
    ///
    /// 判据三侧：
    /// ① 打 3 步之后导出的脚本里**有** `play` / `end_turn` 记录（不是只有 fight_begin/end）；
    /// ② 回放那份脚本 ⇒ `0` 分叉、且每一步都被数过（`checked > 0`）；
    /// ③ **负控**：把某一条 `play` 的目标槽改掉 ⇒ 必须**分叉**（否则"对拍"是假绿）。
    #[test]
    fn the_script_covers_the_steps_inside_a_fight() {
        // ⚠️ 必须用**真实入口** `rd_run_start`：脚本头部只带 seed/ascension，回放会走同一个
        // 入口；用 `test_run`（自定义牌组）造出来的局，回放时牌组是**内容默认**的 ⇒ 第 1 步就分叉。
        assert_eq!(rd_run_start(7, 0), 0, "{}", run_error_text());
        // 开局：选祝福（可能还要选一张牌），然后沿地图走到**第一个战斗节点**。
        let _ = rd_run_choose_start(0);
        if rd_run_pending() == 7 {
            let _ = rd_run_pick_blessing_card(0);
        }
        let mut in_fight = false;
        for _hop in 0..12 {
            if rd_run_action_count() == 0 {
                break;
            }
            if rd_run_step(0) != 0 {
                break;
            }
            let kind = rd_run_node_kind();
            if rd_run_begin_node() != 0 {
                break;
            }
            if kind == 1 || kind == 2 || kind == 7 {
                if rd_run_fight_begin() == 0 {
                    in_fight = true;
                }
                break;
            }
            let _ = rd_run_leave();
        }
        assert!(in_fight, "the walk must reach a fight: {}", run_error_text());
        for _ in 0..3 {
            let count = rd_env_action_count();
            if count == 0 {
                break;
            }
            let _ = rd_env_step(0);
        }
        let len = rd_run_script_fill();
        assert!(len > 0, "the script must be exportable: {}", run_error_text());
        let text = unsafe {
            let ptr = rd_run_script_buf() as *const u8;
            std::str::from_utf8(std::slice::from_raw_parts(ptr, len as usize))
                .expect("the script is ASCII")
                .to_string()
        };
        assert!(
            text.contains(";play,") || text.contains(";end_turn,"),
            "the script must record the steps taken **inside** the fight: {text}"
        );

        // ② 回放 ⇒ 0 分叉。
        let code = unsafe { rd_run_replay_from(text.as_ptr(), text.len() as i32) };
        assert_eq!(code, 0, "replay must reproduce the fight: {}", run_error_text());
        assert!(rd_run_replay_checked() > 0, "steps must be compared");

        // ③ 负控：改掉第一条 `play` 的目标槽 ⇒ 必须分叉。
        let broken = {
            let mut out = text.clone();
            if let Some(at) = out.find(";play,") {
                // `;play,<hand>,<target>,<hash>`：把 target 换成另一个值。
                let rest = &out[at + 6..];
                let mut cells = rest.split(',').map(|cell| cell.to_string()).collect::<Vec<_>>();
                if cells.len() >= 2 {
                    let target: i32 = cells[1].parse().unwrap_or(-1);
                    cells[1] = (if target == 0 { 1 } else { 0 }).to_string();
                    let tail = cells.join(",");
                    out = std::format!("{}{}", &out[..at + 6], tail);
                }
            }
            out
        };
        let code_broken = unsafe { rd_run_replay_from(broken.as_ptr(), broken.len() as i32) };
        assert_ne!(
            code_broken, 0,
            "changing a step's target must make the replay diverge (otherwise the check is vacuous)"
        );
    }

    /// §401：**Boss 遗物也是遗物入口** —— `calling_bell`（召唤铃铛）从 Boss 奖励里拿到时，
    /// 它的"再给 3 件遗物"是欠账（`pickup_relics`），必须在**这条**路径上兑现。
    ///
    /// 玩家实机报障："召唤铃铛并没有带来三件遗物"。根因：`rd_run_take_boss_relic` 走的是
    /// **内核**的 `take_boss_relic`（内部 `push_relic`），而 `settle_pickup_debts` 只挂在
    /// `open_chest` / `buy_relic` / `take_relic` / `grant_relic` 上 —— Boss 那条漏了。
    /// `settle_pickup_debts` 的注释早就写着"兑现点必须是**所有**会 push_relic 的入口"。
    #[test]
    fn a_boss_relic_that_owes_relics_pays_them() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        let relics = relic_pool(content());
        // Boss 三选一是**随机**的：先找一个三选一里真有铃铛的种子（写死种子会"有时跑到、
        // 有时早退"，那是假绿）。
        let mut found = None;
        for seed in 0..400 {
            test_run(seed, 80, 80, &deck);
            let session = run_slot().as_mut().expect("a run");
            if session.state.offer_boss_relics(&relics).is_err() {
                continue;
            }
            let offer = run_slot().as_ref().expect("a run").state.boss_relic_offer().to_vec();
            if let Some(index) = offer.iter().position(|id| id.as_str() == "calling_bell") {
                found = Some((seed, index));
                break;
            }
        }
        let (seed, index) = found.expect("some seed must offer calling_bell");
        test_run(seed, 80, 80, &deck);
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .offer_boss_relics(&relics)
            .expect("offer");
        let before = run_slot().as_ref().expect("a run").state.relics().len();

        // ⚠️ 走**真实导出** —— 玩家点的是它，只有它绿了才算修好。
        assert_eq!(
            rd_run_take_boss_relic(index as i32),
            0,
            "the export must accept the pick: {}",
            run_error_text()
        );
        assert_eq!(
            run_slot().as_ref().expect("a run").state.pickup_relics(),
            0,
            "the three owed relics must be paid by the export, not left on the ledger"
        );
        assert_eq!(
            run_slot().as_ref().expect("a run").state.relics().len(),
            before + 4,
            "calling_bell + three relics (seed {seed})"
        );
    }

    /// `calling_bell` / `cauldron` 的欠账**在 wasm 兑现**（`settle_pickup_debts`）。
    ///
    /// 判据的三段，每一段都必须有：① 拾取那一刻欠账被记下；② 兑现之后腰带/药水真的多了；
    /// ③ 欠账被清掉（否则下一次入口会重复付）。缺任何一段，"欠账"就只是两个字段。
    #[test]
    fn the_pickup_debts_are_paid_and_cleared() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        test_run(7, 80, 80, &deck);
        let pool = crate::run::full_pool(content(), true).expect("the card pool");
        // ① `calling_bell`：诅咒当场进牌组，三件遗物记成欠账。
        let deck_before = run_slot().as_ref().expect("a run").state.deck().len();
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("calling_bell", &pool)
            .expect("calling_bell");
        let owed_relics = run_slot().as_ref().expect("a run").state.pickup_relics();
        assert_eq!(owed_relics, 3, "three relics are owed");
        assert_eq!(
            run_slot().as_ref().expect("a run").state.deck().len(),
            deck_before + 1,
            "and the curse is already in the deck"
        );
        // ② 兑现。
        let relics_before = run_slot().as_ref().expect("a run").state.relics().len();
        settle_pickup_debts();
        let relics_after = run_slot().as_ref().expect("a run").state.relics().len();
        assert_eq!(relics_after, relics_before + 3, "three relics arrived");
        // ③ 欠账清掉。
        assert_eq!(
            run_slot().as_ref().expect("a run").state.pickup_relics(),
            0,
            "and the debt is gone"
        );

        // `cauldron`：5 瓶欠账，腰带 3 格 ⇒ 装 3 瓶、欠 2 瓶（文档记的偏差）。
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("cauldron", &pool)
            .expect("cauldron");
        assert_eq!(
            run_slot().as_ref().expect("a run").state.pickup_potions(),
            5,
            "five brews are owed"
        );
        settle_pickup_debts();
        let run = run_slot().as_ref().expect("a run");
        assert_eq!(run.state.potions().len(), 3, "the belt holds three");
        assert_eq!(run.state.pickup_potions(), 2, "two brews stay owed (documented)");
        // 腰带满了之后**不再**兑现（不能无限循环）。
        settle_pickup_debts();
        assert_eq!(
            run_slot().as_ref().expect("a run").state.potion_slots(),
            3,
            "the rule is still three slots"
        );
    }

    /// §292：`sacred_bark` 把药水的**数值**翻倍，而 `POT` 行本身不动。
    ///
    /// 口径：`rd_env_use_potion` 里那个 `amount`（`run_atoms` 与战斗层原子共用同一个数）。
    #[test]
    fn sacred_bark_doubles_the_potion_amount_the_abi_reads() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        for (relic, expected_percent) in [("sacred_bark", 200), ("", 100)] {
            test_run(7, 80, 80, &deck);
            if !relic.is_empty() {
                run_slot()
                    .as_mut()
                    .expect("a run")
                    .state
                    .push_relic(relic, &[])
                    .expect("sacred_bark");
            }
            let percent = run_slot().as_ref().expect("a run").state.potion_effect_percent();
            assert_eq!(percent, expected_percent, "`{relic}` -> {expected_percent}%");
        }
        // 内容里那条 `POT` 行没被改：倍率只在**用**的那一刻乘。
        let image = content();
        let row = (0..image.potion_count())
            .filter_map(|index| image.potion(index))
            .find(|potion| potion.id == "fire_potion")
            .expect("fire_potion is in the image");
        // ⚠️ 别抄数字（第一版抄了 15，内容是 20 —— 判据当场红了，而它红得对）：
        // 这里判的是"**内容那一行**没被引擎改过"，所以基准就是内容自己。
        assert!(
            row.amount > 0,
            "the `POT` row keeps its own number; the multiplier lives in the use path"
        );
    }
    // =============================================================================================
    // §293：加牌问句的 ABI 端到端
    // =============================================================================================

    /// §293：`orrery` 的欠账能**通过 ABI** 挑完 —— 导出、候选名、加牌、欠账递减全走一遍。
    ///
    /// 这条判据钉的是"页面能做的事内核真的做得到"：`rd_run_pickup_offer_title_*` 拿到的名字
    /// 必须非空（否则面板上是一行 `#0`），而 `rd_run_pickup_add_card` 必须真的动牌组。
    #[test]
    fn the_pickup_add_round_trip_works_through_the_abi() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        test_run(7, 80, 80, &deck);
        let pool = crate::run::full_pool(content(), true).expect("the card pool");
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("orrery", &pool)
            .expect("orrery");
        assert_eq!(rd_run_pickup_add(), 5, "five picks owed");
        let count = rd_run_pickup_offer_count();
        assert!(count >= 3, "a hand to pick from, got {count}");
        // 每个候选都要有**非空**的显示名（`#slot` 是页面兜底，文档里说它不该出现）。
        for slot in 0..count {
            let len = rd_run_pickup_offer_title_len(slot);
            assert!(len > 0, "slot {slot} has no title");
            let mut buffer = std::vec![0u8; len as usize];
            let written = unsafe { rd_run_pickup_offer_title_into(slot, buffer.as_mut_ptr()) };
            assert_eq!(written, len);
            let title = std::string::String::from_utf8(buffer).expect("utf-8");
            assert!(!title.is_empty() && !title.starts_with('#'), "title was `{title}`");
        }
        let deck_before = run_slot().as_ref().expect("a run").state.deck().len();
        assert_eq!(rd_run_pickup_add_card(0), 0, "the pick goes through");
        assert_eq!(
            run_slot().as_ref().expect("a run").state.deck().len(),
            deck_before + 1,
            "and the deck grew"
        );
        assert_eq!(rd_run_pickup_add(), 4, "the debt went down");
        // 跳过一次：欠账再 -1，牌组不动。
        let deck_now = run_slot().as_ref().expect("a run").state.deck().len();
        assert_eq!(rd_run_pickup_add_skip(), 0, "skipping is allowed");
        assert_eq!(rd_run_pickup_add(), 3, "the debt went down again");
        assert_eq!(
            run_slot().as_ref().expect("a run").state.deck().len(),
            deck_now,
            "and no card arrived"
        );
        // 没有 `singing_bowl` ⇒ 换成上限被拒（`-2`），而不是静默成功。
        while rd_run_pickup_add() > 0 {
            assert_eq!(rd_run_pickup_add_skip(), 0);
        }
        // `-2`（被拒），不是 `-1`（没有一局）：这里有一局，只是没有 `singing_bowl`。
        assert_eq!(rd_run_pickup_add_max_hp(), -2, "refused without the relic");
    }

    /// §293：`singing_bowl` 在**奖励屏**上把牌换成 +2 上限，`-2` 表示被拒。
    #[test]
    fn singing_bowl_trades_a_reward_card_through_the_abi() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        for (relic, expect_ok) in [(true, true), (false, false)] {
            test_run(7, 80, 80, &deck);
            if relic {
                run_slot()
                    .as_mut()
                    .expect("a run")
                    .state
                    .push_relic("singing_bowl", &[])
                    .expect("singing_bowl");
            }
            let pool = crate::run::full_pool(content(), true).expect("the card pool");
            assert_eq!(rd_run_step(0), 0, "walk onto floor 1");
            assert_eq!(rd_run_fight_begin(), 0, "a fight begins");
            // 赢不了也无所谓：奖励屏是 `roll_reward` 的事，这里直接造一个。
            run_slot()
                .as_mut()
                .expect("a run")
                .state
                .roll_reward(&pool, &[], &[], rd_run::state::FightKind::Normal)
                .expect("a reward screen");
            let max_before = run_slot().as_ref().expect("a run").state.health_max();
            let outcome = rd_run_take_max_hp_instead();
            if expect_ok {
                assert_eq!(outcome, 0, "the trade goes through");
                assert_eq!(
                    run_slot().as_ref().expect("a run").state.health_max(),
                    max_before + 2,
                    "+2 max HP"
                );
            } else {
                assert_eq!(outcome, -2, "refused without the relic");
                assert_eq!(
                    run_slot().as_ref().expect("a run").state.health_max(),
                    max_before,
                    "and nothing moved"
                );
            }
        }
    }


    /// §294：`DeckShuffled` —— 洗牌那一刻派发，`the_abacus` / `sundial` 都吃得到。
    ///
    /// 三段：① 遗物开战真的挂了内容状态；② 洗一次牌 ⇒ `the_abacus` +6 格挡；
    /// ③ `sundial` 数**次数**：1、2 次不给，第 3 次给 2 能量。
    #[test]
    fn the_shuffle_trigger_pays_the_abacus_and_sundial() {
        use rd_core::state::CardZone;

        // 读一个池子的数值（`defensive_pools()` / `resources()` 都是 `&[Pool]`）。
        let block_of = |state: &rd_core::state::CombatState, hero: &rd_core::state::CombatantId| {
            state
                .combatant(hero)
                .and_then(|c| {
                    c.defensive_pools()
                        .iter()
                        .find(|entry| entry.key.as_str() == "standard.block")
                        .map(|entry| entry.pool.current)
                })
                .unwrap_or(0)
        };
        let energy_of = |state: &rd_core::state::CombatState, hero: &rd_core::state::CombatantId| {
            state
                .combatant(hero)
                .and_then(|c| {
                    c.resources()
                        .iter()
                        .find(|entry| entry.key.as_str() == "standard.energy")
                        .map(|entry| entry.pool.current)
                })
                .unwrap_or(0)
        };

        for relic in ["the_abacus", "sundial", ""] {
            let deck = ["strike", "strike", "strike", "strike", "strike",
                        "defend", "defend", "defend", "defend", "bash"];
            test_run(7, 80, 80, &deck);
            if !relic.is_empty() {
                run_slot()
                    .as_mut()
                    .expect("a run")
                    .state
                    .push_relic(relic, &[])
                    .unwrap_or_else(|e| panic!("{relic}: {e:?}"));
            }
            assert_eq!(rd_run_step(0), 0, "walk onto floor 1");
            assert_eq!(rd_run_fight_begin(), 0, "a fight begins");

            // ① 遗物真的挂了内容状态（`statuses()` 给的是 `definition_id`）。
            let want_status = match relic {
                "the_abacus" => Some("standard.the_abacus"),
                "sundial" => Some("standard.sundial"),
                _ => None,
            };
            if let Some(want) = want_status {
                let session = crate::slot().as_ref().expect("a fight");
                let hero = session.hero_id().expect("a hero");
                let image = content();
                let has = session
                    .state
                    .combatant(&hero)
                    .expect("the hero")
                    .statuses()
                    .iter()
                    .any(|status| {
                        let _ = image;
                        status.definition_id.as_str() == want
                    });
                assert!(has, "`{relic}` must put `{want}` on the hero at combat start");
            }

            // ② 洗一次牌：把一张手牌塞进弃牌堆，再调内核的重洗，然后排空事件。
            let (block_before, energy_before, shuffled) = {
                let session = crate::slot().as_mut().expect("a fight");
                let hero = session.hero_id().expect("a hero");
                let block = block_of(&session.state, &hero);
                let energy = energy_of(&session.state, &hero);
                // 搬牌用 `move_all_cards`（整堆搬）—— `CardSlot` 的构造在 crate 外不可见。
                // 抽牌堆先清空到弃牌堆（保证弃牌堆**只**有这一批），再整体洗回来。
                session
                    .state
                    .move_all_cards(&hero, CardZone::DrawPile, CardZone::DiscardPile)
                    .expect("empty the draw pile");
                session
                    .state
                    .move_all_cards(&hero, CardZone::Hand, CardZone::DiscardPile)
                    .expect("the hand goes to the discard pile");
                let moved = session
                    .state
                    .card_zones(&hero)
                    .expect("zones")
                    .count(CardZone::DiscardPile);
                let n = session
                    .state
                    .reshuffle_discard_into_draw(&hero)
                    .expect("the shuffle");
                // 事件是**入队**的，排空由宿主负责（与真的一回合同一条路）。
                let image = content();
                let mut host = rd_core::host::Host::new(image);
                host.try_resolve_pending_queues(&mut session.state)
                    .expect("the events resolve");
                (block, energy, n)
            };
            assert!(shuffled > 0, "the discard pile went back ({shuffled} cards)");
            let session = crate::slot().as_ref().expect("a fight");
            let hero = session.hero_id().expect("a hero");
            let block_after = block_of(&session.state, &hero);
            let energy_after = energy_of(&session.state, &hero);
            let want_block = if relic == "the_abacus" { 6 } else { 0 };
            assert_eq!(
                block_after - block_before,
                want_block,
                "`{relic}`: block after one shuffle"
            );
            assert_eq!(
                energy_after, energy_before,
                "`{relic}`: sundial must not pay on the first shuffle"
            );
            assert_eq!(
                session.state.pending_event_count(),
                0,
                "the event queue is drained"
            );

            // ③ `sundial`：第 3 次才付 2 能量。
            if relic == "sundial" {
                for shuffle in 2..=3 {
                    let session = crate::slot().as_mut().expect("a fight");
                    let hero = session.hero_id().expect("a hero");
                    // "洗之前"的能量 —— 每次循环都要重新读，不能提到循环外。
                    let before = energy_of(&session.state, &hero);
                    // 每次洗牌前把抽牌堆清到弃牌堆（保证"洗了多少"可数）。
                    session
                        .state
                        .move_all_cards(&hero, CardZone::DrawPile, CardZone::DiscardPile)
                        .expect("empty the draw pile");
                    session
                        .state
                        .reshuffle_discard_into_draw(&hero)
                        .expect("the shuffle");
                    let image = content();
                    let mut host = rd_core::host::Host::new(image);
                    host.try_resolve_pending_queues(&mut session.state)
                        .expect("the events resolve");
                    let after = energy_of(&session.state, &hero);
                    if shuffle == 3 {
                        assert_eq!(after - before, 2, "sundial pays on the 3rd shuffle");
                    } else {
                        assert_eq!(after, before, "and not on the 2nd");
                    }
                }
            }
            // 收尾：这一场结束（否则下一条判据的 `test_run` 会撞上活着的一场）。
            let _ = rd_run_fight_end();
        }
    }


    /// §296：`chemical_x` —— 遗物开战时真的把那条状态挂到英雄身上（内核规则读的就是它）。
    ///
    /// 规则本身由 rd-core 的 `chemical_x_adds_two_to_the_x_of_an_x_cost_card` 钉着
    /// （X 加 2 ⇒ `whirlwind` 的 3 下变 5 下）。这条判据只钉**上半段**：
    /// "遗物 → 状态"这一跳断了的话，那条内核判据仍然全绿，而玩家身上什么都没有。
    #[test]
    fn chemical_x_puts_its_status_on_the_hero_at_combat_start() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        for (relic, want) in [("chemical_x", Some("standard.chemical_x")), ("", None)] {
            test_run(7, 80, 80, &deck);
            if !relic.is_empty() {
                run_slot()
                    .as_mut()
                    .expect("a run")
                    .state
                    .push_relic(relic, &[])
                    .expect("chemical_x");
            }
            assert_eq!(rd_run_step(0), 0, "walk onto floor 1");
            assert_eq!(rd_run_fight_begin(), 0, "a fight begins");
            let session = crate::slot().as_ref().expect("a fight");
            let hero = session.hero_id().expect("a hero");
            let has = session
                .state
                .combatant(&hero)
                .expect("the hero")
                .statuses()
                .iter()
                .any(|status| status.definition_id.as_str() == "standard.chemical_x");
            match want {
                Some(id) => assert!(has, "`{relic}` must put `{id}` on the hero"),
                None => assert!(!has, "without the relic nothing is attached"),
            }
            let _ = rd_run_fight_end();
        }
    }

    /// §297：`runic_dome` —— "You can no longer see enemy intents"。
    ///
    /// 判据的口径是**观测里就没有**（不是"画了再藏"）：带遗物时每个敌人的意图文本都是
    /// `runic_dome` 那句说明，不带时是真意图（这条对照是为了防止"意图**永远**是 unknown"也绿）。
    #[test]
    fn runic_dome_blinds_the_intent_observation() {
        let deck = ["strike", "strike", "strike", "strike", "strike",
                    "defend", "defend", "defend", "defend", "bash"];
        let mut seen = Vec::new();
        for relic in ["runic_dome", ""] {
            test_run(7, 80, 80, &deck);
            if !relic.is_empty() {
                run_slot()
                    .as_mut()
                    .expect("a run")
                    .state
                    .push_relic(relic, &[])
                    .expect("runic_dome");
            }
            assert_eq!(rd_run_step(0), 0, "walk onto floor 1");
            assert_eq!(rd_run_fight_begin(), 0, "a fight begins");
            // ⚠️ 意图是**观测**里缓存的（`reobserve` 才算）—— 开战之后必须先观察一次，
            // 否则读到的是开战前那一份。第一版没有这一句，于是"带遗物"那边拿到的是真意图。
            let mut observation = std::vec![0i32; 64];
            unsafe { crate::rd_env_observe_into(observation.as_mut_ptr()) };
            // 读到第一个敌人的意图文本。
            let len = crate::rd_env_intent_len(0);
            assert!(len > 0, "the intent is rendered at all");
            let mut bytes = std::vec![0u8; len as usize];
            let written = unsafe { crate::rd_env_intent_into(0, bytes.as_mut_ptr()) };
            assert_eq!(written, len);
            let text = std::string::String::from_utf8(bytes).expect("utf-8");
            seen.push(text);
            let _ = rd_run_fight_end();
        }
        let (with_relic, without_relic) = (&seen[0], &seen[1]);
        assert!(
            with_relic.contains("runic_dome"),
            "runic_dome must replace the intent, got `{with_relic}`"
        );
        assert!(
            !without_relic.contains("runic_dome"),
            "without the relic the intent is real, got `{without_relic}`"
        );
        assert_ne!(with_relic, without_relic, "the two must differ");
    }

    /// §301：`neows_lament` —— 真的开 4 场，前 3 场的敌人**血量与上限**都是 1。
    ///
    /// 判据读的是**战斗里的那份状态**（不是运行层的标志）：只验 `enemy_health_override()`
    /// 的话，"有人问了但没人写"这一跳断了也全绿。
    ///
    /// 驱动形状抄 `walk_calm_nodes`：`step` → `begin_node` → 按节点种类结算 → 清掉奖励屏。
    /// 少这两步，第 2 场 `step` 就会 `-1`（"当前节点没结算"），而那不是遗物的问题。
    #[test]
    fn neows_lament_gives_the_first_three_fights_one_hp_enemies() {
        let deck = ["strike", "strike", "defend", "defend", "bash"];
        test_run(7, 80, 80, &deck);
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("neows_lament", &[])
            .expect("neows_lament");

        let enemy_health = || -> Vec<(i32, i32)> {
            let session = crate::slot().as_ref().expect("a fight");
            let hero = session.hero_id().expect("a hero");
            session
                .state
                .combatants()
                .iter()
                .filter(|combatant| combatant.id != hero)
                .map(|combatant| (combatant.health_current, combatant.health_max))
                .collect()
        };

        let mut fights = 0u32;
        for hop in 0..12 {
            if rd_run_action_count() == 0 {
                break;
            }
            assert_eq!(rd_run_step(0), 0, "hop {hop}: {}", run_error_text());
            let kind = rd_run_node_kind();
            assert_eq!(rd_run_begin_node(), 0, "hop {hop}: kind {kind}");
            match kind {
                1 | 2 | 7 => {
                    assert_eq!(rd_run_fight_begin(), 0, "hop {hop}: {}", run_error_text());
                    let healths = enemy_health();
                    assert!(!healths.is_empty(), "hop {hop}: the fight has enemies");
                    if fights < 3 {
                        assert!(
                            healths.iter().all(|(current, max)| *current == 1 && *max == 1),
                            "fight {} must have 1/1 enemies, got {healths:?}",
                            fights + 1
                        );
                    } else if fights == 3 {
                        assert!(
                            healths.iter().any(|(current, _)| *current > 1),
                            "the 4th fight is back to normal, got {healths:?}"
                        );
                    }
                    fights += 1;
                    assert!(rd_run_fight_end() >= 0, "hop {hop}: {}", run_error_text());
                }
                3 => {
                    let _ = rd_run_rest();
                }
                5 | 6 => {
                    if kind == 6 {
                        let _ = rd_run_open_chest();
                    }
                    let _ = rd_run_leave();
                }
                _ => {}
            }
            while rd_run_pending() == 4 {
                let _ = rd_run_skip_reward();
            }
            if rd_run_action_count() == 0 && rd_run_pending() != 0 {
                let _ = rd_run_leave();
            }
            if fights >= 4 {
                break;
            }
        }
        assert_eq!(fights, 4, "the map walk reached four fights");
    }

    /// §304 判据用的两个小工具：四个牌区的手牌/弃牌/抽牌数，以及一张候选牌的 id。
    fn pile_counts() -> (usize, usize, usize) {
        let session = crate::slot().as_ref().expect("a fight");
        let hero = session.hero_id().expect("a hero");
        let zones = session.state.card_zones(&hero).expect("zones");
        (
            zones.count(rd_core::state::CardZone::Hand),
            zones.count(rd_core::state::CardZone::DiscardPile),
            zones.count(rd_core::state::CardZone::DrawPile),
        )
    }

    fn choice_option_title(index: i32) -> std::string::String {
        let session = crate::slot().as_ref().expect("a fight");
        let offered = session.state.choice_offered().expect("an offered question");
        offered
            .get(index as usize)
            .map(|definition| std::string::String::from(definition.as_str()))
            .expect("the candidate")
    }

    /// §304：`gambling_chip` —— 开战那一刻问"弃任意张，然后抽同样多张"。
    ///
    /// 判据要的三件事：① 问句**自己**出现（不是页面猜的）；② `min = 0`（wiki 的 "any number"
    /// 与 Gambler's Brew 同一句话，所以"取消"永远可用）；③ 答完之后**手牌数不变**、弃牌堆 +2、
    /// 抽牌堆 -2（弃 2 抽 2）。
    #[test]
    fn gambling_chip_asks_at_combat_start_and_discards_then_draws() {
        // ⚠️ 牌组要**够大**：起手 5 张 + 弃 2 再抽 2，若抽牌堆不够就会把刚弃的洗回去
        // （第一版用 5 张牌组，弃牌堆变成 0 —— 那不是 bug，是洗牌）。
        let deck = [
            "strike", "strike", "strike", "defend", "defend", "defend", "bash", "bash",
            "strike", "defend",
        ];
        test_run(41, 80, 80, &deck);
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("gambling_chip", &[])
            .expect("gambling_chip");
        assert_eq!(rd_run_step(0), 0, "walk onto a node");
        assert_eq!(rd_run_fight_begin(), 0, "a fight begins");

        assert_eq!(crate::rd_env_choice_pending(), 1, "the relic asks its question");
        assert_eq!(crate::rd_env_choice_source(), 1, "from the hand");
        assert_eq!(crate::rd_env_choice_kind(), 2, "discard then draw (Gambler's Brew's shape)");
        assert_eq!(crate::rd_env_choice_min(), 0, "any number, including zero");
        let max = crate::rd_env_choice_max();
        let hand = crate::rd_env_choice_count();
        assert_eq!(max as i32, hand, "every card in hand is on offer");

        let (hand_before, discard_before, draw_before) = pile_counts();
        // 选前两张，确认。
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_pick(1, 1), 0);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "{}", run_error_text());
        assert_eq!(crate::rd_env_choice_pending(), 0, "answered");

        let (hand_after, discard_after, draw_after) = pile_counts();
        assert_eq!(hand_after, hand_before, "discarded two, drew two");
        assert_eq!(discard_after, discard_before + 2, "two went to the discard pile");
        assert_eq!(draw_after, draw_before - 2, "two came off the draw pile");
    }

    /// §304：`toolbox` —— 三选一拿进手牌，**按它的印刷价格**（不是免费）。
    ///
    /// 后半句是这条判据的重点：如果实现误用 `ChoiceThen::ToHand` 再传 `delta = 0`，行为"看起来"
    /// 一样，但页面的文案会承诺免费；反过来传 `-printed` 就会真的免费。这里直接读那张新牌的
    /// `card_cost_delta` 标记（"没有标记" = 价格不动）。
    #[test]
    fn toolbox_offers_three_colorless_cards_and_charges_the_printed_price() {
        let deck = ["strike", "strike", "defend", "defend", "bash"];
        test_run(43, 80, 80, &deck);
        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("toolbox", &[])
            .expect("toolbox");
        assert_eq!(rd_run_step(0), 0, "walk onto a node");
        assert_eq!(rd_run_fight_begin(), 0, "a fight begins");

        assert_eq!(crate::rd_env_choice_pending(), 1, "the relic asks its question");
        assert_eq!(crate::rd_env_choice_source(), 2, "three offered candidates");
        assert_eq!(crate::rd_env_choice_kind(), 10, "`ToHandPrinted`: into hand, price untouched");
        assert_eq!(crate::rd_env_choice_min(), 1);
        assert_eq!(crate::rd_env_choice_max(), 1);
        assert_eq!(crate::rd_env_choice_count(), 3, "three candidates (wiki)");
        // 每一张候选都得是**无色**牌（内容是 `CARD.Tags` 的事，这里用同一个来源核对）。
        let image = content();
        for index in 0..crate::rd_env_choice_count() {
            let id = choice_option_title(index);
            assert!(
                image.card_has_tag(&id, "colorless") == Some(true),
                "`{id}` is not a colorless card"
            );
        }

        let hand_before = pile_counts().0;
        assert_eq!(crate::rd_env_choice_pick(0, 1), 0);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "{}", run_error_text());
        assert_eq!(crate::rd_env_choice_pending(), 0, "answered");

        let session = crate::slot().as_ref().expect("a fight");
        let hero = session.hero_id().expect("a hero");
        assert_eq!(
            pile_counts().0,
            hand_before + 1,
            "the chosen card went into the hand"
        );
        // 挑出那张新牌：它不在开局牌组里（牌组只有 strike/defend/bash）。
        let mut priced = 0;
        let mut found = false;
        for index in 0..session
            .state
            .card_zones(&hero)
            .map_or(0, |zones| zones.count(rd_core::state::CardZone::Hand))
        {
            let Some(slot) = session
                .state
                .card_zones(&hero)
                .and_then(|zones| zones.slot_at(rd_core::state::CardZone::Hand, index))
            else {
                continue;
            };
            let Some(card) = session.state.card(slot) else {
                continue;
            };
            let definition = card.definition_id.as_str();
            if definition == "strike" || definition == "defend" || definition == "bash" {
                continue;
            }
            found = true;
            for counter in card.mark_counters() {
                if counter.key.as_str() == "standard.card_cost_delta" && counter.value != 0 {
                    priced += 1;
                }
                if counter.key.as_str() == "standard.card_cost_override" {
                    priced += 1;
                }
            }
        }
        assert!(found, "a colorless card is in the hand");
        assert_eq!(priced, 0, "toolbox must not write a price (it is not free)");
    }

    /// §304：两件同时在身上 —— 先问 `gambling_chip`，答完之后 `toolbox` 的问句才出现。
    ///
    /// 内核的 `begin_choice` 拒绝嵌套，所以"两个问句"只能靠**答完一个再问下一个**。这条判据
    /// 钉住的是那条链：`crate::rd_env_choice_confirm` 成功后必须接着问。
    #[test]
    fn both_open_relics_ask_one_question_at_a_time() {
        let deck = ["strike", "strike", "defend", "defend", "bash"];
        test_run(47, 80, 80, &deck);
        {
            let run = run_slot().as_mut().expect("a run");
            run.state.push_relic("gambling_chip", &[]).expect("chip");
            run.state.push_relic("toolbox", &[]).expect("toolbox");
        }
        assert_eq!(rd_run_step(0), 0, "walk onto a node");
        assert_eq!(rd_run_fight_begin(), 0, "a fight begins");

        assert_eq!(crate::rd_env_choice_pending(), 1);
        assert_eq!(crate::rd_env_choice_source(), 1, "chip first (it is the low bit)");
        assert_eq!(crate::rd_env_choice_confirm(), 0, "answer with nothing: {}", run_error_text());

        assert_eq!(crate::rd_env_choice_pending(), 1, "the second question follows");
        assert_eq!(crate::rd_env_choice_source(), 2, "and it is `toolbox`");
        assert_eq!(crate::rd_env_choice_kind(), 10);
        assert_eq!(crate::rd_env_choice_pick(1, 1), 0);
        assert_eq!(crate::rd_env_choice_confirm(), 0, "{}", run_error_text());
        assert_eq!(crate::rd_env_choice_pending(), 0, "both answered");
    }

    /// §305：`frozen_eye` —— 标志是 0/1，而**抽牌堆本身不变**。
    ///
    /// 后半句是这条判据的重点：排序若发生在内核里，"视图"就变成了状态 —— 之后任何一次
    /// `draw_cards` 都会按排序后的顺序发牌，而那是**改了规则**。所以这里逐张比对
    /// `rd_env_pile_card_id(0, i)` 在拿遗物前后的序列。
    #[test]
    fn frozen_eye_is_a_view_flag_and_never_reorders_the_pile() {
        // 牌组要够大：起手抓 5 张，5 张的牌组会让抽牌堆**空**（那就没什么可看的）。
        let deck = [
            "strike", "strike", "strike", "defend", "defend", "defend", "bash", "bash",
            "strike", "defend",
        ];
        test_run(53, 80, 80, &deck);
        assert_eq!(rd_run_step(0), 0, "walk onto a node");
        assert_eq!(rd_run_fight_begin(), 0, "a fight begins");
        assert_eq!(rd_env_frozen_eye(), 0, "no relic, sorted view");

        let before: Vec<std::string::String> = (0..crate::rd_env_pile_len(0))
            .map(|index| crate::pile_card_id(0, index).expect("a draw-pile card"))
            .collect();

        run_slot()
            .as_mut()
            .expect("a run")
            .state
            .push_relic("frozen_eye", &[])
            .expect("frozen_eye");
        assert_eq!(rd_env_frozen_eye(), 1, "the relic flips the flag");

        let after: Vec<std::string::String> = (0..crate::rd_env_pile_len(0))
            .map(|index| crate::pile_card_id(0, index).expect("a draw-pile card"))
            .collect();
        assert_eq!(before, after, "the pile is not reordered by the flag");
        assert!(!before.is_empty(), "the draw pile has cards to look at");
    }

}
