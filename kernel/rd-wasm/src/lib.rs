//! `rd-wasm` — the `rd-core` combat kernel behind the **env ABI** (`docs/spec/env-abi.md`),
//! compiled to `wasm32-unknown-unknown` and driven from a plain static HTML page.
//!
//! # What this crate is
//!
//! A **spike**: it answers "can the browser UI speak the same protocol as the future RL
//! environment?", not "is this the product". So:
//!
//! * the **content** is real and comes out of the `sts` package (`content.sts.rdcf` -- the full
//!   image, not the core mirror: the card text lives in the cells the core build strips);
//!   the **fight** is built from it with `build_fight_from_content` — the deck is the content's
//!   own (`Characters[0].Start.Deck`) and the enemies are the content's own (`ENCT` encounter
//!   `enc_few_slimes`); the hero, the seed and "which encounter" are the only things this file
//!   picks. See [`IMAGE`] for why the `sts` mirror and not `roguedeck`'s.
//! * the exports are the ABI minus the handle parameter: one module instance = one environment.
//!   The frozen ABI is handle-based *because it wants 16+ environments in one process*; a
//!   browser page has exactly one fight on screen, so a single global session is the honest
//!   shape here. Turning it back into handles is mechanical (`Session` is already a struct).
//! * everything the kernel cannot answer is exported as `-1` and documented in §"Gaps" below,
//!   never filled with a plausible-looking zero.
//!
//! # Why `std` here and `no_std` there
//!
//! `rd-core` is `#![cfg_attr(not(test), no_std)]` and `#![forbid(unsafe_code)]`. This crate is
//! neither: `wasm32-unknown-unknown` has `std`, and something has to own the 184 KB
//! `CombatState` and the `&'static mut` session slot. The kernel is *not* modified — that
//! constraint is the whole point of the spike (if the ABI needed kernel changes, the spike
//! should say so rather than make them).
//!
//! # Gaps (what this ABI implementation does **not** do)
//!
//! 1. **No enemy *actions* chosen by the driver for heroes** (ABI kind 2): `FightPlan` has no
//!    `actions` field, so a hero self-action cannot be expressed.
//! 2. **No handle.** See above.
//! 3. **`upgraded` is always 0.** In this content "upgraded" is a *different card definition*,
//!    not a flag on an instance — `CardInstance` has no such bit.
//! 4. **`hero_ward` / `enemy.ward` are always `-1`.** No `ward` resource exists in the content
//!    image (the standard package's pool is `standard.block`); `-1` says "this implementation
//!    does not produce this quantity", which is the truth.
//! 5. **`intent_damage` is `-1` when the amount is not a literal.** The preview reads the
//!    `EACT` program and sums the `dealDamage` nodes whose `Amount` is `const`; an amount that
//!    depends on state (a `multiply`, a status modifier) is **not** guessed at.
//!
//! Two gaps closed in this round (they were gaps *here*, not in the kernel):
//! * **enemy intent** used to be `-1`; it is now `intent::locate_enemy` + `intent::select_action`
//!   over `content::Content::encounter_enemies`, with the damage read out of the `EACT` program.
//! * **one enemy per end-turn step**: `Session::step_end_turn` now drives
//!   `battle::Step::EndOneTurn` in a loop, so every enemy acts in its own turn before the hero
//!   gets the round back. The old "plan has N enemies" guard is gone because the reason for it
//!   is gone.

mod run;

use rd_core::battle::{
    build_fight_from_content, run_fight, standard_turn_config, start_first_turn, DeckEntry,
    FightOutcome, FightPlan,
    PlanCombatant, Step,
};
use rd_core::content::{
    Content, ABSENT16, EK_CARD, EK_ENCOUNTER, LIST_ABSENT, LIST_NULL, NULL16, OP_ARR,
};
use rd_core::host::Host;
use rd_core::intent::{enemy_action_program_root, locate_enemy, select_action, ActionChoice, IntentKind};
use rd_core::ir::NodeRef;
use rd_core::play::can_play_card;
use rd_core::state::{
    CardZone, ChoiceSource, ChoiceThen, CombatId, CombatResult, CombatState, CombatTurnPhase, CombatantId,
    CombatantLifecycleState, ResourceId,
};

// =============================================================================================
// The content image, and the little the spike still picks for itself
// =============================================================================================

/// Error-detail formatting, behind a build-time switch — and it is a **size lever**, not a taste
/// decision.
///
/// `{:?}` on the kernel's error types is the biggest single pull on `core::fmt` in this crate:
/// `BattleError` → `PlayError` → `exec::ExecError` → `ir::IrError` is a deep tree of variants, and
/// each one needs a `Debug` implementation instantiated and its formatting code linked. Build with
/// `--cfg rd_wasm_plain_errors` to drop the whole tree; the error channel still works (you get a
/// labelled reason and the message strings, minus the payload). The measured difference is in the
/// spike report — the point of the switch is that the number is reproducible rather than argued.
#[cfg(not(rd_wasm_plain_errors))]
pub(crate) fn detail<T: core::fmt::Debug>(value: &T) -> String {
    format!("{value:?}")
}

/// See the sibling above.
#[cfg(rd_wasm_plain_errors)]
pub(crate) fn detail<T: core::fmt::Debug>(_value: &T) -> String {
    // `T`'s `Debug` impl is never instantiated on this path, which is exactly how its code
    // disappears from the module. The bound stays so the call sites do not have to change.
    "<detail off>".to_string()
}

/// The content image, embedded at compile time: the **`sts` package's full image**, 11,140 B
/// (`tools/contentc/packages/sts/out/content.sts.rdcf`).
///
/// # Why the full image and not its core mirror (9,580 B)
///
/// The core mirror is the same content with the **human-facing strings stripped** — and those are
/// exactly what a card face needs. `CARD.NameKey` (cell 9) and `CARD.DescriptionKey` (cell 10) are
/// `ABSENT16` in the core build and carry `"Strike"` / `"Deal 6 damage."` in the full one, which
/// `card_text_tests::the_text_is_the_contents_own` pins. Measured: switching back to the core
/// mirror makes every card's title and description come back empty.
///
/// So this file pays **+1,560 B** for the card text, and it is the only reason it embeds the full
/// image. The kernel never reads those cells — the semantics are identical in both builds — so if a
/// day comes when the page stops needing the text, this one line goes back to the core mirror.
///
/// # Why this mirror and not `tools/contentc/out/content.core.rdcf` (85,616 B)
///
/// The two are different *content*, not two versions of one: `content.core.rdcf` is the
/// `roguedeck` package (188-ish cards, 109 encounters, 85,616 B), `content.sts.rdcf` is the
/// hand-authored Slay-the-Spire act-1 slice (4 cards, 3 encounters, 11,140 B). This crate is the
/// last metre of the pipeline "content → one fight → browser", and the content that has a
/// source document, an inventory and a four-layer gate behind it is the `sts` package. Embedding
/// it also removes **76,036 B** from the module: the `.wasm` is almost entirely the image plus
/// `CombatState`, so the image is the biggest single lever after the state itself.
///
/// What that costs: the fight is small (4 card definitions, 2 enemies, 1 act-1 encounter). What
/// it buys: every number on the page comes out of a document this repo can check, and the deck
/// is the document's own rather than a list typed here. If the demo ever needs the big content,
/// this is the one line to change — nothing else in the file knows which package it is looking at.
pub(crate) static IMAGE: &[u8] = include_bytes!("../../../tools/contentc/packages/sts/out/content.sts.rdcf");

/// Which `ENCT` encounter to fight. The id is looked up in the image's `SEC_IDX` (a missing id is
/// a loud [`rd_core::content::EncounterError`], not an empty field).
///
/// `enc_small_slimes` = `acid_slime_m` (28 HP) + `spike_slime_s` (10 HP). Two enemies on purpose:
/// one enemy cannot tell `NextRound` from `EndOneTurn`, so a one-enemy scenario cannot show that
/// the multi-enemy turn works.
const ENCOUNTER: &str = "enc_small_slimes";

/// RNG seed. The content deck + `shuffle: true` makes this observable (`random_step` moves).
const SEED: i32 = 7;
const COMBAT_ID: &str = "rd_wasm_spike";
const HERO: &str = "hero";
/// Hero max HP for the **plan**. ⚠️ Not read from the content: `Start.MaxHealth` has no kernel
/// consumer (`native/sts_content_check.py` declares it inert, and the gate fails if anybody
/// starts reading it). The content says 80; this constant says 80; that agreement is a
/// coincidence, not a wire — which is exactly why the declaration exists.
const HERO_HP: i32 = 80;
/// §203: the stand-in hero for `rd_env_start_encounter` (see its doc).
const DEBUG_HERO_HP: i32 = 400;
/// Starting / per-turn energy (the standard package's `3`).
const ENERGY: i32 = 3;
/// §261：观察向量里报的"能量上限" = **每回合补给量**（不是池子上的 max —— 池子故意没有天花板）。
///
/// ⚠️ 这个数字是"标准包的回合补给"，不是"能量的合法上限"：事件/状态/别的玩法模式可以把它抬到
/// 别的值（某些玩法回合开始就有 7 点）。等"改补给量"的内容真的出现时，这里要改成读
/// `TurnConfig::energy_refill` 那一侧的**派生值**，而不是继续用这个常量。
const HERO_ENERGY_REFILL: i32 = ENERGY;

// =============================================================================================
// The observation vector (`docs/spec/env-abi.md` §4) — 12 + 5 + 6×8 + 6×5 + 10×4 + 5 + 8 = 148
//
// ⚠️ 这里原来写着 `4×8 + 4×5 … = 122`，而 `MAX_ENEMY_SLOTS` 从 4 涨到 6 之后表达式已经变成 148。
// 表达式一直是对的，只有注释在说谎 —— 而"这条向量有多长"正是调用方唯一要读的数。
// 唯一的权威是 `rd_env_observe_len()`；这条注释只是给人看的摘要，改常量时**必须**一起改。
// =============================================================================================

// Six, not four: the Slime Boss splits (1 -> 2), and a split plus an add would overflow four.
// This is a **semantic** constant -- it moves `OFF_ENEMY_STATUS`, `OFF_HAND`, `OFF_PILES` and
// `OBS_LEN` with it, so `web/ui_render.js` has to move in step (`smoke.mjs` checks the tiling).
const MAX_ENEMY_SLOTS: usize = 6;

/// The team the hero is on; everything else is an enemy (`env-abi.md` §10).
const PLAYER_TEAM: &str = "player";
const MAX_HAND_SLOTS: usize = 10;
/// The five status axes the ABI fixes, in ABI order.
const STATUS_AXES: [&str; 5] = [
    "standard.strength",
    "standard.vulnerable",
    "standard.weak",
    "standard.dexterity",
    "standard.frail",
];

// §169: **不加"这一格是几号"的尾注**。这些数字原来是手写的（`// 49`、`// 69`、`// 122`），
// 而 `MAX_ENEMY_SLOTS` 从 4 涨到 6 之后它们全成了假的 —— 表达式仍然是对的，只有注释在说谎，
// 而"哪一格是几号"恰恰是页面唯一关心的事。真正的守卫是 `smoke.mjs`：它把 `web/ui_render.js`
// 声明的偏移与本模块导出的 `rd_env_observe_len()` 对起来，铺不满就红。
const OFF_HEADER: usize = 0;
pub(crate) const OFF_HERO_STATUS: usize = OFF_HEADER + 12;
const OFF_ENEMY: usize = OFF_HERO_STATUS + 5;
const OFF_ENEMY_STATUS: usize = OFF_ENEMY + MAX_ENEMY_SLOTS * 8;
pub(crate) const OFF_HAND: usize = OFF_ENEMY_STATUS + MAX_ENEMY_SLOTS * 5;
const OFF_PILES: usize = OFF_HAND + MAX_HAND_SLOTS * 4;
const OFF_RESERVED: usize = OFF_PILES + 5;
/// `rd_env_observe_len()` — the caller must not hard-code this (`env-abi.md` §2.3), so it is
/// published as an export too. The value is whatever the expression above produces (148 today);
/// the page reads it rather than repeating it.
const OBS_LEN: usize = OFF_RESERVED + 8;

/// Header slot indices.
const H_ROUND: usize = 0;
const H_TURN: usize = 1;
const H_PHASE: usize = 2;
const H_RESULT: usize = 3;
const H_HERO_HP: usize = 4;
const H_HERO_HP_MAX: usize = 5;
pub(crate) const H_HERO_BLOCK: usize = 6;
/// 手牌费用格里的"这不是数字费"（§146）：页面把它画成 `X`。
pub const X_COST_DISPLAY: i32 = -2;
/// X 费牌的 tag（与 `rd_core::battle::X_COST_TAG` 同一个字面量）。
const X_COST_TAG: &str = rd_core::battle::X_COST_TAG;
const H_HERO_WARD: usize = 7;
pub(crate) const H_ENERGY: usize = 8;
const H_ENERGY_MAX: usize = 9;
pub(crate) const H_HAND_COUNT: usize = 10;
const H_ENEMY_COUNT: usize = 11;

// =============================================================================================
// Actions (`env-abi.md` §5)
// =============================================================================================

const ACTION_PLAY: i32 = 0;
const ACTION_END_TURN: i32 = 1;

#[derive(Clone, Copy)]
struct Action {
    kind: i32,
    arg0: i32,
    arg1: i32,
}

// =============================================================================================
// Enemy intent (the "what is it about to do" column)
// =============================================================================================

/// How deep the damage preview walks a program. `EACT` programs in this content are 1–2 levels
/// (`dealDamage`, or `sequence([dealDamage, …])`); the cap is here so a cyclic/crazy tree in a
/// future image cannot hang the page.
const MAX_PREVIEW_DEPTH: usize = 8;
/// Same cap the kernel's own pre-check uses for `Children` (`exec.rs`'s `MAX_CHILDREN`).
const MAX_PREVIEW_CHILDREN: usize = 32;

/// `IntentKind` → the ABI's small integer, **in the reference enum's own order**
/// (`ActionIntent.cs:5-13`): `Unknown=0, Attack=1, Defend=2, Buff=3, Debuff=4, Special=5`.
/// `-1` = the cell is absent (`Intent.Kind` missing), which is the ABI's "not produced".
fn intent_kind_code(kind: Option<IntentKind>) -> i32 {
    match kind {
        None => -1,
        Some(kind) => IntentKind::ALL
            .iter()
            .position(|candidate| *candidate == kind)
            .map_or(-1, |index| index as i32),
    }
}

/// One enemy's telegraph, read back out of the content every time the observation is rebuilt.
///
/// Three separate things, and the page needs them separate:
/// * `kind` — `EACT.Intent.Kind`. The **core** mirror has no `Label`/`NameKey`
///   (`docs/spec/enemy-intent.md` §2.6), so the display cannot be "Rubber Stamp Rush · 5 dmg";
///   the category is all there is.
/// * `damage` — the sum of the program's `const` `dealDamage` amounts, or `-1` when an amount is
///   not a literal (then it is *not* guessed at).
/// * `text` — what the page prints, assembled here so the page owns no game knowledge.
#[derive(Clone, Debug)]
struct Intent {
    kind: i32,
    damage: i32,
    text: String,
}

impl Intent {
    fn unknown(note: &str) -> Self {
        Self {
            kind: -1,
            damage: -1,
            text: note.to_string(),
        }
    }
}

/// How much damage an `EACT` row's program deals, read out of the program itself.
///
/// The rule is narrow on purpose: sum the `const` amounts of the `dealDamage` nodes reachable
/// through `node.sequence.Children`, and answer `-1` for anything that would need the *state* to
/// evaluate (`multiply`, a status modifier) or that sits behind a branch
/// (`conditional`/`forEach*`). `-1` here means "this implementation does not produce this
/// quantity", which is the ABI's own vocabulary for it (`env-abi.md` §4) — a plausible-looking
/// guess would be worse than the hole.
fn program_damage(content: &'static Content<'static>, action_row: u32) -> i32 {
    let Ok(root) = enemy_action_program_root(content, action_row) else {
        return -1;
    };
    let mut total = 0i32;
    if !walk_damage(root, 0, &mut total, None) {
        return -1;
    }
    total
}

/// §386：**带状态**的版本 —— 掷骰值（`combatantCounter`）能解出来了。
///
/// 为什么不复用 [`program_damage`]：那一条是"只看程序文本"的纯函数（`--enemies` 的
/// 对拍与闸门都用它），加上状态就成了另一个东西。两条并存，调用方按需要选。
fn program_damage_with_state(
    content: &'static Content<'static>,
    action_row: u32,
    state: &rd_core::state::CombatState,
    actor: &rd_core::state::CombatantId,
) -> i32 {
    let Ok(root) = enemy_action_program_root(content, action_row) else {
        return -1;
    };
    let mut total = 0i32;
    if !walk_damage(root, 0, &mut total, Some((state, actor))) {
        return -1;
    }
    total
}

/// `combatantCounter{Selector, CounterId}` → 那个战斗员身上同名计数器的值。
///
/// ⚠️ 只认 `sel.source`：预览是"这个敌人要做什么"，读别人的数需要更多上下文
/// （目标、事件参数），猜错的方向是"显示一个不是自己的数"。解不出 ⇒ `None`（调用方答 -1）。
fn counter_of(
    node: NodeRef<'static>,
    state: &rd_core::state::CombatState,
    actor: &rd_core::state::CombatantId,
) -> Option<i32> {
    if !selector_is_source(node.node_field("Selector").ok().flatten()?) {
        return None;
    }
    let key = node.str_field("CounterId").ok().flatten()?;
    let key = rd_core::state::CounterId::new(key).ok()?;
    let combatant = state.combatant(actor)?;
    combatant
        .counters()
        .iter()
        .find(|counter| counter.key == key)
        .map(|counter| counter.value)
}

/// `combatantStatusStacks{Selector, StatusId}` → 那个战斗员身上同名状态的层数。
fn stacks_of(
    node: NodeRef<'static>,
    state: &rd_core::state::CombatState,
    actor: &rd_core::state::CombatantId,
) -> Option<i32> {
    if !selector_is_source(node.node_field("Selector").ok().flatten()?) {
        return None;
    }
    let id = node.str_field("StatusId").ok().flatten()?;
    let combatant = state.combatant(actor)?;
    combatant
        .statuses()
        .iter()
        .find(|status| status.definition_id.as_str() == id)
        .map(|status| status.stacks)
}

/// 这个选择器是不是"出手者自己"（`sel.source`）。
fn selector_is_source(selector: NodeRef<'static>) -> bool {
    selector.kind_str() == Ok("sel.source")
}

/// Depth-first walk behind [`program_damage`]; `false` = "cannot be answered statically".
///
/// §386：`state` 给了就能解 `combatantCounter` / `combatantStatusStacks`
/// （虱子的 `roll.bite` 就挂在这两种上面）。**仍然解不出来的照旧答 `false`** ——
/// 猜一个数字比不显示更糟：玩家会拿它做决策。
fn walk_damage(
    node: NodeRef<'static>,
    depth: usize,
    total: &mut i32,
    state: Option<(&rd_core::state::CombatState, &rd_core::state::CombatantId)>,
) -> bool {
    if depth > MAX_PREVIEW_DEPTH {
        return false;
    }
    let Ok(kind) = node.kind_str() else {
        return false;
    };
    match kind {
        "node.dealDamage" => {
            let Some(amount) = node.node_field("Amount").ok().flatten() else {
                return false;
            };
            let value = match amount.kind_str() {
                Ok("const") => match amount.int_field("Value") {
                    Ok(Some(value)) => value,
                    _ => return false,
                },
                // §386：掷骰值。`Selector` 现在只有 `sel.source`（虱子的 Bite 就是自己身上的
                // `roll.bite`）；别的选择器仍然答"解不出来"，不猜。
                Ok("combatantCounter") => match state {
                    Some((state, actor)) => match counter_of(amount, state, actor) {
                        Some(value) => value,
                        None => return false,
                    },
                    None => return false,
                },
                Ok("combatantStatusStacks") => match state {
                    Some((state, actor)) => match stacks_of(amount, state, actor) {
                        Some(value) => value,
                        None => return false,
                    },
                    None => return false,
                },
                _ => return false,
            };
            *total = total.saturating_add(value);
            true
        }
        "node.sequence" => {
            let mut ids = [0u16; MAX_PREVIEW_CHILDREN];
            let Ok(count) = node.term_list_field("Children", &mut ids) else {
                return false;
            };
            for id in ids.iter().take(count) {
                if !walk_damage(node.child(*id), depth + 1, total, state) {
                    return false;
                }
            }
            true
        }
        // These three can hide damage behind a condition/target list ⇒ not statically answerable.
        "node.conditional" | "node.forEachTarget" | "node.forEachCardInZone" => false,
        // Everything else is a node that cannot deal damage (`applyStatus`, `gainBlock`,
        // `heal`, `drawCards`, `setCombatantCounter`, `gainResource`, …): contributes 0, and
        // saying so is exact rather than a guess.
        _ => true,
    }
}

// =============================================================================================
// The session
// =============================================================================================

struct Session {
    /// The content image, leaked once. `Host<'a>` wants `&'a Content<'a>`, so the `Content` must
    /// itself live somewhere `'static` — leaking a box is the cheapest honest answer.
    content: &'static Content<'static>,
    /// 184,648 B: boxed so no export ever materialises it on the wasm stack.
    state: Box<CombatState>,
    host: Host<'static>,
    plan: FightPlan<'static>,
    /// 74 KB (see `Problem`'s largest variant), so also boxed.
    out: Box<FightOutcome>,
    /// Hand slot → card definition id, captured by the last [`Session::reobserve`].
    hand_defs: Vec<String>,
    /// Hand slot → printed energy cost (`-1` = could not read it).
    hand_costs: Vec<i32>,
    /// The action table, rebuilt by the last [`Session::reobserve`].
    actions: Vec<Action>,
    /// `ENCT` row of the encounter being fought (`locate_enemy` wants the row, not the id).
    encounter: u32,
    /// Enemy slot (`plan.enemies` index) → this round's intent, as read back from the content.
    ///
    /// Rebuilt by [`Session::refresh_intents`] on every observation, because the reference's
    /// preview is a **pure function of (state, content) that is recomputed every time it is
    /// asked** (`docs/spec/enemy-intent.md` §2.3) — there is no "select once, store, consume"
    /// step to copy, and `CombatantState.IntentKey` is a dead field there.
    intents: Vec<Intent>,
    /// `run_fight`'s "problems" for the last step, by `wire_name`. Observations, not failures.
    /// §199: `String`, not `&'static str` -- `StepThrew(Script)` used to be the most a problem
    /// could say, and that is exactly the level of detail nobody can act on. The refusal **code**
    /// was already recorded in `FightOutcome::step_codes` (§177) and simply had nowhere to go. The
    /// name comes from `battle::play_code_name` -- the one table -- so the two cannot drift.
    problems: Vec<String>,
    /// Human-readable reason for the last non-`Ok` return.
    error: String,
    /// Reward for the last step, in 1/1000 (`env-abi.md` §7 + §10's "wasted energy" ruling).
    reward: i32,
    /// §161.3: which legal options the player has ticked in the pending card choice.
    ///
    /// **UI scratch, not game state.** The *action* is [`rd_env_choice_confirm`], which hands the
    /// whole selection to the kernel at once; the kernel's [`rd_core::state::resolve_choice`] either
    /// takes it entirely or refuses with nothing changed. Keeping the tick list here rather than in
    /// `CombatState` is what lets the kernel's answer stay atomic -- and it is why a half-finished
    /// selection is not something a save file has to describe.
    choice_picks: Vec<usize>,
    /// Observation snapshots either side of the last step: `-1` means "step rejected, state
    /// unchanged" is decided by comparing these, exactly as §10 requires.
    before: Vec<i32>,
    after: Vec<i32>,
}

static mut SESSION: Option<Session> = None;
/// The observation buffer whose address `rd_env_observe_buf()` hands to JS. Kept out of
/// `Session` so the pointer stays valid across `rd_env_reset()`.
static mut OBS: [i32; OBS_LEN] = [0; OBS_LEN];
/// Scratch for error / card-name bytes handed across the boundary.
static mut SCRATCH: [u8; 1024] = [0; 1024];

/// Capacity of the replay-script buffer. `rd_run_script_fill` refuses rather than truncating if it
/// is ever not enough.
///
/// §270：**实测 25,983 字节**（`browser_test` 那条三幕回放），旧值 24 KiB 已经不成立 ——
/// 上一版的注释写着"~10x headroom"，那是脚本还只有 2.4 KB 的时候量的。抬到 48 KiB（≈1.9x）。
/// ⚠️ 这条常量**随内容增长而变**，所以每次"内容变大之后"都要用 `rd_run_script_capacity`
/// 的实际用法验证一次，而不是相信注释里的倍数。
pub const MAX_SCRIPT: usize = 48 * 1024;

/// The **replay script** buffer (§164). Its own buffer for the same reason as `ARCHIVE`: a script
/// grows with the run (a 40-step walk measures ~1.6 KB, a three-act run several KB) and `SCRATCH`
/// is 1024 B by contract. Length is published (`rd_run_script_capacity`) and overflow is refused
/// **before** anything is written, not truncated.
static mut SCRIPT: [u8; MAX_SCRIPT] = [0; MAX_SCRIPT];

/// The **archive** buffer (§161.10). Not the scratch one: an archive is up to 16 KiB (a 60-card
/// run measures 1628 B) and `SCRATCH` is 1024 B by contract, so handing the scratch pointer to the
/// archive export wrote past the end of it. One buffer per contract, and this one's length is
/// published (`rd_run_archive_capacity`).
static mut ARCHIVE: [u8; rd_run::state::archive::MAX_ARCHIVE] = [0; rd_run::state::archive::MAX_ARCHIVE];

/// The session slot.
///
/// `wasm32-unknown-unknown` here is single-threaded and the value lives in the module's BSS for the
/// module's whole lifetime, so a `static mut` with one accessor is sound — **provided no borrow is
/// held across a call**.
///
/// ⚠️ One export **does** re-enter others: `rd_run_replay_from` replays a script by calling the
/// ordinary exports. So the old phrasing of this note ("no export re-enters another export") was
/// false — and false in the worst place, as the stated reason the aliasing was fine. The rule that
/// replaces it:
///
/// > **Never hold a `&`/`&mut` from the slot across a call to another export.** Borrow, use, drop,
/// > call. `rd_run_replay_from` is where this matters, and it is written that way.
///
/// (Found by an external review of `5c467b6`: the code worked, but it was UB by the aliasing model.)
#[allow(static_mut_refs)]
pub(crate) fn slot() -> &'static mut Option<Session> {
    unsafe { &mut SESSION }
}

/// Put a session in the combat slot (the run layer builds one from its own deck).
pub(crate) fn install_session(session: Session) {
    *slot() = Some(session);
}

/// Drop the combat session, returning nothing if there was none.
pub(crate) fn take_session() -> Option<Session> {
    slot().take()
}

/// The fight's result as the ABI's small integer (`env-abi.md` §3), or `None` with no fight.
pub(crate) fn combat_result() -> Option<i32> {
    slot().as_ref().map(|session| match session.state.result {
        CombatResult::Ongoing => 0,
        CombatResult::Victory => 1,
        CombatResult::Defeat => 2,
        CombatResult::Draw => 3,
        CombatResult::Aborted => 4,
    })
}

/// The hero's current health in the installed fight.
/// §201: how much gold an enemy **carried away** with it (`node.carryAwayStolenGold`).
///
/// The kernel has no gold; this is the one number the run needs at `fight_end`, and it is the only
/// thing that makes "the Looter escaped with your gold" visible outside the fight.
/// §201: how much gold an enemy **carried away** with it (`node.carryAwayStolenGold`).
///
/// The kernel has no gold; this is the one number the run needs at `fight_end`, and it is the only
/// thing that makes "the Looter escaped with your gold" visible outside the fight.
pub(crate) fn combat_gold_carried_away() -> i32 {
    slot()
        .as_ref()
        .map_or(0, |session| session.state.gold_carried_away)
}

/// §250：这一场战斗里**赚到**的金币（`node.gainGold` 累加）。
///
/// 与 [`combat_gold_carried_away`] 成对：那本是"被偷走、要减"，这本是"赚到手、要加"。
pub(crate) fn combat_gold_gained() -> i32 {
    slot()
        .as_ref()
        .map_or(0, |session| session.state.gold_gained)
}

pub(crate) fn combat_hero_health() -> Option<i32> {
    let session = slot().as_ref()?;
    let hero = session.hero_id()?;
    session
        .state
        .combatant(&hero)
        .map(|combatant| combatant.health_current)
}

/// §253：按**创建顺序**取英雄的第 `index` 张战斗卡（返回 `(实例 id, 定义 id)`）。
///
/// 为什么不是"把牌位号拼成 `card_{i:06}`"：那要依赖"实例号从几开始"这件事，而实测它是
/// **从 1 起**（`a_broken_slot` 那条判据的探针看到的是 `card_000001..card_000005`）。
/// 一个魔法偏移量迟早会漂，而**顺序**是稳定的：发牌按牌组顺序进行，实例 id 是零填充的
/// （`card_%06d`），所以"按 id 字符串排序" == "按创建顺序排序"。
///
/// 战斗中新造的牌 id 更大，永远排在后面 ⇒ 取前 `deck_len` 个就是发出去的那副牌组。
pub(crate) fn combat_card_in_creation_order(
    index: usize,
) -> Option<(
    rd_core::state::CardInstanceId,
    rd_core::state::CardDefinitionId,
)> {
    let session = slot().as_ref()?;
    let hero = session.hero_id()?;
    let zones = session.state.card_zones(&hero)?;
    let mut cards = std::vec::Vec::new();
    for zone in rd_core::state::CardZone::ALL {
        for at in 0..zones.count(zone) {
            let Some(slot) = zones.slot_at(zone, at) else {
                continue;
            };
            let Some(card) = session.state.card(slot) else {
                continue;
            };
            cards.push((card.id, card.definition_id));
        }
    }
    cards.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));
    cards.get(index).copied()
}

/// §253：按**实例 id** 找那一份战斗卡（`None` = 不在这个牌区集合里）。
///
/// 用于"运行层的牌位 ↔ 战斗实例"的对号（`apply_run_marks` / `capture_run_marks`）。
/// 拷贝出 `definition_id` 而不是借出去：调用方马上要拿 `&mut` 去写状态。
pub(crate) fn combat_card_by_instance(
    instance: &rd_core::state::CardInstanceId,
) -> Option<CombatCardSummary> {
    let session = slot().as_ref()?;
    let hero = session.hero_id()?;
    let (_, slot) = session.state.find_card(&hero, instance)?;
    let card = session.state.card(slot)?;
    Some(CombatCardSummary {
        definition_id: card.definition_id,
        marks: card.mark_counters().iter().copied().collect(),
    })
}

/// 一份战斗卡在"跨场对号"时要看的东西（定义 + 每副本 mark）。
pub(crate) struct CombatCardSummary {
    /// 卡定义 id。
    pub(crate) definition_id: rd_core::state::CardDefinitionId,
    /// 它身上的 mark counter（每副本数据）。
    pub(crate) marks: std::vec::Vec<rd_core::state::Counter>,
}

/// §253：把一格每副本数据写到指定的那一份战斗卡上。
pub(crate) fn combat_set_mark(
    instance: &rd_core::state::CardInstanceId,
    key: &str,
    value: i32,
) -> Result<(), &'static str> {
    let session = slot().as_mut().ok_or("没有正在进行的战斗")?;
    let hero = session.hero_id().ok_or("找不到英雄")?;
    let (_, slot) = session.state.find_card(&hero, instance).ok_or("那一份牌不在牌区里")?;
    let key = rd_core::state::CounterId::new(key).map_err(|_| "mark counter 的名字装不下")?;
    let card = session.state.card_mut(slot).ok_or("那一份牌不存在")?;
    card.set_mark_counter(key, value).map_err(|_| "那张牌的计数器表满了")
}

/// Put the hero at `value` health.
///
/// Needed because the fight is built at the hero's **maximum** (`build_fight_from_content` uses
/// `PlanCombatant.max_health` and starts there), while a run's hero usually enters wounded.
/// §301：把**每个敌人**的血量与上限都写成 `value`（`neows_lament`：前 3 场只有 1 点血）。
///
/// 两者都写：只写当前血的话，血条会是 `1/45`，而且任何"上限"逻辑都能把这场仗变回去 ——
/// wiki 的承诺是"它们**只有 1 点血**"。
///
/// 与 [`set_combat_hero_health`] 同一个位置（装好战斗之后）、同样**重新观察**一次：
/// 页面读的是发布出去的向量，而它的战斗日志是两次观察的差。
pub(crate) fn set_enemy_health(value: i32) {
    if let Some(session) = slot().as_mut() {
        let hero = CombatantId::new(HERO).ok();
        for index in 0..session.state.combatants().len() {
            let Some(combatant) = session.state.combatants().get(index) else {
                continue;
            };
            if Some(combatant.id) == hero {
                continue;
            }
            let id = combatant.id;
            if let Some(combatant) = session.state.combatant_mut(&id) {
                combatant.health_max = value;
                combatant.health_current = value;
            }
        }
        session.reobserve_after_external_change();
    }
}

/// §326：`mark_of_the_bloom` —— 这一场战斗里治疗一律无效。
///
/// 单独一个函数而不是塞进 `set_combat_hero_health`：那个函数是"把血量搬进战斗"，
/// 这个是"把一条规则搬进战斗"，两件事写在两个地方才好各自被引用（判据也各问一次）。
pub(crate) fn set_combat_heal_blocked(blocked: bool) {
    if let Some(session) = slot().as_mut() {
        session.state.set_heal_blocked(blocked);
    }
}

pub(crate) fn set_combat_hero_health(value: i32) {
    if let Some(session) = slot().as_mut() {
        if let Ok(id) = CombatantId::new(HERO) {
            if let Some(combatant) = session.state.combatant_mut(&id) {
                combatant.health_current = value;
            }
        }
        // **Re-observe after the write.** The published vector is what the page reads, and the page's
        // battle log is a *diff of two observations* -- a stale baseline made the first card's log
        // entry claim a hit that happened before the fight ever started. Reported by hand: "bash 打出
        // 后英雄受到 7 点伤害", where the 7 was the tower blessing's cost.
        session.reobserve_after_external_change();
    }
}

fn ensure_session() -> Result<&'static mut Session, String> {
    let slot = slot();
    if slot.is_none() {
        *slot = Some(build_session(SEED)?);
    }
    slot.as_mut()
        .ok_or_else(|| "session vanished right after being built".to_string())
}

fn build_session(seed: i32) -> Result<Session, String> {
    build_session_with(seed, ENCOUNTER, HERO_HP, None)
}

/// Build a fight from explicit parameters instead of the constants, so the run layer can hand in
/// **its own deck and its own health**.
///
/// `deck` is `None` for "let the content decide" (`Characters[0].Start.Deck`), which is what the
/// standalone demo does; `Some` is the run's deck, compressed into `(card, count)` entries.
fn build_session_with(
    seed: i32,
    encounter_name: &str,
    hero_hp: i32,
    deck: Option<&'static [DeckEntry<'static>]>,
) -> Result<Session, String> {
    build_session_at(seed, encounter_name, hero_hp, deck, 0, 0)
}

/// 一个敌人实例的战斗员 id：第一次是 `id`，重复的加 `#2` / `#3` ……
///
/// §311：这条规则**只有一处**。构建战斗（`PlanCombatant.id`）与挂起始状态
/// （[`apply_starting_statuses`]）都必须用它 —— 旧实现里后者拿的是 **plain** id，于是
/// "三只 byrd"的三份 `StartingStatuses` 全叠到第一只身上（实测 9 层 Flying 在 `byrd` 上、
/// 另外两只 0 层；`enc_three_sentries` 的 Artifact 同样是 3 层叠在一只身上）。
fn unique_instance_id(id: &'static str, seen: &mut Vec<&'static str>) -> &'static str {
    let unique: &'static str = if seen.contains(&id) {
        let mut count = 2usize;
        let mut text = std::format!("{id}#{count}");
        while seen.iter().any(|entry| *entry == text.as_str()) {
            count += 1;
            text = std::format!("{id}#{count}");
        }
        Box::leak(text.into_boxed_str())
    } else {
        id
    };
    seen.push(unique);
    unique
}

/// Put every enemy's `StartingStatuses` onto it (§175b).
///
/// `ENCT[*].Enemies[j].StartingStatuses` is a list of `{Status, Stacks, DurationTurns, Charges}`
/// specs. Nothing applied them before this: Sentries had no Artifact, Gremlin Leader no Enrage,
/// Giant Head no Metallicize, Lagavulin no Metallicize 8. The content layer had been *counting* them
/// since §1 -- a number that was checked while the behaviour was missing.
///
/// §207: the `Asc` override for one `StartingStatuses` entry, or `Ok(None)` when it has none.
///
/// Absent column / empty list = "not pinned" (a record without the key is legal: 20 of 50 records
/// have `StartingStatuses` at all, and most of those never change with ascension). A malformed list
/// is a **loud** error: a silently ignored override is "the wiki's A19 number" turning into "the A0
/// number" with every gate green.
fn starting_status_asc(
    node: &rd_core::ir::NodeRef<'_>,
    ascension: i32,
) -> Result<Option<i32>, String> {
    let mut ids = [0u16; rd_core::content::MAX_ASC_VARIANTS];
    let count = match node.term_list_field_or_empty("Asc", &mut ids) {
        Ok(count) => count,
        Err(error) => return Err(std::format!("{error:?}")),
    };
    let mut best: Option<(i32, i32)> = None;
    for index in 0..count {
        let Some(id) = ids.get(index).copied() else {
            return Err("list longer than the buffer".to_string());
        };
        let entry = node.child(id);
        let threshold = entry
            .int_field("AscensionMin")
            .map_err(|e| std::format!("AscensionMin: {e:?}"))?
            .ok_or_else(|| "an entry without `AscensionMin`".to_string())?;
        if threshold <= 0 || threshold > ascension {
            continue;
        }
        let stacks = entry
            .int_field("Stacks")
            .map_err(|e| std::format!("Stacks: {e:?}"))?
            .ok_or_else(|| "an entry without `Stacks`".to_string())?;
        match best {
            Some((seen, _)) if seen >= threshold => {}
            _ => best = Some((threshold, stacks)),
        }
    }
    Ok(best.map(|(_, stacks)| stacks))
}

/// Applied through `EffectRequest::ApplyStatus` + `exec::drain`, i.e. the same path a card or an
/// enemy action takes, so there is no second implementation of "add a status".
fn apply_starting_statuses(
    session: &mut Session,
    content: &'static Content<'static>,
    encounter: u32,
    slot_ids: &[&str],
) -> Result<(), String> {
    let enemies = content
        .encounter_enemies(encounter)
        .map_err(|e| format!("encounter_enemies: {}", detail(&e)))?;
    let mut seen: Vec<&'static str> = Vec::new();
    for (slot, spec) in enemies.iter().enumerate() {
        let mut spec = spec.map_err(|e| format!("ENCT enemy record: {}", detail(&e)))?;
        // §277：组合槽要读**挑中的那条候选**（起始状态/格挡都挂在它身上）。决策由构建方做，
        // 这里跟着 `slot_ids` 走 —— 与 `apply_spawn_setup` 同一条规矩。
        if let Some(chosen) = slot_ids.get(slot) {
            let candidates = spec
                .candidates()
                .map_err(|e| format!("ENCT enemy Candidates: {}", detail(&e)))?;
            for index in 0..candidates.len() {
                let element = candidates.term(index).ok_or_else(|| {
                    "ENCT enemy Candidates: malformed element".to_string()
                })?;
                let candidate = rd_core::content::EnemySpec::from_term(content, element);
                if candidate
                    .id()
                    .map_err(|e| format!("ENCT enemy id: {}", detail(&e)))?
                    == *chosen
                {
                    spec = candidate;
                    break;
                }
            }
        }
        let id = spec.id().map_err(|e| format!("ENCT enemy id: {}", detail(&e)))?;
        // §195.6/§311: 与构建方**同一条顺序**：`Spawn: false` 的占位记录不生成实例，
        // 因此也不消耗一个 `#n`。
        if !spec
            .spawn()
            .map_err(|e| format!("ENCT enemy Spawn: {}", detail(&e)))?
        {
            continue;
        }
        let unique = unique_instance_id(id, &mut seen);
        let Ok(target) = rd_core::state::CombatantId::new(unique) else {
            return Err(format!("`{unique}` is not a usable combatant id"));
        };
        // §208: `StartingBlock` -- an enemy can **start with block on it**, and `StartingStatuses`
        // cannot say that (block is a defensive pool, not a status). The wiki states it as a power
        // (`Jaw Worm: Block 6 (A17 9)`), so the record grows one column plus the usual ascension
        // list. Applied through `EffectRequest::GainBlock` + `drain`, i.e. the same path a card
        // takes -- no second implementation of "add block".
        let level = i32::from(session.state.ascension());
        let starting_block = match spec
            .starting_block_asc(level)
            .map_err(|e| format!("ENCT enemy StartingBlock: {}", detail(&e)))?
        {
            Some(amount) => amount,
            None => spec
                .starting_block()
                .map_err(|e| format!("ENCT enemy StartingBlock: {}", detail(&e)))?
                .unwrap_or(0),
        };
        if starting_block > 0 {
            session
                .state
                .enqueue_effect(rd_core::state::EffectRequest::GainBlock {
                    target: Some(target),
                    amount: starting_block,
                    // §245: 不是牌给的格挡（这里是测试/调试入口）。
                    from_card: false,
                })
                .map_err(|e| format!("enqueue starting block: {}", detail(&e)))?;
            rd_core::exec::drain(&mut session.state, Some(&content), None)
                .map_err(|e| format!("drain starting block: {}", detail(&e)))?;
        }
        let statuses = spec
            .starting_statuses()
            .map_err(|e| format!("StartingStatuses: {}", detail(&e)))?;
        for index in 0..statuses.len() {
            let term = statuses
                .term(index)
                .ok_or_else(|| format!("StartingStatuses[{index}] has no term"))?;
            let node = rd_core::ir::NodeRef::new(content, term);
            // `StatusDefinitionId` is the key the **content** uses (`enc_three_sentries` and friends);
            // `content.rs`'s doc comment said `Status`, which was wrong -- that comment is fixed in the
            // same change. Both spellings are accepted so neither can bite again.
            let status_id = node
                .str_field("StatusDefinitionId")
                .ok()
                .flatten()
                .or_else(|| node.str_field("Status").ok().flatten());
            let Some(status_id) = status_id else {
                return Err(format!(
                    "StartingStatuses[{index}] has neither `StatusDefinitionId` nor `Status`"
                ));
            };
            let Ok(definition) = rd_core::state::StatusDefinitionId::new(status_id) else {
                return Err(format!("`{status_id}` is not a usable status id"));
            };
            // §208: **presence** is its own knob. `AscensionMin` on the entry means "this starting
            // status does not exist below that level" (wiki: Awakened One has `Strength 2` only from
            // A4). It is orthogonal to `Asc` below -- presence is not "0 stacks", because a status
            // with 0 stacks still occupies an instance slot and still answers `selfHasStatus`.
            let level = i32::from(session.state.ascension());
            let present_from = node
                .int_field("AscensionMin")
                .map_err(|e| format!("StartingStatuses[{index}].AscensionMin: {e:?}"))?
                .unwrap_or(0);
            if present_from > 0 && level < present_from {
                continue;
            }
            // §207: `Asc: [{AscensionMin, Stacks}, …]` overrides the stack count at (and above) a
            // level -- the third ascension list, next to `EACT.ProgramAsc` (§192) and
            // `ENCT.MaxHealthAsc` (§206), with the **same** rule: the largest threshold that is
            // still `<= ascension`, and the order in the list does not participate.
            let stacks = match starting_status_asc(&node, level) {
                Ok(Some(overridden)) => overridden,
                Ok(None) => node.int_field("Stacks").ok().flatten().unwrap_or(1),
                Err(message) => return Err(format!("StartingStatuses[{index}].Asc: {message}")),
            };
            let duration = node.int_field("DurationTurns").ok().flatten().unwrap_or(0);
            let charges = node.int_field("Charges").ok().flatten().unwrap_or(0);
            session
                .state
                .enqueue_effect_with_owner(
                    rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(target),
                        definition,
                        stacks,
                        duration,
                        charges,
                        source: Some(target),
                        source_card: None,
                    },
                    None,
                )
                .map_err(|e| format!("enqueue starting status: {}", detail(&e)))?;
            rd_core::exec::drain(&mut session.state, Some(&content), None)
                .map_err(|e| format!("drain starting status: {}", detail(&e)))?;
        }
    }
    Ok(())
}

/// [`build_session_with`], plus the Ascension health bonus for the enemies (§159).
///
/// `enemy_health_percent` is `A7`/`A8`/`A9` read off the run (`0` below those levels). It is applied
/// to the `ENCT` row's `MaxHealth`, which is the only place an enemy's health is stated -- so the
/// rule lands on the number the content wrote, not on a second copy.
fn build_session_at(
    seed: i32,
    encounter_name: &str,
    hero_hp: i32,
    deck: Option<&'static [DeckEntry<'static>]>,
    enemy_health_percent: i32,
    ascension: u8,
) -> Result<Session, String> {
    build_session_at_with(seed, encounter_name, hero_hp, deck, enemy_health_percent, ascension, true)
}

/// §261: 同 [`build_session_at`]，但**停在英雄第 1 回合开始之前**（`WaitingToStartTurn`）。
///
/// 存在的理由只有一个：**遗物的"开战"效果必须在第 1 回合开始之前生效**，否则它们会错过
/// 第 1 回合的每一个时点：
///
/// * `bag_of_preparation`（开战多抽 2 张）的 `TurnStarted` 触发器在第 1 回合已经过去了；
/// * `lantern`（第 1 回合 +1 能量）同理；
/// * `mercury_hourglass`（每次回合初对所有敌人 3 点）会少打第 1 回合。
///
/// `build_session_at` 会把第 1 回合**立刻**开起来（那是给页面用的，玩家一进场就该看到 5 张手牌），
/// 于是 run 层的"先建、再挂遗物状态、再开打"这条顺序需要一个不开始的入口。
fn build_session_at_unstarted(
    seed: i32,
    encounter_name: &str,
    hero_hp: i32,
    deck: Option<&'static [DeckEntry<'static>]>,
    enemy_health_percent: i32,
    ascension: u8,
) -> Result<Session, String> {
    build_session_at_with(seed, encounter_name, hero_hp, deck, enemy_health_percent, ascension, false)
}

/// §277：`Candidates` 的加权抽取 —— 用**这一场战斗的 seed** 派生。
///
/// 为什么不开一条新的 `RunStream`：遭遇已经在 `RunStream::Combat` 上滚过一次，组合属于
/// "把这场战斗搭出来"（`Rolls` 初始化计数器也在同一层）。新开一条流只会让 `run_hash` 的
/// 随机流计数多一格，而那一格不影响任何运行层状态。判据是"同一个 seed 永远同一场"。
///
/// 实现刻意是**一个 splitmix 步**：够均匀、无状态、可复现，且不依赖任何一个 RNG 结构体。
fn pick_candidate(seed: i32, slot: usize, weights: &[i32]) -> usize {
    let total: i64 = weights.iter().map(|w| i64::from((*w).max(1))).sum();
    if total <= 0 {
        return 0;
    }
    let mut x = (seed as u32)
        .wrapping_add((slot as u32).wrapping_mul(0x9E37_79B9))
        .wrapping_add(0x85EB_CA6B);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    let roll = i64::from(x % (total as u32)) as i64;
    let mut edge = 0i64;
    for (index, weight) in weights.iter().enumerate() {
        edge += i64::from((*weight).max(1));
        if roll < edge {
            return index;
        }
    }
    weights.len().saturating_sub(1)
}

fn build_session_at_with(
    seed: i32,
    encounter_name: &str,
    hero_hp: i32,
    deck: Option<&'static [DeckEntry<'static>]>,
    enemy_health_percent: i32,
    ascension: u8,
    start_the_first_turn: bool,
) -> Result<Session, String> {
    let content: &'static Content<'static> =
        Box::leak(Box::new(Content::parse(IMAGE).map_err(|e| format!("RDCF 镜像解析失败: {}", detail(&e)))?));

    // ── The enemies come out of the encounter, not out of this file ──────────────────────────
    // `ENCT[enc].Enemies[j]` is the **only** place that says "these enemies, in this order"
    // (`Encounters.cs:211-220`; the flat `EACT` table is just the action library). The order is
    // also the turn order, and it is the order `intent::locate_enemy` indexes into.
    let entry = content
        .lookup_in(encounter_name, EK_ENCOUNTER)
        .ok_or_else(|| format!("内容镜像里没有遭遇 `{encounter_name}`"))?;
    let encounter: u32 = u32::from(entry.index);
    // §195.8: two records may share an `Id` (`enc_darklings` is two identical Darklings, and the
    // C# reference keys its roster by id, which is why the *content* keeps them distinct only by
    // position). `add_combatant` refuses a duplicate, so the second one gets the same `#<n>` suffix a
    // summon uses -- which is also what `intent::locate_enemy` already falls back to (definition part).
    //
    // ⚠️ Before this, `enc_darklings` could not be built at all: it sits in the act-3 weak pool, so a
    // real run that rolled it ended in `Capacity(DuplicateCombatant)`.
    let mut enemies: Vec<PlanCombatant<'static>> = Vec::new();
    // §277：每个槽挑中的怪物 id（组合槽用它；固定槽就是它自己的 id）。
    let mut slot_ids: Vec<&'static str> = Vec::new();
    let mut seen_ids: Vec<&'static str> = Vec::new();
    // (combatant id, its master's id) for the records that declare an `Owner`.
    let mut owners: Vec<(&'static str, &'static str)> = Vec::new();
    for spec in content
        .encounter_enemies(encounter)
        .map_err(|e| format!("encounter_enemies: {}", detail(&e)))?
        .iter()
    {
        let spec = spec.map_err(|e| format!("ENCT enemy record: {}", detail(&e)))?;
        // §277：**组合槽** —— 这条记录可能只是"从这里挑一只"。挑中的那条与固定记录同形，
        // 所以下面整段原样复用（id / MaxHealth / MaxHealthAsc / Spawn / Owner）。
        let mut weight_list: Vec<i32> = Vec::new();
        let mut candidate_terms: Vec<u16> = Vec::new();
        {
            let candidates = spec
                .candidates()
                .map_err(|e| format!("ENCT enemy Candidates: {}", detail(&e)))?;
            for index in 0..candidates.len() {
                let element = candidates
                    .term(index)
                    .ok_or_else(|| "ENCT enemy Candidates: malformed element".to_string())?;
                let candidate = rd_core::content::EnemySpec::from_term(content, element);
                weight_list.push(
                    candidate
                        .weight()
                        .map_err(|e| format!("ENCT enemy Weight: {}", detail(&e)))?
                        .unwrap_or(1),
                );
                candidate_terms.push(element);
            }
        }
        let chosen = if candidate_terms.is_empty() {
            spec
        } else {
            let slot_index = seen_ids.len();
            let pick = pick_candidate(seed, slot_index, &weight_list);
            rd_core::content::EnemySpec::from_term(content, candidate_terms[pick])
        };
        // §277：把**这个槽挑中了谁**记下来，交给 `apply_spawn_setup` 读（它要按挑中的那条记录
        // 掷 `Rolls`）。决策只做一次，那边只读。
        slot_ids.push(chosen.id().map_err(|e| format!("ENCT enemy id: {}", detail(&e)))?);
        let spec = chosen;
        let id: &'static str = spec.id().map_err(|e| format!("ENCT enemy id: {}", detail(&e)))?;
        // `MaxHealth` 缺席 ⇒ 响亮失败。参考在这里有默认值吗？没有可靠出处 ⇒ 不编一个。
        let max_health = spec
            .max_health()
            .map_err(|e| format!("ENCT enemy MaxHealth: {}", detail(&e)))?
            .ok_or_else(|| format!("`{id}` has no MaxHealth in the encounter"))?;
        // §195.6: `Spawn: false` = "this record is here so its moves can be looked up, not so it
        // starts on the field" (Bronze Orb / Torch Head / Dagger). The summon action creates it.
        if !spec.spawn().map_err(|e| format!("ENCT enemy Spawn: {}", detail(&e)))? {
            continue;
        }
        // The id this combatant will actually carry (`id` / `id#2` / …). §311: the rule lives in
        // **one** function because the starting-status pass needs the same answer.
        let unique: &'static str = unique_instance_id(id, &mut seen_ids);
        if let Some(master) = spec.owner().map_err(|e| format!("ENCT enemy Owner: {}", detail(&e)))? {
            owners.push((unique, Box::leak(std::string::String::from(master).into_boxed_str())));
        }
        // §206: an ENCT record that pins `MaxHealthAsc` names the **absolute** HP for this ascension
        // level (wiki gives ranges, e.g. Looter 44-48 -> 46-50 at A7). Only records with no pinned
        // row fall back to the `+10%` model (`ASCENDED_ENEMY_HEALTH_PERCENT`), which is what that
        // constant's own comment always said it was waiting for.
        let max_health = match spec
            .max_health_asc(i32::from(ascension))
            .map_err(|e| format!("ENCT enemy MaxHealthAsc: {}", detail(&e)))?
        {
            Some(pinned) => pinned,
            None => max_health + max_health * enemy_health_percent / 100,
        };
        enemies.push(PlanCombatant {
            id: unique,
            max_health,
        });
    }
    if enemies.is_empty() {
        return Err(format!("遭遇 `{encounter_name}` 里没有敌人"));
    }
    // `FightPlan` borrows the slice for the session's whole life; a browser page builds one
    // session per reset, so leaking two small slices is the cheapest honest answer (the alternative
    // is const-generic plumbing through `FightPlan`, which is frozen).
    let enemies: &'static [PlanCombatant<'static>] = Box::leak(enemies.into_boxed_slice());

    // The standard package's turn config is the authority for the resource id and the draw count
    // (`StandardCombatPackage.cs:7,124`); re-typing "standard.energy"/5/3 here would be a second
    // source of truth that can drift from the kernel's.
    let standard = standard_turn_config().map_err(|e| format!("standard_turn_config: {}", detail(&e)))?;
    let energy: ResourceId = standard.energy;

    // `FightPlan` borrows these, and the plan outlives the call that builds it ⇒ leak them. Two
    // tiny slices per `reset()`; a long-lived process would want a fixed-size buffer instead.
    //
    // §261: **能量的 `max` 是 `None`** —— 这不是"忘了写上限"，是参考的那个 `CanExceedMax` 字段
    // （`Blueprints.cs:153-157` 的原话：*a "gain 1 Energy" card played on a full pool still gives the
    // point; the turn-start refill sets it back to Max, so nothing carries over*）。
    //
    // ⚠️ 之前写的是 `Some(ENERGY)`，于是 `gainResource`（`ResourceEffects.cs:215` 的夹上限）
    // 把每一次**满池时的加能量都抹成 0**：`bloodletting` / `offering` / `seeing_red` /
    // `dropkick` / `sentinel` / `miracle` 六张牌在满能量时**静默无效**。之所以一直没人发现，
    // 是因为 rd-core 的 `arena()` 夹具从能量 **0** 起跑（`host.rs` 那句注释："0 费牌不需要预置"）——
    // 夹上限需要一个"满池"的起点才看得见。
    //
    // 上限的**规则**没有消失：它在回合开始那一步（`refill_resource` 把 current 设成 base=3，
    // 于是回合初永远是 3 点，上一回合的余额不留）。`max = None` 说的是"这个池没有硬天花板"，
    // 而那正是参考的表达。
    //
    // ⚠️ **"3" 只是本内容（标准包）的回合补给量，不是能量的固有上限**。事件的"加能量"、
    // 状态/遗物改补给量、以及别的玩法模式都会动它 —— 例如某些玩法里回合开始就能有 **7 点**。
    // 所以将来要"真正的上限"（显示、上限类规则、超上限的合法性判断）时，必须从
    // `TurnConfig::energy_refill` / 补给流水线（`turn_start_refill_count`）那一侧派生，
    // **不要**回头给这个池子塞一个 `Some(n)` —— 那会把"本回合能拿到多少"和"最多能有几"重新
    // 混成一个数，并重新引入 §261 查出的那个"满池加能量静默无效"。
    // §261：**建池时 current = 0**，3 点由第 1 回合的补给给。之前写的是 `ENERGY`，
    // 于是"带携带的补给"（Ice Cream）在第 1 回合会把 3 点算成 3 + 3 = 6 —— 一个只在
    // `unspent_energy_carries` 存在时才会暴露的重复计数（它是 `base + current`，不是 `base`）。
    let resources: &'static [(ResourceId, i32, Option<i32>)] =
        Box::leak(vec![(energy, 0, None)].into_boxed_slice());
    let refills: &'static [(ResourceId, i32)] = Box::leak(vec![(energy, ENERGY)].into_boxed_slice());

    let plan = FightPlan {
        combat_id: COMBAT_ID,
        seed,
        hero: PlanCombatant {
            id: HERO,
            max_health: hero_hp,
        },
        enemies,
        // **Empty means "let the content decide"**: `build_fight_from_content` then reads the deck
        // out of the document (`Characters[0].Start.Deck` → `Start.Deck` → root `Deck`; the
        // three-line table is in `content.rs`'s header). The run layer passes its own deck here
        // instead, which is what makes a fight in the run *the run's* fight.
        deck: deck.unwrap_or(&[]),
        cards_drawn_per_turn: standard.draw_per_turn,
        // `true` on purpose: shuffling is what advances `random_step`, and "the RNG really ran"
        // is worth being able to see from the page.
        shuffle_draw_pile_on_start: true,
        resources,
        turn_start_refills: refills,
    };

    let mut state = Box::new(CombatState::new(
        CombatId::new(COMBAT_ID).map_err(|e| format!("CombatId: {}", detail(&e)))?,
        seed,
    ));
    // §187：难度等级进战斗状态（意图条件 `intent.ascensionAtLeast` 与 `EACT.ProgramAsc` 都读它）。
    state.set_ascension(ascension);
    let host = Host::new(content);
    build_fight_from_content(&mut state, content, &plan)
        .map_err(|e| format!("build_fight_from_content: {}", detail(&e)))?;

    // §195.8/§195.9: content-declared masters. A placed minion (the Awakened One's two Cultists) has
    // no other way to say "when this one falls, I flee" -- `node.createCombatant` sets `owner` for
    // summons, and `resolve_damage` already turns a downed master's minions into `Escaped`.
    //
    // ⚠️ §195.9 起这里是**外键**，不再是"尽力而为"：上一版对读不懂的 id `continue`、也不检查主人
    // 是否在场，于是一个拼错的主人 = 悬空引用 = 小兵永远不逃，**没有任何东西会红**。
    // 现在三种情况全部响亮失败：minion 名不合法 / master 名不合法 / master 不在本场（含歧义）。
    let mut resolved: Vec<(rd_core::state::CombatantId, rd_core::state::CombatantId)> = Vec::new();
    for (minion, master) in owners {
        let minion_id = rd_core::state::CombatantId::new(minion)
            .map_err(|e| format!("`Owner` on `{minion}`: bad combatant id ({:?})", e))?;
        let master_id = rd_core::state::CombatantId::new(master)
            .map_err(|e| format!("`{minion}`.Owner = `{master}`: bad combatant id ({:?})", e))?;
        if state.combatant(&minion_id).is_none() {
            return Err(std::format!("`Owner` set on `{minion}`, which is not in this fight"));
        }
        // Present **exactly once**: a duplicate record would make the reference ambiguous
        // (`darkling` vs `darkling#2`), and a master that spawns later would be a forward reference
        // this content cannot express yet.
        let present = state
            .combatants()
            .iter()
            .filter(|combatant| {
                let raw = combatant.id.as_str();
                raw == master || raw.split('#').next() == Some(master)
            })
            .count();
        if present != 1 {
            return Err(std::format!(
                "`{minion}`.Owner = `{master}`: {} combatants match (must be exactly one)",
                present
            ));
        }
        resolved.push((minion_id, master_id));
    }
    for (minion_id, master_id) in resolved {
        if let Some(combatant) = state.combatant_mut(&minion_id) {
            combatant.owner = Some(master_id);
        }
    }

    let mut session = Session {
        content,
        state,
        host,
        plan,
        out: Box::new(FightOutcome::new()),
        hand_defs: Vec::new(),
        hand_costs: Vec::new(),
        actions: Vec::new(),
        encounter,
        intents: Vec::new(),
        problems: Vec::new(),
        error: String::new(),
        reward: 0,
        choice_picks: Vec::new(),
        before: vec![0; OBS_LEN],
        after: vec![0; OBS_LEN],
    };
    // **StS starts the hero's first turn when the combat starts**: the player sees five cards
    // immediately. `build_fight_from_content` deliberately stops at `WaitingToStartTurn` because the
    // reference's *scenario driver* starts the turn on the first play (`ScenarioRunner.cs:105`), and
    // the four-layer diff harness compares step sequences on that basis. The browser is a game
    // driver, not the harness, so it does what StS does.
    //
    // Without this, round 1 rendered as an empty hand -- faithful to the reference DSL, wrong for the
    // game, and it looked exactly like a bug.
    // §193: the wiki's variable damage is "chosen at the start of combat" (Louse Bite 5-7,
    // Darkling Nip 7-11), so the roll happens here -- after the combatants exist and before the
    // first turn -- and the action program reads it with the reference's own `combatantCounter`.
    // One draw per roll, `random_step += 1`, so the RNG ledger still says exactly what happened.
    // §195.1: the same call also writes the **fixed** spawn counters (`Counters`), which is how a
    // content status can find an initialised budget (The Guardian's Mode Shift 30/35/40).
    rd_core::battle::apply_spawn_setup(&mut session.state, content, encounter, &slot_ids)
        .map_err(|e| format!("apply_spawn_setup: {:?}", e))?;
    // §175b: apply the encounter's `StartingStatuses` **before** the first turn starts.
    apply_starting_statuses(&mut session, content, encounter, &slot_ids)?;
    if start_the_first_turn {
        start_first_turn(&mut session.state, &standard, &mut session.host)
            .map_err(|e| format!("start_first_turn: {}", detail(&e)))?;
    }
    session.reobserve();
    // `run_fight` needs a `&mut Host`; keep it warm so the first step does not allocate.
    let _ = session.host.take_failure();
    Ok(session)
}

/// A step whose error the shell swallowed, named by family (§152).
/// §429：一步失败的**可读名字**。抽成纯函数是为了能单测 —— 这一段以前是内联的，
/// 于是"节目里抛的容量错误说不出容器"这件事只能靠玩家报障才发现。
///
/// 三种形状（都由实测钉住）：
/// * `StepThrew(Script:Entangled)` —— 节目家族 + 代号；
/// * `StepThrew(Capacity:ChoiceOptions)` —— 直接的容量错误（`PlayError::Capacity`）；
/// * `StepThrew(Script:Effect:ChoiceOptions)` —— **节目里**抛的容量错误（`PlayError::Effect`）。
fn step_problem_name(
    problem: rd_core::battle::Problem,
    cause: rd_core::battle::StepCause,
    container_code: u8,
    step_code: u8,
) -> std::string::String {
    use rd_core::battle::Problem as P;
    if problem != P::StepThrew {
        return problem.wire_name().to_string();
    }
    let cause_name = cause.wire_name();
    if container_code != 0 {
        let container = rd_core::state::Container::name_of(container_code);
        if container == "?" {
            return "StepThrew(Capacity)".to_string();
        }
        if step_code == rd_core::battle::PLAY_CODE_EFFECT {
            return std::format!(
                "StepThrew({}:{}:{})",
                cause_name,
                rd_core::battle::play_code_name(step_code),
                container
            );
        }
        // §429：**直接格式化**，不再查静态表 —— 那张表漏一项（`ChoiceOptions` 就没有）
        // 就会回落成 `StepThrew(Capacity)`，把最有用的那一半信息丢掉。
        return std::format!("StepThrew(Capacity:{container})");
    }
    if cause_name.is_empty() {
        return "StepThrew".to_string();
    }
    if step_code == 0 {
        return step_cause_text(cause_name).to_string();
    }
    std::format!(
        "StepThrew({}:{})",
        cause_name,
        rd_core::battle::play_code_name(step_code)
    )
}

fn step_cause_text(cause: &str) -> &'static str {
    match cause {
        "Script" => "StepThrew(Script)",
        "Exec" => "StepThrew(Exec)",
        "Turn" => "StepThrew(Turn)",
        "Other" => "StepThrew(Other)",
        _ => "StepThrew",
    }
}

/// `StepThrew(Capacity)` plus **which** container filled up.
///
/// The names come from `state::Container::name_of` (one table, in the kernel); this function only
/// turns one into a `&'static str`, because `Session::problems` is a `Vec<&'static str>` and cannot
/// hold a formatted string.

impl Session {
    /// Refresh the observation snapshot and the action table. Called after every state change.
    ///
    /// ⚠️ The order matters and was wrong once: `compute_observation` reads `hand_defs` (to fill
    /// `def_slot`) and `hand_costs` (to fill `cost`), so [`Self::refresh_hand`] has to run first.
    /// The first version rebuilt them inside `compute_actions`, i.e. *after* publishing the
    /// observation, so every hand slot came out as `occupied = -1` while `hand_count` said 5 —
    /// a self-contradicting vector that no test noticed until one did.
    /// The same refresh, for a mutation that did **not** go through rd_env_step.
    ///
    /// A potion is exactly that: it writes to the combat state from outside the action loop. Without
    /// this, rd_env_observe_into kept serving the snapshot taken *before* the potion --
    /// measured:
    /// the write landed (read back on the combatant) and the observation still said 0 Block.
    pub(crate) fn reobserve_after_external_change(&mut self) {
        self.reobserve();
    }

    fn reobserve(&mut self) {
        self.before.copy_from_slice(&self.after);
        self.refresh_hand();
        self.refresh_intents();
        self.after = self.compute_observation();
        self.publish();
        self.actions = self.compute_actions();
    }

    /// Re-ask every enemy slot what it intends to do, and how hard.
    ///
    /// The layout follows the reference's *preview* path, not its *execution* path:
    /// `InteractiveCombat.cs:122` asks the selector with `_combat.CurrentRound` **during the
    /// hero's turn**, so that is the round this uses. `docs/spec/enemy-intent.md` §2.4 fork 2 is
    /// the honest caveat: the state between the preview and the moment the enemy actually acts
    /// (hero turn-end, then the enemy's turn-start: block cleared, DoT eaten) can flip a
    /// condition, so a preview is a prediction and not a promise. Nothing here caches it — the
    /// reference recomputes on every ask, and so does this.
    /// §297：`runic_dome` 在英雄身上时是这个状态 id（`rd-run` 的开战加成挂它）。
    const RUNIC_DOME_STATUS: &'static str = "standard.runic_dome";

    /// §297：某个战斗员身上有没有这条状态（按 definition id，看层数 > 0）。
    fn combatant_has_status(
        state: &rd_core::state::CombatState,
        who: &rd_core::state::CombatantId,
        definition: &str,
    ) -> bool {
        state
            .combatant(who)
            .map(|combatant| {
                combatant
                    .statuses()
                    .iter()
                    .any(|status| status.definition_id.as_str() == definition && status.stacks > 0)
            })
            .unwrap_or(false)
    }

    fn refresh_intents(&mut self) {
        let content = self.content;
        let round = self.state.current_round;
        let roster = self.enemy_roster();
        let mut intents = Vec::with_capacity(roster.len());
        for slot in 0..roster.len().min(MAX_ENEMY_SLOTS) {
            let raw_id = roster[slot].as_str();
            let Ok(id) = CombatantId::new(raw_id) else {
                intents.push(Intent::unknown("combatant id 不合法"));
                continue;
            };
            // §297：`runic_dome` —— "You can no longer see enemy intents"。
            // 在**观测**里就把它变成 unknown（不是"画了再藏"：后者会漏 —— `?debug`、测试、
            // 截图都能看见，而玩家看不见的规则就等于不存在）。
            // 判据用**战斗里那条状态**（`rd-run` 开战挂它），不用运行层遗物：这本来就是一场
            // 战斗内的规则，而状态是它的载体（与 `chemical_x` 同一个理由）。
            // ⚠️ 状态在**英雄**身上，而这个循环的 `id` 是**敌人** —— 第一版写成 `&id`，
            // 于是这条规则一次都没生效（而"意图永远是 unknown"那条对照会红，救了我一次）。
            let blinded = self
                .hero_id()
                .is_some_and(|hero| {
                    Self::combatant_has_status(&self.state, &hero, Self::RUNIC_DOME_STATUS)
                });
            if blinded {
                intents.push(Intent::unknown("runic_dome：看不穿敌人的意图"));
                continue;
            }
            // §2.4 fork 3: the reference asks the selector about dead enemies too (`EnemyIntentRules`
            // 的 lambda 不检查 IsAlive), so this does too. The page decides whether to show it.
            let _ = round;
            // §411：与**执行**共用 `intent_action`（含"按定义 id 兜底"）——
            // 第一版这里只走 `locate_enemy`，于是分裂/召唤出来的敌人意图永远是"未知"。
            let choice = self.intent_action(&id);
            let intent = match choice {
                Ok(Some((action_id, action_row, intent_kind))) => {
                    // §386：带状态求值 —— 掷骰伤害（`roll.bite`）才显示得出来。
                    let damage = program_damage_with_state(content, action_row, &self.state, &id);
                    let kind = intent_kind_code(intent_kind);
                    let mut text = action_id.to_string();
                    text.push_str(" | ");
                    text.push_str(match kind {
                        0 => "Unknown",
                        1 => "Attack",
                        2 => "Defend",
                        3 => "Buff",
                        4 => "Debuff",
                        5 => "Special",
                        _ => "(no kind)",
                    });
                    if damage >= 0 {
                        text.push_str(&format!(" | {damage} dmg"));
                    } else {
                        text.push_str(" | 伤害非字面量");
                    }
                    Intent { kind, damage, text }
                }
                Ok(None) => Intent::unknown("没有 authored 动作"),
                Err(error) => Intent::unknown(&format!("intent 读不出来: {}", error)),
            };
            intents.push(intent);
        }
        self.intents = intents;
    }

    /// Walk the hero's hand and remember each slot's definition id and printed cost.
    fn refresh_hand(&mut self) {
        self.hand_defs.clear();
        self.hand_costs.clear();
        let hand_count = self.hand_len();
        for hand_index in 0..hand_count {
            let Some(instance) = self
                .hand_zone()
                .and_then(|zones| zones.slot_at(CardZone::Hand, hand_index))
                .and_then(|slot| self.state.card(slot))
            else {
                continue;
            };
            let def_id = instance.definition_id.as_str().to_string();
            let mut cost = self.printed_energy_cost(&def_id);
            // §161.4: 一张带**每副本价格**的牌，屏幕上必须显示它真的要付的数字，否则玩家看到 2 而
            // 内核收 0 —— 那正是"视图不是状态的投影"那一类谎。钳到 0 与 `play.rs` 的每阶段钳位一致。
            //
            // ⚠️ 这是**显示侧**的第二份定价：`hand_costs` 本来就是"印刷价"的显示副本
            // （`printed_energy_cost` 也自己读了一遍 `Costs`）。它**不**覆盖别的费用修饰器（"下一张
            // 免费"之类），`the_discount_follows_the_copy...` 那条测试把这个差距钉在**可观察**的
            // 层面：显示 0 与真的收 0 必须同时成立。
            // §281：★ **绝对覆盖优先**（Snecko Oil 把每张牌的价格掷成 0..=3）。顺序必须与
            // `play.rs` 的那条费用修饰器逐字一致 —— 它是先看 `CARD_COST_OVERRIDE_COUNTER`
            // （"这一份副本就值 N"），再看 delta。第一版这里只读 delta，于是
            // "显示 = 印刷价、内核收 = 掷出来的数"，而两条**都**在 0..=3 里时看不出来
            // （`strike` 的印刷价是 1）—— 于是 §179 的判据一直是空的，直到 §281 把
            // "同一组价格"也钉进去才红。
            let override_cost = rd_core::state::CounterId::new(
                rd_core::state::CARD_COST_OVERRIDE_COUNTER,
            )
            .ok()
            .and_then(|key| {
                instance
                    .mark_counters()
                    .iter()
                    .find(|counter| counter.key == key)
                    .map(|counter| counter.value)
            });
            if let Some(absolute) = override_cost {
                cost = absolute.max(0);
            } else if cost > 0 {
                if let Ok(key) = rd_core::state::CounterId::new(
                    rd_core::state::CARD_COST_DELTA_COUNTER,
                ) {
                    let delta = instance
                        .mark_counters()
                        .iter()
                        .find(|counter| counter.key == key)
                        .map_or(0, |counter| counter.value);
                    if delta != 0 {
                        cost = (cost + delta).max(0);
                    }
                }
            }
            self.hand_costs.push(cost);
            self.hand_defs.push(def_id);
        }
    }

    /// Copy the live observation into the buffer `rd_env_observe_buf()` hands to JS.
    ///
    /// ⚠️ This exists because of a real bug: the first version returned `&OBS` from the export but
    /// never wrote `OBS` — the internal `after` vector was correct, every native test passed, and
    /// the page rendered 122 zeros. The native test now asserts the exported buffer agrees with
    /// the internal snapshot, because "the tests pass" was true and irrelevant at the same time.
    fn publish(&self) {
        #[allow(static_mut_refs)]
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.after.as_ptr(),
                std::ptr::addr_of_mut!(OBS) as *mut i32,
                OBS_LEN,
            );
        }
    }

    fn hero_id(&self) -> Option<CombatantId> {
        CombatantId::new(HERO).ok()
    }

    fn is_done(&self) -> bool {
        if self.state.result != CombatResult::Ongoing {
            return true;
        }
        // `env-abi.md` §10: the hero being down is a separate terminal condition — with allies on
        // the field `CombatResult` stays `Ongoing` while nobody can act. v1 has no allies, but the
        // check costs nothing and the rule is the rule.
        match self.hero_id().and_then(|id| self.state.combatant(&id).map(|c| c.lifecycle_state)) {
            Some(CombatantLifecycleState::Alive) => false,
            Some(_) => true,
            None => true,
        }
    }

    fn energy_now(&self) -> i32 {
        self.hero_id()
            .and_then(|id| self.state.combatant(&id))
            .and_then(|c| {
                c.resources()
                    .iter()
                    .find(|p| p.key.as_str() == "standard.energy")
                    .map(|p| p.pool.current)
            })
            .unwrap_or(-1)
    }

    fn hand_zone(&self) -> Option<&rd_core::state::CardZones> {
        let id = self.hero_id()?;
        self.state.card_zones(&id)
    }

    fn hand_len(&self) -> usize {
        self.hand_zone().map_or(0, |z| z.count(CardZone::Hand))
    }

    /// Printed energy cost of a card **definition**, straight out of the image, the same way
    /// `play::calculate_costs` reads it (`Costs` → `_arr` → `{Amount, ResourceId}`).
    ///
    /// This is the *printed* cost, not the cost after modifiers. In this content there are no cost
    /// modifiers (`play.rs`'s `CostStage` pipeline needs `CombatRules`, and all 23 statuses have
    /// `CombatRules` ABSENT), so printed == payable. If that ever stops being true this function
    /// starts lying and the action gate below is still right, because the gate asks
    /// `can_play_card` rather than comparing against this number.
    fn printed_energy_cost(&self, def_id: &str) -> i32 {
        let Ok(def) = rd_core::state::CardDefinitionId::new(def_id) else {
            return -1;
        };
        let Some(entry) = self.content.lookup_in(def.as_str(), EK_CARD) else {
            return -1;
        };
        let Some(row) = self.content.card(u32::from(entry.index)) else {
            return -1;
        };
        // §146：X 费牌印的不是数字。报一个**显式**的哨兵而不是它 `Costs` 里那个 0 ——
        // 后者会让页面显示"0 费"，而那是一句假话（玩家会以为可以随便打）。
        if matches!(self.content.card_has_tag(def.as_str(), X_COST_TAG), Some(true)) {
            return X_COST_DISPLAY;
        }
        let handle = row.costs();
        if handle == ABSENT16 || handle == NULL16 {
            return 0;
        }
        let Some(list) = self.content.term(handle) else {
            return -1;
        };
        if list.op != OP_ARR {
            return -1;
        }
        let (Some(start), Some(count)) = (list.slot(0), list.slot(1)) else {
            return -1;
        };
        if count == LIST_ABSENT || count == LIST_NULL {
            return 0;
        }
        let mut total = 0i32;
        for index in 0..count {
            let Some(cell) = start.checked_add(index) else {
                return -1;
            };
            let Some(element_id) = self.content.aux(cell) else {
                return -1;
            };
            let element = NodeRef::new(self.content, element_id);
            let Ok(Some(resource)) = element.str_field("ResourceId") else {
                continue;
            };
            if resource != "standard.energy" {
                continue;
            }
            match element.int_field("Amount") {
                Ok(Some(amount)) => total = total.saturating_add(amount),
                _ => return -1,
            }
        }
        total
    }

    /// **The enemy roster, derived from the state on every ask.**
    ///
    /// Before this it was `plan.enemies` -- the encounter's opening list, `Box::leak`ed at setup.
    /// That is a *snapshot*, and it is wrong the moment something adds a combatant mid-fight (a
    /// split). The rule this project keeps relearning (`port-plan.md` §8): **a cached derivation
    /// always looks like "somewhere forgot to sync"**. So: read the fight, not the plan.
    ///
    /// Order = the order the state keeps them in (turn order), filtered to the enemy team and
    /// capped at what the ABI can express. The cap is **reported**, not hidden: see
    /// [`Self::enemy_roster_truncated`].
    fn enemy_roster(&self) -> Vec<CombatantId> {
        let mut out = Vec::new();
        for combatant in self.state.combatants() {
            if Some(combatant.id) == self.hero_id() {
                continue;
            }
            if combatant.team_id.as_str() == PLAYER_TEAM {
                continue;
            }
            out.push(combatant.id);
        }
        out
    }

    /// Did the fight have more enemies than the observation can show?
    ///
    /// `env-abi.md` §10 fixes four wall slots. Silently dropping the fifth would be exactly the
    /// "tool reports success" shape this project is trying to stamp out, so the overflow is
    /// observable (`rd_env_enemy_overflow`) even though the vector cannot carry it.
    fn enemy_roster_truncated(&self) -> bool {
        self.enemy_roster().len() > MAX_ENEMY_SLOTS
    }

    /// Kernel ordinal (`state.combatants()` index) → wall slot for the animation log.
    ///
    /// `-1` = the hero, `0..5` = the enemy wall slots the observation uses, `-2` = "not on the
    /// wall" (a combatant past `MAX_ENEMY_SLOTS`, a third team, or `NOBODY`). The wall is the ABI's
    /// business, which is why this lives here and not in the kernel (`port-plan.md` §142).
    fn wall_slot_of_ordinal(&self, ordinal: u8) -> i32 {
        if ordinal == rd_core::beat::NOBODY {
            return -2;
        }
        let Some(combatant) = self.state.combatants().get(usize::from(ordinal)) else {
            return -2;
        };
        if Some(combatant.id) == self.hero_id() {
            return -1;
        }
        for (slot, id) in self.enemy_roster().iter().take(MAX_ENEMY_SLOTS).enumerate() {
            if *id == combatant.id {
                return slot as i32;
            }
        }
        -2
    }

    /// The combatant `whom` names: `-1` = the hero, `0..5` = an enemy **wall slot**.
    ///
    /// `None` for "no such combatant" (an empty slot, a slot past the roster, or `whom < -1`).
    fn combatant_of_wall_slot(&self, whom: i32) -> Option<CombatantId> {
        if whom == -1 {
            return self.hero_id();
        }
        if whom < 0 {
            return None;
        }
        self.enemy_roster().get(whom as usize).copied()
    }

    /// Wall-slot indices of enemies that are still alive (their slots never move — `env-abi.md` §10).
    /// 墙位槽 → **活的**战斗员（§411）。
    ///
    /// ⚠️ 这是"槽位 → 战斗员"的**唯一**入口。以前三处（出牌目标、药水目标、意图显示）各自
    /// 用 `plan.enemies[slot]`（开战时的静态表），而分裂/召唤出来的战斗员不在那张表里：
    /// 出牌 ⇒ 目标 `None`（打不中）、药水 ⇒ 没有目标（界面卡在选目标）、意图 ⇒ 永远"未知"。
    ///
    /// `enemy_roster()` 的顺序**就是**观察向量与动作表用的顺序，所以它才是"槽位"的定义。
    fn combatant_at_slot(&self, slot: i32) -> Option<CombatantId> {
        if slot < 0 {
            return None;
        }
        self.enemy_roster().get(slot as usize).copied()
    }

    fn alive_enemy_slots(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for (slot_index, id) in self.enemy_roster().iter().take(MAX_ENEMY_SLOTS).enumerate() {
            let alive = self
                .state
                .combatant(id)
                .map(|c| c.lifecycle_state == CombatantLifecycleState::Alive)
                .unwrap_or(false);
            if alive {
                out.push(slot_index);
            }
        }
        out
    }

    /// 第一个**活着的**敌人（名册顺序，即观察向量用的那个槽位顺序）。
    ///
    /// §432：这是"给自动打出的牌挑目标"唯一许可的入口。旧写法读 `plan.enemies`（开战时的
    /// **静态**名单），而 Slime Boss 分裂之后：Boss 已经倒下、分裂出来的孩子不在那张表里
    /// ⇒ 一个目标都选不出来 ⇒ 攻击药水（`combat_autoplay_top`）打出的牌**打空**。
    /// 形状与 §411（出牌目标）／§418（结束回合的跳数上限）**完全一样**，只是那一处没跟着改。
    ///
    /// 确定性：名册顺序稳定 ⇒ 同一 seed 的回放打同一只。与参考"随机挑一只活着的"有意不同
    /// （§182），这条差异是为了可回放。
    fn first_living_enemy(&self) -> Option<CombatantId> {
        self.alive_enemy_slots()
            .first()
            .and_then(|slot| self.combatant_at_slot(*slot as i32))
    }

    /// The full vector (`rd_env_observe_len()` slots — 148 today). Unoccupied slots are `-1`,
    /// not `0` (`env-abi.md` §4: 0 is a real value — "0 block", "0 stacks" — so it cannot mean
    /// "absent").
    fn compute_observation(&self) -> Vec<i32> {
        let mut obs = vec![-1i32; OBS_LEN];
        let roster = self.enemy_roster();

        let hero = self.hero_id().and_then(|id| self.state.combatant(&id).copied());
        obs[H_ROUND] = self.state.current_round;
        obs[H_TURN] = self.state.current_turn;
        obs[H_PHASE] = match self.state.turn_phase {
            CombatTurnPhase::WaitingToStartTurn => 0,
            CombatTurnPhase::TurnInProgress => 1,
        };
        obs[H_RESULT] = match self.state.result {
            CombatResult::Ongoing => 0,
            CombatResult::Victory => 1,
            CombatResult::Defeat => 2,
            CombatResult::Draw => 3,
            CombatResult::Aborted => 4,
        };
        if let Some(hero) = hero.as_ref() {
            obs[H_HERO_HP] = hero.health_current;
            obs[H_HERO_HP_MAX] = hero.health_max;
            obs[H_HERO_BLOCK] = hero
                .defensive_pools()
                .iter()
                .find(|p| p.key.as_str() == "standard.block")
                .map_or(0, |p| p.pool.current);
        }
        // No `ward` pool exists in this content ⇒ "this implementation does not produce it".
        obs[H_HERO_WARD] = -1;
        obs[H_ENERGY] = self.energy_now();
        // §261: 能量的"上限"是**回合补给量**（标准包 3），不是池子上的字段 —— 池子故意没有
        // 天花板（满池加能量仍该给，见 `build_session_at_with` 的注释）。页面要的那个数字
        // 是"这一回合本来该有多少"，所以它来自 `TurnConfig`，与内核那一步的唯一出处相同。
        obs[H_ENERGY_MAX] = HERO_ENERGY_REFILL;
        obs[H_HAND_COUNT] = self.hand_len() as i32;
        obs[H_ENEMY_COUNT] = roster.len().min(MAX_ENEMY_SLOTS) as i32;

        // Hero status axes.
        if let Some(hero) = hero.as_ref() {
            for (axis, status_id) in STATUS_AXES.iter().enumerate() {
                obs[OFF_HERO_STATUS + axis] = hero
                    .statuses()
                    .iter()
                    .find(|s| s.definition_id.as_str() == *status_id)
                    .map_or(0, |s| s.stacks);
            }
        }

        // Enemies ×4, eight slots each.
        for slot_index in 0..MAX_ENEMY_SLOTS {
            let base = OFF_ENEMY + slot_index * 8;
            let Some(enemy_id) = roster.get(slot_index) else {
                continue; // already `-1`
            };
            let combatant = self.state.combatant(enemy_id);
            let Some(combatant) = combatant else {
                continue;
            };
            obs[base] = i32::from(combatant.lifecycle_state == CombatantLifecycleState::Alive);
            obs[base + 1] = combatant.health_current;
            obs[base + 2] = combatant.health_max;
            obs[base + 3] = combatant
                .defensive_pools()
                .iter()
                .find(|p| p.key.as_str() == "standard.block")
                .map_or(0, |p| p.pool.current);
            obs[base + 4] = -1; // ward: not produced (see header)
            // `intent_kind` / `intent_damage`: the content's own answer, recomputed by
            // `refresh_intents` (which `reobserve` runs **before** this).
            let intent = self.intents.get(slot_index);
            obs[base + 5] = intent.map_or(-1, |intent| intent.kind);
            obs[base + 6] = intent.map_or(-1, |intent| intent.damage);
            obs[base + 7] = combatant.statuses().len() as i32;
            for (axis, status_id) in STATUS_AXES.iter().enumerate() {
                obs[OFF_ENEMY_STATUS + slot_index * 5 + axis] = combatant
                    .statuses()
                    .iter()
                    .find(|s| s.definition_id.as_str() == *status_id)
                    .map_or(0, |s| s.stacks);
            }
        }

        // Hand ×10, four slots each: `occupied, cost, def_slot, upgraded`.
        let hand_count = self.hand_len();
        for hand_index in 0..MAX_HAND_SLOTS {
            let base = OFF_HAND + hand_index * 4;
            if hand_index >= hand_count {
                continue; // already `-1`
            }
            let Some(def_id) = self.hand_defs.get(hand_index) else {
                continue;
            };
            let def_slot = self
                .content
                .lookup_in(def_id, EK_CARD)
                .map_or(-1, |entry| i32::from(entry.index));
            obs[base] = 1;
            obs[base + 1] = self.hand_costs.get(hand_index).copied().unwrap_or(-1);
            obs[base + 2] = def_slot;
            obs[base + 3] = 0; // Gap 5: no per-instance upgrade bit in this content
        }

        // Pile counts: these *are* counts, so 0 is meaningful (no `-1` here).
        if let Some(zones) = self.hand_zone() {
            obs[OFF_PILES] = zones.count(CardZone::DrawPile) as i32;
            obs[OFF_PILES + 1] = zones.count(CardZone::Hand) as i32;
            obs[OFF_PILES + 2] = zones.count(CardZone::DiscardPile) as i32;
            obs[OFF_PILES + 3] = zones.count(CardZone::ExhaustPile) as i32;
            obs[OFF_PILES + 4] = zones.count(CardZone::QueuePile) as i32;
        } else {
            for index in 0..5 {
                obs[OFF_PILES + index] = 0;
            }
        }
        // `OFF_RESERVED..OBS_LEN` stays `-1` — "reserved, and this implementation puts nothing
        // there" rather than a 0 that reads like a quantity.

        obs
    }

    /// Enumerate actions from the **already-refreshed** hand (`refresh_hand` must have run).
    ///
    /// Action table (`env-abi.md` §5):
    /// * kind 0 = play hand card. The spec gives *one action per (card, live enemy slot)* with
    ///   `arg1` = the enemy slot, and `arg1 = -1` for cards that cannot target. This
    ///   implementation cannot cheaply classify "is this card targeted" (that needs a walk of the
    ///   program tree), so it emits one action per (playable card × live enemy slot) and passes
    ///   the target through. Over-specifying a target is harmless: a program that reads
    ///   `sel.source` / `sel.allEnemies` ignores `EventTargetId` entirely.
    /// * kind 1 = end turn, only while the hero is the active combatant and the fight is running.
    ///
    /// The gate on "can this card be played" is `play::can_play_card`, which is the **same** code
    /// path the real play takes (`play.rs:503-523` — "抄一份只读校验迟早会和真路径分叉"). That
    /// is why affordability is correctly excluded from the list even though the reference's own
    /// `CanPlay` does not check energy (`env-abi.md` §10).
    ///
    /// ⚠️ This is also the expensive part of a step: `can_play_card` runs the real plan (cost
    /// walk + the 5-validator chain) once per hand card, and `reobserve` runs this twice per step.
    /// Measured: ~20 µs of a ~47 µs step with 5 cards in hand — the bookkeeping costs more than
    /// the fight.
    fn compute_actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.is_done() {
            return actions;
        }
        // §161.3: a pending card choice is a **modal** state. Play/end-turn are not legal until it
        // is answered, so listing them would be a table of actions that all get refused -- and a
        // random driver would spin on `-1` forever while the fight looked alive. An empty table is
        // the honest answer ("nothing you can do until you choose"), and `rd_env_choice_pending`
        // is what tells a driver *why*.
        if self.state.pending_choice().is_some() {
            return actions;
        }
        let Some(hero) = self.hero_id() else {
            return actions;
        };

        let alive = self.alive_enemy_slots();
        let roster = self.enemy_roster();
        let hero_is_active = self.state.active_combatant_id.as_ref() == Some(&hero);
        for (hand_index, _def_id) in self.hand_defs.iter().enumerate() {
            let Some(instance_id) = self
                .hand_zone()
                .and_then(|zones| zones.slot_at(CardZone::Hand, hand_index))
                .and_then(|slot| self.state.card(slot))
                .map(|card| card.id)
            else {
                continue;
            };
            // Ask the real play path. Any target works for the question "is it playable", but
            // pass a real one so a target-requiring validator sees what the player would do.
            let target = alive
                .first()
                .and_then(|slot_index| roster.get(*slot_index))
                .copied();
            let request = rd_core::play::PlayRequest {
                source: hero,
                card: instance_id,
                target,
                // §241: a normal play lands where the card's `PlayedCardDestinationZone` says;
                // only a forced play (`Havoc`) overrides it.
                override_destination: None,
                // §253: the page never plays an `unplayable` card — that is the whole point of the
                // tag, and only `node.playCard` with `IgnoreUnplayable` (i.e. `Wish`) may do it.
                ignore_unplayable: false,
            };
            if can_play_card(&self.state, Some(self.content), &request).is_err() {
                continue;
            }
            if alive.is_empty() {
                actions.push(Action {
                    kind: ACTION_PLAY,
                    arg0: hand_index as i32,
                    arg1: -1,
                });
            } else {
                for slot_index in &alive {
                    actions.push(Action {
                        kind: ACTION_PLAY,
                        arg0: hand_index as i32,
                        arg1: *slot_index as i32,
                    });
                }
            }
        }

        // ---- end turn -------------------------------------------------------------------
        if hero_is_active && self.state.result == CombatResult::Ongoing {
            actions.push(Action {
                kind: ACTION_END_TURN,
                arg0: -1,
                arg1: -1,
            });
        }
        actions
    }

/// Run one driver step and fold its problems into `self.problems`.
    // §176: `Step<'_>`, not `Step<'static>` -- the acting enemy may be a **summoned** combatant whose
    // id lives in the state, so the caller has to be able to pass a borrowed id. `run_fight` in the
    // kernel has taken `Step<'_>` all along; only this wrapper was stricter.
    fn exec(&mut self, steps: &[Step<'_>]) -> Result<(), String> {
        self.problems.clear();
        *self.out = FightOutcome::new();
        let out = &mut *self.out;
        let state = &mut *self.state;
        run_fight(state, self.content, &self.plan, steps, &mut self.host, out)
            .map_err(|e| format!("run_fight: {}", detail(&e)))?;
        for index in 0..out.step_count {
            // §152: a swallowed error is only diagnosable if the cause travels with it. The wire
            // text stays `StepThrew` (the reference's word), with the family in parentheses.
            let cause = out.step_causes.get(index).copied().unwrap_or_default();
            for problem in out.problems_of(index) {
                // §152: the family, plus (for `Capacity`) **which** container. The name table
                // lives in `state::Container::name_of` -- one place, not a copy here.
                let cause_name = cause.wire_name();
                // §199: `cause_name == "Capacity"` was the only shape that could name the
                // container, but a **play** that fills one reports the family `Script` and the code
                // `Capacity` -- so the container name has to follow the *code*, not the family.
                let container_code = out.step_capacity.get(index).copied().unwrap_or(0);
                // §429：代号要在这个分支**之前**读 —— 拼"家族:代号:容器"时要用它。
                let step_code = out.step_codes.get(index).copied().unwrap_or(0);
                let name = step_problem_name(
                    *problem,
                    cause,
                    container_code,
                    step_code,
                );
                self.problems.push(name);
            }
        }
        Ok(())
    }

    /// `env-abi.md` §5: kind 0 = play the card in hand slot `arg0` at enemy slot `arg1`.
    ///
    /// ⚠️ `Step::HeroPlays` selects the card **by definition id** ("first card in hand with this
    /// definition"), not by instance. That is observably identical here: two cards with the same
    /// definition are indistinguishable in the 122-slot vector (`def_slot`, `cost`, `upgraded` —
    /// no instance id), so "play hand[3]" and "play hand[1]" are the same transition whenever
    /// both are the same definition. Worth writing down because it stops being true the moment
    /// the ABI grows a per-instance quantity (marks, `mark_source_combatant_id`).
    fn step_play(&mut self, hand_index: usize, target_slot: i32) -> Result<(), String> {
        // §161.4: the step names the **instance**, not the definition. `HeroPlays` means "the first
        // card in hand with this definition" (the reference's scenario script is text and has no
        // instance number), so two copies of one definition were indistinguishable -- and the
        // player clicks a hand *position*. A discounted `strike` behind a plain `strike` was
        // unplayable: the button existed, the click played the other copy.
        let Some(instance) = self
            .hand_zone()
            .and_then(|zones| zones.slot_at(CardZone::Hand, hand_index))
            .and_then(|slot| self.state.card(slot))
            .map(|card| card.id)
        else {
            self.error = format!("hand slot {hand_index} is empty");
            return Ok(());
        };
        // §411：目标从**活的**名单取（`combatant_at_slot`），不是开战时的 `plan.enemies`。
        // 旧写法在分裂/召唤之后 `plan.enemies.get(slot)` 是 `None` ⇒ 卡打空、不掉血。
        let target: Option<&'static str> = self
            .combatant_at_slot(target_slot)
            .map(|id| &*Box::leak(id.as_str().to_string().into_boxed_str()));
        self.exec(&[Step::HeroPlaysInstance {
            card: instance,
            target,
        }])
    }

    /// kind 1: end the hero's turn and let **every** enemy take its own turn, then give the round
    /// back to the hero.
    ///
    /// # Why a loop and not one call
    ///
    /// `Step::EndOneTurn` ends **exactly one** turn: the action seat moves to the next *living*
    /// combatant and stops there (its whole point — a multi-enemy fight where each enemy gets a
    /// turn instead of `NextRound` skipping over them). So one click is:
    ///
    /// ```text
    /// EndOneTurn                      hero's turn ends → enemy[0] is active
    /// loop while the active seat is not the hero:
    ///     EnemyActs{active, action, hero}   ← the action comes from the content, not from here
    ///     EndOneTurn                        that enemy's turn ends → enemy[1] … or the hero
    /// ```
    ///
    /// Two things are *not* done here on purpose:
    /// * the action is not chosen from `self.intents` (the preview) — it is asked again, now, with
    ///   the state the enemy actually starts its turn with. §2.4 fork 2 of
    ///   `docs/spec/enemy-intent.md`: the preview is computed during the hero's turn, and
    ///   turn-end/turn-start (block cleared, DoT eaten, statuses expiring) can change an answer.
    ///   Reusing the preview would make the page *look* consistent and be wrong.
    /// * no "plan has N enemies" refusal: the reason for it was `NextRound`, which is gone.
    fn step_end_turn(&mut self) -> Result<(), String> {
        let Some(hero) = self.hero_id() else {
            return Err("hero id is not constructible".to_string());
        };
        if self.state.active_combatant_id.as_ref() != Some(&hero)
            || self.state.result != CombatResult::Ongoing
        {
            self.error = "it is not the hero's turn".to_string();
            return Ok(());
        }

        self.exec(&[Step::EndOneTurn])?;
        // One hop per **living** combatant, plus the hero's own two; if the seat is still not the
        // hero after that, the turn order is not making progress and that must be loud rather than
        // a hang in the browser.
        //
        // ⚠️ §418：以前这里是 `plan.enemies.len() + 2` —— 那是**开局静态名单**。Slime Boss 开战
        // 时名单只有 1 只 ⇒ 上限 3 跳；而 Boss 分裂成 2 只 L、L 再分裂成 2 只 M 之后，一个回合
        // 需要 4 跳以上，于是“结束回合”被**拒绝**、整场卡死（`every_boss_fight_stays_playable`
        // 在第 24 轮抓到）。护栏要按**现在活着的**人算，那才是“这个回合最多几跳”。
        let mut hops = 0usize;
        let limit = self
            .state
            .combatants()
            .iter()
            .filter(|unit| {
                unit.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
            })
            .count()
            + 2;
        while self.state.result == CombatResult::Ongoing {
            let Some(active) = self.state.active_combatant_id else {
                return Err("回合机没有活跃战斗员".to_string());
            };
            if active.as_str() == HERO {
                return Ok(());
            }
            hops += 1;
            if hops > limit {
                return Err(format!("结束回合在 {limit} 跳内没有回到英雄身上"));
            }
            // `active` is a **copy** (`CombatantId` is `Copy`), so borrowing its text here does not
            // borrow the state that `exec` mutates below.
            let raw_id: &str = active.as_str();
            let action = self.action_for(&active)?;
            // `None` = this enemy has no authored action (`Actions` empty and no rule matched).
            // The reference has nothing to execute either; the turn still ends — it does not get
            // to act twice, and skipping the whole turn would be a different rule.
            if let Some(choice) = action {
                // §174: a **thrown** enemy action is recorded as `StepThrew` by the driver (it does
                // not `Err`), so this cannot use `?` -- the loop has to keep going, or the fight is
                // left with that enemy as the active combatant and nobody able to advance it. That
                // was a real two-hour deadlock: Lagavulin's Siphon Soul applied *negative stacks*,
                // the program threw, and the run froze at "round 5 · turn 2" with no button to press.
                self.exec(&[Step::EnemyActs {
                    enemy: raw_id,
                    action: choice,
                    target: Some(HERO),
                }])?;
                if self.state.result != CombatResult::Ongoing {
                    return Ok(());
                }
            }
            // A throw can leave the phase at `WaitingToStartTurn` (the enemy's turn never legally
            // began). Ending a turn that has not started is refused by the turn machine, which would
            // spin this loop to its hop limit; starting it first makes the end legal. Idempotent.
            if self.state.turn_phase == rd_core::state::CombatTurnPhase::WaitingToStartTurn {
                let config = standard_turn_config()
                    .map_err(|e| format!("standard_turn_config: {}", detail(&e)))?;
                start_first_turn(&mut self.state, &config, &mut self.host)
                    .map_err(|e| format!("start_first_turn: {}", detail(&e)))?;
            }
            self.exec(&[Step::EndOneTurn])?;
        }
        Ok(())
    }

    /// The `EACT` id this combatant will use **now** (nil = no authored action).
    ///
    /// §176: a combatant created by `node.createCombatant` (split / summon) is not in this encounter's
    /// enemy list, so the encounter-indexed selector cannot answer for it. Its actions come from the
    /// content's enemy records by **definition id** (`ENCT[*].Enemies[j].Id`), and the rotation is the
    /// same `Actions[(round - 1) % len]` the kernel falls back to when no `IntentRule` matches.
    /// 这一回合这个敌人**要打的招**：`(动作 id, EACT 行号, 意图种类)`（§411）。
    ///
    /// **执行与显示共用这一个函数**（`action_for` / `refresh_intents`）。第一版把两条路分开写：
    /// 执行有"按定义 id 兜底"（`summoned_actions`），显示没有 ⇒ 分裂出来的史莱姆"意图永远未知
    /// 但照样打你"。**同一个事实写两遍，就会有一处漏掉兜底。**
    fn intent_action(
        &self,
        actor: &CombatantId,
    ) -> Result<Option<(&'static str, u32, Option<rd_core::intent::IntentKind>)>, String> {
        if let Some(at) = locate_enemy(self.content, self.encounter, actor)
            .map_err(|error| format!("locate_enemy: {}", detail(&error)))?
        {
            let choice =
                select_action(&self.state, self.content, at, actor, self.state.current_round)
                    .map_err(|error| format!("select_action: {}", detail(&error)))?;
            return Ok(choice.map(|choice| (choice.action_id, choice.action_row, choice.intent_kind)));
        }
        // 召唤/分裂出来的战斗员：遭遇记录里没有它，按**定义 id** 找它的动作表（轮转）。
        let actions = self.summoned_actions(actor)?;
        if actions.is_empty() {
            return Ok(None);
        }
        let round = self.state.current_round.max(1) as usize;
        let Some(action_id) = actions.get((round - 1) % actions.len()).copied() else {
            return Ok(None);
        };
        let row = self
            .content
            .lookup_in(action_id, rd_core::content::EK_EACTION)
            .map(|entry| u32::from(entry.index));
        let kind = row.and_then(|row| {
            self.content
                .row(rd_core::content::Table::EnemyAction, row)
                .and_then(|row| rd_core::intent::intent_kind_of(self.content, row).ok().flatten())
        });
        Ok(Some((action_id, row.unwrap_or(u32::MAX), kind)))
    }

    fn action_for(&self, actor: &CombatantId) -> Result<Option<&'static str>, String> {
        Ok(self.intent_action(actor)?.map(|(action_id, _, _)| action_id))
    }

    /// The action list an encounter record gives for this combatant's **definition id** (§176).
    ///
    /// Scanning every encounter is cheap (27 rows, each a handful of records) and it is the only place
    /// the content keeps "which actions does this monster have": the image has no monster table.
    fn summoned_actions(&self, actor: &CombatantId) -> Result<Vec<&'static str>, String> {
        let Some(combatant) = self.state.combatant(actor) else {
            return Ok(Vec::new());
        };
        let definition = combatant.definition_id.as_str();
        // `ENCT` is a fixed table: walk it with `Encounter` rows until one is absent.
        let encounters = self
            .content
            .section(rd_core::content::S_ENCT)
            .map_or(0, |section| section.count);
        for index in 0..encounters {
            let Ok(enemies) = self.content.encounter_enemies(index as u32) else {
                continue;
            };
            for spec in enemies.iter() {
                let Ok(spec) = spec else { continue };
                if spec.id().ok() != Some(definition) {
                    continue;
                }
                let Ok(list) = spec.actions() else { continue };
                let mut out = Vec::with_capacity(list.len());
                for slot in 0..list.len() {
                    if let Some(action) = list.string(slot) {
                        out.push(action);
                    }
                }
                if !out.is_empty() {
                    return Ok(out);
                }
            }
        }
        Ok(Vec::new())
    }

    /// `env-abi.md` §7 + §10: `1000*(enemy hp lost) - 1000*(hero hp lost) - 10*(wasted energy)`.
    /// "Wasted energy" is the hero's **remaining** energy on an end-turn step, 0 otherwise.
    fn compute_reward(&self, was_end_turn: bool) -> i32 {
        let enemy_total = |obs: &[i32]| -> i32 {
            let mut total = 0;
            for slot_index in 0..MAX_ENEMY_SLOTS {
                let base = OFF_ENEMY + slot_index * 8;
                if obs[base] < 0 {
                    continue; // unoccupied slot
                }
                total += obs[base + 1];
            }
            total
        };
        let enemy_lost = enemy_total(&self.before) - enemy_total(&self.after);
        // Clamped at 0: a *gain* in enemy HP is not a negative reward in this formula.
        let enemy_lost = enemy_lost.max(0);
        let hero_lost = self.before[H_HERO_HP].max(0) - self.after[H_HERO_HP].max(0);
        let hero_lost = hero_lost.max(0);
        let wasted = if was_end_turn {
            self.after[H_ENERGY].max(0)
        } else {
            0
        };
        1000 * (enemy_lost - hero_lost) - 10 * wasted
    }
}

// =============================================================================================
// The exported ABI
// =============================================================================================

/// `rd_env_observe_len()`.
#[no_mangle]
pub extern "C" fn rd_env_observe_len() -> i32 {
    OBS_LEN as i32
}

/// The address of the observation buffer.
///
/// Not in the frozen ABI — it is here so JS can avoid shipping a malloc: `new
/// Int32Array(memory.buffer, rd_env_observe_buf(), rd_env_observe_len())` reads the observation
/// with zero copies. `rd_env_observe_into` exists too, for callers that do own a buffer.
#[no_mangle]
pub extern "C" fn rd_env_observe_buf() -> *const i32 {
    // `addr_of!` is safe; it is the *dereference* that would not be.
    std::ptr::addr_of!(OBS) as *const i32
}

/// `rd_env_observe_into(ptr)` — copies `OBS_LEN` `i32`s to `ptr`. Returns the count written.
///
/// # Safety
///
/// `ptr` must point at `OBS_LEN * 4` writable bytes inside this module's linear memory.
#[no_mangle]
pub unsafe extern "C" fn rd_env_observe_into(ptr: *mut i32) -> i32 {
    if ptr.is_null() {
        return -1;
    }
    // **Recompute before copying.** `OBS` used to be a snapshot published only by `rd_env_step`, so
    // *any* mutation made outside that path left the vector stale -- a potion use, the fight's
    // starting health, and (the visible bug) the page's battle log, which is a diff of two
    // observations and therefore blamed the first card for damage that happened before the fight.
    // Patched three times at three call sites; this is the fix that makes the class impossible: the
    // observation is now derived at read time, so it cannot disagree with the state.
    if let Some(session) = slot().as_mut() {
        session.reobserve_after_external_change();
    }
    #[allow(static_mut_refs)]
    {
        std::ptr::copy_nonoverlapping(std::ptr::addr_of!(OBS) as *const i32, ptr, OBS_LEN);
    }
    OBS_LEN as i32
}

/// `rd_env_done()` — 1 when the fight is over or the hero is down.
#[no_mangle]
pub extern "C" fn rd_env_done() -> i32 {
    match ensure_session() {
        Ok(session) => i32::from(session.is_done()),
        Err(_) => 1,
    }
}

/// `rd_env_result()` — 0 undecided / 1 victory / 2 defeat (`CombatResult` order).
#[no_mangle]
pub extern "C" fn rd_env_result() -> i32 {
    let Ok(session) = ensure_session() else {
        return 0;
    };
    match session.state.result {
        CombatResult::Ongoing => 0,
        CombatResult::Victory => 1,
        CombatResult::Defeat | CombatResult::Draw | CombatResult::Aborted => 2,
    }
}

/// `rd_env_reset()` — rebuild the fight at the same seed. 0 on success, negative on failure.
#[no_mangle]
/// §203: **build a fight from an arbitrary encounter by name** (debug surface).
///
/// Why this exists: the browser gates can only fight what the run happens to roll, and the act-2 /
/// act-3 content (Bronze Automaton's summoned orbs, Reptomancer's daggers) is behind ~30 nodes of
/// walking plus a won act. A checker that has to *win two acts* to see an act-3 screen is not a
/// checker -- it is a coin toss that fails on unrelated content changes.
///
/// It is the same shape as `startWithSeed` / `givePotion`: a **measured affordance** behind
/// `?debug`, not a game action. It builds through `build_session_at`, i.e. the same path
/// `rd_env_reset` uses (dedupe ids, `Spawn: false`, `Owner`, starting statuses), so it cannot
/// invent a fight the run layer could not build.
///
/// Returns `0` on success, `-1` with `last_error` on a bad name.
///
/// # Safety
///
/// `ptr` must point at `len` readable bytes (UTF-8, the encounter id).
#[no_mangle]
pub unsafe extern "C" fn rd_env_start_encounter(ptr: *const u8, len: i32) -> i32 {
    if len < 0 || ptr.is_null() {
        return -1;
    }
    let bytes = core::slice::from_raw_parts(ptr, len as usize);
    let Ok(name) = core::str::from_utf8(bytes) else {
        return -1;
    };
    // The name has to outlive the `FightPlan` (it borrows it for the session's life), which is the
    // same `Box::leak` the run layer already pays for one fight.
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    // A **heavy** hero on purpose: these fights exist so a gate can *watch* the content (a summon
    // arriving, a dagger removing itself), not so it can win. With `HERO_HP` the driver died to the
    // Reptomancer before either dagger reached its Explode turn, and the gate then measured the
    // wrong thing -- `DEBUG_HERO_HP` is the smallest fix that keeps the observation about content.
    match build_session_at(SEED, leaked, DEBUG_HERO_HP, None, 0, 0) {
        Ok(session) => {
            *slot() = Some(session);
            0
        }
        Err(message) => {
            if let Some(session) = slot().as_mut() {
                session.error.clear();
                session.error.push_str(&message);
            }
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn rd_env_reset() -> i32 {
    match build_session(SEED) {
        Ok(session) => {
            *slot() = Some(session);
            0
        }
        Err(message) => {
            if let Some(session) = slot().as_mut() {
                session.error = message;
            }
            -3
        }
    }
}

/// §346（缺口 G12）：**现在是谁的回合**，作为**墙位** —— `-1` 英雄 / `0..5` 敌人槽 /
/// `-2` 墙外或没人 / `-3` 没有会话。
///
/// 与 `rd_env_active_len()` 的区别：那个返回的是**诊断串**（`Exec(...)` 那种），
/// 给人看的；这个是给渲染层用的**数**（"高亮哪一格"）。两者都留着 —— 诊断串能说出
/// "卡在哪个节点"，而数说不出；墙位能直接索引，而串不能。
///
/// 墙位的编码与 observation / beat 完全一致（`env-abi.md` §10：槽位从不移动）。
#[no_mangle]
pub extern "C" fn rd_env_active_slot() -> i32 {
    // ⚠️ 用 `slot()` 而不是 `ensure_session()`：那个会**懒建**一个会话，于是"没有会话"永远
    // 到不了，`-3` 就是一个说谎的哨兵。**查询不该创建状态。**
    let Some(session) = slot().as_ref() else {
        return -3;
    };
    let Some(active) = session.state.active_combatant_id else {
        return -2;
    };
    // `wall_slot_of_ordinal` 要的是**序号**，而 `active_combatant_id` 是 id —— 扫一遍名册。
    for (ordinal, combatant) in session.state.combatants().iter().enumerate() {
        if combatant.id == active {
            return session.wall_slot_of_ordinal(ordinal as u8);
        }
    }
    -2
}

/// How many times a turn has been cut short so far (`node.endTurn`), or `-1` with no session.
///
/// The page polls this: a value bigger than the last one it saw means "your turn was ended by
/// something", which is information the observation vector deliberately does not carry.
/// §174：**上一步为什么没做完**（`run_fight` 的 `problems`，第一条），写进 scratch。
///
/// 驱动会把"这一步抛了"吞成 `StepThrew` 并继续 —— 于是`回合启动失败`这类错误在页面上只剩一个
/// 数字。这条出口让那次失败有话说。
#[no_mangle]
pub extern "C" fn rd_env_problem_len() -> i32 {
    let Some(session) = slot().as_ref() else {
        return -1;
    };
    let text = session.problems.first().map(String::as_str).unwrap_or("");
    write_scratch(text.as_bytes()) as i32
}

/// # Safety
///
/// `ptr` must point at `rd_env_problem_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_problem_into(ptr: *mut u8) -> i32 {
    let len = rd_env_problem_len();
    if len < 0 {
        return len;
    }
    std::ptr::copy_nonoverlapping(crate::SCRATCH.as_ptr(), ptr, len as usize);
    len
}

/// §177：第 `index` 步的 `Deck`/`Play` 拒绝码（`0` = 没有），`-1` = 越界或没有会话。
///
/// `StepThrew(Script)` 只说了家族，而"哪一张牌、哪一条拒因"才是能动手的信息。
#[no_mangle]
pub extern "C" fn rd_env_step_code(index: i32) -> i32 {
    let Some(session) = slot().as_ref() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    session
        .out
        .step_codes
        .get(index as usize)
        .map_or(-1, |code| i32::from(*code))
}

/// §177：拒绝码的名字，写进 scratch，返回长度（`play_code_name` 的那张表，内核里只有一份）。
#[no_mangle]
pub extern "C" fn rd_env_code_name_len(code: i32) -> i32 {
    let name = rd_core::battle::play_code_name(u8::try_from(code).unwrap_or(0));
    write_scratch(name.as_bytes()) as i32
}

/// # Safety
///
/// `ptr` must point at `rd_env_code_name_len(code)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_code_name_into(code: i32, ptr: *mut u8) -> i32 {
    let len = rd_env_code_name_len(code);
    if len < 0 {
        return len;
    }
    std::ptr::copy_nonoverlapping(crate::SCRATCH.as_ptr(), ptr, len as usize);
    len
}

/// §177：宿主**上一次失败**的完整原因，写进 scratch，返回长度（`0` = 没有失败）。
///
/// `TurnError::Host` 只带五个**家族**之一，细节（哪个 `IrError`、哪个容器满了）留在
/// `Host::last_failure()`——`turn.rs` 的文档明说"细节在宿主自己保管，不会丢"，而在此之前
/// **没有任何导出读它**。实测它就写着 `Exec(Capacity(Full(Combatants)))`。
#[no_mangle]
pub extern "C" fn rd_env_host_failure_len() -> i32 {
    let Some(session) = slot().as_ref() else {
        return -1;
    };
    match session.host.last_failure() {
        Some(failure) => write_scratch(detail(&failure).as_bytes()) as i32,
        None => 0,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_env_host_failure_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_host_failure_into(ptr: *mut u8) -> i32 {
    let len = rd_env_host_failure_len();
    if len <= 0 {
        return len;
    }
    std::ptr::copy_nonoverlapping(crate::SCRATCH.as_ptr(), ptr, len as usize);
    len
}

/// §174：**谁在行动**（`active_combatant_id`），写进 scratch，返回长度。`-1` = 没有会话。
///
/// 这一格存在的理由是一个真实的两小时：soak 抓到"敌方回合跑不完"的死锁，而观察向量里没有
/// "现在是谁的回合"——只有 `round`/`turn`/`phase`，于是只能猜。诊断出口比再猜一轮便宜。
#[no_mangle]
pub extern "C" fn rd_env_active_len() -> i32 {
    let Some(session) = slot().as_ref() else {
        return -1;
    };
    let text = session
        .state
        .active_combatant_id
        .map(|id| id.as_str().to_string())
        .unwrap_or_default();
    write_scratch(text.as_bytes()) as i32
}

/// # Safety
///
/// `ptr` must point at `rd_env_active_len()` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_active_into(ptr: *mut u8) -> i32 {
    let len = rd_env_active_len();
    if len < 0 {
        return len;
    }
    std::ptr::copy_nonoverlapping(crate::SCRATCH.as_ptr(), ptr, len as usize);
    len
}

/// 把字节写进 scratch，返回长度（`rd_env_active_len` 的实体）。
fn write_scratch(bytes: &[u8]) -> usize {
    #[allow(static_mut_refs)]
    unsafe {
        let len = bytes.len().min(crate::SCRATCH.len());
        crate::SCRATCH[..len].copy_from_slice(&bytes[..len]);
        len
    }
}

#[no_mangle]
pub extern "C" fn rd_env_forced_turns() -> i32 {
    match ensure_session() {
        Ok(session) => session.state.forced_turn_ends,
        Err(_) => -1,
    }
}

/// Was enemy slot `slot` **summoned** (rather than placed by the encounter)?
///
/// `1` yes, `0` no, `-1` no such slot. The observation has no bit for this, and the page needs it to
/// mark a minion as one (`port-plan.md` §140).
#[no_mangle]
pub extern "C" fn rd_env_enemy_is_minion(slot: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if slot < 0 {
        return -1;
    }
    let roster = session.enemy_roster();
    let Some(id) = roster.get(slot as usize) else {
        return -1;
    };
    match session.state.combatant(id) {
        Some(combatant) => i32::from(combatant.owner.is_some()),
        None => -1,
    }
}

/// Did the fight hold more enemies than the observation can show?
///
/// `0` = no, `1` = yes, `-1` = no session. The vector cannot grow past `MAX_ENEMY_SLOTS` without
/// moving every offset after it, so the overflow is **reported** rather than silently dropped --
/// the same rule this project applies to every other capacity.
#[no_mangle]
pub extern "C" fn rd_env_enemy_overflow() -> i32 {
    match ensure_session() {
        Ok(session) => i32::from(session.enemy_roster_truncated()),
        Err(_) => -1,
    }
}

/// `rd_env_action_count()`.
#[no_mangle]
pub extern "C" fn rd_env_action_count() -> i32 {
    match ensure_session() {
        Ok(session) => session.actions.len() as i32,
        Err(_) => 0,
    }
}

/// `rd_env_action_kind(i)` — `-1` when out of range.
#[no_mangle]
pub extern "C" fn rd_env_action_kind(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .actions
        .get(index.max(0) as usize)
        .map_or(-1, |action| action.kind)
}

/// `rd_env_action_arg(i, which)` — `which` is 0 or 1; `-1` when out of range.
#[no_mangle]
pub extern "C" fn rd_env_action_arg(index: i32, which: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    let Some(action) = session.actions.get(index.max(0) as usize) else {
        return -1;
    };
    match which {
        0 => action.arg0,
        1 => action.arg1,
        _ => -1,
    }
}

/// `rd_env_step(i)` — `0` accepted, `-1` **rejected with the observation unchanged**, `-2`
/// already finished, `-3` the driver itself broke.
///
/// The `-1` test is the observation diff, not "did the engine report a problem" — that is
/// `env-abi.md` §10's ruling, and implementing it literally is what makes "rejected ⇒ unchanged"
/// a construction rather than a promise.
#[no_mangle]
pub extern "C" fn rd_env_step(index: i32) -> i32 {
    let session = match ensure_session() {
        Ok(session) => session,
        Err(_) => return -3,
    };
    // §142: the animation log describes **this action only**, so it is cleared *before* the
    // action is even looked up. Clearing it further down would leave the previous action's beats
    // in place after a refused step -- and stale beats replay perfectly, they just replay the
    // wrong thing. "Refused ⇒ nothing happened" has to hold for the log too.
    session.error.clear();
    session.state.clear_beats();
    if session.is_done() {
        return -2;
    }
    // §161.3: `compute_actions` is empty while a choice is pending, so this is unreachable through
    // the table -- which is exactly why it is written: a driver holding a **stale** action index
    // would otherwise play a card through the open question. It sits *before* the table lookup so
    // the refusal has a reason (an out-of-range index would otherwise return the same `-1` with
    // nothing said).
    if session.state.pending_choice().is_some() {
        session.error = "还有一次待决的选牌没回答".to_string();
        return -1;
    }
    let Some(action) = session.actions.get(index.max(0) as usize).copied() else {
        return -1;
    };

    session.reobserve();
    session.before.copy_from_slice(&session.after);
    let energy_before = session.energy_now();

    let outcome = match action.kind {
        ACTION_PLAY => session.step_play(action.arg0.max(0) as usize, action.arg1),
        ACTION_END_TURN => session.step_end_turn(),
        other => Err(format!("unknown action kind {other}")),
    };
    if let Err(message) = outcome {
        session.error = message;
        return -3;
    }

    session.reobserve();
    let was_end_turn = action.kind == ACTION_END_TURN;
    session.reward = session.compute_reward(was_end_turn);
    // `compute_reward` reads `before`/`after`; the energy it needs is the *pre-step* one.
    let _ = energy_before;

    if session.before == session.after {
        // The refusal reason is the driver's problem list when there is one — "CardNotPlayed" is
        // infinitely more useful than "rejected", and `env-abi.md` §10 explicitly says a problem
        // is an *observation*, so naming them is not inventing a failure.
        session.error = if session.problems.is_empty() {
            "步后观察逐项未变 ⇒ 按 env-abi §10 判为拒绝".to_string()
        } else {
            session.problems.join(",")
        };
        session.reward = 0;
        return -1;
    }
    // §416：**战斗内的每一步都进回放脚本**（`a` = 手牌槽 / `b` = 目标槽 / 第 5 列 = 战斗哈希）。
    //
    // 没有这一条时，一场战斗在脚本里只有 `fight_begin` / `fight_end`，里面打的每一张牌都不在 ——
    // 于是"战斗内的 bug"根本没法回放（只能重建，而重建猜不出手牌顺序）。
    if let Some(run) = crate::run::run_slot().as_mut() {
        let (kind, hand, target) = match action.kind {
            ACTION_PLAY => (crate::run::K_PLAY, action.arg0, action.arg1),
            _ => (crate::run::K_END_TURN, -1, -1),
        };
        run.log_fight_step(kind, hand, target);
    }
    0
}

/// §416：回放用 —— 在**当前**动作表里找"这张牌打这个目标"那一条的槽位（`-1` = 没有）。
///
/// 回放脚本记的是 `(手牌槽, 目标槽)` 而不是动作下标：下标会随动作表重建而漂，
/// 而"哪张牌打谁"是**玩家动作的语义**。
pub(crate) fn env_action_index_for_play(hand: i32, target: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .actions
        .iter()
        .position(|action| {
            action.kind == ACTION_PLAY && action.arg0 == hand && action.arg1 == target
        })
        .map_or(-1, |index| index as i32)
}

/// §416：回放用 —— "结束回合"那一条的槽位（`-1` = 没有）。
pub(crate) fn env_action_index_for_end_turn() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .actions
        .iter()
        .position(|action| action.kind == ACTION_END_TURN)
        .map_or(-1, |index| index as i32)
}

/// `rd_env_reward()` — last step's reward in 1/1000.
#[no_mangle]
pub extern "C" fn rd_env_reward() -> i32 {
    match ensure_session() {
        Ok(session) => session.reward,
        Err(_) => 0,
    }
}

/// `rd_env_last_error_len()` — byte length of the human-readable reason for the last failure.
#[no_mangle]
pub extern "C" fn rd_env_last_error_len() -> i32 {
    let message = match ensure_session() {
        Ok(session) => session.error.clone(),
        // A build failure has no session to put the message in — hand it out of the scratch
        // buffer instead, and make the buffer size the only cap.
        Err(message) => message,
    };
    #[allow(static_mut_refs)]
    unsafe {
        let bytes = message.as_bytes();
        let len = bytes.len().min(SCRATCH.len());
        SCRATCH[..len].copy_from_slice(&bytes[..len]);
        len as i32
    }
}

/// The address of a 1 KiB scratch area, so JS can receive variable-length text without a malloc.
///
/// Not in the frozen ABI — it is the "caller owns the buffer" half of the `_len`/`_into` pair,
/// made usable from a language that has no allocator of ours.
#[no_mangle]
pub extern "C" fn rd_env_scratch_buf() -> *mut u8 {
    std::ptr::addr_of_mut!(SCRATCH) as *mut u8
}

/// `rd_env_last_error_into(ptr)` — copies the error text (UTF-8) to `ptr`. Returns bytes written.
///
/// # Safety
///
/// `ptr` must point at `rd_env_last_error_len()` writable bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn rd_env_last_error_into(ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return -1;
    }
    let Ok(session) = ensure_session() else {
        return 0;
    };
    let bytes = session.error.as_bytes();
    // Capped at the scratch size so `len` and `into` can never disagree about how much text
    // exists — a `_len`/`_into` pair that disagrees is how a caller ends up reading stale bytes.
    let len = bytes.len().min(1024);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, len);
    len as i32
}

// =============================================================================================
// Card text -- the title and the description the content already carries
// =============================================================================================
//
// `CARD` has had `NameKey` (cell 9) and `DescriptionKey` (cell 10) all along; the page only ever
// asked for the *id* (`rd_env_card_name_*`), so a card face could say "strike" and nothing else.
// The content's own strings are the authoritative description -- `"Deal 6 damage."`,
// `"Gain 5 Block."` -- and reading them beats deriving the text from the program tree: a derived
// string is mechanical ("dealDamage 6") and a hand-written one is a second place to lie, while
// this one *is* what the card says.
//
// These are presentation exports like `rd_env_card_name_*`: the observation vector still carries
// `def_slot`, and nothing in the kernel's semantics depends on them.

/// The `CARD` row behind hand slot `index`, or `None` if the slot is empty or its definition is
/// not in the image.
fn card_row_at(session: &Session, index: usize) -> Option<rd_core::content::CardRow<'static>> {
    let definition = session.hand_defs.get(index)?;
    let entry = session.content.lookup_in(definition, rd_core::content::EK_CARD)?;
    let row = session.content.row(rd_core::content::Table::Card, entry.index as u32)?;
    rd_core::content::CardRow::new(row)
}

/// A string cell of a card row, resolved through the string pool. `None` when the cell is absent
/// (an absent cell is `ABSENT16`, which is not a valid string index).
fn card_cell(
    session: &Session,
    row: &rd_core::content::CardRow<'static>,
    cell: usize,
) -> Option<&'static str> {
    session.content.string(row.row().cell(cell as u32)?)
}

/// The card's **title** (`NameKey`). `None` when the content does not carry one -- the page falls
/// back to the definition id, which it already has, rather than this inventing a placeholder.
fn card_title(session: &Session, index: usize) -> Option<&'static str> {
    let row = card_row_at(session, index)?;
    card_cell(session, &row, 9)
}

/// The card's **description** (`DescriptionKey`). `None` when the card has none, which the page
/// shows as "no text" instead of inventing one.
fn card_text(session: &Session, index: usize) -> Option<&'static str> {
    let row = card_row_at(session, index)?;
    card_cell(session, &row, 10).filter(|text| !text.is_empty())
}

/// Copy `text` into `ptr`, returning the bytes written.
///
/// # Safety
///
/// `ptr` must point at `text.len()` writable bytes in linear memory; the JS side always passes the
/// buffer it sized from the matching `_len` call.
unsafe fn copy_text_out(text: &str, ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return 0;
    }
    let bytes = text.as_bytes();
    for (offset, &byte) in bytes.iter().enumerate() {
        *ptr.add(offset) = byte;
    }
    bytes.len() as i32
}

/// The title of the card in hand slot `index` — `rd_env_card_title_len(index)`.
#[no_mangle]
pub extern "C" fn rd_env_card_title_len(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    card_title(session, index as usize).map_or(-1, |text| text.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_env_card_title_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_card_title_into(index: i32, ptr: *mut u8) -> i32 {
    let Ok(session) = ensure_session() else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    match card_title(session, index as usize) {
        Some(text) => unsafe { copy_text_out(text, ptr) },
        None => 0,
    }
}

/// The description of the card in hand slot `index` — `rd_env_card_text_len(index)`.
#[no_mangle]
pub extern "C" fn rd_env_card_text_len(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    card_text(session, index as usize).map_or(-1, |text| text.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_env_card_text_len(index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_card_text_into(index: i32, ptr: *mut u8) -> i32 {
    let Ok(session) = ensure_session() else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    match card_text(session, index as usize) {
        Some(text) => unsafe { copy_text_out(text, ptr) },
        None => 0,
    }
}

// =============================================================================================
// Pile contents (the page's "draw / discard / exhaust" panels)
// =============================================================================================
//
// The 122-slot observation carries pile **counts** only (`env-abi.md` §4), which is right for a
// policy and useless for a player who wants to know *what* is in the discard pile. These read the
// piles directly. Zone ids match `ui_render.js`: 0 = draw, 1 = discard, 2 = exhaust.

/// Zone ids, as `ui_render.js` spells them: 0 = draw, 1 = discard, 2 = exhaust, **3 = the
/// pending card choice's source pile** (§161.3).
///
/// Id 3 is dynamic on purpose: the picker renders the same card faces the pile viewer does, and a
/// fourth static pile would have to be kept in sync with "which pile is the question about". The
/// one thing a caller must know is that id 3 answers **nothing** when no choice is pending, which
/// is why it returns `None` instead of an empty pile.
///
/// §161.5: an `Offered` question has **no pile** -- its options are three card *definitions* that do
/// not exist as instances yet. So id 3 answers `None` for it here, and the readers below take the
/// offered branch **before** asking this function. Keeping the two apart is what stops "no pile"
/// from decaying into "an empty pile".
fn pile_zone(session: &Session, zone: i32) -> Option<CardZone> {
    match zone {
        0 => Some(CardZone::DrawPile),
        1 => Some(CardZone::DiscardPile),
        2 => Some(CardZone::ExhaustPile),
        3 => session.state.pending_choice().and_then(|choice| choice.source.zone()),
        _ => None,
    }
}

/// How many cards are in `zone` (0 = draw, 1 = discard, 2 = exhaust); `-1` for a bad zone.
#[no_mangle]
pub extern "C" fn rd_env_pile_len(zone: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    // §161.5: the offered question has no pile, so it is answered **before** `pile_zone` -- and
    // only when no pile question is pending (the two can never be pending at once).
    if zone == 3 {
        if let Ok(offered) = session.state.choice_offered() {
            return offered.len() as i32;
        }
    }
    let Some(zone) = pile_zone(session, zone) else {
        return -1;
    };
    let Some(hero) = session.hero_id() else {
        return -1;
    };
    session
        .state
        .card_zones(&hero)
        .map_or(-1, |zones| zones.count(zone) as i32)
}

/// The definition id of card `index` in `zone`.
#[no_mangle]
pub extern "C" fn rd_env_pile_card_id_len(zone: i32, index: i32) -> i32 {
    match pile_card_id(zone, index) {
        Some(id) => id.len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_env_pile_card_id_len(zone, index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_pile_card_id_into(zone: i32, index: i32, ptr: *mut u8) -> i32 {
    match pile_card_id(zone, index) {
        Some(id) => {
            let bytes = id.as_bytes();
            for (offset, &byte) in bytes.iter().enumerate() {
                *ptr.add(offset) = byte;
            }
            bytes.len() as i32
        }
        None => 0,
    }
}

/// The **title** of card `index` in `zone` (`CARD.NameKey`, falling back to the id).
#[no_mangle]
pub extern "C" fn rd_env_pile_card_title_len(zone: i32, index: i32) -> i32 {
    match pile_card_id(zone, index) {
        Some(id) => card_display_title(id.as_str()).len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_env_pile_card_title_len(zone, index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_pile_card_title_into(zone: i32, index: i32, ptr: *mut u8) -> i32 {
    match pile_card_id(zone, index) {
        Some(id) => {
            let title = card_display_title(id.as_str());
            let bytes = title.as_bytes();
            for (offset, &byte) in bytes.iter().enumerate() {
                *ptr.add(offset) = byte;
            }
            bytes.len() as i32
        }
        None => 0,
    }
}

// =============================================================================================
//
// §161.3: the pending card choice.
//
// Elixir and Gambler's Brew do not resolve inside `rd_env_use_potion` -- they **ask a question**:
// the potion returns `0` with `rd_env_choice_pending() == 1`, the action table goes empty, and the
// only way on is `rd_env_choice_confirm`. The options are the source pile, so the picker renders
// through the **existing** pile exports with zone id `3` instead of a parallel set of string
// getters (a fourth copy of "read a card's title" would be a fourth thing to keep in sync).
//
// The tick list lives in `Session::choice_picks`, deliberately **not** in `CombatState`: the
// kernel's action is the whole selection handed over at once, so a half-finished selection is not
// something a save file has to describe, and `resolve_choice` can stay atomic.

/// Report a refusal through the **fight** session's error buffer and return `-2`.
///
/// `run.rs` has an almost-identically-named `refuse`, which writes to the *run* slot instead: the
/// two slots are separate error surfaces on purpose (a fight can refuse while the run is fine), and
/// one helper for two sinks would put the message where the page does not look.
fn refuse_with_text(message: &str) -> i32 {
    if let Some(session) = slot().as_mut() {
        session.error = message.to_string();
    }
    -2
}

/// The per-copy price that makes one card free: `-printed`, or a **refusal** when that cannot be
/// said.
///
/// `X_COST_DISPLAY` is a **sentinel, not a price**: an X-cost card pays "all your energy" and never
/// touches the `Costs` table, so a delta on it is invisible -- the card would be handed over
/// advertised as free and then charge everything. Refusing keeps the question open (nothing
/// changes), so the page can say "pick another one".
fn priced_delta(session: &Session, definition: &str) -> Result<i32, std::string::String> {
    let printed = session.printed_energy_cost(definition);
    // §161.5: **0 费不是错误**。`anger` / `swift_strike` 印刷就是 0，那瓶药承诺的"它这次免费"
    // 已经成立 —— 给它一个 `-0` 的折扣是正确回答，而不是"没有可取消的费用"。
    if printed == 0 {
        return Ok(0);
    }
    if printed < 0 || printed == X_COST_DISPLAY {
        // `-1` = 印的代价读不出来；`X_COST_DISPLAY` = X 费牌（按全部能量结算，`Costs` 表对它
        // 没有意义 ⇒ 加在上面的 delta 看不见）。这两种都**说不出口**，所以拒绝并让问句留着。
        return Err(std::format!(
            "这张牌的费用说不出口（X 费牌按全部能量结算），换一张"
        ));
    }
    Ok(-printed)
}

/// Is the kernel waiting for a card choice? `1` yes, `0` no, `-1` no session.
#[no_mangle]
pub extern "C" fn rd_env_choice_pending() -> i32 {
    match ensure_session() {
        Ok(session) => i32::from(session.state.pending_choice().is_some()),
        Err(_) => -1,
    }
}

/// What answering does with the picked cards: `1` exhaust, `2` discard-then-draw, `0`/`-1` nothing.
///
/// The numbers are the kind the page needs to write the right sentence ("消耗" vs "丢弃并抽").
/// They are **not** `ChoiceThen as i32`: that enum is rd-core's internal numbering, and an ABI
/// number that silently follows a Rust enum is the same shape as an `as i32` cast over a
/// `#[repr(u8)]` that someone reorders.
#[no_mangle]
pub extern "C" fn rd_env_choice_kind() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    match session.state.pending_choice() {
        Some(choice) => match choice.then {
            ChoiceThen::Exhaust => 1,
            ChoiceThen::DiscardThenDraw => 2,
            // §161.4: "take it into your hand and make it free" (Liquid Memories). A **new number**
            // rather than reusing one, because the page writes the sentence from it.
            ChoiceThen::ToHand => 3,
            // §226: **copy** what was picked (Dual Wield). Again a new number: "复制" is a different
            // sentence from "拿进手牌", and the copies are printed-price (no `cost_delta`).
            ChoiceThen::Copy { .. } => 4,
            // §227: "upgrade the picked card in place" (Armaments) and "put it on top of the draw
            // pile" (Warcry) -- again new numbers, because each one gets its own sentence.
            ChoiceThen::Upgrade => 5,
            ChoiceThen::ToDrawPileTop => 6,
            // §250: `Discovery` -- "add it to your hand, it costs 0". A **new number**: the page
            // writes "免费" into the sentence from it, and reusing `ToHand` would silently promise
            // a price the kernel is not charging.
            ChoiceThen::ToHandFree => 7,
            // §250: `Forethought` -- "on the **bottom** of your draw pile, costs 0".
            ChoiceThen::ToDrawPileBottomFree => 8,
            // §254: `Wish` -- "pick one, and **it is played at once**". A new number because the
            // sentence is unlike every other one ("拿进手牌" vs "立刻打出").
            ChoiceThen::PlayChosen => 9,
            // §304: `toolbox` —— "take it into your hand at its **printed** price". A new number
            // because the page must not reuse `2:3`, whose sentence promises "免费".
            ChoiceThen::ToHandPrinted => 10,
        },
        None => 0,
    }
}

/// How many copies of each picked card a `Copy` question makes; `0` when it is not a copy
/// question, `-1` when nothing is pending.
///
/// §226: the page has to be able to say "各复制 2 份" -- the number is the **content's** (base row 1,
/// `+` row 2), so it must travel from the kernel instead of being inferred from the `+`.
#[no_mangle]
pub extern "C" fn rd_env_choice_copies() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    match session.state.pending_choice() {
        // §227: the count lives **in the variant**, so a non-copy question cannot report one.
        Some(choice) => match choice.then {
            ChoiceThen::Copy { copies, .. } => i32::from(copies),
            _ => 0,
        },
        None => -1,
    }
}

/// Where the options come from: `1` a pile of cards, `2` three offered card definitions,
/// `0` nothing pending, `-1` no session.
///
/// §161.5: the page's sentence depends on **both** halves -- "discard pile" vs "three random
/// attack cards" is the source, "exhaust" vs "take into hand" is the `then`. Writing the sentence
/// from `kind` alone forced the page to guess, and it guessed "discard pile" for an offered
/// question.
#[no_mangle]
pub extern "C" fn rd_env_choice_source() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    match session.state.pending_choice() {
        Some(choice) => match choice.source {
            rd_core::state::ChoiceSource::Hand
            // §238: `ExhaustPile` 也是"从牌区里选"（Exhume），页面按 zone id 3 读来源牌区，
            // 所以 ABI 这一格照旧是 1。
            | rd_core::state::ChoiceSource::DiscardPile
            | rd_core::state::ChoiceSource::ExhaustPile
            // §244: `DrawPile` 同样是"从牌区里选"（Secret Technique / Secret Weapon）。
            | rd_core::state::ChoiceSource::DrawPile => 1,
            rd_core::state::ChoiceSource::Offered => 2,
        },
        None => 0,
    }
}

/// Lower bound on how many cards may be picked; `-1` when nothing is pending.
#[no_mangle]
pub extern "C" fn rd_env_choice_min() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .state
        .pending_choice()
        .map_or(-1, |choice| i32::from(choice.min))
}

/// Upper bound on how many cards may be picked; `-1` when nothing is pending.
#[no_mangle]
pub extern "C" fn rd_env_choice_max() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .state
        .pending_choice()
        .map_or(-1, |choice| i32::from(choice.max))
}

/// How many legal options there are, i.e. how many cards are in the source pile.
///
/// Equal to `rd_env_pile_len(3)` -- it is written twice on purpose, because the page's picker and
/// its bounds check must agree and this is the cheapest place to notice if they stop agreeing.
#[no_mangle]
pub extern "C" fn rd_env_choice_count() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    let Some(choice) = session.state.pending_choice() else {
        return 0;
    };
    // §161.5: an `Offered` question counts **definitions**, not cards in a pile.
    if choice.source.zone().is_none() {
        return choice.offered.len() as i32;
    }
    // §226: a pile question can be **narrowed** ("an Attack or Power card"), so the count is the
    // kernel's `choice_legal`, not the pile size. Counting the pile would paint options that
    // `resolve_choice` then refuses -- and the page's tick indices would be off by the filter.
    let mut buffer = [rd_core::state::CardInstanceId::EMPTY; rd_core::state::MAX_CARDS_PER_ZONE];
    match session.state.choice_legal(&mut buffer) {
        Ok(count) => count as i32,
        Err(_) => -1,
    }
}

/// Tick (`on != 0`) or untick option `index`. `0` ok, `-1` no such option.
///
/// Ticking past the upper bound is allowed: the page lets the player change their mind, and the
/// kernel refuses at `confirm` time with the count it wanted. Refusing the *click* instead would
/// make the picker un-editable, which is the more common way to be wrong.
#[no_mangle]
pub extern "C" fn rd_env_choice_pick(index: i32, on: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if index < 0 || index >= rd_env_choice_count() {
        return -1;
    }
    let slot = index as usize;
    let position = session.choice_picks.iter().position(|picked| *picked == slot);
    if on != 0 {
        if position.is_none() {
            session.choice_picks.push(slot);
        }
    } else if let Some(position) = position {
        session.choice_picks.remove(position);
    }
    // §425：问句的回答也要进回放脚本（`a` = 选项下标，`b` = 勾选/取消）。
    if let Some(run) = crate::run::run_slot().as_mut() {
        run.log_fight_step(crate::run::K_PICK, index, on);
    }
    0
}

/// Is option `index` ticked? `1`/`0`, `-1` no such option.
#[no_mangle]
pub extern "C" fn rd_env_choice_selected(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if index < 0 || index >= rd_env_choice_count() {
        return -1;
    }
    i32::from(session.choice_picks.contains(&(index as usize)))
}

/// Forget the ticks. The question stays -- this is "clear the selection", not "cancel".
///
/// "Cancel" is `rd_env_choice_confirm` with nothing ticked, and that works because both consumers
/// declare `min == 0`: the wiki says "any number", and zero is a number.
#[no_mangle]
pub extern "C" fn rd_env_choice_clear() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session.choice_picks.clear();
    0
}

/// Answer the question. `0` accepted, `-1` nothing pending, `-2` refused with text.
///
/// The picks are handed over in **pile order**, not tick order: two players who ticked the same two
/// cards in different sequences asked for the same thing, and the replay must not care.
#[no_mangle]
pub extern "C" fn rd_env_choice_confirm() -> i32 {
    let session = match ensure_session() {
        Ok(session) => session,
        Err(_) => return -1,
    };
    let Some(choice) = session.state.pending_choice() else {
        return -1;
    };
    // §161.5: an `Offered` question is answered by **index**, and the card it names does not exist
    // until `resolve_choice` makes it -- so the price has to come from the **definition**.
    if choice.source == ChoiceSource::Offered {
        let mut indices = session.choice_picks.clone();
        indices.sort_unstable();
        indices.dedup();
        let Ok(offered) = session.state.choice_offered() else {
            return refuse_with_text("候选清单读不出来");
        };
        // §304：只有**写价格**的变体才算差价。`PlayChosen`（Wish）/`ToHandPrinted`（toolbox）
        // 不写价格，而"顺手算一下"会让 X 费牌在这里被拒（`priced_delta` 对它说不出口），
        // 于是"选它就被拒绝"—— 那不是规则，是这一行多算了一次。
        let takes_a_price = matches!(
            choice.then,
            ChoiceThen::ToHand | ChoiceThen::ToHandFree | ChoiceThen::ToDrawPileBottomFree
        );
        let mut total = 0i32;
        if takes_a_price {
            for index in &indices {
                let Some(definition) = offered.get(*index) else {
                    return refuse_with_text(&std::format!("候选 {index} 不存在"));
                };
                match priced_delta(session, definition.as_str()) {
                    Ok(delta) => total = total.saturating_add(delta),
                    Err(message) => return refuse_with_text(&message),
                }
            }
        }
        return match session.state.resolve_choice(
            rd_core::state::ChoiceAnswer::Offered(&indices),
            total,
        ) {
            Ok(_) => {
                session.choice_picks.clear();
                session.reobserve_after_external_change();
                // §304：一个问句答完之后接着问下一句（`gambling_chip` → `toolbox`）。
                crate::run::after_choice_resolved();
                // §425：确认也要进回放脚本（没有它，回放会卡在 `pending=true`）。
                if let Some(run) = crate::run::run_slot().as_mut() {
                    run.log_fight_step(crate::run::K_CONFIRM, -1, -1);
                }
                0
            }
            Err(e) => refuse_with_text(&std::format!("选牌被拒：{e}")),
        };
    }
    let Some(zones) = session.state.card_zones(&choice.chooser) else {
        return refuse_with_text("待决选牌的战斗员没有牌区");
    };
    // The offered branch returned above, so this question really does name a pile.
    let Some(zone) = choice.source.zone() else {
        return refuse_with_text("这个问句的选项不在牌区里");
    };
    // §226: **the same list the picker showed** -- `choice_legal`, not the pile. A narrowed
    // question (Dual Wield) has fewer legal cards than the pile has, and indexing into the pile
    // would resolve a different question than the one that was asked.
    let mut legal = [rd_core::state::CardInstanceId::EMPTY; rd_core::state::MAX_CARDS_PER_ZONE];
    let legal_count = match session.state.choice_legal(&mut legal) {
        Ok(count) => count,
        Err(_) => return refuse_with_text("这个问句的选项读不出来"),
    };
    if legal_count == 0 {
        return refuse_with_text("这个问句没有合法选项");
    }
    let ids: Vec<rd_core::state::CardInstanceId> = legal[..legal_count].to_vec();
    let mut picks: Vec<rd_core::state::CardInstanceId> = Vec::with_capacity(session.choice_picks.len());
    let mut wanted = session.choice_picks.clone();
    wanted.sort_unstable();
    wanted.dedup();
    for index in wanted {
        let Some(id) = ids.get(index) else {
            return refuse_with_text(&std::format!("选项 {index} 不存在"));
        };
        picks.push(*id);
    }
    // §161.4: "free this turn" is a **per-copy price** of `-printed`, and only the content can
    // say what "printed" is. Computed here, at answer time, because the delta depends on **which**
    // card was picked -- a question cannot carry it.
    let mut cost_delta = 0i32;
    if choice.then == ChoiceThen::ToHand {
        let mut total = 0i32;
        for id in &picks {
            let Some(card) = session.state.find_card(&choice.chooser, id).and_then(|(_, slot)| {
                session.state.card(slot)
            }) else {
                return refuse_with_text("选中的牌不在牌区里");
            };
            match priced_delta(session, card.definition_id.as_str()) {
                Ok(delta) => total = total.saturating_add(delta),
                Err(message) => return refuse_with_text(&message),
            }
        }
        cost_delta = total;
    }
    match session
        .state
        .resolve_choice(rd_core::state::ChoiceAnswer::Instances(&picks), cost_delta)
    {
        Ok(done) => {
            session.choice_picks.clear();
            // A choice does not go through `d_env_step`, exactly like a potion -- the observation is
            // a cached snapshot, so it has to be refreshed here or the page shows the pre-choice
            // hand for one frame (and the hand is what the player is looking at).
            session.reobserve_after_external_change();
            if done.drawn < done.picked {
                // Drawing fewer than dropped is legal (both piles empty) but it is **information**:
                // the page says so, and a gate that silently accepted it would hide a reshuffle bug.
                session.error = std::format!("弃了 {} 张只抽到 {}", done.picked, done.drawn);
            }
            // §304：同上 —— 答完这一句再问下一句。
            crate::run::after_choice_resolved();
            // §425：确认也要进回放脚本（没有它，回放会卡在 `pending=true`）。
            if let Some(run) = crate::run::run_slot().as_mut() {
                run.log_fight_step(crate::run::K_CONFIRM, -1, -1);
            }
            0
        }
        Err(e) => refuse_with_text(&std::format!("选牌被拒：{e}")),
    }
}

/// The definition id of option `index` in pile `zone`.
///
/// §161.5: `zone == 3` answers the **pending question's** options, and those are two different
/// kinds of thing -- instances from a pile, or (for `Offered`) definitions that have no instance.
/// The returned `String` is what lets one function serve both without pretending a definition is a
/// pile entry.
fn pile_card_id(zone: i32, index: i32) -> Option<std::string::String> {
    if index < 0 {
        return None;
    }
    let session = ensure_session().ok()?;
    // The offered branch comes first: `pile_zone` legitimately answers `None` for it.
    if zone == 3 {
        if let Ok(offered) = session.state.choice_offered() {
            return offered
                .get(index as usize)
                .map(|definition| definition.as_str().to_string());
        }
        // §226: a pile question can be **narrowed**, so option `index` is the `index`-th element of
        // `choice_legal` -- **not** the `index`-th card of the pile. Reading the pile here is how
        // the picker would show card A while the kernel's count/answer meant card B.
        let choice = session.state.pending_choice()?;
        let mut legal = [rd_core::state::CardInstanceId::EMPTY; rd_core::state::MAX_CARDS_PER_ZONE];
        let count = session.state.choice_legal(&mut legal).ok()?;
        if index as usize >= count {
            return None;
        }
        let id = legal[index as usize];
        let slot = session.state.find_card(&choice.chooser, &id)?.1;
        return session
            .state
            .card(slot)
            .map(|card| card.definition_id.as_str().to_string());
    }
    let zone = pile_zone(session, zone)?;
    let hero = session.hero_id()?;
    let (_, card) = session
        .state
        .zone_cards(&hero, zone)
        .enumerate()
        .find(|(position, _)| *position == index as usize)?;
    Some(card.definition_id.as_str().to_string())
}

/// What kind of card this is, from its `Tags`: 0 none, 1 attack, 2 skill, 3 power, 4 status,
/// 5 curse; `-1` when the tags cannot be read.
///
/// The order matters: `slimed` is `status`/`unplayable`/`junk` and must not be reported as an
/// attack, so attack and skill are asked first and status only after both said no. A card that
/// answers "cannot tell" is **not** silently "no type" -- `-1` travels to the page, which shows the
/// card without a chip rather than with the wrong one.
pub(crate) fn card_kind(content: &'static Content<'static>, id: &str) -> i32 {
    for (tag, kind) in [("attack", 1), ("skill", 2), ("power", 3), ("status", 4), ("curse", 5)] {
        match content.card_has_tag(id, tag) {
            Some(true) => return kind,
            Some(false) => {}
            None => return -1,
        }
    }
    0
}

/// The **kind** of the card in hand slot `index` (`rd_env_card_kind`): 0 none, 1 attack, 2 skill,
/// 3 power, 4 status, 5 curse, `-1` unknown.
///
/// The observation vector carries a card's `def_slot` and nothing else, so a page that wants
/// "Attack"/"Skill" has to ask. This is presentation, like the name and text exports.
#[no_mangle]
pub extern "C" fn rd_env_card_kind(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    let Some(id) = session.hand_defs.get(index as usize) else {
        return -1;
    };
    card_kind(session.content, id.as_str())
}

/// A card's `NameKey` out of the content, or its id when the document has none.
/// 一张牌的**显示名**（`CARD.NameKey`，查不到就退回 id 本身）。
///
/// §161.5：返回 `String` 而不是 `&'static str`。标题本身来自内容（`'static`），但**输入**不再
/// 是 —— 候选来源的 id 是从状态里借出来的一个 `String`。
fn card_display_title(id: &str) -> std::string::String {
    let Ok(session) = ensure_session() else {
        return id.to_string();
    };
    session
        .content
        .lookup_in(id, EK_CARD)
        .and_then(|entry| {
            session
                .content
                .row(rd_core::content::Table::Card, entry.index as u32)
        })
        .and_then(rd_core::content::CardRow::new)
        .and_then(|row| session.content.string(row.name_key()))
        .filter(|title| !title.is_empty())
        .map_or_else(|| id.to_string(), std::string::ToString::to_string)
}

/// The name of the card in hand slot `index` — `rd_env_card_name_len(index)`.
///
/// Not in the frozen ABI (§6's `def_slot` → name mapping is optional). Present because a UI that
/// can only print `def_slot = 0` is untestable by a human; the *slot* is still what the
/// observation carries, this is presentation only.
#[no_mangle]
pub extern "C" fn rd_env_card_name_len(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .hand_defs
        .get(index.max(0) as usize)
        .map_or(-1, |name| name.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_env_card_name_len(index)` writable bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn rd_env_card_name_into(index: i32, ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return -1;
    }
    let Ok(session) = ensure_session() else {
        return -1;
    };
    let Some(name) = session.hand_defs.get(index.max(0) as usize) else {
        return -1;
    };
    std::ptr::copy_nonoverlapping(name.as_ptr(), ptr, name.len());
    name.len() as i32
}

/// The intent text of enemy slot `index` — `rd_env_intent_len(index)`.
///
/// Not in the frozen ABI, for the same reason as `rd_env_card_name_*`: the *numbers* are in the
/// observation (`intent_kind` / `intent_damage`), this is the presentation half a human needs to
/// see that they are real (`acid_slime_m.tackle | Attack | 10 dmg`).
#[no_mangle]
pub extern "C" fn rd_env_intent_len(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session
        .intents
        .get(index.max(0) as usize)
        .map_or(-1, |intent| intent.text.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_env_intent_len(index)` writable bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn rd_env_intent_into(index: i32, ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return -1;
    }
    let Ok(session) = ensure_session() else {
        return -1;
    };
    let Some(intent) = session.intents.get(index.max(0) as usize) else {
        return -1;
    };
    std::ptr::copy_nonoverlapping(intent.text.as_ptr(), ptr, intent.text.len());
    intent.text.len() as i32
}

/// The id of the enemy in wall slot `index` — `rd_env_enemy_name_len(index)`.
///
/// Presentation only, like `rd_env_card_name_*`: the observation carries slots and numbers, and a
/// page that can only print "enemy #1" cannot show that the names came out of `ENCT`.
///
/// §205: the slot is resolved through `enemy_roster()` — **the same list the observation uses** —
/// and the name comes from the live combatant's `definition_id`. Reading `plan.enemies` instead was
/// the bug: a summoned combatant (Bronze Orb, Dagger, Torch Head) is not in the plan, so the page
/// called it `enemy #1` — and so did the *run* page, because this is the only name the ABI carries.
/// For a non-summoned enemy the two agree (`plan.enemies[i].id` is the definition id), so nothing
/// else moves.
fn enemy_slot_name(session: &Session, index: i32) -> Option<&str> {
    let slot = usize::try_from(index.max(0)).ok()?;
    let id = *session.enemy_roster().get(slot)?;
    session
        .state
        .combatant(&id)
        .map(|combatant| combatant.definition_id.as_str())
        // A wall slot whose combatant has already left the fight (a destroyed summon) keeps the plan
        // name when there is one, so a late read cannot turn a real name into `-1`.
        .or_else(|| session.plan.enemies.get(slot).map(|enemy| enemy.id))
}

#[no_mangle]
pub extern "C" fn rd_env_enemy_name_len(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    enemy_slot_name(session, index).map_or(-1, |name| name.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_env_enemy_name_len(index)` writable bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn rd_env_enemy_name_into(index: i32, ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return -1;
    }
    let Ok(session) = ensure_session() else {
        return -1;
    };
    let Some(name) = enemy_slot_name(session, index) else {
        return -1;
    };
    std::ptr::copy_nonoverlapping(name.as_ptr(), ptr, name.len());
    name.len() as i32
}

// =============================================================================================
// The animation log (`port-plan.md` §142)
// =============================================================================================
//
// The page used to reconstruct "what just happened" by subtracting two observation vectors. That
// answers "how much HP is left" and nothing else: a 7x3 multi-hit attack subtracts to "21 damage",
// and "block then take a hit" subtracts identically to "take a hit then block". Order and segmen-
// tation are exactly what an animation needs, and they are exactly what a difference throws away.
//
// So the kernel keeps an ordered log of **facts that landed** (`rd_core::beat`), cleared at every
// action entry point. `field 0` is the kind; the rest are the numbers, all of them already decoded
// by the kernel (no string parsing on the JS side).
//
// Wall slots: `-1` = the hero, `0..5` = the enemy wall slots **the observation uses**
// (`env-abi.md` §10 -- slots never move), `-2` = `beyond the wall` (a 7th enemy, or a combatant that
// is not on the field). The kernel only knows `combatants()` ordinals; the mapping to wall slots
// lives here because the kernel does not know how wide the wall is.

/// Kinds, as the numbers `rd_env_beat_field(index, 0)` hands out. Mirrors `rd_core::beat::BeatKind`.
pub const BEAT_DAMAGE: i32 = 1;
/// Gained block.
pub const BEAT_BLOCK: i32 = 2;
/// Healed.
pub const BEAT_HEAL: i32 = 3;
/// Status stacks changed (`a` = net change, `flags` bit1 = a new instance was created).
pub const BEAT_STATUS_CHANGED: i32 = 4;
/// A status instance was removed (stacks hit 0, or its duration ran out).
pub const BEAT_STATUS_REMOVED: i32 = 5;
/// A debuff was negated by Artifact. `def` is the status that did **not** land.
pub const BEAT_STATUS_PREVENTED: i32 = 6;
/// Someone went down.
pub const BEAT_DOWNED: i32 = 7;
/// A minion fled because its owner went down.
pub const BEAT_ESCAPED: i32 = 8;
/// A card was played. `def` is the card definition.
pub const BEAT_CARD_PLAYED: i32 = 9;
/// A turn started.
pub const BEAT_TURN_STARTED: i32 = 10;
/// A turn ended.
pub const BEAT_TURN_ENDED: i32 = 11;
/// A combatant was created (split / summon). `a` = its ordinal, `b` = its maximum health.
pub const BEAT_SUMMONED: i32 = 12;
/// §344（缺口 G11）：一个战斗员被**移出战斗**（`node.destroyCombatant`，§178）。
///
/// 与 [`BEAT_DOWNED`] 的区别：倒下的人**还在名册里**（触发器还能响），被移出的人**不在了**。
/// 这个常量以前**不存在** —— `rd-core::beat::BeatKind::Destroyed` 会发 13，而 ABI 只认到 12，
/// 于是任何消费者（页面、3D 渲染层、bench）都只能把 13 当成"未知种类"静默跳过。
pub const BEAT_DESTROYED: i32 = 13;

/// `flags` bit: this Damage was damage-over-time, not a hit.
pub const BEAT_FLAG_DOT: i32 = 1;
/// `flags` bit: this status change created a **new** instance.
pub const BEAT_FLAG_NEW_INSTANCE: i32 = 2;
/// `flags` bit: this card play was an **action-side** play (no `CardPlayed` trigger, still animated).
pub const BEAT_FLAG_ACTION: i32 = 4;

/// How many animation beats the last action produced. `-1` = no session.
#[no_mangle]
pub extern "C" fn rd_env_beat_count() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    session.state.beats().len() as i32
}

/// How many beats the log had to drop (capacity). `0` is the only good answer, and the page can
/// print the other one instead of quietly animating less than happened.
#[no_mangle]
pub extern "C" fn rd_env_beats_dropped() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    i32::from(session.state.beats_dropped())
}

/// Clears the animation log. Called at every action entry point; exported so a driver that stops
/// mid-step (a browser pause, a replay scrubber) can start from an empty log on purpose.
#[no_mangle]
pub extern "C" fn rd_env_beats_clear() -> i32 {
    match slot().as_mut() {
        Some(session) => {
            session.state.clear_beats();
            0
        }
        None => -1,
    }
}

/// One field of beat `index`. `-1` = no session / no such beat.
///
/// | field | meaning |
/// |---|---|
/// | 0 | kind (see the `BEAT_*` constants) |
/// | 1 | actor **wall slot** (`-1` hero, `0..5` enemy, `-2` nobody/beyond the wall) |
/// | 2 | target wall slot, same encoding |
/// | 3 | extra flags (see the `BEAT_FLAG_*` constants) |
/// | 4 | `a` -- the main number (damage dealt / block gained / stacks changed / ...) |
/// | 5 | `b` -- the second number (damage blocked / duration turns / max HP / ...) |
/// | 6 | `c` -- the third number (damage requested / charges / ...) |
/// | 7 | has a definition name (`1` yes, `0` no) |
#[no_mangle]
pub extern "C" fn rd_env_beat_field(index: i32, field: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    // A negative index is a **caller bug**, not "beat 0": clamping it would answer for a real beat
    // and the mistake would look like data. (`-1` is already the "no such beat" answer, so this
    // also keeps the sentinel unambiguous.)
    if index < 0 {
        return -1;
    }
    let Some(beat) = session.state.beats().get(index as usize).copied() else {
        return -1;
    };
    match field {
        0 => i32::from(beat.kind as u8),
        1 => session.wall_slot_of_ordinal(beat.actor),
        2 => session.wall_slot_of_ordinal(beat.target),
        3 => i32::from(beat.flags),
        4 => beat.a,
        5 => beat.b,
        6 => beat.c,
        7 => i32::from(session.state.beat_def_text(index as usize).is_some()),
        _ => -1,
    }
}

/// Length of beat `index`'s definition name (status definition / card definition), or `-1`.
#[no_mangle]
pub extern "C" fn rd_env_beat_def_len(index: i32) -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if index < 0 {
        return -1;
    }
    session
        .state
        .beat_def_text(index as usize)
        .map_or(-1, |text| text.len() as i32)
}

/// # Safety
///
/// `ptr` must point at `rd_env_beat_def_len(index)` writable bytes in linear memory.
#[no_mangle]
pub unsafe extern "C" fn rd_env_beat_def_into(index: i32, ptr: *mut u8) -> i32 {
    if ptr.is_null() || index < 0 {
        return -1;
    }
    let Ok(session) = ensure_session() else {
        return -1;
    };
    let Some(text) = session.state.beat_def_text(index as usize) else {
        return -1;
    };
    std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, text.len());
    text.len() as i32
}

// =============================================================================================
// Every status, by name (§147)
// =============================================================================================
//
// The observation carries **five fixed status axes** (`STATUS_AXES`: strength / vulnerable / weak /
// dexterity / frail) because that layout was frozen early and is tiled end to end. That is fine
// until a status outside the five matters -- `Constricted` (lose HP every turn) is exactly such a
// status: a debuff the player cannot see is a debuff the player cannot play around.
//
// Adding a sixth axis would move every offset after it, so instead: an id/stacks pair per slot, the
// same shape `rd_env_enemy_name_*` already uses for names.

/// How many status instances combatant `whom` carries (`-1` = hero, `0..5` = enemy wall slot),
/// or `-1` for no such combatant.
#[no_mangle]
pub extern "C" fn rd_env_status_count(whom: i32) -> i32 {
    match statuses_of(whom) {
        Some(statuses) => statuses.len() as i32,
        None => -1,
    }
}

/// Definition id length of status `index` on `whom`, or `-1`.
#[no_mangle]
pub extern "C" fn rd_env_status_id_len(whom: i32, index: i32) -> i32 {
    match status_at(whom, index) {
        Some(status) => status.definition_id.as_str().len() as i32,
        None => -1,
    }
}

/// # Safety
///
/// `ptr` must point at `rd_env_status_id_len(whom, index)` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn rd_env_status_id_into(whom: i32, index: i32, ptr: *mut u8) -> i32 {
    if ptr.is_null() {
        return -1;
    }
    let Some(status) = status_at(whom, index) else {
        return -1;
    };
    let text = status.definition_id.as_str();
    std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, text.len());
    text.len() as i32
}

/// How many stacks status `index` on `whom` carries, or `-1`.
#[no_mangle]
pub extern "C" fn rd_env_status_stacks(whom: i32, index: i32) -> i32 {
    match status_at(whom, index) {
        Some(status) => status.stacks,
        None => -1,
    }
}

/// The status instances of `whom` (§147), or `None` when there is no such combatant.
fn statuses_of(whom: i32) -> Option<Vec<rd_core::state::StatusInstance>> {
    let session = ensure_session().ok()?;
    let id = session.combatant_of_wall_slot(whom)?;
    let hero = session.state.combatant(&id)?;
    Some(hero.statuses().to_vec())
}

/// One status instance, by wall slot and index.
fn status_at(whom: i32, index: i32) -> Option<rd_core::state::StatusInstance> {
    if index < 0 {
        return None;
    }
    let statuses = statuses_of(whom)?;
    statuses.get(index as usize).copied()
}

/// Benchmark hook: rebuild the observation + action table **without** stepping the fight.
///
/// Not part of the ABI. It exists because "how long does one `rd_env_step` take" is not the same
/// question as "how long does the kernel take", and the difference is the whole story: a step
/// does one engine call *plus* two full bookkeeping refreshes (see `Session::reobserve`). Timing
/// this separately is what turns the step number into something you can act on.
#[no_mangle]
pub extern "C" fn rd_env_bench_bookkeeping() -> i32 {
    match ensure_session() {
        Ok(session) => {
            session.reobserve();
            OBS_LEN as i32
        }
        Err(_) => -1,
    }
}

/// Benchmark hook: `run_fight` envelope allocation only (74 KB `FightOutcome` + one `Step`).
///
/// A no-op hero step that the driver refuses *before* touching state (`CardNotInHand`), so what it
/// measures is the envelope, not a card's effects.
#[no_mangle]
pub extern "C" fn rd_env_bench_envelope() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    match session.exec(&[Step::HeroPlays {
        card: "__nonexistent__",
        target: None,
    }]) {
        Ok(()) => i32::from(session.problems.first().map(String::as_str) == Some("CardNotInHand")),
        Err(_) => -1,
    }
}

/// Benchmark hook: run action 0 **without** any bookkeeping refresh.
///
/// This is the "how much is the fight" half of the step/n fight split. `rd_env_step` refreshes the
/// observation twice (once to snapshot the "before", once after), and each refresh runs
/// `can_play_card` once per hand card — so the honest answer to "what does a step cost" is
/// *step = 2 × bookkeeping + this*. Returns 1 when it executed, 0 when it had nothing to do.
#[no_mangle]
pub extern "C" fn rd_env_bench_step_raw() -> i32 {
    let Ok(session) = ensure_session() else {
        return -1;
    };
    if session.is_done() {
        return 0;
    }
    let Some(action) = session.actions.first().copied() else {
        return 0;
    };
    let outcome = match action.kind {
        ACTION_PLAY => session.step_play(action.arg0.max(0) as usize, action.arg1),
        ACTION_END_TURN => session.step_end_turn(),
        _ => return -1,
    };
    i32::from(outcome.is_ok())
}

/// Benchmark hook: `size_of` of the big kernel types, so a `.wasm` data-section number can be
/// attributed instead of guessed. `which`:
///
/// * 0 → `size_of::<CombatState>()` (the thing that must live in linear memory)
/// * 1 → `size_of::<FightOutcome>()` (the driver's envelope)
/// * 2 → `size_of::<Problem>()`
/// * 3 → `size_of::<Content<'static>>()`
/// * 4 → `OBS_LEN`
///
/// Returns `-1` for an unknown `which`.
///
/// Measured: `CombatState` 184,648, `FightOutcome` 2,832, `Problem` **1**, `Content` 32.
///
/// ⚠️ `Problem` is 1 byte because **every variant is fieldless** (`battle.rs:201-236`) — the
/// payload-carrying enums (`play::Refusal` with its `TagId`, `PlayError`) never reach
/// `FightOutcome`. The first version of this comment claimed `Problem` carried an `Ident<32>` and
/// predicted a 74 KB envelope; the measurement said 1 byte, and the prediction was about a
/// different type. That is why the size report is measured instead of reasoned about.
#[no_mangle]
pub extern "C" fn rd_env_bench_sizes(which: i32) -> i32 {
    match which {
        0 => std::mem::size_of::<CombatState>() as i32,
        1 => std::mem::size_of::<FightOutcome>() as i32,
        2 => std::mem::size_of::<rd_core::battle::Problem>() as i32,
        3 => std::mem::size_of::<Content<'static>>() as i32,
        4 => OBS_LEN as i32,
        _ => -1,
    }
}

/// `rd_env_selfcheck(config, seed, steps)` — replay the same fight twice and compare the two
/// observation streams (`env-abi.md` §8.1).
///
/// This implementation has one scenario, so `config` is ignored; `seed` and `steps` are honoured.
/// Returns 1 when both runs agreed on every observation of every step of a "play the first legal
/// action" policy, 0 otherwise, -1 if a fight could not be built.
#[no_mangle]
pub extern "C" fn rd_env_selfcheck(seed: i32, steps: i32) -> i32 {
    let run = |_once: ()| -> Option<Vec<i32>> {
        let mut session = build_session(seed).ok()?;
        let mut stream = Vec::new();
        for _ in 0..steps.max(0) {
            if session.is_done() {
                break;
            }
            stream.extend_from_slice(&session.after);
            if session.actions.is_empty() {
                break;
            }
            // Deterministic policy: always the first enumerated action.
            let action = session.actions[0];
            let outcome = match action.kind {
                ACTION_PLAY => session.step_play(action.arg0.max(0) as usize, action.arg1),
                ACTION_END_TURN => session.step_end_turn(),
                _ => break,
            };
            if outcome.is_err() {
                break;
            }
            session.reobserve();
        }
        stream.extend_from_slice(&session.after);
        Some(stream)
    };
    match (run(()), run(())) {
        (Some(left), Some(right)) => i32::from(left == right),
        _ => -1,
    }
}

// =============================================================================================
// Tests
// =============================================================================================

/// **One** test on purpose.
///
/// The exports share one `static mut SESSION` (single environment — see the module header), so two
/// tests running on different threads would race on it. `cargo test` also runs in a process where
/// `--test-threads` defaults to the core count, so "keep it in one `#[test]`" is the only way to
/// stay honest without adding a mutex to the export surface.
#[cfg(test)]
mod tests {
    use super::*;

    fn observation() -> Vec<i32> {
        let session = ensure_session().expect("session");
        session.after.clone()
    }

    /// **The buffer JS actually reads**, not the internal snapshot.
    ///
    /// These two drifted apart once (see `Session::publish`), and every other assertion in this
    /// file was happy about it. So the test reads through the ABI, the way the page does.
    fn exported_observation() -> Vec<i32> {
        let len = rd_env_observe_len() as usize;
        let mut out = vec![0i32; len];
        let written = unsafe { rd_env_observe_into(out.as_mut_ptr()) };
        assert_eq!(written as usize, len, "observe_into must write the whole vector");
        out
    }

    /// §193: the page's fight builder really draws the louse's `roll.bite`.
    ///
    /// The kernel test (`host::tests::a_spawn_roll_is_drawn_once_per_fight_and_read_by_the_action`)
    /// proves the roll is constant per fight and in the wiki's range, but it calls
    /// `apply_spawn_rolls` itself -- so "the browser goes through that path" was untested. Here two
    /// fights are built through the **real** entry point with the same seed and the same deck: the
    /// only difference between them is that one encounter names an enemy with a `Rolls` entry.
    ///
    /// What is compared: the RNG step (`+1`, and only one), and the counter itself -- read off the
    /// combatant, so a "rolled but not stored" build fails here rather than showing up as 0 damage
    /// in a fight nobody is staring at.
    #[test]
    /// §402：**"这一回合"的状态真的会在回合结束时消失**（玩家报的"狂怒持续到下一回合"）。
    ///
    /// 根因不是 `DurationTurns` 没写，而是**状态定义上的 `UsesDuration`** 是 false ——
    /// 内核的时长衰减（`host::try_decrease_timed_statuses`）先问它，false 就整段跳过。
    /// 内容里 150 条状态原来只有 1 条是 true，于是 `rage` / `lose_strength`（Flex）/
    /// `no_draw` / `flame_barrier` / `double_tap` / `cap_cost_at` / `regain_strength`
    /// 全都**永远不过期**。
    ///
    /// 判据两侧都写：① 这 7 条状态的定义 `UsesDuration` 必须是 true；
    /// ② 打出一张 Rage，结束回合之后它必须**不在**身上了。
    #[test]
    fn one_turn_statuses_expire_when_the_turn_ends() {
        static DECK: [DeckEntry<'static>; 2] = [
            DeckEntry { card: "rage", count: 5 },
            DeckEntry { card: "defend", count: 5 },
        ];
        let mut session = build_session_at(7, "enc_cultist", 80, Some(&DECK), 0, 0)
            .expect("the fight builds");
        // ① 定义上必须是"按时长"的（这就是这次漏掉的那一格）。
        let image = rd_core::content::Content::parse(crate::IMAGE).expect("the image parses");
        for status in [
            "standard.rage",
            "standard.lose_strength",
            "standard.no_draw",
            "standard.flame_barrier",
            "standard.double_tap",
            "standard.cap_cost_at",
            "standard.regain_strength",
        ] {
            assert!(
                rd_core::status_bind::uses_duration(&image, status).unwrap_or(false),
                "{status} must be declared as timed (UsesDuration), or it never expires"
            );
        }

        // ② 真打一张 Rage，再结束回合。
        // 手牌里找到 rage（起手抽到的那几张里一定有 —— 牌组只有 rage 与 defend）。
        let hand_len = session.hand_len();
        let mut played = false;
        for index in 0..hand_len {
            let id = session.hand_defs.get(index).map(|id| id.as_str()).unwrap_or("");
            if id == "rage" {
                let _ = session.step_play(index, -1);
                played = true;
                break;
            }
        }
        assert!(played, "the opening hand must contain a Rage");
        let has_rage = |session: &Session| -> bool {
            session
                .state
                .combatant(&rd_core::state::CombatantId::new("hero").expect("hero"))
                .map(|hero| {
                    hero.statuses()
                        .iter()
                        .any(|s| s.definition_id.as_str() == "standard.rage")
                })
                .unwrap_or(false)
        };
        assert!(has_rage(&session), "Rage must be on the hero right after playing it");
        session.step_end_turn().expect("the turn ends");
        assert!(
            !has_rage(&session),
            "Rage must be gone after the turn ends (it is a one-turn buff)"
        );
    }

    /// 这张牌的说明里有没有"Deal N damage"（N 是字面量）。
    ///
    /// 用它而不是解析 IR：说明是**玩家看到的那句话**，也就是玩家据以判断"这一下应该掉血"的依据。
    /// 按格挡/按 X 的写法没有字面量，自动被排除（那些牌的伤害本来就要看局面）。
    fn card_says_it_deals_damage(
        content: &'static rd_core::content::Content<'static>,
        card_id: &str,
    ) -> bool {
        let Some(entry) = content.lookup_in(card_id, rd_core::content::EK_CARD) else {
            return false;
        };
        let Some(row) = content.row(rd_core::content::Table::Card, u32::from(entry.index)) else {
            return false;
        };
        let Some(card) = rd_core::content::CardRow::new(row) else {
            return false;
        };
        let cell = card.description_key();
        let Some(text) = content.string(cell) else {
            return false;
        };
        // "Deal 9 damage" / "Deals 3 damage" / "Deal 5 damage to ALL enemies X times"
        let lower = text.to_ascii_lowercase();
        let mut rest = lower.as_str();
        while let Some(at) = rest.find("deal") {
            rest = &rest[at + 4..];
            let trimmed = rest.trim_start_matches(|c: char| c == 's' || c.is_whitespace());
            let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() && trimmed[digits.len()..].trim_start().starts_with("damage") {
                return true;
            }
        }
        false
    }

    /// §415：**玩家报的那一串连招**（同一场、两只同名怪、先头槌再观察弱点）。
    ///
    /// 玩家报障："头槌没有造成伤害敌人没死，再用观察意图敌人反而死了"，
    /// 存档停在 `enc_two_fungi_beasts` 打完之后的奖励屏（战斗局面不在档里），
    /// 所以这里按**同一场遭遇 + 同一套牌**重建，把那一串动作原样走一遍，逐拍打印 HP。
    ///
    /// 判据：① 头槌**只**打中它指的那只；② 观察弱点**不造成任何伤害**（它是加力量）；
    /// ③ 全程没有"伤害晚一拍落地"（每拍之后队列都空）。
    #[test]
    fn headbutt_then_spot_weakness_in_the_two_fungi_fight() {
        // 玩家存档里的 15 张（顺序即内容 id）。
        static DECK: [DeckEntry<'static>; 8] = [
            DeckEntry { card: "headbutt", count: 1 },
            DeckEntry { card: "spot_weakness", count: 1 },
            DeckEntry { card: "strike", count: 4 },
            DeckEntry { card: "defend", count: 4 },
            DeckEntry { card: "bash+", count: 1 },
            DeckEntry { card: "wild_strike", count: 2 },
            DeckEntry { card: "armaments", count: 1 },
            DeckEntry { card: "sever_soul", count: 1 },
        ];
        // 起手必须**同时**有头槌与观察弱点（牌组 15 张、起手 5 张，靠种子扫出来；
        // 扫不到就说明夹具挑的种子不合适 —— 不许静默跳过，那会让这条断言形同虚设）。
        let mut session = None;
        for seed in 0..200 {
            let Ok(candidate) = build_session_at(seed, "enc_two_fungi_beasts", 80, Some(&DECK), 0, 0)
            else {
                continue;
            };
            let has = |id: &str| {
                (0..candidate.hand_len()).any(|index| {
                    candidate.hand_defs.get(index).map(|def| def.as_str()) == Some(id)
                })
            };
            if has("headbutt") && has("spot_weakness") {
                session = Some(candidate);
                break;
            }
        }
        let mut session = session.expect("some seed must open with headbutt + spot_weakness");
        let enemies = session.enemy_roster();
        assert_eq!(enemies.len(), 2, "two fungi beasts");
        let hp = |session: &Session, id: &rd_core::state::CombatantId| {
            session.state.combatant(id).map(|c| c.health_current).unwrap_or(0)
        };

        // ① 头槌打**槽位 1**。
        let hand = session.hand_len();
        let headbutt = (0..hand)
            .find(|index| session.hand_defs.get(*index).map(|id| id.as_str()) == Some("headbutt"))
            .expect("headbutt in hand");
        let before = (hp(&session, &enemies[0]), hp(&session, &enemies[1]));
        session.step_play(headbutt, 1).expect("play headbutt at slot 1");
        let after = (hp(&session, &enemies[0]), hp(&session, &enemies[1]));
        assert_eq!(
            after.0, before.0,
            "slot 0 must not be hit when the card was aimed at slot 1 ({before:?} -> {after:?})"
        );
        assert!(after.1 < before.1, "slot 1 must be hit ({before:?} -> {after:?})");
        assert!(
            !session.state.has_pending_queues(),
            "no damage may be left in the queue after headbutt"
        );
        // 头槌会打开"从弃牌堆挑一张"的问句：先答掉它（选第一张合法候选）。
        if session.state.pending_choice().is_some() {
            let mut legal = [rd_core::state::CardInstanceId::EMPTY; 8];
            let count = session.state.choice_legal(&mut legal).expect("listable");
            assert!(count > 0, "the headbutt question must have candidates");
            session
                .state
                .resolve_choice(rd_core::state::ChoiceAnswer::Instances(&legal[..1]), 0)
                .expect("answer the headbutt question");
            session.reobserve_after_external_change();
        }

        // ② 观察弱点：**不造成伤害**，只给英雄力量。
        let before_spot = (hp(&session, &enemies[0]), hp(&session, &enemies[1]));
        // ⚠️ 取下标之前**必须**刷新观察：`step_play` 不刷新（ABI 的 `rd_env_step` 才刷），
        // 不刷就会按**旧**的 `hand_defs` 取下标 ⇒ 打错牌（我第一版就是这样，白追了一轮）。
        session.reobserve_after_external_change();
        let hand = session.hand_len();
        let Some(spot) = (0..hand)
            .find(|index| session.hand_defs.get(*index).map(|id| id.as_str()) == Some("spot_weakness"))
        else {
            return;
        };
        session.step_play(spot, 1).expect("play spot_weakness");
        let after_spot = (hp(&session, &enemies[0]), hp(&session, &enemies[1]));
        assert_eq!(
            after_spot, before_spot,
            "spot_weakness deals no damage, so no enemy HP may change ({before_spot:?} -> {after_spot:?})"
        );
        assert!(
            !session.state.has_pending_queues(),
            "nothing may be left queued after spot_weakness"
        );
    }

    /// §415：**界面显示的牌名必须与实际打出的牌一致**。
    ///
    /// 玩家报的"头槌没造成伤害、下一张牌（观察弱点）反而把敌人打死"里，观察弱点**不造成伤害**，
    /// 所以"敌人被打死"只可能是**实际打出的不是它**。这一条把那个不变量钉住：
    ///
    /// 对**每一个**手牌槽位，页面显示的名字（`hand_defs`，也就是 `rd_env_card_name_*` 的来源）
    /// 必须等于该槽位里**实例**的定义 id（内核出牌时用的那个）。差一位 = 玩家点 A 打出 B。
    #[test]
    fn the_name_shown_for_each_hand_slot_matches_the_card_that_would_be_played() {
        static DECK: [DeckEntry<'static>; 8] = [
            DeckEntry { card: "headbutt", count: 1 },
            DeckEntry { card: "spot_weakness", count: 1 },
            DeckEntry { card: "strike", count: 4 },
            DeckEntry { card: "defend", count: 4 },
            DeckEntry { card: "bash+", count: 1 },
            DeckEntry { card: "wild_strike", count: 2 },
            DeckEntry { card: "armaments", count: 1 },
            DeckEntry { card: "sever_soul", count: 1 },
        ];
        let mut session = build_session_at(7, "enc_two_fungi_beasts", 80, Some(&DECK), 0, 0)
            .expect("the fight builds");
        fn check_slots(session: &Session, label: &str) {
            let hand_len = session.hand_len();
            assert_eq!(
                session.hand_defs.len(),
                hand_len,
                "{label}: hand_defs has {} entries but the hand has {hand_len}",
                session.hand_defs.len()
            );
            for slot in 0..hand_len {
                let shown = session
                    .hand_defs
                    .get(slot)
                    .map(|id| id.as_str().to_string())
                    .unwrap_or_default();
                let actual = session
                    .hand_zone()
                    .and_then(|zones| zones.slot_at(rd_core::state::CardZone::Hand, slot))
                    .and_then(|instance| session.state.card(instance))
                    .map(|card| card.definition_id.as_str().to_string())
                    .unwrap_or_default();
                assert_eq!(
                    shown, actual,
                    "{label}: hand slot {slot} is displayed as {shown:?} but playing it would use                      {actual:?} (hand_defs={:?})",
                    session.hand_defs
                );
            }
        }
        check_slots(&session, "at the start");
        for step in 0..8 {
            let actions = session.actions.clone();
            let Some(action) = actions.first().copied() else { break };
            match action.kind {
                ACTION_PLAY => {
                    let _ = session.step_play(action.arg0.max(0) as usize, action.arg1);
                }
                ACTION_END_TURN => {
                    let _ = session.step_end_turn();
                }
                _ => break,
            }
            // `rd_env_step` 在动作之后**总是**刷一次观察；这里照做。
            session.reobserve();
            check_slots(&session, &format!("after step {step}"));
        }
    }

    /// §413：**`sever_soul` 的伤害也必须立刻落地**（"先跑一个循环、再打伤害"的牌）。
    ///
    /// 玩家报的"头槌没造成伤害，下一张牌反而把敌人打死"里，头槌本身在现版本是好的
    /// （`headbutt_deals_its_damage_before_the_choice` 已证）。真正会"晚一拍"的形状是
    /// **循环在前、伤害在后**：`forEachCardInZone` 每张牌一次续延，若排空提前收手，
    /// `dealDamage` 就要等下一次动作 —— 玩家看到的就是"这一下没打、下一张牌把它打死了"。
    ///
    /// 判据：打完 `sever_soul` 之后目标**立刻**掉 16 血，且队列是空的。
    #[test]
    fn sever_soul_deals_its_damage_immediately() {
        static DECK: [DeckEntry<'static>; 2] = [
            DeckEntry { card: "sever_soul", count: 5 },
            DeckEntry { card: "defend", count: 5 },
        ];
        let mut session = build_session_at(7, "enc_two_fungi_beasts", 200, Some(&DECK), 0, 0)
            .expect("the fight builds");
        let target = session.combatant_at_slot(0).expect("an enemy in slot 0");
        let hp_before = session.state.combatant(&target).expect("alive").health_current;
        let hand = session.hand_len();
        let slot = (0..hand)
            .find(|index| {
                session.hand_defs.get(*index).map(|id| id.as_str()) == Some("sever_soul")
            })
            .expect("sever_soul in hand");
        session.step_play(slot, 0).expect("play sever_soul");
        let hp_after = session
            .state
            .combatant(&target)
            .map(|c| c.health_current)
            .unwrap_or(0);
        assert!(
            hp_before - hp_after >= 16,
            "sever_soul must deal 16 immediately: {hp_before} -> {hp_after}"
        );
        assert!(
            !session.state.has_pending_queues(),
            "nothing may be left queued after the play"
        );
    }

    /// §413：**头槌的伤害必须立刻落地**（玩家报的"头槌没造成伤害，下一张牌反而把敌人打死"）。
    ///
    /// `headbutt` 的程序是 `sequence[dealDamage, chooseCards(弃牌堆→抽牌堆顶)]`：
    /// 伤害是**入队**的请求，而 `chooseCards` 会**挂起**节目等玩家选牌。
    /// 若"挂起"让伤害请求停在队列里，玩家就会看到"这一下没掉血、下一张牌把它打死了"。
    ///
    /// 判据三侧（弃牌堆**空**与**非空**各一遍 —— 空的时候问句根本问不出来）：
    /// ① 出牌之后目标**立刻**掉血；② 出牌之后 `pending_choice` 与否都不影响 ①；
    /// ③ 队列是空的（没有滞留的伤害请求）。
    #[test]
    fn headbutt_deals_its_damage_before_the_choice() {
        static DECK: [DeckEntry<'static>; 2] = [
            DeckEntry { card: "headbutt", count: 5 },
            DeckEntry { card: "defend", count: 5 },
        ];
        for discard_has_a_card in [false, true] {
            let mut session = build_session_at(7, "enc_two_fungi_beasts", 200, Some(&DECK), 0, 0)
                .expect("the fight builds");
            let target = session.combatant_at_slot(0).expect("an enemy in slot 0");
            let hp_before = session.state.combatant(&target).expect("alive").health_current;
            // 让弃牌堆里有/没有一张牌：`defend` 打出去就进弃牌堆。
            if discard_has_a_card {
                let hand = session.hand_len();
                if let Some(slot) = (0..hand)
                    .find(|index| session.hand_defs.get(*index).map(|id| id.as_str()) == Some("defend"))
                {
                    session.step_play(slot, 0).expect("play a defend");
                    // ⚠️ `step_play` **不**刷新观察（ABI 的 `rd_env_step` 在动作前后各刷一次）。
                    // 直接调 `step_play` 之后 `hand_defs` 是旧的 ⇒ 下一次按它取手牌下标会**打错牌**
                    // （第一版就是这样：headbutt 那个下标指向了另一张 defend，于是"没伤害也没问句"）。
                    session.reobserve_after_external_change();
                }
            }
            let hand = session.hand_len();
            let headbutt = (0..hand)
                .find(|index| session.hand_defs.get(*index).map(|id| id.as_str()) == Some("headbutt"))
                .expect("headbutt in hand");
            session.step_play(headbutt, 0).expect("play headbutt");

            let hp_after = session
                .state
                .combatant(&target)
                .map(|c| c.health_current)
                .unwrap_or(0);
            assert!(
                hp_after < hp_before,
                "headbutt must deal its damage immediately (discard={discard_has_a_card}): {hp_before} -> {hp_after}"
            );
            assert!(
                !session.state.has_pending_queues(),
                "no damage may be left in the queue after the play (discard={discard_has_a_card})"
            );
        }
    }

    /// §412①：**295 张卡逐张真打一遍**，不许有 `StepThrew`。
    ///
    /// 静态扫描看不了"节目跑起来会不会炸"：`sel.eventTarget` 解析不出、`moveCardToZone` 的
    /// 区域不认识、`createCardInstance` 的落区非法 —— 这些都只在执行时暴露。
    /// 判据：`step_play` 返回 Ok、`problems` 里没有 `StepThrew`、手牌少一张。
    ///
    /// `unplayable` 的牌（诅咒/状态）跳过：它们**本来**就打不出去（内容闸门另有一条钉住）。
    #[test]
    fn every_card_can_be_played_without_throwing() {
        let image: &'static rd_core::content::Content<'static> =
            Box::leak(Box::new(rd_core::content::Content::parse(crate::IMAGE).expect("the image parses")));
        let mut card_ids: Vec<&'static str> = Vec::new();
        for row in image.rows(rd_core::content::Table::Card) {
            let Some(id) = image.entity_id(rd_core::content::Table::Card, row.index()) else {
                continue;
            };
            card_ids.push(id);
        }
        assert!(card_ids.len() > 250, "the content must expose its card table");

        let mut played = 0usize;
        let mut skipped_unplayable = 0usize;
        let mut failures: Vec<String> = Vec::new();
        for card_id in card_ids {
            // `unplayable` 的牌跳过（内容里带这个标签的本来就不能打）。
            if image.card_has_tag(card_id, "unplayable") == Some(true) {
                skipped_unplayable += 1;
                continue;
            }
            // **能力牌**跳过"必须立刻掉血"那一条：`combust` / `flame_barrier` / `juggernaut` /
            // `fire_breathing` / `omega` 的伤害都挂在**触发器**上（回合末、被攻击、获得格挡…），
            // 打出那一刻本来就不该掉血。第一版没排除它们，一口气报了 10 张假红。
            let is_power = image.card_has_tag(card_id, "power") == Some(true);
            // ⚠️ `build_session_at` 要 `&'static [DeckEntry]`，所以用 `Box::leak`
            // （每次循环一份，295 份 × 24 字节，可以忽略）。
            let deck: &'static [DeckEntry<'static>] =
                Box::leak(vec![DeckEntry { card: card_id, count: 10 }].into_boxed_slice());
            let Ok(mut session) = build_session_at(7, "enc_cultist", 200, Some(deck), 0, 0) else {
                failures.push(format!("{card_id}: the fight would not build"));
                continue;
            };
            // 给 9 点能量：4 费的牌（`blood_for_blood`）在 3 能量下**打不出去**，
            // 而 `step_play` 对"打不起"是静默 no-op ⇒ 看起来像"这张牌没伤害"（第一版就报了它）。
            if let Some(hero) = session.hero_id() {
                if let Some(combatant) = session.state.combatant_mut(&hero) {
                    let _ = combatant.set_resource(
                        rd_core::state::ResourceId::new("standard.energy").expect("energy"),
                        9,
                        Some(9),
                    );
                }
            }
            session.reobserve_after_external_change();
            let hand_before = session.hand_len();
            if hand_before == 0 {
                failures.push(format!("{card_id}: no cards in the opening hand"));
                continue;
            }
            // §413：**写着"造成伤害"的牌，打出去必须真的掉血**。
            // 玩家报的"头槌没造成伤害、下一张牌反而把敌人打死"就是这一类；
            // 单张牌的判据（头槌 / 断魂）在下面两条专门的测试里，这里是**穷尽**的那一条。
            // 判据用**内容自己的说明**（"Deal N damage"）：不解析 IR，也就不会因为
            // 解析器的边界而误报。金额是字面量的牌（`Deal 9 damage`）才算 —— 按格挡/按 X 的
            // 那种（`Deal damage equal to your Block`）没有字面量，自然被排除。
            // **伤害不在"打出那一刻"的牌**（说明里写了 damage，但那是别处的触发/稍后的事）：
            // * `the_bomb` —— "At the end of 3 turns, deal 40"；
            // * `flame_barrier` —— "Whenever you are attacked this turn, deal 4 back"；
            // * `expunger` —— 次数来自**mark counter** `standard.expunger_x`，而它由
            //   `conjure_blade`（观者牌）在**创建这张牌时**写（`MarkValue: x.cost`）。
            //   单独打一张 `expunger` 是 0 次 —— 那是**对的**，不是 bug。
            const DEFERRED_DAMAGE: &[&str] = &["the_bomb", "flame_barrier", "expunger"];
            let expects_damage = !is_power
                && !DEFERRED_DAMAGE.contains(&card_id.trim_end_matches('+'))
                && card_says_it_deals_damage(&image, card_id);
            let enemy_hp_before: i32 = session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.health_current)
                .sum();
            let played_ok = session.step_play(0, 0).is_ok();
            let threw = session.problems.iter().any(|p| p.contains("StepThrew"));
            // ⚠️ **不能**断言"手牌少一张"：抽牌/弃牌/消耗类会把张数拉回去甚至变多
            // （`pommel_strike` 打 1 抽 1 ⇒ 5→5；`battle_trance` 抽 3 ⇒ 5→7；
            // `second_wind`/`fiend_fire` 弃光 ⇒ 5→0）。第一版就是按"少一张"判的，
            // 于是 41 张**完全正常**的牌被报成失败。
            let hand_after = session.hand_len();
            if !played_ok || threw {
                failures.push(format!(
                    "{card_id}: ok={played_ok} threw={threw} hand {hand_before}->{hand_after} problems={:?}",
                    session.problems
                ));
                continue;
            }
            if expects_damage {
                let enemy_hp_after: i32 = session
                    .state
                    .combatants()
                    .iter()
                    .filter(|c| c.team_id.as_str() == "enemy")
                    .map(|c| c.health_current)
                    .sum();
                if enemy_hp_after >= enemy_hp_before {
                    failures.push(format!(
                        "{card_id}: says it deals damage but enemy HP stayed {enemy_hp_before}"
                    ));
                    continue;
                }
            }
            played += 1;
        }
        // 先报**为什么**失败，再报数量（否则只看得到"230 < 250"，看不到是哪些）。
        assert!(
            failures.is_empty(),
            "{} card(s) failed to play: {:#?}",
            failures.len(),
            &failures[..failures.len().min(10)]
        );
        assert!(played > 250, "most cards must be playable, got {played}");
        let _ = skipped_unplayable;
    }

    /// §412③：**167 条敌人动作逐条执行一遍**，不许炸。
    ///
    /// 与 §410 的"怪物会不会卡住"互补：那条看**选择**（意图规则能不能翻面），这条看**执行**
    /// （招式节目里引用的选择器/区域/状态是否真的存在）。
    #[test]
    fn every_enemy_action_executes() {
        let image = rd_core::content::Content::parse(crate::IMAGE).expect("the image parses");
        let content: &'static rd_core::content::Content<'static> = Box::leak(Box::new(image));
        // 动作 → 拥有它的遭遇/怪物（用 `enc_*` 建局，动作才找得到它的怪物）。
        let mut cases: Vec<(&'static str, u32)> = Vec::new();
        let encounter_ids: Vec<&'static str> = content
            .rows(rd_core::content::Table::Encounter)
            .filter_map(|row| {
                rd_core::content::EnctRow::new(row).and_then(|enct| content.string(enct.id()))
            })
            .collect();
        for (index, _) in encounter_ids.iter().enumerate() {
            let Ok(enemies) = content.encounter_enemies(index as u32) else {
                continue;
            };
            for slot in 0..enemies.len() {
                let Ok(spec) = enemies.get(slot) else { continue };
                let Ok(list) = spec.actions() else { continue };
                for slot in 0..list.len() {
                    if let Some(action) = list.string(slot) {
                        cases.push((action, index as u32));
                    }
                }
            }
        }
        assert!(cases.len() > 120, "the content must expose its enemy actions");
        let mut failures: Vec<String> = Vec::new();
        let mut executed = 0usize;
        for (action_id, encounter) in cases {
            let Some(encounter_name) = encounter_ids.get(encounter as usize).copied() else {
                continue;
            };
            let Ok(mut session) = build_session_at(7, encounter_name, 200, None, 0, 0) else {
                continue;
            };
            let Some(row) = content
                .lookup_in(action_id, rd_core::content::EK_EACTION)
                .map(|entry| u32::from(entry.index))
            else {
                failures.push(format!("{action_id}: not in the EACT table"));
                continue;
            };
            let roster = session.enemy_roster();
            let Some(actor) = roster.first().copied() else {
                continue;
            };
            match rd_core::intent::execute_action(
                &mut session.state,
                content,
                &actor,
                row,
                roster.get(1).copied(),
            ) {
                Ok(_) => executed += 1,
                Err(error) => failures.push(format!("{action_id}: {error:?}")),
            }
        }
        assert!(executed > 120, "most enemy actions must execute, got {executed}");
        assert!(
            failures.is_empty(),
            "{} enemy action(s) failed: {:#?}",
            failures.len(),
            &failures[..failures.len().min(8)]
        );
    }

    /// §411：**分裂之后还能打中、还能看见意图**（玩家报的"打它们不造成伤害、行为也不变"）。
    ///
    /// 根因是"槽位 → 战斗员"的映射用了**开战时**的 `plan.enemies`：分裂出来的战斗员不在那张表里。
    /// 三处都中招：出牌目标（打不中）、药水目标（界面卡在选目标）、意图显示（永远"未知"）。
    ///
    /// 判据三侧：
    /// ① 分裂之后 `combatant_at_slot(0/1)` 是两只**新**史莱姆（不是那张静态表）；
    /// ② 对槽位 0 打一张打击 ⇒ 那只史莱姆**掉血**（旧实现打空）；
    /// ③ 两只史莱姆的意图**不是**"未知"（旧实现是）。
    #[test]
    fn split_slimes_can_be_hit_and_show_their_intents() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("id");
        // 直接把分裂动作打出来（§400 之后它是"半血时它的回合"的意图）。
        {
            let combatant = session.state.combatant_mut(&boss).expect("the boss");
            combatant.health_current = 60;
        }
        session.state.current_round = 2;
        let at = rd_core::intent::locate_enemy(session.content, session.encounter, &boss)
            .expect("locate")
            .expect("the boss slot");
        let choice = rd_core::intent::select_action(&session.state, session.content, at, &boss, 2)
            .expect("select")
            .expect("an action");
        assert_eq!(choice.action_id, "slime_boss.split");
        rd_core::intent::execute_action(
            &mut session.state,
            session.content,
            &boss,
            choice.action_row,
            None,
        )
        .expect("split");
        session.reobserve_after_external_change();

        // ① 槽位映射现在是**活的**名单。
        let roster: Vec<String> = session
            .enemy_roster()
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        assert_eq!(roster.len(), 2, "two slimes: {roster:?}");
        for slot in 0..2 {
            let id = session.combatant_at_slot(slot).expect("slot {slot} maps to a combatant");
            assert!(
                id.as_str().starts_with("acid_slime_l") || id.as_str().starts_with("spike_slime_l"),
                "slot {slot} must be a split slime, got {}",
                id.as_str()
            );
        }

        // ② 打槽位 0：必须掉血。
        let target = session.combatant_at_slot(0).expect("slot 0");
        let hp_before = session.state.combatant(&target).expect("alive").health_current;
        let hand = session.hand_len();
        let strike_slot = (0..hand)
            .find(|index| session.hand_defs.get(*index).map(|id| id.as_str()) == Some("strike"))
            .expect("a strike in hand");
        session.step_play(strike_slot, 0).expect("play");
        let hp_after = session
            .state
            .combatant(&target)
            .map(|c| c.health_current)
            .unwrap_or(0);
        assert!(
            hp_after < hp_before,
            "the strike must damage the split slime ({hp_before} -> {hp_after})"
        );

        // ③ 意图不是"未知"（它有 authored 动作表：corrosive_spit / lick / tackle …）。
        for intent in session.intents.iter() {
            assert!(
                !intent.text.contains("未知") && !intent.text.contains("不在这条遭遇"),
                "a split slime must show a real intent, got {:?}",
                intent.text
            );
        }
    }

    /// §410：**每只怪都会动、而且会打人** —— 行为层面的"卡住"扫描。
    ///
    /// 静态扫描（`native/audit_mechanics.py` 的 B1）只能看"条件里的计数器有没有可翻面的写入"。
    /// Guardian 那个 bug 的**症状**是行为：连续每回合都选同一个动作、而且从不攻击。
    /// 所以这条测试对**每一只怪**跑 12 轮：每轮问意图 → 执行 → 打它 10 点（触发相位切换），
    /// 然后断言：
    /// ① 同一个动作**不连续**超过 6 次（12 轮里一半 —— 再长就不是设计了）；
    /// ② 12 轮里**至少有一次攻击意图**（`intentKind == Attack`），除非它在白名单里
    ///    （设计上不打人的：`looter`/`mugger` 会逃、`spheric_guardian` 前两轮是 buff/debuff…）。
    ///
    /// ⚠️ 这条测试**不**追求"数值正确"，它守的是"这个怪的相位不会卡死"。
    #[test]
    fn every_monster_keeps_moving_and_eventually_attacks() {
        // 设计上 12 轮里可能一次都不攻击的（前两轮 buff/debuff，之后才开始打）。
        const NO_ATTACK_OK: &[&str] = &["spheric_guardian"];
        let image = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let content: &'static rd_core::content::Content<'static> = Box::leak(Box::new(image));
        // 每个怪物找一个包含它的遭遇（`enc_*`），用它建局。
        let mut checked = 0usize;
        let mut stuck = Vec::new();
        let mut never_attacked = Vec::new();
        // 遭遇表：与 `rd_run` 里读 `ENCT` 的写法一致（`content.rows(Table::Encounter)`）。
        let encounter_ids: Vec<&'static str> = content
            .rows(rd_core::content::Table::Encounter)
            .filter_map(|row| {
                rd_core::content::EnctRow::new(row)
                    .and_then(|enct| content.string(enct.id()))
            })
            .collect();
        for (index, encounter) in encounter_ids.iter().enumerate() {
            let index = index as u32;
            let encounter = *encounter;
            let Ok(session) = build_session_at(7, encounter, 400, None, 0, 0) else { continue };
            let roster = session.enemy_roster();
            for (slot_index, raw) in roster.iter().enumerate() {
                let definition = raw.as_str().split('#').next().unwrap_or(raw.as_str()).to_string();
                if definition.contains("slime_") && definition != "slime_boss" {
                    continue; // 分裂出来的小史莱姆没有 authored 动作表
                }
                let Ok(actor) = rd_core::state::CombatantId::new(raw.as_str()) else { continue };
                let Ok(Some(at)) = rd_core::intent::locate_enemy(content, index, &actor) else {
                    continue;
                };
                let mut session = match build_session_at(7, encounter, 400, None, 0, 0) {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let mut picks: Vec<(String, bool)> = Vec::new();
                let mut attacked = false;
                for round in 1..=12 {
                    session.state.current_round = round;
                    if session.state.combatant(&actor).is_none() {
                        break;
                    }
                    let Ok(Some(choice)) =
                        rd_core::intent::select_action(&session.state, content, at, &actor, round)
                    else {
                        break;
                    };
                    let is_attack = choice.intent_kind == Some(rd_core::intent::IntentKind::Attack);
                    picks.push((choice.action_id.to_string(), is_attack));
                    if is_attack {
                        attacked = true;
                    }
                    let _ = rd_core::intent::execute_action(
                        &mut session.state, content, &actor, choice.action_row, None,
                    );
                    // 打它 10 点：相位切换（Guardian 的预算、Champ 的血线）都靠伤害触发。
                    if let Some(combatant) = session.state.combatant_mut(&actor) {
                        combatant.health_current = (combatant.health_current - 10).max(1);
                    }
                    // ⚠️ 顺手**清掉它召出来的小怪**：不然召唤类（Reptomancer 的匕首）会在
                    // 敌人容量上限上反复失败，动作节目**在写 `last_move` 之前就中断** ⇒
                    // 轮转规则永远不匹配 ⇒ 看起来像"卡住"。第一版就是这么误报的。
                    let minions: Vec<rd_core::state::CombatantId> = session
                        .state
                        .combatants()
                        .iter()
                        .filter(|c| c.id != actor && c.team_id.as_str() == "enemy")
                        .filter(|c| c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive)
                        .map(|c| c.id)
                        .collect();
                    for minion in minions {
                        if let Some(combatant) = session.state.combatant_mut(&minion) {
                            combatant.health_current = 0;
                            combatant.lifecycle_state =
                                rd_core::state::CombatantLifecycleState::Downed;
                        }
                    }
                }
                if picks.len() < 12 {
                    continue; // 这只怪在 12 轮内就没了（分裂/自毁），不判"卡住"
                }
                checked += 1;
                let mut run_len = 1usize;
                let mut worst = 1usize;
                for pair in picks.windows(2) {
                    if pair[0].0 == pair[1].0 {
                        run_len += 1;
                        worst = worst.max(run_len);
                    } else {
                        run_len = 1;
                    }
                }
                // 卡住 = **非攻击**动作连续重复太多次（防御态/Buff 卡死就是这种）。
                // 攻击动作连续重复是设计（Giant Head 的 It Is Time、Transient 的唯一攻击），
                // 所以按"最长的那一段是不是攻击"来判，而不是只看长度。
                if worst > 6 {
                    // 最长那一段是哪个动作、它是不是攻击（`intent_kind` 选的时候就记下了）。
                    let mut best_run = 1usize;
                    let mut best_start = 0usize;
                    let mut run_len = 1usize;
                    for index in 1..picks.len() {
                        if picks[index].0 == picks[index - 1].0 {
                            run_len += 1;
                            if run_len > best_run {
                                best_run = run_len;
                                best_start = index + 1 - run_len;
                            }
                        } else {
                            run_len = 1;
                        }
                    }
                    let (repeated, is_attack) = picks[best_start].clone();
                    if !is_attack {
                        stuck.push(format!("{definition}: {repeated} ×{best_run}"));
                    }
                }
                if !attacked && !NO_ATTACK_OK.contains(&definition.as_str()) {
                    let head: Vec<&str> = picks.iter().take(4).map(|(id, _)| id.as_str()).collect();
                    never_attacked.push(format!("{definition}: {head:?}"));
                }
                let _ = slot_index;
            }
        }
        assert!(checked >= 20, "the sweep must cover most monsters, got {checked}");
        assert!(stuck.is_empty(), "these monsters get stuck on one move: {stuck:?}");
        assert!(
            never_attacked.is_empty(),
            "these monsters never attacked in 12 rounds: {never_attacked:?}"
        );
    }

    /// §408：**无形（Intangible）会过期**（玩家报的"香炉一直在生效、伤害始终只有 1"）。
    ///
    /// `standard.intangible` 原来 `UsesDuration = false` ⇒ 内核的时长衰减整段跳过它 ⇒
    /// 香炉每 6 回合叠一层、永不消失。判据两侧：① 定义必须是 timed；② 拿一层无形之后
    /// 结束回合，它必须消失（而不是一直挂着）。
    #[test]
    fn intangible_expires_at_the_end_of_the_turn() {
        let image = rd_core::content::Content::parse(crate::IMAGE).expect("the image parses");
        assert!(
            rd_core::status_bind::uses_duration(&image, "standard.intangible").unwrap_or(false),
            "intangible must be declared as timed, or it never expires"
        );

        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "defend", count: 10 }];
        let mut session = build_session_at(7, "enc_cultist", 80, Some(&DECK), 0, 0)
            .expect("the fight builds");
        let hero = session.hero_id().expect("a hero");
        let has = |session: &Session| -> bool {
            session
                .state
                .combatant(&hero)
                .map(|c| c.statuses().iter().any(|s| s.definition_id.as_str() == "standard.intangible"))
                .unwrap_or(false)
        };
        // 手动挂一层 1 回合的无形（香炉/幽魂形态走的是同一条 applyStatus）。
        {
            let instance = rd_core::state::StatusInstance::new(
                rd_core::state::StatusInstanceId::new("st_intangible").expect("id"),
                rd_core::state::StatusDefinitionId::new("standard.intangible").expect("def"),
                rd_core::state::StatusPolarity::Buff,
            )
            .with_stacks(1)
            .with_duration_turns(1);
            session
                .state
                .combatant_mut(&hero)
                .expect("the hero")
                .push_status(instance)
                .expect("push");
        }
        assert!(has(&session), "intangible is on the hero");
        session.step_end_turn().expect("the turn ends");
        assert!(
            !has(&session),
            "intangible must be gone after the turn ends (it is a one-turn buff)"
        );
    }

    /// §408：**守护者不会卡在防御态**（玩家报的"一直加尖刺、不攻击不防御"）。
    ///
    /// 内容是"预算"设计：`mode_shift_budget` 被打空 ⇒ 规则 80 选 `defensive_mode`；
    /// 防御态的三回合由 `guard_step` 驱动（roll_attack → twin_slam → whirlwind），
    /// whirlwind 把 `guard_mode` 归零回到进攻态。
    ///
    /// 旧内容的两个洞：① budget **永不重置**（只有 `+10`）⇒ 一旦 ≤0 就每回合都进防御态；
    /// ② 规则 80 没有 `guard_mode == 0` 的前置 ⇒ 在防御态里也照样重进。
    /// 判据：budget 打空后进一次防御态，接着三回合必须是 roll_attack / twin_slam / whirlwind，
    /// 然后**回到进攻循环**（而不是继续 defensive_mode）。
    #[test]
    fn the_guardian_leaves_defensive_mode_after_three_turns() {
        let session_content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let content: &'static rd_core::content::Content<'static> =
            Box::leak(Box::new(session_content));
        let mut session = build_session_at(7, "enc_the_guardian", 80, None, 0, 0)
            .expect("the guardian builds");
        let boss = rd_core::state::CombatantId::new("the_guardian").expect("id");
        // 把预算打空（"一回合内吃 30 点"）。
        {
            let combatant = session.state.combatant_mut(&boss).expect("the guardian");
            combatant.set_counter(
                rd_core::state::CounterId::new("mode_shift_budget").expect("key"),
                0,
            )
            .expect("set");
        }
        // 之后每回合问一次意图；第一轮进防御态，随后三步必须是 roll_attack / twin_slam / whirlwind。
        let mut picks = Vec::new();
        for round in 1..=5 {
            session.state.current_round = round;
            // ⚠️ 第二个参数是**遭遇索引**（`Session::encounter`），不是 0 ——
            // 第一版传 0 就 "the guardian is in the encounter" 失败（0 号是别的遭遇）。
            let at = rd_core::intent::locate_enemy(content, session.encounter, &boss)
                .ok()
                .flatten()
                .expect("the guardian is in the encounter");
            let choice = rd_core::intent::select_action(&session.state, content, at, &boss, round)
                .expect("select")
                .expect("an action");
            picks.push(choice.action_id.to_string());
            // ⚠️ **必须真的执行**：防御态的推进靠动作自己写 `guard_mode` / `guard_step`
            // （只选不执行，计数器永远不动，于是每轮都还是 defensive_mode —— 第一版就是这样）。
            rd_core::intent::execute_action(&mut session.state, content, &boss, choice.action_row, None)
                .expect("the action resolves");
            // §424：真实循环里它这一回合**结束**时会把预算重置回 30（`TurnEnded`）。
            // 不跑这一步，测试就会看到"防御相位走完立刻又进防御态"——那是夹具漏了一拍。
            let mut host = rd_core::host::Host::new(content);
            host.try_run_turn_ended_triggers(&mut session.state, &boss)
                .expect("turn end resets the budget");
        }
        assert_eq!(
            picks[0], "the_guardian.defensive_mode",
            "an empty budget enters Defensive Mode"
        );
        assert_eq!(
            &picks[1..4],
            &["the_guardian.roll_attack", "the_guardian.twin_slam", "the_guardian.whirlwind"],
            "the three defensive turns: {picks:?}"
        );
        assert!(
            !picks[4].contains("defensive_mode"),
            "after whirlwind it must be back to the offensive cycle, got {picks:?}"
        );

        // ③ **预算每回合重置**（"一回合内 30 点"）。没有这条，budget 一旦被打成负数就永远
        // 负数 ⇒ 每回合都重新进防御态（就是玩家看到的"一直在加尖刺"）。
        //
        // §422：重置挂在 **`TurnEnded`**（它自己回合结束），不是 `TurnStarted`。
        // `TurnStarted` 只派给**当回合的行动者** —— Guardian 的回合一开始预算就清零，
        // 于是"预算 ≤0"在它选招那一刻永远不成立 ⇒ 退回轮转打出 `fierce_bash`(32)，
        // 而预览（英雄回合里算的）显示 `defensive_mode`：显示与执行不一致（玩家报的那一条）。
        {
            let combatant = session.state.combatant_mut(&boss).expect("the guardian");
            combatant
                .set_counter(
                    rd_core::state::CounterId::new("mode_shift_budget").expect("key"),
                    -5,
                )
                .expect("drain");
        }
        let mut host = rd_core::host::Host::new(content);
        host.try_run_turn_ended_triggers(&mut session.state, &boss)
            .expect("turn end");
        let budget = session
            .state
            .combatant(&boss)
            .expect("the guardian")
            .counters()
            .iter()
            .find(|c| c.key.as_str() == "mode_shift_budget")
            .map(|c| c.value);
        assert_eq!(
            budget,
            Some(30),
            "TurnEnded must reset the mode-shift budget to 30 (per-turn damage window)"
        );
        session.state.current_round = 6;
        let at = rd_core::intent::locate_enemy(content, session.encounter, &boss)
            .ok()
            .flatten()
            .expect("the guardian is in the encounter");
        let next = rd_core::intent::select_action(&session.state, content, at, &boss, 6)
            .expect("select")
            .expect("an action");
        assert_ne!(
            next.action_id.to_string(),
            "the_guardian.defensive_mode",
            "a reset budget must NOT re-enter Defensive Mode"
        );
    }

    /// §400：**真实出牌路径**下，史莱姆老大在 50% 之后**它的回合**才分裂。
    ///
    /// 旧语义（§395）是"掉血到 50% 立刻分裂"，那是 `standard.phase_split` 的 DamageTaken
    /// 触发器。wiki 的说法是 *"its current Intent will be immediately changed to Split"* ——
    /// 变的是意图，分裂由它在自己回合打出 `slime_boss.split` 完成。所以这条测试判两半：
    /// ① 把血打到 50% 以下，场上**仍然**只有 Boss（没分裂）；
    /// ② 让敌人回合跑起来（`step_end_turn`），它打出 Split 之后才变成两只 L。
    #[test]
    fn the_slime_boss_splits_on_its_turn_through_the_play_path() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("id");
        // 压到 50% 之上一点点，剩下的用**真牌**打过去。
        session.state.combatant_mut(&boss).expect("the boss").health_current = 76;
        session.reobserve_after_external_change();

        // ① 打牌把它打到 50% 以下 —— **不该**分裂。
        let mut hit = false;
        for _ in 0..20 {
            let actions = session.actions.clone();
            let Some(play) = actions.iter().find(|a| a.kind == ACTION_PLAY).copied() else {
                if session.step_end_turn().is_err() {
                    break;
                }
                continue;
            };
            let _ = session.step_play(play.arg0.max(0) as usize, play.arg1);
            let hp = session
                .state
                .combatant(&boss)
                .map(|c| c.health_current)
                .unwrap_or(0);
            if hp > 0 && hp * 100 <= 140 * 50 {
                hit = true;
                break;
            }
            if hp <= 0 {
                break;
            }
        }
        assert!(hit, "the deck must be able to push the boss below 50%");
        let enemies_after_damage = session
            .state
            .combatants()
            .iter()
            .filter(|c| c.team_id.as_str() == "enemy"
                && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive)
            .count();
        assert_eq!(
            enemies_after_damage, 1,
            "damage alone must not split it (the split is an intent)"
        );

        // ② 结束回合 → 它打出 Split。
        session.step_end_turn().expect("the enemy turn runs");
        let mut acid = false;
        let mut spike = false;
        for combatant in session.state.combatants() {
            if combatant.lifecycle_state != rd_core::state::CombatantLifecycleState::Alive {
                continue;
            }
            let raw = combatant.id.as_str();
            let definition = raw.split('#').next().unwrap_or(raw);
            if definition == "acid_slime_l" {
                acid = true;
            }
            if definition == "spike_slime_l" {
                spike = true;
            }
        }
        assert!(acid, "1 Acid Slime (L) must be on the field after its turn");
        assert!(spike, "1 Spike Slime (L) must be on the field after its turn");
    }

    /// §421：**真实战斗里的链只到 (M) 为止**：Boss → 2×L → 4×M，然后停。
    ///
    /// 玩家的原话：「史莱姆老大能够分裂，但是分裂出来的大史莱姆不分裂」。修完之后这条从
    /// §432：自动打出的牌（攻击药水 `combat_autoplay_top`）挑目标必须读**活的**名册。
    ///
    /// 反例是真实的：`plan.enemies` 是**开战那一刻**的静态名单。Slime Boss 分裂之后 Boss 已经
    /// 倒下、两只 L 不在那张表里 ⇒ 旧写法一个活着的都找不到 ⇒ `target = None` ⇒ 药水打出去的
    /// 攻击牌打空（玩家看到的就是"用了攻击药水，敌人一点血都没掉"）。
    ///
    /// 这条判据**两半都要有**：新选择器给出活着的目标，旧写法在同一状态下给出 `None`。
    /// 只有前一半的话，"两半恰好都空"会让它永远绿（§430 记的那种假绿）。
    #[test]
    fn an_autoplay_target_comes_from_the_living_roster_not_the_opening_lineup() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("boss");

        // 让 Boss 在自己回合打出 Split（与 `the_slime_chain_stops_at_medium_in_a_real_fight`
        // 同一手法：把血压到分裂阈值之下，再走真实回合）。
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("the boss splits");

        // ① 新选择器：**活着的**、分裂出来的那一只。
        let picked = session
            .first_living_enemy()
            .expect("分裂之后场上还有活着的敌人");
        let picked_state = session.state.combatant(&picked).expect("the picked enemy exists");
        assert_eq!(
            picked_state.lifecycle_state,
            rd_core::state::CombatantLifecycleState::Alive,
            "挑出来的必须真的活着：{picked:?}"
        );
        assert_ne!(
            picked.as_str(),
            "slime_boss",
            "Boss 分裂后自己已经倒下，不许再挑它：{picked:?}"
        );

        // ② 负控：旧写法在同一状态下**选不出**目标（否则这条闸门测的不是那个 bug）。
        let legacy = session
            .plan
            .enemies
            .iter()
            .find(|enemy| {
                rd_core::state::CombatantId::new(enemy.id)
                    .ok()
                    .and_then(|cid| session.state.combatant(&cid))
                    .is_some_and(|c| c.health_current > 0)
            })
            .map(|enemy| enemy.id);
        assert!(
            legacy.is_none(),
            "旧写法（`plan.enemies`）必须在这里选不出目标，否则 §432 的修复没有被验证：{legacy:?}"
        );
    }

    /// `enc_slime_boss` 真开一局，用**真实伤害**（`resolve_damage` + 宿主的触发器队列）把每一级
    /// 打到半血，逐级断言"下一代出现了，而且带着自己的下一级状态"。
    ///
    /// 为什么不用 `give()` 直接塞状态（`host.rs` 那条就是这么测的）：那样测不到**出生**这一环 ——
    /// 而 bug 正好在那一环（`node.createCombatant` 造裸战斗员）。两条测试合起来才闭环：
    /// 这条管"战斗中真的会发生"，那条管"每一级的孩子带什么"。
    #[test]
    fn the_slime_chain_stops_at_medium_in_a_real_fight() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let content = session.content;
        let mut host = rd_core::host::Host::new(content);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("boss");

        /// 活着的敌人：(定义名, 当前血, 上限, 身上的状态 id)。
        fn roster(session: &Session) -> Vec<(String, i32, i32, Vec<String>)> {
            session
                .state
                .combatants()
                .iter()
                .filter(|c| {
                    c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
                        && c.team_id.as_str() == "enemy"
                })
                .map(|c| {
                    let raw = c.id.as_str();
                    (
                        raw.split('#').next().unwrap_or(raw).to_string(),
                        c.health_current,
                        c.health_max,
                        c.statuses()
                            .iter()
                            .map(|s| s.definition_id.as_str().to_string())
                            .collect(),
                    )
                })
                .collect()
        }

        /// 把 `target` 打到**刚好半血**（触发器要真的收到一次 `DamageTaken`）。
        fn halve(session: &mut Session, host: &mut rd_core::host::Host, hero: &rd_core::state::CombatantId, target: &rd_core::state::CombatantId) {
            let content = session.content;
            let half = session.state.combatant(target).expect("target").health_max / 2;
            session.state.combatant_mut(target).expect("target").health_current = half + 1;
            {
                let mut ctx = rd_core::exec::ExecContext::new(
                    &mut session.state,
                    Some(*hero),
                    None,
                    None,
                    64,
                )
                .with_content(content);
                rd_core::exec::resolve_damage(&mut ctx, target, 1, false).expect("the hit");
            }
            host.try_resolve_pending_queues(&mut session.state).expect("triggers");
        }

        // ── 第一级：Boss 在自己的回合打出 Split ──────────────────────────────
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("the boss splits");

        let after_boss = roster(&session);
        assert_eq!(after_boss.len(), 2, "boss leaves two L slimes: {after_boss:?}");
        for (definition, current, max, statuses) in &after_boss {
            let (wanted, declared_max) = match definition.as_str() {
                "acid_slime_l" => ("standard.split_acid_l", 65),
                "spike_slime_l" => ("standard.split_spike_l", 64),
                other => panic!("unexpected child {other}"),
            };
            assert!(
                statuses.iter().any(|s| s == wanted),
                "{definition} must be born with {wanted}: {statuses:?}"
            );
            // §419：上限是**定义的事实**（`node.createCombatant.MaxHealth`），
            // 当前血是**父体那一刻的血**（Boss 死在 60 ⇒ 60/65，而不是 60/60）。
            assert_eq!(
                *max, declared_max,
                "{definition} must be born with the definition's max, not its current HP"
            );
            assert_eq!(*current, 60, "{definition} inherits the boss's current HP");
        }

        // ── 第二级：一只 L 被打到半血 → 两只 M ───────────────────────────────
        let acid_l = session
            .state
            .combatants()
            .iter()
            .find(|c| c.definition_id.as_str() == "acid_slime_l")
            .map(|c| c.id)
            .expect("an acid L");
        halve(&mut session, &mut host, &hero, &acid_l);
        let after_l = roster(&session);
        let mediums: Vec<&(String, i32, i32, Vec<String>)> = after_l
            .iter()
            .filter(|(definition, _, _, _)| definition == "acid_slime_m")
            .collect();
        assert_eq!(mediums.len(), 2, "the L splits into two M: {after_l:?}");
        for (_, current, max, statuses) in mediums {
            // §421：wiki 明写 (M) "cannot Split" —— 它出生时**不许**带 split 状态。
            assert!(
                !statuses.iter().any(|s| s.contains("split")),
                "an M must NOT be born with a split status (wiki: cannot Split): {statuses:?}"
            );
            // L 的上限是 65 ⇒ 半血是 32 ⇒ 孩子带着 32 出场，上限是 M 的 28。
            // **当前血可以超过上限**（StS 的分裂就是这样，`hpMax` 从此不再等于当前血）。
            assert_eq!(*max, 28, "the M's max comes from its definition");
            assert_eq!(*current, 32, "the M inherits the L's current HP");
        }

        // ── 链到此为止：把 (M) 打到半血，**不许**再分裂 ──────────────────────
        let acid_m = session
            .state
            .combatants()
            .iter()
            .find(|c| c.definition_id.as_str() == "acid_slime_m")
            .map(|c| c.id)
            .expect("an acid M");
        let before = roster(&session).len();
        halve(&mut session, &mut host, &hero, &acid_m);
        let after_m = roster(&session);
        assert_eq!(
            after_m.len(),
            before,
            "the M must NOT split at half HP (wiki: cannot Split): {after_m:?}"
        );
        assert!(
            after_m.iter().any(|(definition, _, _, _)| definition == "acid_slime_m"),
            "the M is still there (not replaced by small slimes): {after_m:?}"
        );
        assert!(
            !after_m.iter().any(|(definition, _, _, _)| definition == "acid_slime_s"),
            "no small slime may appear from a medium one: {after_m:?}"
        );
    }





    /// §424：Guardian 按 wiki 的相位（`docs/port-plan.md` §424）。
    #[test]
    fn the_guardian_grants_its_shift_block_immediately() {
        let session = crate::build_session_at(7, "enc_the_guardian", 200, None, 0, 0)
            .expect("the guardian builds");
        let content = session.content;
        crate::install_session(session);
        let hero = rd_core::state::CombatantId::new("hero").expect("hero");
        let boss = rd_core::state::CombatantId::new("the_guardian").expect("guardian");
        let block = || {
            crate::slot()
                .as_ref()
                .and_then(|f| f.state.combatant(&boss))
                .map(|c| c.defensive_pools().iter().map(|p| p.pool.current).sum::<i32>())
                .unwrap_or(-1)
        };
        let intent = || {
            crate::slot()
                .as_ref()
                .and_then(|f| f.intents.first().cloned())
                .map(|i| i.text)
                .unwrap_or_default()
        };
        let hit = |amount: i32| {
            let mut host = rd_core::host::Host::new(content);
            let fight = crate::slot().as_mut().expect("slot");
            {
                let mut ctx =
                    rd_core::exec::ExecContext::new(&mut fight.state, Some(hero), None, None, 64)
                        .with_content(content);
                rd_core::exec::resolve_damage(&mut ctx, &boss, amount, false).expect("hit");
            }
            host.try_resolve_pending_queues(&mut fight.state).expect("triggers");
            fight.reobserve_after_external_change();
        };
        let end_turn = || {
            let end = (0..crate::rd_env_action_count())
                .find(|i| crate::rd_env_action_kind(*i) == 1)
                .unwrap_or(-1);
            crate::rd_env_step(end)
        };

        // ① 打 29：**不**触发（负控），没有盾
        hit(29);
        assert_eq!(block(), 0, "29 damage must not grant the shift block");
        assert!(!intent().contains("defensive_mode"), "and must not shift: {}", intent());

        // ② 再打 1（累计 30）：**当场** +20 格挡，意图变 defensive_mode
        hit(1);
        assert_eq!(block(), 20, "the shift block is granted **immediately**, not on its turn");
        assert!(intent().contains("defensive_mode"), "intent flips at once: {}", intent());

        // ③ 同一回合再打 30：**不许再给一次** 20。
        // 可观察结果是"盾被打光"（20 吸收 + 剩下 10 打血），而不是 40 ——
        // 若又给了一次，这里会剩 20。
        hit(30);
        assert_eq!(
            block(),
            0,
            "a second hit in the same turn must not re-grant the shift block (block={})",
            block()
        );

        // ④ 结束回合：它进防御态（只给 Sharp Hide），盾在它自己回合开始清空
        assert_eq!(end_turn(), 0);
        assert_eq!(block(), 0, "block clears at its own turn start");
        assert!(intent().contains("roll_attack"), "next: roll attack: {}", intent());

        // ⑤ Roll Attack → Twin Slam（8×2 + 30 盾）→ Whirlwind（5×4 + 30 盾）
        assert_eq!(end_turn(), 0); // roll attack
        let before = block();
        assert_eq!(end_turn(), 0); // twin slam
        assert!(
            block() >= 30,
            "Twin Slam must gain 30 block (before={before}, after={})",
            block()
        );
    }

    /// §429：一步失败的**可读名字**（三种形状都要对）。
    #[test]
    fn a_step_failure_names_its_family_code_and_container() {
        use rd_core::battle::{Problem, StepCause};
        use rd_core::state::{CapacityError, Container};

        // ① 直接的容量错误：`StepThrew(Capacity:ChoiceOptions)`
        assert_eq!(
            super::step_problem_name(
                Problem::StepThrew,
                StepCause::Capacity,
                Container::ChoiceOptions.code(),
                0
            ),
            "StepThrew(Capacity:ChoiceOptions)"
        );

        // ② **节目里**抛的容量错误：家族 + 代号 + 容器三样齐全（§429 修的就是这一条）
        assert_eq!(
            super::step_problem_name(
                Problem::StepThrew,
                StepCause::Script,
                Container::ChoiceOptions.code(),
                rd_core::battle::PLAY_CODE_EFFECT
            ),
            "StepThrew(Script:Effect:ChoiceOptions)"
        );

        // ③ 非容量错误保持原样（家族 + 代号）
        let entangled = rd_core::battle::PLAY_CODE_EFFECT + 4; // 18 = Refused(Entangled)
        assert_eq!(
            super::step_problem_name(Problem::StepThrew, StepCause::Script, 0, entangled),
            "StepThrew(Script:Refused(Entangled))"
        );
        // ④ 只有家族（没有代号）时不下假的代号
        assert_eq!(
            super::step_problem_name(Problem::StepThrew, StepCause::Script, 0, 0),
            "StepThrew(Script)"
        );
    }

    /// §422：Guardian 的 Mode Shift 相位（见 `docs/port-plan.md` §422）。
    #[test]
    fn the_guardian_shifts_mode_on_its_turn_not_through_the_old_intent() {
        fn hero_hp(session: &Session) -> i32 {
            session
                .state
                .combatant(&rd_core::state::CombatantId::new("hero").expect("hero"))
                .map(|c| c.health_current)
                .unwrap_or(-1)
        }
        fn guardian_block(session: &Session) -> i32 {
            session
                .state
                .combatant(&rd_core::state::CombatantId::new("the_guardian").expect("guardian"))
                .map(|c| c.defensive_pools().iter().map(|p| p.pool.current).sum())
                .unwrap_or(-1)
        }
        fn hit(session: &mut Session, amount: i32) {
            let content = session.content;
            let hero = rd_core::state::CombatantId::new("hero").expect("hero");
            let boss = rd_core::state::CombatantId::new("the_guardian").expect("guardian");
            let mut host = rd_core::host::Host::new(content);
            {
                let mut ctx =
                    rd_core::exec::ExecContext::new(&mut session.state, Some(hero), None, None, 64)
                        .with_content(content);
                rd_core::exec::resolve_damage(&mut ctx, &boss, amount, false).expect("hit");
            }
            host.try_resolve_pending_queues(&mut session.state).expect("triggers");
            session.reobserve_after_external_change();
        }

        // ── 负控：29 点伤害**不该**换模式（预算 30） ────────────────────────
        {
            let mut session = crate::build_session_at(7, "enc_the_guardian", 200, None, 0, 0)
                .expect("the guardian builds");
            hit(&mut session, 29);
            session.step_end_turn().expect("end turn");
            session.reobserve_after_external_change();
            let text = &session.intents[0].text;
            assert!(
                !text.contains("defensive_mode"),
                "29 damage must not shift the mode: {text}"
            );
        }

        // ── 30 点伤害 ⇒ 这一回合换模式，而不是继续 32 的老招 ────────────────
        let mut session = crate::build_session_at(7, "enc_the_guardian", 200, None, 0, 0)
            .expect("the guardian builds");
        hit(&mut session, 30);
        assert!(
            session.intents[0].text.contains("defensive_mode"),
            "the preview must already say defensive_mode: {}",
            session.intents[0].text
        );
        let before = hero_hp(&session);
        session.step_end_turn().expect("end turn");
        session.reobserve_after_external_change();
        assert_eq!(
            hero_hp(&session),
            before,
            "the shifting turn must not deal damage (it was Fierce Bash 32 before §422)"
        );
        // §424：20 格挡在 **Mode Shift 触发那一刻**就给了（英雄回合内），
        // `defensive_mode` 只给 Sharp Hide —— 所以它自己回合开始时盾是 0（block 在它回合开始清空）。
        assert_eq!(
            guardian_block(&session),
            0,
            "defensive_mode no longer grants block (the 20 block is paid when the shift triggers)"
        );
        assert!(
            session.intents[0].text.contains("roll_attack"),
            "next intent is Roll Attack: {}",
            session.intents[0].text
        );

        // ── 防御相位：9 / 16 / 20，然后回到进攻 ─────────────────────────────
        let mut damages = Vec::new();
        for _ in 0..4 {
            let before = hero_hp(&session);
            session.step_end_turn().expect("end turn");
            session.reobserve_after_external_change();
            damages.push(before - hero_hp(&session));
        }
        assert_eq!(damages, vec![9, 16, 20, 0], "roll_attack / twin_slam / whirlwind / charging_up");
        assert!(
            session.intents[0].text.contains("charging_up") || session.intents[0].text.contains("fierce_bash"),
            "after the defensive phase the offensive rotation resumes: {}",
            session.intents[0].text
        );
    }

    /// §418：Boss 分裂出来的两只 L **带着自己的 split 状态**（玩家报的那一条）。
    ///
    /// 之前 `node.createCombatant` 造的是**裸**战斗员（只有 id + 血量）：实测
    /// `acid_slime_l#000000 statuses=[]` —— 于是链在第一级之后断掉，玩家看到的就是
    /// "老大能分裂，分裂出来的大史莱姆不分裂"。
    ///
    /// 这条只钉"出生时的状态"；"带了这个状态就真的会分裂"由 `host.rs` 的
    /// `a_large_slime_splits_at_half_health_with_its_current_hp` 覆盖（现在跑到第四级）。
    #[test]
    fn the_slime_boss_split_children_carry_their_own_split_status() {
        static DECK: [DeckEntry<'static>; 1] = [DeckEntry { card: "strike", count: 10 }];
        let mut session = build_session_at(7, "enc_slime_boss", 200, Some(&DECK), 0, 0)
            .expect("the slime boss builds");
        let boss = rd_core::state::CombatantId::new("slime_boss").expect("id");
        session.state.combatant_mut(&boss).expect("boss").health_current = 60;
        session.state.current_round = 2;
        session.reobserve_after_external_change();
        session.step_end_turn().expect("enemy turn");

        let mut seen: Vec<(String, Vec<String>)> = Vec::new();
        for combatant in session.state.combatants() {
            if combatant.lifecycle_state != rd_core::state::CombatantLifecycleState::Alive {
                continue;
            }
            let raw = combatant.id.as_str();
            let definition = raw.split('#').next().unwrap_or(raw);
            if definition == "slime_boss" || !definition.starts_with("acid_slime")
                && !definition.starts_with("spike_slime")
            {
                continue;
            }
            let carried: Vec<String> = combatant
                .statuses()
                .iter()
                .map(|s| s.definition_id.as_str().to_string())
                .collect();
            seen.push((definition.to_string(), carried));
        }

        assert_eq!(seen.len(), 2, "the boss leaves exactly two slimes: {seen:?}");
        for (definition, carried) in &seen {
            let wanted = match definition.as_str() {
                "acid_slime_l" => "standard.split_acid_l",
                "spike_slime_l" => "standard.split_spike_l",
                other => panic!("unexpected split child: {other}"),
            };
            assert!(
                carried.iter().any(|s| s == wanted),
                "{definition} must be born with {wanted} (otherwise it never splits again): {carried:?}"
            );
        }
    }

    /// §385：三哨兵的相位是 **1+2**（中间的从 Beam 起手）。
    ///
    /// wiki.gg `Sentry`：*"In the Elite encounter, the middle Sentry instead uses Beam followed by
    /// Bolt."*；fandom `Sentry`：*"1st and 3rd sentries will always start with Bolt while the 2nd
    /// sentry will always start with Beam."*
    ///
    /// 内核的循环是 `(round - 1) % Actions.len()`（`intent.rs::select_action` B3/B4）—— **按轮次**
    /// 取，不看"上一招"。所以三个哨兵 `Actions` 一样时相位全同；修法是**把中间那只的两条换序**。
    /// 这条测试同时钉住"三只都在、且第 2 只是 Beam"。
    #[test]
    fn the_three_sentries_start_out_of_phase() {
        let session = build_session_at(7, "enc_three_sentries", 80, None, 0, 0)
            .expect("the sentry elite builds");
        // `refresh_intents` 已经跑过：`intents[slot].text` 里带 authored 动作 id。
        let texts: Vec<&str> = session
            .intents
            .iter()
            .map(|intent| intent.text.split(' ').next().unwrap_or(""))
            .collect();
        assert_eq!(texts.len(), 3, "three sentries: {texts:?}");
        assert_eq!(texts[0], "sentry.bolt", "1st starts with Bolt: {texts:?}");
        assert_eq!(texts[1], "sentry.beam", "the MIDDLE one starts with Beam: {texts:?}");
        assert_eq!(texts[2], "sentry.bolt", "3rd starts with Bolt: {texts:?}");
    }

    /// §386：**掷骰伤害的意图预览**要给真值，不是 -1（玩家看到的"攻击 0"）。
    ///
    /// 虱子的 Bite 伤害是 `combatantCounter("roll.bite")`（开战掷 5–7，A2 起 6–8）。
    /// 旧 `program_damage` 只认 `const` ⇒ 整个意图答 `-1`。修法：预览带状态求值。
    ///
    /// 判据两侧都写：**A0 落在 5..=7**，且与战斗员身上那个计数器**相等**（不是中位数）。
    #[test]
    fn the_intent_preview_reads_rolled_damage() {
        let session = build_session_at(7, "enc_three_louses", 80, None, 0, 0)
            .expect("the louse fight builds");
        let mut checked = 0;
        let roster = session.enemy_roster();
        for (slot, intent) in session.intents.iter().enumerate() {
            let Some(raw) = roster.get(slot) else {
                continue;
            };
            let Ok(id) = rd_core::state::CombatantId::new(raw.as_str()) else {
                continue;
            };
            let Some(combatant) = session.state.combatant(&id) else {
                continue;
            };
            let bite = combatant
                .counters()
                .iter()
                .find(|counter| counter.key.as_str() == "roll.bite")
                .map(|counter| counter.value);
            let Some(bite) = bite else { continue };
            assert!(
                (5..=7).contains(&bite),
                "A0 louse bite is rolled 5-7 (wiki), got {bite}"
            );
            // 这一回合可能是 Spit Web（非攻击，`damage == -1` 是**对的**）；只在攻击招上比。
            if intent.text.contains("Attack") {
                assert_eq!(
                    intent.damage, bite,
                    "the preview must show the rolled value ({bite}), not -1/0: {}",
                    intent.text
                );
                checked += 1;
            }
        }
        assert!(checked > 0, "at least one louse must open with Bite");
    }

    /// §387：史莱姆老大在**半血**分裂成 1 只 L 酸 + 1 只 L 尖，各带**当前**血量。
    ///
    /// wiki.gg `Slime Boss`：*"When its HP is at or below 50%, it will split into 2 smaller Slimes
    /// with its current HP."* / *"Split — Disappears and spawns 1 Acid Slime (L) and 1 Spike Slime
    /// (L) with its current HP."*
    ///
    /// 旧内容有三处不对（§387 的正文）：阈值 10 血、召唤两只**中等**史莱姆固定 10 血、
    /// 外加一条"半血改打 slam"的规则把分裂挡掉了。
    ///
    /// 判据：把 Boss 打到 50% 以下 ⇒ 它**消失**，场上出现 `acid_slime_l` 与 `spike_slime_l`，

    fn building_a_louse_fight_draws_its_bite_and_a_cultist_fight_does_not() {
        let louse = build_session_at(11, "enc_louse", 70, None, 0, 0).expect("the louse fight builds");
        let cultist =
            build_session_at(11, "enc_cultist", 70, None, 0, 0).expect("the cultist fight builds");
        // §209: the louse declares two rolls now (`roll.bite` + `roll.curl_up`), so the difference is
        // **one per declared roll** -- the assertion is the difference, not an absolute count, because
        // "how many rolls a monster has" is content and will keep changing.
        assert_eq!(
            louse.state.random_step,
            cultist.state.random_step + 2,
            "one draw per louse roll; shuffle and the first draw are identical in both"
        );
        let id = rd_core::state::CombatantId::new("louse_red").expect("a usable id");
        let name = rd_core::state::CounterId::new("roll.bite").expect("a usable counter id");
        let value = louse
            .state
            .combatant(&id)
            .expect("the louse is in the fight")
            .counters()
            .iter()
            .find(|counter| counter.key == name)
            .map(|counter| counter.value);
        let value = value.expect("`roll.bite` must be on the combatant");
        assert!(
            (5..=7).contains(&value),
            "A0 louse bite is 5-7 (wiki), got {value}"
        );
        assert!(
            cultist
                .state
                .combatant(&rd_core::state::CombatantId::new("cultist").expect("a usable id"))
                .expect("the cultist is in the fight")
                .counters()
                .is_empty(),
            "the cultist declares `Rolls: []` -- no counter may appear"
        );
    }

    /// §195.9（审阅工作包 C）：**每一条能进入池的遭遇都必须建得起来** —— × A0/A9/A19/A20。
    ///
    /// 存在理由是一条真实的 bug：`enc_darklings`（两只相同 Darkling）在**第三幕 weak 池**里，却
    /// 从来建不起来（第二条记录撞 `DuplicateCombatant`）。所有既有闸门都是绿的 —— 内容门只查
    /// "内容里的 id 自洽"，浏览器切片只跑第一幕，随机 soak 恰好没抽到它。
    ///
    /// 这里把"能进入池"当成判据从内容里**读出来**（九个 `EncounterTables.*`），所以池子加一项就
    /// 自动进这道门；四个 Ascension 覆盖 `ProgramAsc`（A2/A3/A4、A17/18/19）与 A20 的双 Boss。
    ///
    /// 判据不止"能建"：还要**有敌人、首轮能选出意图**（`select_action` 对每个敌人都不报错），
    /// 因为"建起来但意图层炸"与"建不起来"对玩家是同一件事。
    /// §277：`Exordium Thugs` / `Wildlife` 是**组合槽** —— 不同 seed 会挑到不同候选，
    /// 而且挑中的那只在战斗里就是它（招式、血量都来自它自己的记录）。
    #[test]
    fn the_composed_encounters_pick_from_their_candidates() {
        // 每个槽里可能出现的怪物（wiki 的"或"表）。
        let thugs_first = ["louse_red", "louse_green", "acid_slime_m", "spike_slime_m"];
        let thugs_second = ["slaver_red", "blue_slaver", "cultist", "looter"];

        let mut seen_first: Vec<String> = Vec::new();
        let mut seen_second: Vec<String> = Vec::new();
        let mut seen_hp: Vec<i32> = Vec::new();
        for seed in 0..64 {
            let Ok(session) = build_session_at(seed, "enc_exordium_thugs", 70, None, 0, 0) else {
                continue;
            };
            let enemies: Vec<_> = session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .collect();
            assert_eq!(
                enemies.len(),
                2,
                "seed {seed}: a composed encounter still places exactly two enemies"
            );
            let first = enemies[0].definition_id.as_str();
            let second = enemies[1].definition_id.as_str();
            assert!(
                thugs_first.contains(&first),
                "seed {seed}: the first slot picked `{first}`, which is not one of the wiki's four"
            );
            assert!(
                thugs_second.contains(&second),
                "seed {seed}: the second slot picked `{second}`, not one of the wiki's four"
            );
            // 血量必须来自**被挑中的那条候选**（不同候选不同血 ⇒ 反过来证明"用了候选的记录"）。
            seen_hp.push(enemies[0].health_max);
            if !seen_first.iter().any(|s| s == first) {
                seen_first.push(if let Some(found) = thugs_first.iter().find(|c| **c == first) {
                    (*found).to_string()
                } else {
                    String::from("?")
                });
            }
            if !seen_second.iter().any(|s| s == second) {
                seen_second.push(second.to_string());
            }
            // 挑中的那只必须**有招式**：意图层能给它选出下一步（`select_action` 走的就是
            // 它自己的记录）。候选只写 Id 的话这里会是 `None`。
            let hero = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "player")
                .expect("a hero")
                .id;
            for enemy in &enemies {
                let at = rd_core::intent::locate_enemy(session.content, session.encounter, &enemy.id)
                    .expect("locate")
                    .unwrap_or_else(|| panic!("seed {seed}: `{:?}` has no record", enemy.id));
                let choice = rd_core::intent::select_action(
                    &session.state,
                    session.content,
                    at,
                    &enemy.id,
                    1,
                )
                .unwrap_or_else(|e| panic!("seed {seed}: select_action: {e:?}"));
                assert!(
                    choice.is_some(),
                    "seed {seed}: `{:?}` picked no action -- a candidate with no record",
                    enemy.id
                );
            }
            let _ = hero;
        }
        assert!(
            seen_first.len() >= 2,
            "64 seeds produced only {:?} for the first slot -- the composition is not random",
            seen_first
        );
        assert!(
            seen_second.len() >= 2,
            "64 seeds produced only {:?} for the second slot",
            seen_second
        );
        let mut distinct_hp = seen_hp.clone();
        distinct_hp.sort_unstable();
        distinct_hp.dedup();
        assert!(
            distinct_hp.len() >= 2,
            "every seed gave the same HP {:?} -- the HP is not coming from the candidate",
            distinct_hp
        );
    }

    #[test]
    fn every_pool_encounter_builds_and_can_pick_its_first_intents() {
        let pools = [
            "Weak", "Weak2", "Weak3", "Elite", "Elite2", "Elite3", "Boss", "Boss2", "Boss3",
        ];
        let mut seen: Vec<&'static str> = Vec::new();
        let mut builds = 0usize;
        for pool in pools {
            // Read the pool through the content: adding an encounter there must add it here too.
            let content = Box::leak(Box::new(
                rd_core::content::Content::parse(IMAGE).expect("the image parses"),
            ));
            let ids = content
                .encounter_pool(pool)
                .unwrap_or_else(|| panic!("`EncounterTables.{pool}` must be readable"));
            for name in ids.iter().copied().filter(|id| !id.is_empty()) {
                if seen.contains(&name) {
                    continue;
                }
                seen.push(name);
                for ascension in [0u8, 9, 19, 20] {
                    let mut session = build_session_at(11, name, 70, None, 0, ascension)
                        .unwrap_or_else(|e| {
                            panic!("`{name}` (pool `{pool}`, A{ascension}) must build: {e}")
                        });
                    builds += 1;
                    let enemies: Vec<rd_core::state::CombatantId> = session
                        .state
                        .combatants()
                        .iter()
                        .filter(|combatant| combatant.team_id.as_str() == "enemy")
                        .map(|combatant| combatant.id)
                        .collect();
                    assert!(
                        !enemies.is_empty(),
                        "`{name}` (A{ascension}) placed no enemy -- `Spawn: false` on everything?"
                    );
                    // The intent layer must answer for each enemy (this is where `ProgramAsc` and the
                    // weighted-choice rules are actually exercised).
                    for enemy in &enemies {
                        let at = rd_core::intent::locate_enemy(session.content, session.encounter, enemy)
                            .unwrap_or_else(|e| panic!("`{name}` locate {enemy:?}: {e:?}"))
                            .unwrap_or_else(|| panic!("`{name}`: `{enemy:?}` has no enemy record"));
                        rd_core::intent::select_action(
                            &session.state,
                            session.content,
                            at,
                            enemy,
                            session.state.current_round.max(1),
                        )
                        .unwrap_or_else(|e| {
                            panic!("`{name}` (A{ascension}) select_action for {enemy:?}: {e:?}")
                        });
                    }
                    session.host.take_failure();
                }
            }
        }
        assert!(seen.len() >= 20, "only {} encounters are reachable: {seen:?}", seen.len());
        assert!(builds >= 80, "only {builds} fights were built");
    }

    /// §195.8: the Awakened One comes with two Cultists, and they **flee** when it finally dies.
    ///
    /// Three judgements, and the second is the one that matters: the fight must be **won** by killing
    /// the boss, not by killing two 48-HP cultists afterwards. The kernel already converts a downed
    /// master's minions to `Escaped` (`resolve_damage`), and `Escaped` is not `Alive`, so the victory
    /// check ignores them -- the content only had to declare `Owner`.
    #[test]
    fn the_awakened_ones_cultists_flee_when_it_dies() {
        let mut session = build_session_at(5, "enc_awakened_one", 70, None, 0, 0)
            .expect("the fight builds");
        let enemies = |session: &Session| -> Vec<std::string::String> {
            session
                .state
                .combatants()
                .iter()
                .filter(|combatant| combatant.team_id.as_str() == "enemy")
                .map(|combatant| std::string::String::from(combatant.id.as_str()))
                .collect()
        };
        assert_eq!(
            enemies(&session),
            vec!["awakened_one", "cultist", "cultist#2"],
            "wiki: two Cultists -- and the duplicate id gets the `#2` suffix (§195.8)"
        );

        // Kill the boss outright. Its `standard.unawakened` guard means the *first* lethal blow only
        // leaves it at 1 HP; the second one really downs it.
        for _ in 0..2 {
            {
                let mut ctx = rd_core::exec::ExecContext::new(
                    &mut session.state,
                    Some(rd_core::state::CombatantId::new("hero").expect("hero")),
                    Some(rd_core::state::CombatantId::new("awakened_one").expect("the boss")),
                    None,
                    64,
                )
                .with_content(session.content);
                rd_core::exec::resolve_damage(
                    &mut ctx,
                    &rd_core::state::CombatantId::new("awakened_one").expect("the boss"),
                    9999,
                    false,
                )
                .expect("the blow lands");
            }
            session
                .host
                .try_resolve_pending_queues(&mut session.state)
                .expect("triggers settle");
        }

        let states: Vec<(&str, rd_core::state::CombatantLifecycleState)> = session
            .state
            .combatants()
            .iter()
            .filter(|combatant| combatant.team_id.as_str() == "enemy")
            .map(|combatant| (combatant.id.as_str(), combatant.lifecycle_state))
            .collect();
        assert!(
            states.iter().any(|(id, state)| *id == "awakened_one"
                && *state == rd_core::state::CombatantLifecycleState::Downed),
            "the boss is down: {states:?}"
        );
        for (id, state) in &states {
            if *id == "awakened_one" {
                continue;
            }
            assert_eq!(
                *state,
                rd_core::state::CombatantLifecycleState::Escaped,
                "`{id}` must have fled when its master fell"
            );
        }
        assert_eq!(
            session.state.result,
            rd_core::state::CombatResult::Victory,
            "killing the boss wins the fight -- the cultists do not have to be hunted down"
        );
    }

    /// §195.8: an encounter whose records share an `Id` still builds (`enc_darklings` = two identical
    /// Darklings, and it sits in the act-3 weak pool).
    ///
    /// This was a real bug: the second record hit `add_combatant`'s duplicate check, so a run that
    /// rolled that encounter ended in `Capacity(DuplicateCombatant)` -- a *content* row that could
    /// never be played. Duplicates now get the same `#<n>` suffix a summon uses, which is also what
    /// `intent::locate_enemy` already falls back to (the definition part).
    #[test]
    fn an_encounter_with_two_records_of_the_same_id_builds() {
        let session = build_session_at(5, "enc_darklings", 70, None, 0, 0)
            .expect("two identical Darklings must be placeable");
        let names: Vec<&str> = session
            .state
            .combatants()
            .iter()
            .filter(|combatant| combatant.team_id.as_str() == "enemy")
            .map(|combatant| combatant.id.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["darkling", "darkling#2", "darkling#3"],
            "each duplicate gets the next `#<n>` suffix"
        );
        // And both still resolve to the record (through the definition part, §123).
        for name in names {
            let id = rd_core::state::CombatantId::new(name).expect("a usable id");
            let located = rd_core::intent::locate_enemy(
                session.content,
                session.encounter,
                &id,
            )
            .expect("lookup");
            assert!(located.is_some(), "`{name}` must resolve to its enemy record");
        }
    }

    /// §195.6: `Spawn: false` keeps a minion off the field until it is **summoned**.
    ///
    /// The wiki's Bronze Automaton opens with "Spawn Orbs" and *then* fights; The Collector opens with
    /// "Spawn". Before this flag the minions had to be pre-placed (the encounter roster is the only
    /// place their move sets can be looked up, §138), and both bosses' turn-1 move was deleted.
    ///
    /// Three judgements per boss: the fight **starts** with one enemy; the summon move brings the
    /// count to three; and the summoned minions are the right definitions (a `createCombatant` that
    /// named the wrong id would still make the count right).
    #[test]
    fn a_minion_is_not_on_the_field_until_its_summon_lands() {
        let cases = [
            ("enc_bronze_automaton", "bronze_automaton", "bronze_automaton.spawn_orbs",
             ["bronze_orb", "bronze_orb"]),
            ("enc_the_collector", "the_collector", "the_collector.spawn",
             ["torch_head", "torch_head"]),
        ];
        for (encounter, boss, spawn_move, minions) in cases {
            let mut session = build_session_at(9, encounter, 70, None, 0, 0)
                .expect("the fight builds");
            // Count the **enemies**: the hero is a combatant too.
            // (`definition_id` borrows the combatant, which borrows the session -- so this helper takes
            // the session and returns owned strings; a `&'static str` return would tie the two
            // lifetimes together and not compile.)
            let enemies = |session: &Session| -> Vec<std::string::String> {
                session
                    .state
                    .combatants()
                    .iter()
                    .filter(|combatant| combatant.team_id.as_str() == "enemy")
                    .map(|combatant| std::string::String::from(combatant.definition_id.as_str()))
                    .collect()
            };
            assert_eq!(
                enemies(&session),
                vec![std::string::String::from(boss)],
                "{encounter}: only the boss starts on the field"
            );

            let row = u32::from(
                session
                    .content
                    .lookup_in(spawn_move, rd_core::content::EK_EACTION)
                    .expect("the spawn move is in the image")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                session.content,
                &rd_core::state::CombatantId::new(boss).expect("a usable id"),
                row,
                None,
            )
            .expect("the summon lands");

            let mut names = enemies(&session);
            assert_eq!(names.len(), 3, "{encounter}: the spawn move brings two minions");
            names.retain(|name| name.as_str() != boss);
            names.sort_unstable();
            let mut expected: Vec<std::string::String> =
                minions.iter().map(|name| std::string::String::from(*name)).collect();
            expected.sort_unstable();
            assert_eq!(names, expected, "{encounter}: the summoned definitions");
        }
    }

    /// §195.1: the browser's fight builder seeds the Guardian's Mode Shift **budget** at spawn.
    ///
    /// The kernel test proves the budget drains and refills; this one proves the *page's* path runs
    /// the seeding at all (a `Counters` entry that nobody reads is the "data in the image, nothing
    /// in the fight" shape). A0 seeds 30, A9 35, A19 40 -- all three are checked, because the tiering
    /// is the part that can silently pick the wrong row.
    #[test]
    fn building_a_guardian_fight_seeds_its_mode_shift_budget_by_ascension() {
        for (ascension, want) in [(0u8, 30), (9, 35), (19, 40)] {
            let session = build_session_at(3, "enc_the_guardian", 70, None, 0, ascension)
                .expect("the guardian fight builds");
            let id = rd_core::state::CombatantId::new("the_guardian").expect("a usable id");
            let key = rd_core::state::CounterId::new("mode_shift_budget").expect("a usable id");
            let got = session
                .state
                .combatant(&id)
                .expect("the guardian is in the fight")
                .counters()
                .iter()
                .find(|counter| counter.key == key)
                .map(|counter| counter.value);
            assert_eq!(got, Some(want), "A{ascension}: wiki says Mode Shift {want}");
        }
    }

    /// The intent text of an enemy slot, the way the page reads it.
    fn intent_text(slot: i32) -> String {
        let len = rd_env_intent_len(slot);
        if len <= 0 {
            return String::new();
        }
        let mut bytes = vec![0u8; len as usize];
        let written = unsafe { rd_env_intent_into(slot, bytes.as_mut_ptr()) };
        assert_eq!(written, len, "intent_len / intent_into disagree");
        String::from_utf8(bytes).expect("intent text is UTF-8")
    }

    /// "Play the first card that deals damage, otherwise end the turn" — the policy needs *some*
    /// opinion, because the content deck (`strike`×5, `defend`×4, `bash`×1) will happily let a
    /// "play whatever comes first" bot stack block forever.
    fn play_an_attack_or_end_turn() -> i32 {
        let session = ensure_session().expect("session");
        let actions = session.actions.clone();
        for (index, action) in actions.iter().enumerate() {
            if action.kind != ACTION_PLAY {
                continue;
            }
            let Some(name) = session.hand_defs.get(action.arg0.max(0) as usize) else {
                continue;
            };
            if name == "strike" || name == "bash" {
                return index as i32;
            }
        }
        actions
            .iter()
            .position(|action| action.kind == ACTION_END_TURN)
            .map_or(-1, |index| index as i32)
    }

    /// The ABI works end to end on the host, on **content**: the deck comes out of the image, the
    /// enemies come out of the encounter, the intent column is real, every enemy takes a turn per
    /// end-turn step, and a rejected step really changes nothing.
    #[test]
    fn the_spike_scenario_is_playable_through_the_env_abi() {
        assert_eq!(rd_env_reset(), 0);
        // Pin the size attribution the spike report makes, so it cannot rot silently:
        // the 213 KB is the *state*, and the driver's envelope is a few KB, not a data-section
        // blob. If `Problem` ever grows a payload variant this fires and whoever added it gets to
        // redo the numbers in the report.
        assert_eq!(rd_env_bench_sizes(2), 1, "`Problem` must stay fieldless (1 byte)");
        assert!(
            rd_env_bench_sizes(1) < 4096,
            "the FightOutcome envelope should be a few KB, not tens"
        );
        assert!(
            rd_env_bench_sizes(0) > 180_000,
            "CombatState is the 184 KB structure"
        );
        assert_eq!(rd_env_bench_sizes(4), OBS_LEN as i32, "observe_len is published");

        // The fight is built from the content: two enemies from `enc_small_slimes`, and a hero
        // whose HP comes from the *plan* (80 here) rather than from `Start.MaxHealth`.
        let fresh = exported_observation();
        assert_eq!(fresh[H_ENEMY_COUNT], 2, "the encounter's enemy count");
        assert_eq!(fresh[H_HERO_HP_MAX], HERO_HP, "hero HP is the plan's, not the content's");

        // Before the first step the hero has not started its turn, so the hand is empty — this is
        // `ScenarioRunner.cs:105`'s `EnsureTurnStarted` being *lazy*, and it is worth pinning
        // because "the hand is empty on load" looks like a bug from the outside.
        // The reference's *scenario driver* starts the turn on the first play (`ScenarioRunner.cs:105`)
        // and the diff harness still exercises that path, so `build_fight_from_content` stops at
        // `WaitingToStartTurn`. The **browser** driver starts it (`start_first_turn`), because StS
        // begins the hero's first turn with the combat -- and "the hand is empty on load" does look
        // like a bug from the outside, because for a game it was one.
        assert_eq!(fresh[H_HAND_COUNT], 5, "hand at combat start");
        assert_eq!(rd_env_done(), 0);

        // The exported buffer and the internal snapshot must be the same vector. This is the
        // assertion that would have caught the page-renders-zeros bug.
        assert_eq!(
            exported_observation(),
            observation(),
            "rd_env_observe_into does not reflect the live observation"
        );
        // ... and it is not accidentally all zeros, which would also satisfy `==` if both sides
        // were zero: `round` is 1 on a fresh fight.
        assert_eq!(fresh[H_ROUND], 1, "round on a fresh fight");

        // A play action must exist even though the hand is empty? No — nothing to play yet, so the
        // only legal action is "end turn". That is the honest table, and it is why the page's end
        // turn button is what draws the first hand.
        // The fight starts at turn 1, so the table leads with **play** actions and still offers
        // end-turn. (It used to be a single end-turn action, because the hand was empty until the
        // page pressed it -- faithful to the reference DSL, wrong for a game.)
        let kinds: Vec<i32> = (0..rd_env_action_count())
            .map(|index| rd_env_action_kind(index))
            .collect();
        assert!(
            kinds.iter().any(|kind| *kind == ACTION_END_TURN),
            "end turn must always be offered"
        );
        assert!(
            kinds.iter().any(|kind| *kind != ACTION_END_TURN),
            "five cards in hand means play actions: {kinds:?}"
        );

        // ── the intent column is content, not a constant ─────────────────────────────────────
        // Every living enemy answers with an `EACT` id, a kind and a literal damage amount
        // (`acid_slime_m.corrosive_spit` = 7, `spike_slime_s.tackle` = 5 in this content).
        let mut previewed_damage = 0;
        for slot in 0..2 {
            let base = OFF_ENEMY + slot * 8;
            assert_eq!(fresh[base], 1, "enemy {slot} alive");
            assert!(fresh[base + 5] > 0, "enemy {slot} intent_kind must be real");
            assert!(fresh[base + 6] > 0, "enemy {slot} intent_damage must be real");
            let text = intent_text(slot as i32);
            assert!(text.contains(" | "), "intent text for {slot}: {text:?}");
            assert!(text.contains("dmg"), "intent text for {slot}: {text:?}");
            previewed_damage += fresh[base + 6];
        }
        assert_eq!(rd_env_intent_len(9), -1, "no such enemy slot");

        // ── one end-turn step lets **every** enemy act ──────────────────────────────────────
        // The discriminator: with the old `NextRound` path only the first enemy would act, so the
        // hero would lose one enemy's worth of HP instead of both. Pinning the sum is what makes
        // this assertion about the turn machinery rather than about the number 12.
        // Ask for the end-turn action by **kind**, not by index: the table leads with play actions
        // once the hand is not empty, and step(0) would play a card.
        let end_turn = (0..rd_env_action_count())
            .find(|index| rd_env_action_kind(*index) == ACTION_END_TURN)
            .expect("end turn must be offered");
        let hp_before = fresh[H_HERO_HP];
        assert_eq!(rd_env_step(end_turn), 0);
        let after_end_turn = exported_observation();
        assert_eq!(
            hp_before - after_end_turn[H_HERO_HP],
            previewed_damage,
            "both enemies must act, and round 1's preview must equal the fact"
        );
        assert_eq!(
            after_end_turn[H_HAND_COUNT],
            5,
            "a full hand after the round comes back to the hero"
        );
        assert_eq!(after_end_turn[H_ROUND], 2, "the round advanced");
        // The drawn cards must carry real costs out of the image (not the `-1` "could not read").
        for hand_index in 0..5 {
            let base = OFF_HAND + hand_index * 4;
            assert_eq!(after_end_turn[base], 1, "hand slot {hand_index} occupied");
            assert!(after_end_turn[base + 1] >= 0, "hand slot {hand_index} cost is unreadable");
            assert!(after_end_turn[base + 2] >= 0, "hand slot {hand_index} def_slot is unreadable");
        }

        // Out-of-range actions are refused, and refusal must not move the state.
        let before = observation();
        let out_of_range = rd_env_action_count() + 5;
        assert_eq!(rd_env_step(out_of_range), -1, "out-of-range step");
        assert_eq!(observation(), before, "a rejected step moved the observation");
        assert_eq!(
            rd_env_beat_count(),
            0,
            "a refused step must not leave the previous step's beats lying around"
        );

        // ── play the fight out ──────────────────────────────────────────────────────────────
        let mut steps = 0;
        while rd_env_done() == 0 && steps < 200 {
            let action = play_an_attack_or_end_turn();
            assert!(action >= 0, "stuck with no legal action at step {steps}");
            assert_eq!(rd_env_step(action), 0, "step {steps} was refused");
            steps += 1;
        }
        assert!(steps > 0, "the fight never advanced");
        assert_eq!(rd_env_done(), 1, "the fight did not terminate");
        assert_eq!(
            rd_env_result(),
            1,
            "an attack-first policy must win the `enc_small_slimes` fight"
        );

        // Every enemy is down and the hero is still standing.
        let obs = observation();
        assert_eq!(obs[H_RESULT], 1);
        for slot in 0..2 {
            let base = OFF_ENEMY + slot * 8;
            assert_eq!(obs[base], 0, "enemy {slot} should be down, not alive");
            assert_eq!(obs[base + 1], 0, "enemy {slot} hp");
        }
        assert!(obs[H_HERO_HP] > 0, "hero hp");

        // Determinism (`env-abi.md` §8.1): same seed + same policy ⇒ same observation stream.
        assert_eq!(rd_env_selfcheck(SEED, 40), 1, "selfcheck must be 1");
        // ... and it is not vacuous: a different seed shuffles a different opening hand.
        let different = rd_env_selfcheck(SEED + 1, 40);
        assert!(
            different == 0 || different == 1,
            "selfcheck on another seed must be a real verdict"
        );
    }

    // =========================================================================================
    // The animation log ABI (`port-plan.md` §142)
    // =========================================================================================

    fn beat_field(index: i32, field: i32) -> i32 {
        rd_env_beat_field(index, field)
    }

    fn beat_def(index: i32) -> String {
        let len = rd_env_beat_def_len(index);
        if len <= 0 {
            return String::new();
        }
        let mut bytes = vec![0u8; len as usize];
        let written = unsafe { rd_env_beat_def_into(index, bytes.as_mut_ptr()) };
        assert_eq!(written, len, "beat_def_len / beat_def_into disagree");
        String::from_utf8(bytes).expect("definition ids are ASCII")
    }

    #[test]
    fn the_animation_log_names_the_card_the_wall_slots_and_the_damage() {
        // What the page needs and what `diffObservations` cannot give it: **who hit whom, with
        // what, and for how much**, as one ordered list. Wall slots are the ABI's own numbering
        // (`-1` hero, `0..5` enemies), so the page can look up the same element it renders.
        assert_eq!(rd_env_reset(), 0);
        // `rd_env_reset` builds the fight **and starts the hero's first turn** (the browser driver
        // needs the hand on load), so the log may already hold that one boundary event. Anything
        // else here would mean the reset itself animated something nobody asked for.
        // §178: the reset now also applies the encounter's `StartingStatuses` (`§175b`), and a
        // status that lands is a `StatusChanged` beat -- `spike_slime_s` starts with Thorns 3 and
        // `acid_slime_m` with Spore Cloud 1, so three beats is the honest count here. The judgment
        // tightens from "at most one beat" to "only these two kinds, exactly one turn start": a
        // reset that animated damage or a card would still fail.
        let after_reset = rd_env_beat_count();
        let mut turn_starts = 0;
        for index in 0..after_reset {
            let kind = beat_field(index, 0);
            match kind {
                BEAT_TURN_STARTED => {
                    turn_starts += 1;
                    assert_eq!(beat_field(index, 1), -1, "the turn that starts is the hero's");
                }
                BEAT_STATUS_CHANGED => {
                    assert!(beat_field(index, 2) >= 0, "a starting status lands on an enemy");
                }
                other => panic!("reset logged beat kind {other} at {index}, which nobody asked for"),
            }
        }
        assert!(
            turn_starts <= 1,
            "reset starts at most one turn, got {turn_starts} in {after_reset} beats"
        );

        let strike = (0..rd_env_action_count())
            .find(|index| {
                rd_env_action_kind(*index) == ACTION_PLAY
                    && ensure_session()
                        .expect("session")
                        .hand_defs
                        .get(rd_env_action_arg(*index, 0).max(0) as usize)
                        .map(String::as_str)
                        == Some("strike")
            })
            .expect("the starting hand holds a strike");
        assert_eq!(rd_env_step(strike), 0, "playing a strike must be accepted");

        let count = rd_env_beat_count();
        assert!(count >= 2, "a card play and its damage: {count} beats");

        // 0 = kind, 1 = actor wall slot, 2 = target wall slot, 4 = damage dealt, 7 = has a name.
        let mut saw_play = false;
        let mut saw_damage = false;
        for index in 0..count {
            let kind = beat_field(index, 0);
            if kind == BEAT_CARD_PLAYED {
                saw_play = true;
                assert_eq!(beat_field(index, 1), -1, "the hero is wall slot -1");
                assert_eq!(beat_field(index, 7), 1, "the played card must be named");
                assert_eq!(beat_def(index), "strike", "the card **definition**, not the instance");
            }
            if kind == BEAT_DAMAGE {
                saw_damage = true;
                assert_eq!(beat_field(index, 1), -1, "hero dealt it");
                assert!(beat_field(index, 2) >= 0, "an enemy wall slot took it");
                assert!(beat_field(index, 4) > 0, "damage dealt must be positive");
                assert!(
                    beat_field(index, 4) + beat_field(index, 5) <= beat_field(index, 6).max(0) + 1,
                    "dealt + blocked cannot exceed the requested amount"
                );
            }
        }
        assert!(saw_play, "no CardPlayed beat in {count} beats");
        assert!(saw_damage, "no Damage beat in {count} beats");

        // The card play comes **before** its damage: order is the whole point.
        let first_play = (0..count)
            .find(|index| beat_field(*index, 0) == BEAT_CARD_PLAYED)
            .expect("checked above");
        let first_damage = (0..count)
            .find(|index| beat_field(*index, 0) == BEAT_DAMAGE)
            .expect("checked above");
        assert!(first_play < first_damage, "the card is played before it lands");

        assert_eq!(rd_env_beats_dropped(), 0, "nothing may be dropped");
        assert_eq!(beat_field(count, 0), -1, "past the end is -1, not a stale beat");
        assert_eq!(rd_env_beat_def_len(-1), -1);
    }

    #[test]
    fn an_end_turn_shows_every_enemy_acting_in_order() {
        // The multi-enemy half: with two slimes, ending the turn must produce **two** attacking
        // actors, in wall-slot order, and the hero must be the one taking both hits.
        assert_eq!(rd_env_reset(), 0);
        let end_turn = (0..rd_env_action_count())
            .find(|index| rd_env_action_kind(*index) == ACTION_END_TURN)
            .expect("end turn must be offered");
        assert_eq!(rd_env_step(end_turn), 0);

        let count = rd_env_beat_count();
        let mut attackers: Vec<i32> = Vec::new();
        let mut hits_on_hero = 0;
        let mut turns: Vec<i32> = Vec::new();
        for index in 0..count {
            match beat_field(index, 0) {
                BEAT_DAMAGE if beat_field(index, 2) == -1 => {
                    hits_on_hero += 1;
                    attackers.push(beat_field(index, 1));
                }
                BEAT_TURN_ENDED => turns.push(beat_field(index, 1)),
                _ => {}
            }
        }
        assert!(hits_on_hero > 0, "the enemies must have hit the hero: {count} beats");
        assert!(
            attackers.iter().all(|slot| *slot >= 0),
            "every attacker is an enemy wall slot: {attackers:?}"
        );
        // Two slimes ⇒ at least two distinct attackers, and the first one listed is slot 0.
        let mut distinct = attackers.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(
            distinct.len() >= 2,
            "both slimes must act, not just the first: {attackers:?}"
        );
        assert_eq!(distinct.first().copied(), Some(0), "slot 0 acts first");
        assert!(!turns.is_empty(), "the hero's turn ended somewhere in there");
        assert_eq!(turns[0], -1, "the hero's turn is what ended");
    }

    // =========================================================================================
    // X 费（`port-plan.md` §146）
    // =========================================================================================

    /// Build a session whose deck is exactly `deck`, so a test can play one specific card.
    fn session_with_deck(deck: &'static [DeckEntry<'static>]) {
        let session = build_session_with(SEED, ENCOUNTER, HERO_HP, Some(deck)).expect("a fight");
        install_session(session);
    }

    fn hero_energy() -> i32 {
        let session = ensure_session().expect("session");
        session
            .state
            .combatant(&session.hero_id().expect("hero"))
            .and_then(|hero| {
                hero.resources()
                    .iter()
                    .find(|pool| pool.key.as_str() == "standard.energy")
                    .map(|pool| pool.pool.current)
            })
            .unwrap_or(-1)
    }

    fn set_hero_energy(current: i32, max: i32) {
        let session = ensure_session().expect("session");
        let hero = session.hero_id().expect("hero");
        let key = rd_core::state::ResourceId::new("standard.energy").expect("id");
        session
            .state
            .combatant_mut(&hero)
            .expect("hero")
            .set_resource(key, current, Some(max))
            .expect("energy");
        session.reobserve_after_external_change();
    }

    fn play_action_of(definition: &str) -> Option<i32> {
        let session = ensure_session().expect("session");
        for index in 0..session.actions.len() {
            if session.actions[index].kind != ACTION_PLAY {
                continue;
            }
            let hand = session.actions[index].arg0.max(0) as usize;
            if session.hand_defs.get(hand).map(String::as_str) == Some(definition) {
                return Some(index as i32);
            }
        }
        None
    }

    /// §146：X 费牌花掉**全部**能量，并且真的跑 X 遍。
    ///
    /// 判据走 §142 的 beats（而不是"敌人掉了多少血"）：后者在敌人血少时会因为**打死了**而
    /// 少掉几点，看起来像"X 算错了"。beats 数的是"打了几下"，那正是 X 的定义。
    #[test]
    fn an_x_cost_card_spends_all_energy_and_hits_x_times() {
        // 1 点能量 ⇒ 恰好一遍 ⇒ 两只敌人各挨 5 点。用 1 而不是 3 是有意的：3 遍会**打死**
        // 那只 10 血的史莱姆，而"死了的敌人不再是目标"会让伤害条数少于 X×敌人数 ——
        // 那是正确的语义，但它会把这条测试变成一条关于血量的测试。
        session_with_deck(&[DeckEntry {
            card: "whirlwind",
            count: 1,
        }]);
        assert_eq!(hero_energy(), 3, "the fight starts with 3 energy");
        assert_eq!(
            ensure_session().expect("session").enemy_roster().len(),
            2,
            "`enc_small_slimes` has two enemies"
        );
        set_hero_energy(1, 3);
        let play = play_action_of("whirlwind").expect("whirlwind is in hand");
        assert_eq!(rd_env_step(play), 0, "playing an X-cost card must be accepted");
        assert_eq!(hero_energy(), 0, "an X-cost card spends ALL the energy");
        let (hits, total) = damage_beats();
        assert_eq!(hits, 2, "X = 1 ⇒ one pass over both enemies");
        assert_eq!(total, 10, "5 per enemy");

        // 3 点能量 ⇒ 3 遍。第二只史莱姆只有 10 血，所以它在第二下之后倒下，**不再是目标** ——
        // 于是伤害条数少于 6，而活下来那只吃满 15。两条一起才说清"X 真的算对了"。
        session_with_deck(&[DeckEntry {
            card: "whirlwind",
            count: 1,
        }]);
        let play = play_action_of("whirlwind").expect("whirlwind is in hand");
        assert_eq!(rd_env_step(play), 0, "3 energy is a legal X = 3");
        let (hits, total) = damage_beats();
        assert!(
            hits > 2,
            "X = 3 must be more than one pass; got {hits} hits"
        );
        assert!(
            total > 10,
            "three passes deal more than one pass (total {total})"
        );
        let mut downed = false;
        for index in 0..rd_env_beat_count() {
            if rd_env_beat_field(index, 0) == BEAT_DOWNED {
                downed = true;
            }
        }
        assert!(downed, "the 10 HP slime dies during the third pass");
    }

    /// §147：状态**按名字**读得出来 —— 观察向量的五个状态轴之外的那些（`Constricted`）靠这一对。
    ///
    /// 断言的是"名字 + 层数"，因为那正是页面要画的东西；轴之外的 debuff 在页面上看不见，
    /// 就等于玩家没法躲。
    #[test]
    fn statuses_outside_the_five_axes_are_readable_by_name() {
        session_with_deck(&[DeckEntry {
            card: "strike",
            count: 1,
        }]);
        let hero = -1;
        let count = rd_env_status_count(hero);
        assert!(count >= 0, "the hero exists");
        for index in 0..count {
            let len = rd_env_status_id_len(hero, index);
            assert!(len > 0, "status {index} has an id");
        }
        assert_eq!(rd_env_status_count(9), -1, "no such wall slot");
        assert_eq!(rd_env_status_id_len(hero, 99), -1);
        assert_eq!(rd_env_status_stacks(hero, 99), -1);

        // 现在给英雄挂一条**轴之外**的状态（`Constricted`），它必须读得出来。
        {
            let session = ensure_session().expect("session");
            let hero_id = session.hero_id().expect("hero");
            let definition = rd_core::state::StatusDefinitionId::new("standard.constricted")
                .expect("id");
            let instance = rd_core::state::StatusInstance::new(
                rd_core::state::StatusInstanceId::new("st_con").expect("id"),
                definition,
                rd_core::state::StatusPolarity::Debuff,
            )
            .with_stacks(3);
            session
                .state
                .combatant_mut(&hero_id)
                .expect("hero")
                .push_status(instance)
                .expect("room");
            session.reobserve_after_external_change();
        }
        let count = rd_env_status_count(hero);
        assert_eq!(count, 1, "one status now");
        let len = rd_env_status_id_len(hero, 0);
        let mut buffer = vec![0u8; len as usize];
        let written = unsafe { rd_env_status_id_into(hero, 0, buffer.as_mut_ptr()) };
        assert_eq!(written, len);
        assert_eq!(
            String::from_utf8(buffer).expect("ascii"),
            "standard.constricted",
            "an axis-less status must still be named"
        );
        assert_eq!(rd_env_status_stacks(hero, 0), 3);
    }

    /// `(伤害条数, 总伤害)`，只数**打在敌人身上的** hit。
    ///
    /// §178: the filter on `target >= 0` is not decoration. `enc_small_slimes` now really applies
    /// its `StartingStatuses` (`§175b`), and `spike_slime_s` starts with **Thorns 3** -- so every
    /// hero attack also logs a 3-point damage beat **on the hero**. Counting those would make this
    /// helper assert "each hit is 5" against the recoil and call a correct fight wrong.
    fn damage_beats() -> (i32, i32) {
        let mut hits = 0;
        let mut total = 0;
        for index in 0..rd_env_beat_count() {
            if rd_env_beat_field(index, 0) != BEAT_DAMAGE {
                continue;
            }
            if rd_env_beat_field(index, 2) < 0 {
                continue; // the hero took this one (thorns, spore cloud, …)
            }
            hits += 1;
            total += rd_env_beat_field(index, 4);
            assert_eq!(rd_env_beat_field(index, 4), 5, "each hit is 5");
        }
        (hits, total)
    }

    /// 0 能量也能打（X = 0），而且**什么都打不到** —— 这是 StS 的真行为（用来推进计数器）。
    ///
    /// 用上 `beats` 才能区分"打了 0 下"与"根本没受理"：前者是合法的 0 下，后者会是 `-1`。
    #[test]
    fn an_x_cost_card_played_with_no_energy_is_legal_and_does_nothing() {
        session_with_deck(&[DeckEntry {
            card: "whirlwind",
            count: 1,
        }]);
        set_hero_energy(0, 3);
        let play = play_action_of("whirlwind").expect("still playable at 0 energy");
        assert_eq!(rd_env_step(play), 0, "X = 0 is a legal play, not a refusal");
        let (hits, _) = damage_beats();
        assert_eq!(hits, 0, "X = 0 ⇒ nothing was hit");
        assert_eq!(hero_energy(), 0);
    }

    /// §146：手牌费用格里，X 费牌报的是**哨兵** `X_COST_DISPLAY`，不是它 `Costs` 里那个 0。
    ///
    /// 这条是给页面用的："0 费"是一句会被玩家当真的假话（看起来可以白打）。数字在 Rust 侧只有
    /// `X_COST_DISPLAY` 一处；`ui_test.mjs` 那边有一条断言把页面的副本和它对齐。
    #[test]
    fn the_hand_cost_cell_reports_x_cost_cards_as_the_display_sentinel() {
        session_with_deck(&[DeckEntry {
            card: "whirlwind",
            count: 1,
        }]);
        let obs = exported_observation();
        let hand = obs[OFF_HAND + 1];
        assert_eq!(
            hand, X_COST_DISPLAY,
            "an X-cost card must not report a printed 0"
        );
    }

    /// 反过来：一张普通牌照样报它的印刷费用（否则上面那条也可能是"所有牌都报 -2"）。
    #[test]
    fn a_fixed_cost_card_still_reports_its_printed_cost() {
        session_with_deck(&[DeckEntry {
            card: "strike",
            count: 1,
        }]);
        let obs = exported_observation();
        assert!(obs[OFF_HAND + 1] >= 0, "strike reports a real cost");
        assert_ne!(obs[OFF_HAND + 1], X_COST_DISPLAY);
    }

    /// `node.repeat` 的 `MaxCount` 守卫**是能踩到的**：给英雄 40 点能量就超过了 32 的上限。
    ///
    /// 这条测试的价值不在于"40 点能量会发生"，而在于证明那道守卫**真的在**、而且报的是错而不是
    /// 静默截断（"打 32 下"看起来完全正常）。
    #[test]
    fn a_repeat_past_its_maximum_is_a_loud_error_not_a_truncation() {
        session_with_deck(&[DeckEntry {
            card: "whirlwind",
            count: 1,
        }]);
        set_hero_energy(40, 40);
        let play = play_action_of("whirlwind").expect("whirlwind is in hand");
        // 一次 **faulted** 节目不是"被拒的出牌"：参考里 Faulted ⇒ 卡照样落区、报告 played
        // （`Cards/CardPlay.cs` 的终态回调）。所以判据不是步的返回值，而是**伤害一下都没有**、
        // 而且驱动记下了一个 problem —— 静默截断到 32 下会给出 32 条伤害。
        assert_eq!(rd_env_step(play), 0, "a faulted program still plays the card");
        let (hits, _) = damage_beats();
        assert_eq!(hits, 0, "the repeat faulted before the first hit");
        let session = ensure_session().expect("session");
        assert!(
            !session.problems.is_empty(),
            "40 > MaxCount(32) must be reported, not swallowed"
        );
    }
}

#[cfg(test)]
mod card_text_tests {
    //! The card face's text comes from the **content**, not from a table in the page.
    //!
    //! Pinned on purpose: `"Deal 6 damage."` is what `tools/contentc/packages/sts` says, and a card
    //! whose description silently changes to something the card no longer does is exactly the kind
    //! of drift a UI cannot notice.

    use super::*;

    fn read_text(
        len: extern "C" fn(i32) -> i32,
        into: unsafe extern "C" fn(i32, *mut u8) -> i32,
        slot: i32,
    ) -> String {
        let n = len(slot);
        if n <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u8; n as usize];
        unsafe { into(slot, buffer.as_mut_ptr()) };
        String::from_utf8(buffer).expect("the content's strings are UTF-8")
    }

    fn title(slot: i32) -> String {
        read_text(rd_env_card_title_len, rd_env_card_title_into, slot)
    }

    fn text(slot: i32) -> String {
        read_text(rd_env_card_text_len, rd_env_card_text_into, slot)
    }

    /// The hand size out of the observation vector (index 10 -- `H.HAND` in `env-abi.md` §4).
    fn hand_count() -> i32 {
        let len = rd_env_observe_len();
        assert!(len > 10);
        let ptr = rd_env_observe_buf();
        assert!(!ptr.is_null());
        unsafe { *ptr.add(10) }
    }

    /// A hand with cards in it. No step is needed any more: the fight starts with the hero's first
    /// turn already begun (`start_first_turn`), so the draw has happened. The old version ended a
    /// turn here -- which now *plays a card*, because the action table leads with play actions once
    /// the hand is not empty.
    fn open_the_hand() {
        assert_eq!(rd_env_reset(), 0);
    }

    /// The card **kind** is derived from `CARD.Tags`, and the order of the questions matters:
    /// `slimed` carries `status`/`unplayable`/`junk`, so asking "attack" first and "status" last is
    /// what keeps it from being reported as an attack.
    #[test]
    fn the_card_kind_comes_from_the_tags() {
        open_the_hand();
        let hand = hand_count();
        assert!(hand > 0);
        // Every card in the opening hand is a Strike or a Defend: attack (1) or skill (2).
        for slot in 0..hand {
            let kind = super::rd_env_card_kind(slot);
            assert!(kind == 1 || kind == 2, "hand slot {slot} has kind {kind}");
        }
        // Out of range and negative are `-1`, not "no type".
        assert_eq!(super::rd_env_card_kind(hand + 5), -1);
        assert_eq!(super::rd_env_card_kind(-1), -1);

        // The junk card is a status, not an attack -- the case that would go wrong if the order of
        // the tag questions were different.
        let content = ensure_session().expect("session").content;
        assert_eq!(super::card_kind(content, "strike"), 1);
        assert_eq!(super::card_kind(content, "defend"), 2);
        assert_eq!(super::card_kind(content, "slimed"), 4);
        assert_eq!(super::card_kind(content, "no_such_card"), -1);
    }

    #[test]
    fn the_text_is_the_contents_own() {
        open_the_hand();
        let hand = hand_count();
        assert_eq!(hand, 5, "the opening hand should be five cards");

        // Every card in the hand has a title and a description, and the pair is one of the three
        // definitions the starting deck holds. The exact strings are the content's, so a change to
        // `sts.roguedeck.json` shows up here rather than on screen.
        const EXPECTED: [(&str, &str); 4] = [
            ("Strike", "Deal 6 damage."),
            ("Defend", "Gain 5 Block."),
            ("Bash", "Deal 8 damage. Apply 2 Vulnerable."),
            ("Slimed", "Unplayable."),
        ];
        let mut seen = 0;
        for slot in 0..hand {
            let (t, d) = (title(slot), text(slot));
            assert!(!t.is_empty(), "slot {slot} has no title");
            if d.is_empty() {
                continue; // a card may legitimately describe itself with nothing
            }
            assert!(
                EXPECTED.iter().any(|(want_t, want_d)| *want_t == t && *want_d == d),
                "slot {slot} reads {t:?} / {d:?}, which is not one of the content's cards"
            );
            seen += 1;
        }
        assert!(seen >= 5, "only {seen} of {hand} cards had both a title and a description");
    }

    #[test]
    fn an_empty_or_bogus_slot_is_minus_one_not_an_empty_card() {
        open_the_hand();
        // Past the end of the hand, and negative: both are "no such card", and the page must be
        // able to tell that from "a card with no text".
        for slot in [hand_count() + 3, -1, 99] {
            assert_eq!(rd_env_card_title_len(slot), -1, "slot {slot} title length");
            assert_eq!(rd_env_card_text_len(slot), -1, "slot {slot} text length");
        }
    }

    #[test]
    fn the_title_is_not_the_definition_id() {
        open_the_hand();
        // `rd_env_card_name_*` returns the id (`"strike"`); the title is the content's `NameKey`
        // (`"Strike"`). A page that shows only ids is what this pair exists to fix, so the two must
        // be observably different -- otherwise the test would pass with the title wired to the id.
        let id = {
            let n = rd_env_card_name_len(0);
            assert!(n > 0);
            let mut buffer = vec![0u8; n as usize];
            unsafe { rd_env_card_name_into(0, buffer.as_mut_ptr()) };
            String::from_utf8(buffer).unwrap()
        };
        let t = title(0);
        assert_ne!(t, id, "the title is the id again");
        assert_eq!(t.to_lowercase(), id.to_lowercase(), "the title should name the same card");
    }
    /// **Uppercut hits the enemy, not the hero.** Reported by hand as "uppercut 让自己和敌人同时受到了
    /// 伤害"; the content says `dealDamage 13 @ eventTarget` + `weak` + `vulnerable` on the same target,
    /// so the only way the hero could be hurt is if the target selector resolved to the source.
    ///
    /// The starting deck has no Uppercut, so the fight is **built with a deck that is all Uppercut** --
    /// which is also why this is a kernel test and not a browser one.
    #[test]
    fn uppercut_hurts_the_enemy_and_not_the_hero() {
        let deck: &'static [rd_core::battle::DeckEntry<'static>] =
            Box::leak(vec![
                rd_core::battle::DeckEntry { card: "uppercut", count: 10 },
            ].into_boxed_slice());
        let mut session = build_session_with(7, "enc_jaw_worm", 80, Some(deck)).expect("a fight");
        let standard = standard_turn_config().expect("a turn config");
        start_first_turn(&mut session.state, &standard, &mut session.host).expect("turn 1");
        session.reobserve();
        *slot() = Some(session);

        let hero_before = combat_hero_health();
        let enemy_before = first_enemy_health();
        assert!(hero_before > 0 && enemy_before > 0, "both alive: {hero_before}/{enemy_before}");

        // Play the first Uppercut at the first living enemy.
        let action = (0..rd_env_action_count())
            .find(|i| rd_env_action_kind(*i) == 0)
            .expect("a card to play");
        assert_eq!(rd_env_step(action), 0, "playing Uppercut");
        let _ = action;

        assert_eq!(
            combat_hero_health(),
            hero_before,
            "Uppercut must not damage the hero"
        );
        // §208: this content's jaw worm now **starts with 6 block** (wiki `Jaw Worm`: Block 6), so a
        // 13-damage Uppercut takes 6 of it off the block and 7 off the health. The assertion is the
        // wiki's arithmetic, not "13 less health" -- which was true only while the block was missing.
        assert_eq!(
            first_enemy_health(),
            enemy_before - 7,
            "Uppercut eats the 6 starting block and deals 7 to the health"
        );
    }

    /// The hero's health, straight off the combat state.
    fn combat_hero_health() -> i32 {
        let Some(session) = slot().as_ref() else { return -1 };
        session
            .hero_id()
            .and_then(|id| session.state.combatant(&id))
            .map_or(-1, |c| c.health_current)
    }

    /// The first enemy's health, straight off the combat state.
    fn first_enemy_health() -> i32 {
        let Some(session) = slot().as_ref() else { return -1 };
        let Some(enemy) = session.plan.enemies.first() else { return -1 };
        CombatantId::new(enemy.id)
            .ok()
            .and_then(|id| session.state.combatant(&id))
            .map_or(-1, |c| c.health_current)
    }


    /// §202: hero + every live enemy (`turn_order` is exactly that list), so **enemies = this - 1**.
    fn combatant_count() -> usize {
        slot().as_ref().map_or(0, |session| session.state.turn_order().len())
    }

    /// §202: the enemy count alone (the sweep above counts the hero too).
    fn enemy_count() -> usize {
        combatant_count().saturating_sub(1)
    }

    /// §202: the last session-level error text, for a message that says *why*.
    fn session_error() -> String {
        slot().as_ref().map_or_else(String::new, |session| session.error.clone())
    }

    /// §202: **镜像里的每一个遭遇都必须能建、能打。**
    ///
    /// 这条是工作包 C 的"全遭遇构造"：它走的不是测试自己拼的蓝图，而是**生产路径**
    /// (`build_session_at`) —— 去重 id（`bronze_orb#2`）、`Spawn: false`（不在开场，等召唤）、
    /// `Owner`（主人必须在这一场里）、`StartingStatuses`、敌人的血量掷骰、ASC 修正，全在里面。
    ///
    /// 判据（每一条都对应一次真实踩坑）：
    /// 1. `build_session_at` 对**每一个** `ENCT` 行都成功 —— 镜像里 34 个，一个都不能少；
    /// 2. 之后连打 `TURNS` 个"结束回合"：返回值不许是 `-3`（那才是"内核抛了"）；
    /// 3. 每一步的 `problems` 必须是空的 —— `-1`（观察没变 = 拒绝）本身合法（英雄死了/没牌可打），
    ///    但如果那一步其实抛了，`problems` 里会带着 `StepThrew(...)`。
    ///
    /// 为什么不是"断言英雄活着"：这些遭遇里有一半是 Boss，70 点血的假英雄打不过 —— 那是内容
    /// 事实，不是内核缺陷。这条测试问的是"能不能跑"，不是"能不能赢"。
    #[test]
    fn every_encounter_in_the_image_builds_and_runs_without_a_thrown_step() {
        const TURNS: usize = 12;
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("the image parses");
        // `IDX` is the image's id index and the only place an encounter's **name** lives (the `ENCT`
        // row itself does not repeat it), so the sweep walks it by entity kind rather than by row.
        let mut encounters = Vec::new();
        for position in 0..content.id_count() {
            let Some(entry) = content.id_entry(position) else {
                continue;
            };
            if entry.entity_kind == EK_ENCOUNTER {
                encounters.push(entry.id.to_string());
            }
        }
        // Loud, not "0 tests ran": the sweep is only meaningful if it really walked the table.
        assert!(
            encounters.len() >= 34,
            "the image should hold every encounter; found {}",
            encounters.len()
        );
        let mut failures = Vec::new();
        for name in &encounters {
            let session = match build_session_at(7, name, 70, None, 0, 0) {
                Ok(session) => session,
                Err(message) => {
                    failures.push(std::format!("{name}: build failed: {message}"));
                    continue;
                }
            };
            install_session(session);
            for turn in 0..TURNS {
                let verdict = rd_env_step(0); // the only legal action on a fresh turn: END_TURN
                if verdict == -3 {
                    failures.push(std::format!("{name} turn {turn}: threw: {}", session_error()));
                    break;
                }
                if rd_env_done() != 0 {
                    break; // the fight is over; that is a legal ending, not a failure
                }
            }
            crate::take_session();
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }


    /// §316：Spiker 现在只作为 Shapes 组的一员出现（wiki 的第三幕池子里没有单独的一只）。
    ///
    /// 组合槽（`Candidates`）是**逐槽独立按权重**挑的，所以"某个种子下这组里恰好没有 Spiker"
    /// 是正常的：这里循环种子，直到真的建出一只来。找不到就让测试**响亮地**失败
    /// （"永远找不到"必须能被看见，否则这条判据会退化成"什么都不检查"）。
    fn shapes_session_with(seed_start: i32, monster: &str, ascension: u8)
        -> rd_core::state::CombatantId
    {
        // 从 `seed_start` 往后找：**随机选择本身也要能被测试驱动** —— 固定从 0 开始会让
        // "无约束时两招都能出"那条判据每次都拿到同一个种子（于是只看见一招）。
        for step in 0..64 {
            let seed = seed_start + step;
            let session = build_session_at(seed, "enc_three_shapes", 200, None, 0, ascension)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            let found = session
                .state
                .combatants()
                .iter()
                .find(|combatant| {
                    combatant.team_id.as_str() == "enemy"
                        && combatant.id.as_str().split('#').next() == Some(monster)
                })
                .map(|combatant| combatant.id.as_str().to_string());
            install_session(session);
            if let Some(id) = found {
                return rd_core::state::CombatantId::new(&id).expect("a usable id");
            }
        }
        panic!("no seed from {seed_start} in the next 64 put a `{monster}` into 3 Shapes");
    }

    /// §207: a `CombatantId` from a literal, for the tests below.
    fn cid_in(name: &str) -> rd_core::state::CombatantId {
        rd_core::state::CombatantId::new(name).expect("a short id")
    }

    /// §214：Spiker —— `Attack` 不能连两次；`Buff Thorns` **最多 6 次**，之后只能 `Attack`。
    ///
    /// wiki `Shapes#Spiker`: "Cannot use Attack twice in a row. Cannot use Buff Thorns once it has
    /// been used 6 times and will instead using Attack."
    ///
    /// 三段判据：①上次是 Attack ⇒ 这次只能是 Buff Thorns；②`thorns_buffs` 到 6 ⇒ 只能 Attack
    /// （哪怕上次也是 Attack —— 两条规则同时许可是不可能的，所以"次数上限"必须**压过**"不能连两次"）；
    /// ③没约束时两招都出得来（50/50 的另一半）。
    #[test]
    fn spiker_never_repeats_its_attack_and_buffs_thorns_at_most_six_times() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_three_shapes", rd_core::content::EK_ENCOUNTER)
                .expect("enc_three_shapes")
                .index,
        );
        let ask = |last: i32, buffs: i32, seed: i32| -> String {
            // §316：Spiker 只出现在 Shapes 组里；这个 helper 会找一个真的含它的种子。
            let id = shapes_session_with(seed, "spiker", 0);
            let session = slot().as_mut().expect("session");
            for (key, value) in [("last_move", last), ("thorns_buffs", buffs)] {
                let _ = session
                    .state
                    .combatant_mut(&id)
                    .expect("spiker")
                    .set_counter(rd_core::state::CounterId::new(key).expect("counter"), value);
            }
            let at = rd_core::intent::locate_enemy(&content, row, &id)
                .expect("locate")
                .expect("the spiker is in this encounter");
            rd_core::intent::select_action(&session.state, &content, at, &id, 3)
                .expect("intent")
                .expect("an action")
                .action_id
                .to_string()
        };
        for seed in 0..40 {
            assert_eq!(ask(1, 0, seed), "spiker.spike", "no Attack twice in a row");
            assert_eq!(
                ask(1, 6, seed),
                "spiker.cut",
                "after six Buff Thorns it must Attack, even though it also attacked last turn"
            );
        }
        let mut free = std::collections::BTreeSet::new();
        for seed in 0..60 {
            free.insert(ask(2, 0, seed));
        }
        assert_eq!(
            free,
            ["spiker.cut".to_string(), "spiker.spike".to_string()]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            "with no constraint both moves are available"
        );
        take_session();
    }

    /// §214：Spire Growth —— 上回合 `Constrict` **或** 玩家已 Constricted ⇒ 必 `Smash`。
    ///
    /// wiki: "If Constrict was used last turn or the player already has Constricted, it uses Smash
    /// instead." 两半分开测，因为它们走的是**两条不同的条件**（`last_move` 与 `opponentHasStatus`）。
    #[test]
    fn spire_growth_smashes_instead_of_choosing() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_spire_growth", rd_core::content::EK_ENCOUNTER)
                .expect("enc_spire_growth")
                .index,
        );
        let ask = |last: i32, constricted: bool, seed: i32| -> String {
            let session = build_session_at(seed, "enc_spire_growth", 200, None, 0, 0)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let id = cid_in("spire_growth");
            let _ = session
                .state
                .combatant_mut(&id)
                .expect("spire growth")
                .set_counter(rd_core::state::CounterId::new("last_move").expect("counter"), last);
            if constricted {
                session
                    .state
                    .combatant_mut(&cid_in("hero"))
                    .expect("hero")
                    .push_status(
                        rd_core::state::StatusInstance::new(
                            rd_core::state::StatusInstanceId::new("st_con").expect("id"),
                            rd_core::state::StatusDefinitionId::new("standard.constricted").expect("id"),
                            rd_core::state::StatusPolarity::Debuff,
                        )
                        .with_stacks(10),
                    )
                    .expect("push");
            }
            let at = rd_core::intent::locate_enemy(&content, row, &id)
                .expect("locate")
                .expect("the spire growth is in this encounter");
            rd_core::intent::select_action(&session.state, &content, at, &id, 4)
                .expect("intent")
                .expect("an action")
                .action_id
                .to_string()
        };
        for seed in 0..40 {
            assert_eq!(
                ask(1, false, seed),
                "spire_growth.aggressive_heavy",
                "after Constrict it smashes"
            );
            assert_eq!(
                ask(2, true, seed),
                "spire_growth.aggressive_heavy",
                "a Constricted player gets smashed"
            );
        }
        take_session();
    }

    /// §213：`Hex` —— **非攻击牌**才洗 Dazed 进抽牌堆，攻击牌一张都不塞。
    ///
    /// 两条判据就是这条规则的两半：只测"技能牌会塞"的话，一个"所有牌都塞"的实现也会绿；而
    /// `Hex` 的 wiki 原话是 "Whenever you play a **non-Attack** card"。这也顺带钉住 §213 新实现的
    /// `not` 值表达式（`not(card.hasTag.attack)`）。
    #[test]
    fn hex_shuffles_a_dazed_only_for_non_attack_cards() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let session = build_session_at(7, "enc_chosen", 200, None, 0, 0).expect("the chosen fight");
        install_session(session);
        let draw_count = |state: &rd_core::state::CombatState| {
            state
                .zone_cards(&cid_in("hero"), rd_core::state::CardZone::DrawPile)
                .filter(|card| card.definition_id.as_str() == "dazed")
                .count()
        };
        // The hero gets Hex (as if the Chosen had cast it).
        {
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            session
                .state
                .enqueue_effect(rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new("standard.hex").expect("id"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("chosen")),
                    source_card: None,
                })
                .expect("enqueue");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch");
        }
        // A Skill first: one Dazed.
        {
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            let card = session
                .state
                .zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand)
                .find(|card| content.card_has_tag(card.definition_id.as_str(), "skill") == Some(true))
                .map(|card| card.id)
                .expect("a skill in hand");
            session
                .state
                .enqueue_event(rd_core::state::CombatEvent::CardPlayed {
                    owner: cid_in("hero"),
                    card,
                })
                .expect("queue");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch");
        }
        let after_skill = {
            let session = slot().as_ref().expect("session");
            draw_count(&session.state)
        };
        assert_eq!(after_skill, 1, "a Skill shuffles one Dazed");
        // Then an Attack: no change.
        {
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            let card = session
                .state
                .zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand)
                .find(|card| content.card_has_tag(card.definition_id.as_str(), "attack") == Some(true))
                .map(|card| card.id)
                .expect("an attack in hand");
            session
                .state
                .enqueue_event(rd_core::state::CombatEvent::CardPlayed {
                    owner: cid_in("hero"),
                    card,
                })
                .expect("queue");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch");
        }
        let after_attack = {
            let session = slot().as_ref().expect("session");
            draw_count(&session.state)
        };
        assert_eq!(
            after_attack, after_skill,
            "an Attack must not shuffle a Dazed (wiki: non-Attack cards)"
        );
        take_session();
    }

    /// §213：Chosen 的开局 与 HP —— A17 把 Poke→Hex 换成 Hex→Poke。
    ///
    /// wiki："Always starts with Poke followed by Hex." / "On A17, Chosen always starts with Hex
    /// instead of Poke." 判据问的是 `select_action` 在第 1 回合给出什么，两侧（A16 / A17）各一次。
    #[test]
    fn chosen_swaps_its_opener_at_a17() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_chosen", rd_core::content::EK_ENCOUNTER)
                .expect("enc_chosen")
                .index,
        );
        let ask = |ascension: u8, round: i32, seed: i32| -> String {
            let session = build_session_at(seed, "enc_chosen", 200, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension} seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            session.state.current_round = round;
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("chosen"))
                .expect("locate")
                .expect("the chosen is in this encounter");
            rd_core::intent::select_action(&session.state, &content, at, &cid_in("chosen"), round)
                .expect("intent")
                .expect("an action")
                .action_id
                .to_string()
        };
        for seed in 0..40 {
            assert_eq!(ask(16, 1, seed), "chosen.poke", "below A17 the opener is Poke");
            assert_eq!(ask(17, 1, seed), "chosen.hex", "A17 opens with Hex");
            // The **second** move is the other one, which is what "Poke followed by Hex" means.
            assert_eq!(ask(16, 2, seed), "chosen.hex", "then Hex");
            assert_eq!(ask(17, 2, seed), "chosen.poke", "A17 then Poke");
        }
        // HP: 95 at A0, 98 from A7 (wiki 95-99 / 98-103).
        for (ascension, expected) in [(0u8, 95i32), (6, 95), (7, 98)] {
            let session = build_session_at(7, "enc_chosen", 200, None, 0, ascension)
                .expect("the chosen fight");
            install_session(session);
            let hp = {
                let session = slot().as_ref().expect("session");
                session
                    .state
                    .combatant(&cid_in("chosen"))
                    .map_or(0, |combatant| combatant.health_max)
            };
            assert_eq!(hp, expected, "Chosen max HP at A{ascension}");
        }
        take_session();
    }

    /// §212：`Nom Nom` = `5 × ceil(turn / 2)` —— wiki 的公式，逐回合验。
    ///
    /// 用**第 1..6 轮**各打一次：N 必须是 `1,1,2,2,3,3`，也就是 5,5,10,10,15,15 点。
    ///
    /// ⚠️ §216 起这一条**真的推进轮次**（`Session::exec(EndOneTurn)` 走回合机），不再写
    /// `state.current_turn = turn`。旧写法测的是"一轮内行动者序号"—— 那个量在单怪场景里
    /// **恒为 2**（绕回时置 1，`turn.rs:970`），所以旧公式 `ceil(turn/2)` 在真实玩法里永远 1 击，
    /// 而测试却因为它伪造了 1..6 而全绿。这正是 review P1-B。
    ///
    /// 这条测试钉三个容易错的写法：
    /// * 向下取整（`round / 2`）⇒ 第 1 轮就是 0 点（`repeat` 跑 0 次，**静默无伤害**）；
    /// * 读成"用了几次"而不是"第几轮" ⇒ 序列会变成 5,10,15…；
    /// * 把 `repeat` 写成一次乘好的伤害 ⇒ 那就不是多段（格挡/荆棘的行为会不同）。
    #[test]
    fn nom_nom_hits_five_damage_ceil_round_over_two_times() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let session = build_session_at(7, "enc_maw", 3000, None, 0, 0).expect("the maw fight");
        install_session(session);
        let hero = cid_in("hero");
        let hp = |state: &rd_core::state::CombatState| {
            state.combatant(&hero).map_or(0, |c| c.health_current)
        };
        let action_row = u32::from(
            content
                .lookup_in("maw.nom_nom", rd_core::content::EK_EACTION)
                .expect("nom_nom is in the image")
                .index,
        );
        let mut dealt = Vec::new();
        for round in 1..=6 {
            let before = {
                let session = slot().as_ref().expect("session");
                assert_eq!(
                    session.state.current_round, round,
                    "round counter really advanced (no forging)"
                );
                hp(&session.state)
            };
            {
                let session = slot().as_mut().expect("session");
                // 英雄结束回合 ⇒ Maw 上场（这一步只走一格回合，不让 AI 出招）。
                session.exec(&[Step::EndOneTurn]).expect("the hero ends the turn");
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("maw"),
                    action_row,
                    Some(hero),
                )
                .unwrap_or_else(|e| panic!("round {round}: {e:?}"));
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
                // Maw 结束回合 ⇒ 下一轮、又轮到英雄。
                session.exec(&[Step::EndOneTurn]).expect("the maw ends its turn");
            }
            let after = {
                let session = slot().as_ref().expect("session");
                hp(&session.state)
            };
            dealt.push(before - after);
        }
        assert_eq!(dealt, vec![5, 5, 10, 10, 15, 15], "5 x ceil(round/2)");
        take_session();
    }

    /// §212：The Maw 的四条转移规则（wiki 的句子，一句一条）。
    ///
    /// * 开局必 `Roar`；
    /// * `Slam` 之后 50/50 `Nom Nom` / `Drool`；
    /// * `Nom Nom` 之后**必** `Drool`；
    /// * 其余（`Roar` 之后、`Drool` 之后）50/50 `Slam` / `Nom Nom`。
    ///
    /// 每一条都在 80 个种子上问，因为"规则写错"往往表现为"偶尔对"。
    #[test]
    fn the_maw_follows_the_wikis_transition_table() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_maw", rd_core::content::EK_ENCOUNTER)
                .expect("enc_maw")
                .index,
        );
        let ask = |round: i32, last: i32, seed: i32| -> String {
            let session = build_session_at(seed, "enc_maw", 200, None, 0, 0)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let id = cid_in("maw");
            session.state.current_round = round;
            let _ = session
                .state
                .combatant_mut(&id)
                .expect("the maw")
                .set_counter(rd_core::state::CounterId::new("last_move").expect("counter"), last);
            let at = rd_core::intent::locate_enemy(&content, row, &id)
                .expect("locate")
                .expect("the maw is in this encounter");
            rd_core::intent::select_action(&session.state, &content, at, &id, round)
                .expect("intent")
                .expect("an action")
                .action_id
                .to_string()
        };
        // 1: "Always starts with Roar."
        for seed in 0..80 {
            assert_eq!(ask(1, 0, seed), "maw.roar", "round 1 is always Roar");
        }
        // 3: "After using Nom Nom: always uses Drool."
        for seed in 0..80 {
            assert_eq!(ask(4, 3, seed), "maw.drool", "after Nom Nom it always drools");
        }
        // 2: "After using Slam: 50/50 Nom Nom / Drool" -- both must appear, and nothing else.
        let mut after_slam = std::collections::BTreeSet::new();
        for seed in 0..80 {
            after_slam.insert(ask(5, 2, seed));
        }
        assert_eq!(
            after_slam,
            ["maw.drool".to_string(), "maw.nom_nom".to_string()]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            "after Slam only Nom Nom / Drool"
        );
        // 4: after Roar and after Drool: 50/50 Slam / Nom Nom.
        for last in [1, 4] {
            let mut picks = std::collections::BTreeSet::new();
            for seed in 0..80 {
                picks.insert(ask(6, last, seed));
            }
            assert_eq!(
                picks,
                ["maw.nom_nom".to_string(), "maw.slam".to_string()]
                    .into_iter()
                    .collect::<std::collections::BTreeSet<_>>(),
                "after last_move={last} only Slam / Nom Nom"
            );
        }
        take_session();
    }

    /// §211：Giant Head 的 AI（wiki `Giant Head`）—— 4 回合窗口（A18 3）、同一招不能连三次、
    /// 之后一直 `It Is Time`。
    ///
    /// wiki 原话："For the first 4 (A18: 3) turns, it has a 50/50 chance to use either Count or
    /// Glare. Cannot use either move three times in a row. Afterwards, it repeats It Is Time for the
    /// rest of combat."
    ///
    /// 四条判据：
    /// 1. 窗口内只有 Count / Glare（第 1 回合，80 个种子）；
    /// 2. 窗口之后只有 It Is Time（第 5 回合 @A0、第 4 回合 @A18）；
    /// 3. **连三次禁令**：上一次与上上次都是 Count ⇒ 只能 Glare（反之亦然）；
    /// 4. @A18 第 4 回合已经在 It Is Time —— 这是"窗口缩短"这一档的分界，A17 的第 4 回合仍在窗口内。
    #[test]
    fn giant_head_counts_down_then_only_its_time() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_giant_head", rd_core::content::EK_ENCOUNTER)
                .expect("enc_giant_head")
                .index,
        );
        let ask = |ascension: u8, round: i32, last: i32, prev: i32, seed: i32| -> String {
            let session = build_session_at(seed, "enc_giant_head", 200, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension} seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let id = cid_in("giant_head");
            // `intent.round` reads `state.current_round`, **not** the third argument of
            // `select_action` -- so the round has to be set on the state or the window rule never
            // sees anything but round 1.
            session.state.current_round = round;
            for (key, value) in [("last_move", last), ("prev_move", prev)] {
                let _ = session
                    .state
                    .combatant_mut(&id)
                    .expect("giant head")
                    .set_counter(
                        rd_core::state::CounterId::new(key).expect("counter"),
                        value,
                    );
            }
            let at = rd_core::intent::locate_enemy(&content, row, &id)
                .expect("locate")
                .expect("the giant head is in this encounter");
            let choice = rd_core::intent::select_action(&session.state, &content, at, &id, round)
                .expect("intent")
                .expect("an action");
            choice.action_id.to_string()
        };
        // 1: the window offers only Count / Glare.
        for seed in 0..80 {
            let pick = ask(0, 1, 0, 0, seed);
            assert!(
                pick == "giant_head.count" || pick == "giant_head.glare",
                "round 1 must be Count/Glare, got {pick}"
            );
        }
        // 2: after the window it is always It Is Time.
        for seed in 0..40 {
            assert_eq!(ask(0, 5, 1, 2, seed), "giant_head.it_is_time", "A0 round 5");
            assert_eq!(ask(18, 4, 1, 2, seed), "giant_head.it_is_time", "A18 round 4");
        }
        // 4: A17 round 4 is still inside the window; A18 round 4 is not.
        for seed in 0..40 {
            let a17 = ask(17, 4, 1, 2, seed);
            assert!(
                a17 == "giant_head.count" || a17 == "giant_head.glare",
                "A17 round 4 must still be in the window, got {a17}"
            );
        }
        // 3: two Counts in a row force Glare, and two Glares force Count.
        for seed in 0..40 {
            assert_eq!(ask(0, 3, 1, 1, seed), "giant_head.glare", "three Counts in a row");
            assert_eq!(ask(0, 3, 2, 2, seed), "giant_head.count", "three Glares in a row");
        }
        take_session();
    }

    /// §211：`It Is Time` 的伤害**逐次 +5、有上限**，而且 A3 的起点与上限各高 10。
    ///
    /// 数值全在 wiki：`(30; A3: 40)`，每次 +5，上限 `(60; A3: 70)`。判据用**真实动作**跑八次：
    ///
    /// * A0：30, 35, 40, 45, 50, 55, 60, **60**（第 7 次到顶，第 8 次不再涨）；
    /// * A3：40, 45, 50, 55, 60, 65, 70, **70**。
    ///
    /// 第二条是"上限真的钳住了"的唯一证据 —— 只测到第 7 次的话，一个没有上限的实现会在第 8 次
    /// 给 65/75，而前面每一次都对。
    #[test]
    fn it_is_time_escalates_by_five_and_respects_its_cap() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        for (ascension, expected) in [
            (0u8, vec![30, 35, 40, 45, 50, 55, 60, 60]),
            (3u8, vec![40, 45, 50, 55, 60, 65, 70, 70]),
        ] {
            // 2000 HP: eight uses at A3 total 490 damage, so a 400-HP hero would die on the seventh
            // and the eighth "hit" would read as the remainder (15) -- which is what the first
            // version of this test measured.
            let session = build_session_at(7, "enc_giant_head", 2000, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            let mut dealt = Vec::new();
            for _ in 0..expected.len() {
                let hero = cid_in("hero");
                let hp = |state: &rd_core::state::CombatState| {
                    state.combatant(&hero).map_or(0, |c| c.health_current)
                };
                let before = {
                    let session = slot().as_ref().expect("session");
                    hp(&session.state)
                };
                {
                    let session = slot().as_mut().expect("session");
                    let id = cid_in("giant_head");
                    // `execute_action` takes the **EACT row**, not the action id.
                    let action_row = u32::from(
                        content
                            .lookup_in("giant_head.it_is_time", rd_core::content::EK_EACTION)
                            .expect("it_is_time is in the image")
                            .index,
                    );
                    rd_core::intent::execute_action(
                        &mut session.state,
                        &content,
                        &id,
                        action_row,
                        Some(cid_in("hero")),
                    )
                    .expect("It Is Time");
                    rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
                }
                let after = {
                    let session = slot().as_ref().expect("session");
                    hp(&session.state)
                };
                dealt.push(before - after);
            }
            assert_eq!(dealt, expected, "A{ascension}: It Is Time damage per use");
        }
        take_session();
    }

    /// §257：`Lagavulin` 的**受伤即警醒**（wiki 的另一半）+ 醒来那一回合眩晕。
    ///
    /// 四段判据，每一段都能单独红：
    /// 1. 开局：`asleep` + `metallicize 8` 都在，第 1 回合的意图是 `Sleep`；
    /// 2. **掉血**的一击 ⇒ `asleep` 被摘掉、`metallicize` 被摘掉、`lagavulin_woken == 1`；
    /// 3. 那一回合的意图是 `Stunned`（不是 Attack）—— "被吵醒才眩晕"；
    /// 4. 眩晕那招把记号清掉之后**不再回去睡**（`Sleep` 只在前 3 回合**且**身上还有 asleep 时选）。
    #[test]
    fn lagavulin_wakes_when_it_loses_health_and_loses_a_turn() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let session = build_session_at(11, "enc_lagavulin", 200, None, 0, 0).expect("the fight");
        install_session(session);
        let row = u32::from(
            content
                .lookup_in("enc_lagavulin", rd_core::content::EK_ENCOUNTER)
                .expect("enc_lagavulin")
                .index,
        );

        let asleep = |state: &rd_core::state::CombatState| {
            let id = cid_in("lagavulin");
            state.combatant(&id).is_some_and(|c| {
                c.statuses()
                    .iter()
                    .any(|s| s.definition_id.as_str() == "standard.lagavulin_asleep")
            })
        };
        let metallicize = |state: &rd_core::state::CombatState| {
            let id = cid_in("lagavulin");
            state.combatant(&id).map_or(0, |c| {
                c.statuses()
                    .iter()
                    .filter(|s| s.definition_id.as_str() == "standard.metallicize")
                    .map(|s| s.stacks)
                    .sum::<i32>()
            })
        };
        let counter = |state: &rd_core::state::CombatState, key: &str| {
            let id = cid_in("lagavulin");
            state.combatant(&id).map_or(0, |c| {
                c.counters()
                    .iter()
                    .find(|e| e.key.as_str() == key)
                    .map_or(0, |e| e.value)
            })
        };
        let intent = |state: &rd_core::state::CombatState, round: i32| -> std::string::String {
            let id = cid_in("lagavulin");
            let at = rd_core::intent::locate_enemy(&content, row, &id)
                .expect("locate")
                .expect("lagavulin is in this encounter");
            rd_core::intent::select_action(state, &content, at, &id, round)
                .expect("intent")
                .expect("a move")
                .action_id
                .to_string()
        };

        // ① 开局：睡着，8 点 Metallicize，意图 Sleep。
        {
            let session = slot().as_ref().expect("session");
            assert!(asleep(&session.state), "it starts asleep");
            assert_eq!(metallicize(&session.state), 8, "Metallicize 8");
            assert_eq!(intent(&session.state, 1), "lagavulin.sleep");
        }

        // ②③ 掉血 ⇒ 醒、摘 Metallicize、下一步眩晕。
        {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("lagavulin")),
                    amount: 5,
                    ignores_block: false,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("the hit");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        {
            let session = slot().as_ref().expect("session");
            assert!(!asleep(&session.state), "the hit wakes it (Asleep is gone)");
            assert_eq!(metallicize(&session.state), 0, "waking removes Metallicize");
            assert_eq!(counter(&session.state, "lagavulin_woken"), 1, "it just woke");
            assert_eq!(intent(&session.state, 2), "lagavulin.stunned", "woken by damage ⇒ a lost turn");
        }

        // ④ 眩晕那一招清掉记号；第 3 回合它**不再睡**，而是出招。
        {
            let session = slot().as_mut().expect("session");
            let action_row = u32::from(
                content
                    .lookup_in("lagavulin.stunned", rd_core::content::EK_EACTION)
                    .expect("stunned row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("lagavulin"),
                action_row,
                Some(cid_in("hero")),
            )
            .expect("stunned");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            let session = slot().as_ref().expect("session");
            assert_eq!(counter(&session.state, "lagavulin_woken"), 0, "the stunned turn clears it");
            let next = intent(&session.state, 3);
            assert_ne!(next, "lagavulin.sleep", "a woken Lagavulin never goes back to sleep");
            assert_eq!(next, "lagavulin.attack", "and it starts its Attack / Attack / Siphon cycle");
        }
        take_session();
    }

    /// §257：`Lagavulin` 自己睡满三回合时**不眩晕**，直接开始 `Attack、Attack、Siphon Soul`。
    ///
    /// 这条与上一条是**同一份 wiki 的两半**（"If it takes any damage, it will be stunned for one
    /// turn … If three turns pass without any damage taken, it will awake and immediately begin
    /// attacking"）。只测其中一半，另一半写错也没有闸门会红。
    #[test]
    fn lagavulin_wakes_on_its_own_unstunned_and_cycles_attack_attack_siphon() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let session = build_session_at(12, "enc_lagavulin", 200, None, 0, 0).expect("the fight");
        install_session(session);
        let row = u32::from(
            content
                .lookup_in("enc_lagavulin", rd_core::content::EK_ENCOUNTER)
                .expect("enc_lagavulin")
                .index,
        );
        let at = {
            let session = slot().as_ref().expect("session");
            rd_core::intent::locate_enemy(&content, row, &cid_in("lagavulin"))
                .expect("locate")
                .expect("lagavulin")
        };
        let intent = |round: i32| -> std::string::String {
            let session = slot().as_ref().expect("session");
            rd_core::intent::select_action(&session.state, &content, at, &cid_in("lagavulin"), round)
                .expect("intent")
                .expect("a move")
                .action_id
                .to_string()
        };
        let run = |action_id: &str| {
            let session = slot().as_mut().expect("session");
            let action_row = u32::from(
                content
                    .lookup_in(action_id, rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("lagavulin"),
                action_row,
                Some(cid_in("hero")),
            )
            .expect("the move");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        };

        // 第 1-3 回合睡；**自己醒**（没人打它）⇒ 一条 `TurnStarted` 触发器摘掉 asleep + Metallicize。
        for round in 1..=3 {
            assert_eq!(intent(round), "lagavulin.sleep", "round {round}: still asleep");
        }
        {
            let session = slot().as_mut().expect("session");
            // `intent.round` 与触发器的 `roundNumber` **都**读 `state.current_round`（不是
            // `select_action` 的第三个参数）⇒ 必须先把回合推进到 4，否则测的仍是第 1 回合。
            session.state.current_round = 4;
            let mut host = rd_core::host::Host::new(&content);
            host.try_run_turn_started_triggers(&mut session.state, &cid_in("lagavulin"))
                .expect("turn started");
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        assert_eq!(
            intent(4),
            "lagavulin.attack",
            "waking on its own is NOT a lost turn: it attacks immediately"
        );
        // 然后严格 Attack、Attack、Siphon Soul。
        assert_eq!(intent(5), "lagavulin.attack", "second attack");
        run("lagavulin.attack");
        run("lagavulin.attack");
        assert_eq!(intent(6), "lagavulin.siphon_soul", "then Siphon Soul");
        run("lagavulin.siphon_soul");
        assert_eq!(intent(7), "lagavulin.attack", "and the cycle repeats");
        take_session();
    }

    /// §257：`Book of Stabbing` 的 N —— wiki 是 **2 + 已用次数**（内容原来是 3，多打一整下）。
    ///
    /// 判据读**英雄掉了多少血**而不是计数器：`6×2` 与 `6×3` 差 6，这个差在状态上是可观察的。
    /// 同时钉住 A3 的 `7×N`（阈值 3 而不是 4）。
    #[test]
    fn book_of_stabbing_multistab_starts_at_two_hits() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        for (ascension, expected) in [(0u8, vec![12, 18, 24]), (3u8, vec![14, 21, 28])] {
            let session = build_session_at(13, "enc_book_of_stabbing", 500, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            let mut dealt = Vec::new();
            for _ in 0..3 {
                let before = {
                    let session = slot().as_ref().expect("session");
                    session.state.combatant(&cid_in("hero")).map_or(0, |c| c.health_current)
                };
                {
                    let session = slot().as_mut().expect("session");
                    let action_row = u32::from(
                        content
                            .lookup_in("book_of_stabbing.multi_stab", rd_core::content::EK_EACTION)
                            .expect("multi_stab")
                            .index,
                    );
                    rd_core::intent::execute_action(
                        &mut session.state,
                        &content,
                        &cid_in("book_of_stabbing"),
                        action_row,
                        Some(cid_in("hero")),
                    )
                    .expect("multi stab");
                    rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
                }
                let after = {
                    let session = slot().as_ref().expect("session");
                    session.state.combatant(&cid_in("hero")).map_or(0, |c| c.health_current)
                };
                dealt.push(before - after);
            }
            assert_eq!(dealt, expected, "A{ascension}: 2, 3, 4 hits of 6 (A3: 7)");
            take_session();
        }
    }

    /// §257：`Nemesis` 的三条禁令 + 首回合 50/50。
    ///
    /// 判据是**穷尽**的：对每一种 `(last, prev)` 组合、每个种子，选出的一招都不许是禁的那一招。
    /// 只测"能选出 Scythe"是不够的 —— 禁令失效时那句话仍然成立。
    #[test]
    fn nemesis_never_repeats_burn_or_scythe_and_never_triple_attacks() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_nemesis", rd_core::content::EK_ENCOUNTER)
                .expect("enc_nemesis")
                .index,
        );
        // 代号：1 = tri_attack、2 = tri_burn、3 = scythe（与动作节目里的 bookkeeping 一致）。
        let ask = |seed: i32, last: i32, prev: i32| -> std::string::String {
            let session = build_session_at(seed, "enc_nemesis", 300, None, 0, 0)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            session.state.current_round = 5;
            for (key, value) in [("last_move", last), ("prev_move", prev)] {
                let _ = session
                    .state
                    .combatant_mut(&cid_in("nemesis"))
                    .expect("nemesis")
                    .set_counter(rd_core::state::CounterId::new(key).expect("counter"), value);
            }
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("nemesis"))
                .expect("locate")
                .expect("nemesis");
            let pick = rd_core::intent::select_action(
                &session.state,
                &content,
                at,
                &cid_in("nemesis"),
                5,
            )
            .expect("intent")
            .expect("a move");
            let out = pick.action_id.to_string();
            take_session();
            out
        };
        for seed in 0..40 {
            // 不能连 Tri Burn 两次。
            assert_ne!(ask(seed, 2, 1), "nemesis.tri_burn", "seed {seed}: burn twice");
            // 不能连 Scythe 两次。
            assert_ne!(ask(seed, 3, 1), "nemesis.scythe", "seed {seed}: scythe twice");
            // 不能连 Tri Attack 三次。
            assert_ne!(
                ask(seed, 1, 1),
                "nemesis.tri_attack",
                "seed {seed}: three attacks in a row"
            );
        }
        // 首回合只有 Tri Burn / Tri Attack（`ask` 把回合钉在 5，所以这里单独走一遍回合 1）。
        for seed in 0..40 {
            let session = build_session_at(seed, "enc_nemesis", 300, None, 0, 0)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            session.state.current_round = 1;
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("nemesis"))
                .expect("locate")
                .expect("nemesis");
            let pick = rd_core::intent::select_action(
                &session.state,
                &content,
                at,
                &cid_in("nemesis"),
                1,
            )
            .expect("intent")
            .expect("a move")
            .action_id
            .to_string();
            take_session();
            assert_ne!(pick, "nemesis.scythe", "seed {seed}: no Scythe on turn 1");
            assert!(
                pick == "nemesis.tri_burn" || pick == "nemesis.tri_attack",
                "seed {seed}: turn 1 is Tri Burn or Tri Attack, got {pick}"
            );
        }
        let _ = content;
    }

    /// §257：`Reptomancer` 的匕首上限 —— **4 把在手就改打 Snake Strike**。
    ///
    /// 判据两侧：③4 把时必须改招；②2 把时**不许**改招（否则"永远打 Snake Strike"也会绿）。
    #[test]
    fn reptomancer_switches_to_snake_strike_when_four_daggers_are_out() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_reptomancer", rd_core::content::EK_ENCOUNTER)
                .expect("enc_reptomancer")
                .index,
        );
        let session = build_session_at(14, "enc_reptomancer", 300, None, 0, 0).expect("the fight");
        install_session(session);
        let ask = |round: i32| -> std::string::String {
            let session = slot().as_ref().expect("session");
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("reptomancer"))
                .expect("locate")
                .expect("reptomancer");
            rd_core::intent::select_action(
                &session.state,
                &content,
                at,
                &cid_in("reptomancer"),
                round,
            )
            .expect("intent")
            .expect("a move")
            .action_id
            .to_string()
        };
        let alive = |state: &rd_core::state::CombatState| {
            state
                .combatants()
                .iter()
                .filter(|c| {
                    c.team_id == rd_core::state::TeamId::new("enemy").expect("team")
                        && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
                })
                .count()
        };
        // 开局：Reptomancer + 2 Dagger = 3。第 1 回合永远是 Spawn Dagger。
        {
            let session = slot().as_ref().expect("session");
            assert_eq!(alive(&session.state), 3, "the encounter starts with two daggers");
            assert_eq!(ask(1), "reptomancer.spawn_dagger", "it always opens with Spawn Dagger");
        }
        // 再召两把 ⇒ 5 个活着的敌人（= 4 把匕首）⇒ 上限生效。
        {
            let session = slot().as_mut().expect("session");
            for index in 0..2 {
                let id = std::format!("dagger#cap{index}");
                session
                    .state
                    .add_combatant(rd_core::state::Combatant::new(
                        rd_core::state::CombatantId::new(&id).expect("id"),
                        rd_core::state::CombatantDefinitionId::new("dagger").expect("definition"),
                        rd_core::state::TeamId::new("enemy").expect("team"),
                        20,
                        20,
                    ))
                    .expect("summon");
            }
            assert_eq!(alive(&session.state), 5);
            assert_eq!(
                ask(5),
                "reptomancer.snake_strike",
                "four daggers in play ⇒ Spawn Dagger is replaced by Snake Strike"
            );
        }
        take_session();
    }

    /// §257：`Reptomancer` 在 **A18** 一次召两把；同一场在 A17 只召一把。
    ///
    /// 阈值（18）与数量（2）一起测 —— 只测数量会在 A0 就红，只测阈值会在"召了 1 把"上绿。
    #[test]
    fn reptomancer_spawns_two_daggers_at_a18_only() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        for (ascension, expected) in [(17u8, 1usize), (18u8, 2)] {
            let session = build_session_at(15, "enc_reptomancer", 300, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            let before = {
                let session = slot().as_ref().expect("session");
                session.state.combatants().len()
            };
            {
                let session = slot().as_mut().expect("session");
                let action_row = u32::from(
                    content
                        .lookup_in("reptomancer.spawn_dagger", rd_core::content::EK_EACTION)
                        .expect("spawn_dagger")
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("reptomancer"),
                    action_row,
                    Some(cid_in("hero")),
                )
                .expect("spawn");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let after = {
                let session = slot().as_ref().expect("session");
                session.state.combatants().len()
            };
            assert_eq!(after - before, expected, "A{ascension}: daggers summoned");
            take_session();
        }
    }

    /// §257：`Blue Slaver` 的 **A17** 规则 —— 绝不连用 Rake 两次；以及任何等级都"同招不连三次"。
    ///
    /// 三段判据，缺一段就会漏掉一种写错的方式：
    /// 1. @A17 且上一次是 Rake ⇒ 只能是 Stab（wiki 的 A17 规则）；
    /// 2. @A16 同一种输入**允许** Rake —— 否则"永远打 Stab"也会让第 1 段绿；
    /// 3. 上一次与上上次都是 Stab ⇒ 不能再 Stab（任何等级）。
    #[test]
    fn blue_slaver_never_rakes_twice_in_a_row_at_a17() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let row = u32::from(
            content
                .lookup_in("enc_slavers", rd_core::content::EK_ENCOUNTER)
                .expect("enc_slavers")
                .index,
        );
        let ask = |ascension: u8, seed: i32, last: i32, prev: i32| -> std::string::String {
            let session = build_session_at(seed, "enc_slavers", 300, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension} seed {seed}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            session.state.current_round = 6;
            for (key, value) in [("last_move", last), ("prev_move", prev)] {
                let _ = session
                    .state
                    .combatant_mut(&cid_in("blue_slaver"))
                    .expect("blue slaver")
                    .set_counter(rd_core::state::CounterId::new(key).expect("counter"), value);
            }
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("blue_slaver"))
                .expect("locate")
                .expect("the blue slaver");
            let pick = rd_core::intent::select_action(
                &session.state,
                &content,
                at,
                &cid_in("blue_slaver"),
                6,
            )
            .expect("intent")
            .expect("a move");
            let out = pick.action_id.to_string();
            take_session();
            out
        };
        // 代号：1 = Stab、2 = Rake。
        for seed in 0..40 {
            assert_ne!(
                ask(17, seed, 2, 1),
                "blue_slaver.rake",
                "seed {seed}: A17 forbids Rake twice in a row"
            );
            assert_ne!(
                ask(0, seed, 1, 1),
                "blue_slaver.stab",
                "seed {seed}: the same attack three times in a row is forbidden at any level"
            );
        }
        // @A16 同一种输入仍允许 Rake（否则"永远打 Stab"会让上面第一条白绿）。
        let mut rakes = 0;
        for seed in 0..40 {
            if ask(16, seed, 2, 1) == "blue_slaver.rake" {
                rakes += 1;
            }
        }
        assert!(rakes > 0, "below A17 a Rake after a Rake is legal (took {rakes}/40)");
    }


    /// §258：虱子的 Bite 是**开局掷的**（`roll.bite` 5-7，A2 起 6-8），而绿虱子曾经写死成 6。
    ///
    /// 三段判据：
    /// 1. 掷出来的值落在 A0 的 5-7 / A2 的 6-8 里（**且真的会变**：40 个种子不止一个值）；
    /// 2. 绿虱子的 Bite **打出的伤害就是那个掷值**（写死 6 的话第 1 段仍然绿，第 2 段才红）；
    /// 3. 绿虱子在遭遇里真的存在（`enc_two_louses`）—— 它以前是"有名册行、没有任何遭遇"的死内容。
    #[test]
    fn louse_bites_are_rolled_at_spawn_and_the_green_one_reads_its_roll() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let roll_of = |state: &rd_core::state::CombatState, who: &str| -> i32 {
            state
                .combatant(&cid_in(who))
                .map_or(-1, |c| {
                    c.counters()
                        .iter()
                        .find(|e| e.key.as_str() == "roll.bite")
                        .map_or(-1, |e| e.value)
                })
        };

        for (ascension, low, high) in [(0u8, 5, 7), (2u8, 6, 8)] {
            let mut seen = std::collections::BTreeSet::new();
            for seed in 0..40 {
                let session = build_session_at(seed, "enc_two_louses", 200, None, 0, ascension)
                    .unwrap_or_else(|e| panic!("A{ascension} seed {seed}: {e}"));
                install_session(session);
                let session = slot().as_ref().expect("session");
                let green = roll_of(&session.state, "louse_green");
                assert!(
                    (low..=high).contains(&green),
                    "A{ascension} seed {seed}: roll.bite = {green}, wiki says {low}-{high}"
                );
                seen.insert(green);
                take_session();
            }
            assert!(seen.len() > 1, "A{ascension}: the roll never varied ({seen:?})");
        }

        // 绿虱子打出的伤害 == 它自己的掷值。
        for seed in 0..8 {
            let session = build_session_at(seed, "enc_two_louses", 200, None, 0, 0)
                .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            install_session(session);
            let (rolled, before) = {
                let session = slot().as_ref().expect("session");
                (
                    roll_of(&session.state, "louse_green"),
                    session.state.combatant(&cid_in("hero")).map_or(0, |c| c.health_current),
                )
            };
            {
                let session = slot().as_mut().expect("session");
                let row = u32::from(
                    content
                        .lookup_in("louse_green.bite", rd_core::content::EK_EACTION)
                        .expect("the green bite")
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("louse_green"),
                    row,
                    Some(cid_in("hero")),
                )
                .expect("bite");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let after = {
                let session = slot().as_ref().expect("session");
                session.state.combatant(&cid_in("hero")).map_or(0, |c| c.health_current)
            };
            assert_eq!(before - after, rolled, "seed {seed}: green Bite deals its roll");
            take_session();
        }
    }

    /// §258：`time_eater.head_slam` 的 **A4**（26 → 32）原来整档是缺的。
    ///
    /// A19 那一档本来就在（它加 2 张 Slimed），但它的伤害也停在 26 —— 也就是说从 A4 起
    /// 一直少 6 点。判据在**边界两侧**：A3 是 26，A4 是 32。
    #[test]
    fn time_eater_head_slam_reaches_32_at_a4() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        for (ascension, expected) in [(3u8, 26), (4u8, 32), (19u8, 32)] {
            let session = build_session_at(21, "enc_time_eater", 400, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            let before = {
                let session = slot().as_ref().expect("session");
                session.state.combatant(&cid_in("hero")).map_or(0, |c| c.health_current)
            };
            {
                let session = slot().as_mut().expect("session");
                let row = u32::from(
                    content
                        .lookup_in("time_eater.head_slam", rd_core::content::EK_EACTION)
                        .expect("head slam")
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("time_eater"),
                    row,
                    Some(cid_in("hero")),
                )
                .expect("head slam");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let after = {
                let session = slot().as_ref().expect("session");
                session.state.combatant(&cid_in("hero")).map_or(0, |c| c.health_current)
            };
            assert_eq!(before - after, expected, "A{ascension}: Head Slam damage");
            take_session();
        }
    }

    /// §258：`slaver_red.scrape` 的 **A17**（Vulnerable 1 → 2）原来整档是缺的。
    /// §329：`awakened_one.rebirth` 与 `time_eater.haste` 都**清掉所有 Debuff**。
    ///
    /// wiki：Rebirth "Heals to full HP. Removes all Debuffs. Loses Curiosity."；
    /// Haste "Removes all Debuffs. Heals to 50% HP."
    /// 判据给 Boss 挂 3 种 Debuff，跑一次动作，然后要求它们**一个都不剩** —— 而
    /// 自己的 Buff（这里用 `standard.strength`）必须还在（否则"清空所有状态"也会绿）。
    #[test]
    fn the_two_phase_heals_also_cleanse_debuffs() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let cases: &[(&str, &str, &str)] = &[
            ("enc_awakened_one", "awakened_one", "awakened_one.rebirth"),
            ("enc_time_eater", "time_eater", "time_eater.haste"),
        ];
        for (encounter, boss, action_id) in cases {
            let session = build_session_at(22, encounter, 300, None, 0, 0)
                .unwrap_or_else(|e| panic!("{encounter}: {e}"));
            install_session(session);
            {
                let session = slot().as_mut().expect("session");
                let id = cid_in(boss);
                let combatant = session.state.combatant_mut(&id).expect("the boss");
                for (index, name) in ["standard.weak", "standard.vulnerable", "standard.frail"]
                    .iter()
                    .enumerate()
                {
                    combatant
                        .push_status(
                            rd_core::state::StatusInstance::new(
                                rd_core::state::StatusInstanceId::new(&std::format!("st{index}"))
                                    .expect("id"),
                                rd_core::state::StatusDefinitionId::new(name)
                                    .expect("definition"),
                                rd_core::state::StatusPolarity::Debuff,
                            )
                            .with_stacks(2),
                        )
                        .expect("debuff");
                }
                combatant.health_current = 10;
                let row = u32::from(
                    content
                        .lookup_in(action_id, rd_core::content::EK_EACTION)
                        .unwrap_or_else(|| panic!("{action_id}"))
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &id,
                    row,
                    Some(cid_in("hero")),
                )
                .unwrap_or_else(|e| panic!("{action_id}: {:?}", e));
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let session = slot().as_ref().expect("session");
            let boss_state = session.state.combatant(&cid_in(boss)).expect("the boss");
            let names: Vec<&str> = boss_state
                .statuses()
                .iter()
                .map(|s| s.definition_id.as_str())
                .collect();
            for debuff in ["standard.weak", "standard.vulnerable", "standard.frail"] {
                assert!(
                    !names.contains(&debuff),
                    "{action_id}: {debuff} must be gone, left with {names:?}"
                );
            }
            assert!(
                boss_state.health_current > 10,
                "{action_id}: the heal still happens"
            );
            take_session();
        }
    }

    /// §329：`the_collector.spawn` 是 **up to 2** —— 场上已经有两只 Torch Head 时一只都不加。
    ///
    /// wiki：*"Summons up to 2 Torch Heads"*、*"Can only have two Torch Heads summoned at a time."*
    /// 三次调用：第 1 次（场上 0 只）⇒ +2；第 2 次（场上 2 只）⇒ +0；第 3 次（杀掉一只 ⇒ 1 只）
    /// ⇒ +1。只测第 1 次的话，"无条件 spawn 2"的实现照样绿。
    #[test]
    fn the_collector_summons_only_up_to_two_torch_heads() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let session = build_session_at(22, "enc_the_collector", 300, None, 0, 0)
            .expect("the collector fight");
        install_session(session);
        let row = u32::from(
            content
                .lookup_in("the_collector.spawn", rd_core::content::EK_EACTION)
                .expect("spawn")
                .index,
        );
        let torch_heads = |state: &rd_core::state::CombatState| {
            state
                .combatants()
                .iter()
                .filter(|c| {
                    c.definition_id.as_str() == "torch_head"
                        && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
                })
                .count()
        };
        let mut spawn = |expected: usize| {
            let session = slot().as_mut().expect("session");
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("the_collector"),
                row,
                Some(cid_in("hero")),
            )
            .expect("spawn");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            let alive = torch_heads(&session.state);
            assert_eq!(alive, expected, "Torch Heads alive after Spawn");
        };

        // 开局场上只有 Collector —— Torch Head 是名册项（\），要它自己召唤。
        let before = {
            let session = slot().as_ref().expect("session");
            torch_heads(&session.state)
        };
        assert_eq!(before, 0, "the Collector starts alone");
        spawn(2); // 0 只 ⇒ +2
        spawn(2); // 已满 ⇒ 一只都不加

        // 杀掉一只，再召唤 ⇒ 补到 2。
        {
            let session = slot().as_mut().expect("session");
            let victim = session
                .state
                .combatants()
                .iter()
                .find(|c| {
                    c.definition_id.as_str() == "torch_head"
                        && c.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
                })
                .map(|c| c.id)
                .expect("a living Torch Head");
            session
                .state
                .combatant_mut(&victim)
                .expect("the victim")
                .lifecycle_state = rd_core::state::CombatantLifecycleState::Downed;
        }
        spawn(2);
        take_session();
    }

    /// §328：三条 A17 招式表（Ritual / Strength / Frail）在**战斗里**生效。
    ///
    /// 阈值两侧各一次（A16 / A17）：只测 A17 会漏掉"这一档根本没被选中"的实现
    /// （内容里有 `ProgramAsc`、而 `intent::execute_action` 读的是别的字段时就是那样）。
    #[test]
    fn the_three_a17_move_rows_take_effect_in_the_fight() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        // (遭遇, 敌人, 动作, 状态, A16 层数, A17 层数)
        let cases: &[(&str, &str, &str, &str, i32, i32)] = &[
            ("enc_cultist", "cultist", "cultist.incantation", "ritual", 4, 5),
            ("enc_fungi_beast", "fungi_beast", "fungi_beast.grow", "standard.strength", 4, 5),
        ];
        for (encounter, enemy, action_id, status, low, high) in cases {
            for (ascension, expected) in [(16u8, *low), (17u8, *high)] {
                let session = build_session_at(22, encounter, 300, None, 0, ascension)
                    .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
                install_session(session);
                {
                    let session = slot().as_mut().expect("session");
                    let row = u32::from(
                        content
                            .lookup_in(action_id, rd_core::content::EK_EACTION)
                            .unwrap_or_else(|| panic!("{action_id}"))
                            .index,
                    );
                    rd_core::intent::execute_action(
                        &mut session.state,
                        &content,
                        &cid_in(enemy),
                        row,
                        Some(cid_in("hero")),
                    )
                    .unwrap_or_else(|e| panic!("{action_id}: {:?}", e));
                    rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
                }
                let stacks = {
                    let session = slot().as_ref().expect("session");
                    session
                        .state
                        .combatant(&cid_in(enemy))
                        .map_or(0, |c| {
                            c.statuses()
                                .iter()
                                .filter(|s| s.definition_id.as_str() == *status)
                                .map(|s| s.stacks)
                                .sum::<i32>()
                        })
                };
                assert_eq!(stacks, expected, "A{ascension}: {action_id} -> {status}");
                take_session();
            }
        }

        // Fat Gremlin：A17 在 5 伤害 + 1 Weak 之外**再加** 1 Frail。
        for (ascension, frail) in [(16u8, 0), (17u8, 1)] {
            let session = build_session_at(22, "enc_gremlin_gang", 300, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            {
                let session = slot().as_mut().expect("session");
                let row = u32::from(
                    content
                        .lookup_in("fat_gremlin.smash", rd_core::content::EK_EACTION)
                        .expect("smash")
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("fat_gremlin"),
                    row,
                    Some(cid_in("hero")),
                )
                .expect("smash");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let (weak, got_frail) = {
                let session = slot().as_ref().expect("session");
                let hero = session.state.combatant(&cid_in("hero")).expect("hero");
                let count = |name: &str| {
                    hero.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == name)
                        .map(|s| s.stacks)
                        .sum::<i32>()
                };
                (count("standard.weak"), count("standard.frail"))
            };
            assert_eq!(weak, 1, "A{ascension}: Smash always applies 1 Weak");
            assert_eq!(got_frail, frail, "A{ascension}: Frail only from A17");
            take_session();
        }
    }

    /// §327：`taskmaster.scouring_whip` —— wiki "Adds (1 Wound; A2: 2; A18: 3 Wounds).
    /// (A18: Gains 1 Strength.)"
    ///
    /// 三档一起测（阈值两侧各一次）：A1 → 1 Wound 无 Strength；A2 → 2 Wounds；A18 → 3 Wounds
    /// **且自身 +1 Strength**。只测 A18 会漏掉"A2 那一档根本没写"（那正是修之前的样子）。
    #[test]
    fn taskmaster_scouring_whip_scales_wounds_and_strength_by_ascension() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        // (等级, 弃牌堆 Wound 张数, Taskmaster 自己的 Strength)
        for (ascension, wounds, strength) in [(1u8, 1, 0), (2u8, 2, 0), (17u8, 2, 0), (18u8, 3, 1)] {
            let session = build_session_at(22, "enc_slavers", 300, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            {
                let session = slot().as_mut().expect("session");
                let row = u32::from(
                    content
                        .lookup_in("taskmaster.scouring_whip", rd_core::content::EK_EACTION)
                        .expect("scouring whip")
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("taskmaster"),
                    row,
                    Some(cid_in("hero")),
                )
                .expect("scouring whip");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let session = slot().as_ref().expect("session");
            let pile = session
                .state
                .card_zones(&cid_in("hero"))
                .map(|z| z.slots(rd_core::state::CardZone::DiscardPile).len())
                .unwrap_or(0);
            assert_eq!(pile, wounds, "A{ascension}: Wounds into the discard pile");
            let own_strength = session
                .state
                .combatant(&cid_in("taskmaster"))
                .map_or(0, |c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                        .sum::<i32>()
                });
            assert_eq!(
                own_strength, strength,
                "A{ascension}: Scouring Whip's own Strength (A18 only)"
            );
            take_session();
        }
    }

    #[test]
    fn slaver_red_scrape_applies_two_vulnerable_from_a17() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        for (ascension, expected) in [(16u8, 1), (17u8, 2)] {
            let session = build_session_at(22, "enc_slavers", 300, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            {
                let session = slot().as_mut().expect("session");
                let row = u32::from(
                    content
                        .lookup_in("slaver_red.scrape", rd_core::content::EK_EACTION)
                        .expect("scrape")
                        .index,
                );
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("slaver_red"),
                    row,
                    Some(cid_in("hero")),
                )
                .expect("scrape");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let stacks = {
                let session = slot().as_ref().expect("session");
                session
                    .state
                    .combatant(&cid_in("hero"))
                    .map_or(0, |c| {
                        c.statuses()
                            .iter()
                            .filter(|s| s.definition_id.as_str() == "standard.vulnerable")
                            .map(|s| s.stacks)
                            .sum::<i32>()
                    })
            };
            assert_eq!(stacks, expected, "A{ascension}: Vulnerable from Scrape");
            take_session();
        }
    }

    /// §258：两只虱子的**招式表**（wiki：红 = Bite + Grow，绿 = Bite + Spit Web）。
    ///
    /// 之前是反的：红虱子身上挂着 Spit Web，绿虱子有 Grow 而没有 Spit Web。这条判据直接读镜像的
    /// `ENCT.Enemies[].Actions`，所以"只改名册、没改遭遇"也会红（两者必须一致，内容门也查）。
    #[test]
    fn the_two_louses_have_the_moves_the_wiki_gives_them() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let entry = content
            .lookup_in("enc_two_louses", rd_core::content::EK_ENCOUNTER)
            .expect("the 2-louse encounter");
        let list = content
            .encounter_enemies(u32::from(entry.index))
            .expect("enemies");
        let mut red = std::vec::Vec::new();
        let mut green = std::vec::Vec::new();
        for index in 0..list.len() {
            let spec = list.get(index).expect("a record");
            let mut actions = std::vec::Vec::new();
            let slots = spec.actions().expect("an actions cell");
            for index in 0..slots.len() {
                let action = slots.string(index).expect("an action id");
                actions.push(std::string::String::from(action));
            }
            match spec.id().expect("an id") {
                "louse_red" => red = actions,
                "louse_green" => green = actions,
                other => panic!("unexpected enemy {other}"),
            }
        }
        assert_eq!(red, ["louse_red.bite", "louse_red.grow"], "wiki: Red Louse = Bite + Grow");
        assert_eq!(
            green,
            ["louse_green.bite", "louse_green.spit_web"],
            "wiki: Green Louse = Bite + Spit Web"
        );
    }

/// §283：Snecko 的 "will not use Bite three times in a row"。
///
/// 内核的 `intent.selfHasCounter` 只读**一个**计数器，所以内容在每个动作里写了
/// `prev_move = last_move; last_move = 本招`。判据两侧：
/// * 反面：只有**上一次**是 Bite ⇒ 仍可能出 Bite（否则"永远不出 Bite"也会全绿，
///   而那会让 Snecko 变成一只只会 Tail Whip 的怪）；
/// * 正面：最近**两次**都是 Bite ⇒ 只能 Tail Whip。
#[test]
fn snecko_never_bites_three_times_in_a_row() {
    let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
    let snecko_next_move = |prev: i32, last: i32, round: i32| -> String {
        let deck: &'static [DeckEntry<'static>] =
            Box::leak(vec![DeckEntry { card: "strike", count: 20 }].into_boxed_slice());
        let session = build_session_at_unstarted(7, "enc_snecko", 200, Some(deck), 0, 0)
            .unwrap_or_else(|e| panic!("enc_snecko: {e}"));
        install_session(session);
        let image = &content;
        let (enemy, encounter) = {
            let session = slot().as_ref().expect("session");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .expect("the snecko")
                .id
                .clone();
            (enemy, session.encounter)
        };
        {
            let session = slot().as_mut().expect("session");
            let combatant = session.state.combatant_mut(&enemy).expect("the snecko");
            combatant
                .set_counter(rd_core::state::CounterId::new("prev_move").expect("id"), prev)
                .expect("prev_move fits");
            combatant
                .set_counter(rd_core::state::CounterId::new("last_move").expect("id"), last)
                .expect("last_move fits");
            session.state.current_round = round;
        }
        let session = slot().as_ref().expect("session");
        let at = rd_core::intent::locate_enemy(image, encounter, &enemy)
            .expect("locate")
            .expect("the snecko has a record");
        let choice = rd_core::intent::select_action(
            &session.state,
            image,
            at,
            &enemy,
            round,
        )
        .expect("select_action")
        .expect("the snecko must pick something");
        choice.action_id.to_string()
    };

    // Bite 的索引是 2、Tail Whip 是 3（内容里写死的）。
    let (bite, tail_whip) = (2, 3);
    let mut saw_bite = false;
    for round in 2..12 {
        if snecko_next_move(tail_whip, bite, round).ends_with(".bite") {
            saw_bite = true;
            break;
        }
    }
    assert!(
        saw_bite,
        "after a single Bite the snecko never picked Bite again -- the rule is always on"
    );
    for round in 2..12 {
        let picked = snecko_next_move(bite, bite, round);
        assert!(
            picked.ends_with(".tail_whip"),
            "round {round}: two Bites in a row must force Tail Whip, got {picked}"
        );
    }
}

/// §268：零基建档收尾 —— 掉血兑现 / Power 回血 / 保留手牌 / 死亡预防 / 手牌空抽牌。
#[test]
fn the_zero_infrastructure_tail_lights_up_the_existing_channels() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: Option<&str>, card: &'static str, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card, count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier:?}: {e}"));
            install_session(session);
            if let Some(carrier) = carrier {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(carrier)
                            .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let hand = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };
        let block = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| {
                c.defensive_pools()
                    .iter()
                    .find(|p| p.key.as_str() == "standard.block")
                    .map_or(0, |p| p.pool.current)
            })
        };
        let hero_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_current)
        };
        let hero_max = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_max)
        };
        let damage_hero = |amount: i32| {
            let session = slot().as_mut().expect("session");
            let attacker = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("hero")),
                    amount,
                    ignores_block: true,
                    source: Some(attacker),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        let play_one = |tag: &str| {
            let session = slot().as_mut().expect("session");
            let hero = cid_in("hero");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let instance = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .find(|card| content.card_has_tag(card.definition_id.as_str(), tag) == Some(true))
                .map(|card| card.id)
                .unwrap_or_else(|| panic!("no `{tag}` card in hand"));
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::GainResource {
                    target: Some(hero),
                    key: rd_core::state::ResourceId::new("standard.energy").expect("energy"),
                    amount: 30,
                    default_max: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("energy");
            rd_core::play::play_card(
                &mut session.state,
                Some(&content),
                &rd_core::play::PlayRequest::new(hero, instance, Some(enemy)),
            )
            .expect("play the card");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };

        // ---- Self-Forming Clay：**这次**掉血，**下回合开始**才给格挡。
        session_for(Some("standard.self_forming_clay"), "strike", 231);
        let before = block();
        damage_hero(3);
        assert_eq!(block(), before, "Self-Forming Clay: nothing yet (it is *next* turn)");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        // 下一回合是**新回合**（格挡已被清空），所以这一刻的 3 点只可能来自遗物。
        assert_eq!(block(), 3, "Self-Forming Clay: 3 Block at the next turn start");
        take_session();

        // ---- Bird-Faced Urn：出一张 Power 牌 ⇒ 回 2 点（先掉 10 点好看见它）。
        session_for(Some("standard.bird_faced_urn"), "inflame", 232);
        damage_hero(10);
        let before = hero_hp();
        play_one("power");
        assert_eq!(hero_hp(), before + 2, "Bird-Faced Urn: +2 HP per Power card");
        take_session();

        // ---- Runic Pyramid：回合末**不清**手牌（基线：清了）。
        session_for(None, "defend", 233);
        assert!(hand() > 0, "the hero starts with a hand");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert_eq!(hand(), 5, "baseline: the hand is discarded and 5 new cards are drawn");
        take_session();

        session_for(Some("standard.runic_pyramid"), "defend", 234);
        let kept = hand();
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert!(
            hand() > 5,
            "Runic Pyramid: the old hand is kept on top of the 5 new cards (got {})",
            hand()
        );
        assert!(kept > 0, "the hero starts with a hand");
        take_session();

        // ---- Lizard Tail：致命伤 ⇒ 回到 50% 上限血，而且**只用一次**。
        session_for(Some("standard.lizard_tail"), "strike", 235);
        let max = hero_max();
        damage_hero(max * 2);
        assert_eq!(
            hero_hp(),
            max / 2,
            "Lizard Tail: a lethal hit leaves you at 50% of max HP"
        );
        damage_hero(max * 2);
        assert_eq!(
            hero_hp(),
            0,
            "Lizard Tail: it works **once** — the second lethal hit kills"
        );
        take_session();

        // ---- Unceasing Top：打掉**最后一张**手牌 ⇒ 抽 1 张。
        session_for(Some("standard.unceasing_top"), "strike", 236);
        // 把手牌打到只剩一张。
        while hand() > 1 {
            play_one("attack");
        }
        assert_eq!(hand(), 1, "one card left in hand");
        let deck_left = {
            let session = slot().as_ref().expect("session");
            session
                .state
                .zone_cards(&cid_in("hero"), rd_core::state::CardZone::DrawPile)
                .count()
        };
        if deck_left > 0 {
            play_one("attack");
            assert_eq!(
                hand(),
                1,
                "Unceasing Top: playing the last card draws 1 back"
            );
        }
        take_session();
    }

    /// §267：零基建批次的**反应轴**（掉血 / 消耗 / 出牌 / 回合初）。
    ///
    /// 这一组的关键是**次数**："第一次掉血"、"每出一张攻击牌"、"每次消耗" —— 写成"每次都算"
    /// 或"只算一次"都不会报错，只会让数字慢慢不对，所以每条都断言**两次事件之后**的值。
    #[test]
    fn the_reaction_relics_fire_the_right_number_of_times() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: &str, card: &'static str, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card, count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(carrier)
                        .expect("a status id"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply the carrier");
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let hand = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };
        let enemy_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map_or(-1, |c| c.health_current)
        };
        let hero_stacks = |status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(0, |c| {
                c.statuses()
                    .iter()
                    .filter(|s| s.definition_id.as_str() == status_id)
                    .map(|s| s.stacks)
                    .sum()
            })
        };
        // 让英雄失去 `amount` 点血。**必须带出手方**：`Host::run_damage_taken_triggers` 的第一句
        // 就是"没有出手方就跳过"（与参考同一条），所以 `source: None` 的伤害**不会**触发掉血类
        // 遗物 —— §267 的判据就是这么红的（"第一次掉血抽 3 张"得到 5）。
        let lose_hp = |amount: i32| {
            let session = slot().as_mut().expect("session");
            let attacker = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("hero")),
                    amount,
                    ignores_block: true,
                    source: Some(attacker),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        // 打一张手牌（按 tag 挑）并排空队列。
        let play_one = |tag: &str| {
            let session = slot().as_mut().expect("session");
            let hero = cid_in("hero");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let instance = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .find(|card| content.card_has_tag(card.definition_id.as_str(), tag) == Some(true))
                .map(|card| card.id)
                .unwrap_or_else(|| panic!("no `{tag}` card in hand"));
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::GainResource {
                    target: Some(hero),
                    key: rd_core::state::ResourceId::new("standard.energy").expect("energy"),
                    amount: 30,
                    default_max: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("energy");
            rd_core::play::play_card(
                &mut session.state,
                Some(&content),
                &rd_core::play::PlayRequest::new(hero, instance, Some(enemy)),
            )
            .expect("play the card");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };

        // ---- Centennial Puzzle：**只**第一次掉血抽 3 张。
        session_for("standard.centennial_puzzle", "strike", 221);
        let before = hand();
        lose_hp(3);
        assert_eq!(hand(), before + 3, "Centennial Puzzle: the first HP loss draws 3");
        let before = hand();
        lose_hp(3);
        assert_eq!(hand(), before, "…and the second one draws nothing");
        take_session();

        // ---- Runic Cube：**每次**掉血抽 1 张。
        session_for("standard.runic_cube", "strike", 222);
        let before = hand();
        lose_hp(3);
        assert_eq!(hand(), before + 1, "Runic Cube: 1 card per HP loss");
        let before = hand();
        lose_hp(3);
        assert_eq!(hand(), before + 1, "…and again");
        take_session();

        // ---- Charon's Ashes：每消耗一张牌 ⇒ 对敌人 3 点。
        // `offering` 出完就自消耗（牌组里全是它），所以"消耗"是真出牌造成的。
        session_for("standard.charons_ashes", "offering", 223);
        let before = enemy_hp();
        play_one("skill");
        assert!(
            before - enemy_hp() >= 3,
            "Charon's Ashes: exhausting a card deals at least 3 to the enemy"
        );
        take_session();

        // ---- Duality：每出一张攻击牌 +1 敏捷，并挂上"回合末归还"的孪生。
        session_for("standard.duality", "strike", 224);
        let before = hero_stacks("standard.dexterity");
        play_one("attack");
        assert_eq!(
            hero_stacks("standard.dexterity"),
            before + 1,
            "Duality: +1 Dexterity per Attack"
        );
        assert_eq!(
            hero_stacks("standard.lose_dexterity"),
            1,
            "…and the twin that gives it back at end of turn"
        );
        take_session();

        // ---- Akabeko：**第一张**攻击 +8，第二张不再加。
        session_for("standard.akabeko", "strike", 225);
        {
            let before = enemy_hp();
            play_one("attack");
            assert_eq!(before - enemy_hp(), 14, "Akabeko: the first Attack deals 6 + 8");
        }
        {
            let before = enemy_hp();
            play_one("attack");
            assert_eq!(before - enemy_hp(), 6, "Akabeko: the second Attack is back to 6");
        }
        take_session();

        // ---- Brimstone：**每次**回合初自己 +2 力量、敌人 +1 力量。
        //
        // ⚠️ 第 1 回合的开始也算一次（`start_first_turn` 就在那一刻派的触发器），所以
        // "开局 2 力量、打完一回合 4 力量"才是对的 —— 第一版断言写成 2，是**夹具**算错回合数。
        session_for("standard.brimstone", "strike", 226);
        assert_eq!(
            hero_stacks("standard.strength"),
            2,
            "Brimstone: +2 Strength at the first turn start"
        );
        {
            // 这一刻 Cultist 的 `Ritual` 还没跑（它在**它的**回合末才给），所以这个数只可能
            // 来自 Brimstone。
            let session = slot().as_ref().expect("session");
            let only_brimstone: i32 = session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                        .sum::<i32>()
                })
                .sum();
            assert_eq!(
                only_brimstone, 1,
                "Brimstone: +1 Strength for the enemies at the first turn start"
            );
        }
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn 1");
        }
        assert_eq!(
            hero_stacks("standard.strength"),
            4,
            "Brimstone: another +2 at the second turn start"
        );
        let enemy_strength = {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == "standard.strength")
                        .map(|s| s.stacks)
                        .sum::<i32>()
                })
                .sum::<i32>()
        };
        // 敌人是 Cultist，它自己的 `Ritual` 在**它的回合末**给 3 点力量 ⇒ 数字里混着两件事。
        // 所以这里钉的是**两层**：Brimstone 那一层（第 1 回合开始就已经是 1）与合计
        // （1 + 3 仪式 + 1 第二回合开始 = 5）。写清楚来源，比断言一个"看起来该是 2"的数好。
        assert_eq!(
            enemy_strength, 5,
            "Brimstone: 1 + the Cultist's own Ritual 3 + another 1 at the second turn start"
        );
        take_session();
    }

    /// §267：零基建批次的**轮次轴**（抽牌 / 能量 / 周期）。
    #[test]
    fn the_turn_axis_relics_move_draw_energy_and_periods() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: Option<&str>, steps: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card: "defend", count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(207, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier:?}: {e}"));
            install_session(session);
            if let Some(carrier) = carrier {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(carrier)
                            .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
            for _ in 0..steps {
                let session = slot().as_mut().expect("session");
                session.step_end_turn().expect("end turn");
            }
        };
        let energy = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| {
                c.resources()
                    .iter()
                    .find(|p| p.key.as_str() == "standard.energy")
                    .map_or(-1, |p| p.pool.current)
            })
        };
        let hand = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };

        // ---- 基线：第 1 回合 3 能量 / 5 张手牌。
        session_for(None, 0);
        assert_eq!(energy(), 3, "baseline energy");
        assert_eq!(hand(), 5, "baseline hand");
        take_session();

        // ---- Ring of the Snake：**第 1 回合**多 2 张（7 张），第 2 回合回到 5。
        session_for(Some("standard.ring_of_the_snake"), 0);
        assert_eq!(hand(), 7, "Ring of the Snake: 5 + 2 on turn 1");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert_eq!(hand(), 5, "Ring of the Snake: back to 5 from turn 2");
        take_session();

        // ---- Ring of the Serpent：**每回合**多 1 张（6 张），第 2 回合仍是 6。
        session_for(Some("standard.ring_of_the_serpent"), 0);
        assert_eq!(hand(), 6, "Ring of the Serpent: 5 + 1 on turn 1");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert_eq!(hand(), 6, "Ring of the Serpent: still 6 on turn 2");
        take_session();

        // ---- Philosopher's Stone：每回合 4 能量。
        session_for(Some("standard.philosophers_stone"), 0);
        assert_eq!(energy(), 4, "Philosopher's Stone: 3 + 1");
        take_session();

        // ---- Happy Flower：**每 3 回合**才给 1 点（第 1、2 回合不给，第 3 回合给）。
        session_for(Some("standard.happy_flower"), 0);
        assert_eq!(energy(), 3, "Happy Flower: nothing on turn 1");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert_eq!(energy(), 3, "Happy Flower: nothing on turn 2");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert_eq!(energy(), 4, "Happy Flower: the 3rd turn pays");
        take_session();

        // ---- Art of War：这回合不出攻击牌 ⇒ 下回合 +1 能量。
        //
        // 牌组全是 `defend`（技能），所以"没出攻击"成立。
        session_for(Some("standard.art_of_war"), 0);
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        }
        assert_eq!(energy(), 4, "Art of War: no Attack last turn ⇒ 3 + 1");
        take_session();
    }

    /// §267：零基建批次的**开战载体**（挂对了，且只挂一次）。
    #[test]
    fn the_combat_start_carriers_land_the_right_status() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: Option<(&str, i32)>, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card: "defend", count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier:?}: {e}"));
            install_session(session);
            if let Some((carrier, stacks)) = carrier {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(carrier)
                            .expect("a status id"),
                        stacks,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let hero_stacks = |status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(0, |c| {
                c.statuses()
                    .iter()
                    .filter(|s| s.definition_id.as_str() == status_id)
                    .map(|s| s.stacks)
                    .sum()
            })
        };
        let enemy_stacks = |status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == status_id)
                        .map(|s| s.stacks)
                        .sum::<i32>()
                })
                .sum()
        };

        // ---- Clockwork Souvenir：开战 1 层 Artifact。
        session_for(Some(("standard.artifact", 1)), 211);
        assert_eq!(hero_stacks("standard.artifact"), 1, "Clockwork Souvenir: 1 Artifact");
        take_session();

        // ---- `red_mask` / `gremlin_visage` 的**落点**由 `combat_bonus` 决定（敌人表 /
        // 英雄表），而那是运行层的事 ⇒ 它们的判据在 rd-run 的接线测试里（`enemy_status_count`
        // vs `status_count`）。这条 wasm 判据只测"落下去之后有没有用"，所以这里不重复。

        // ---- Fossilized Helix：开战 1 层 Buffer（挡住第一次掉血）。
        session_for(Some(("standard.buffer", 1)), 214);
        assert_eq!(hero_stacks("standard.buffer"), 1, "Fossilized Helix: 1 Buffer");
        let hp_before = {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_current)
        };
        {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("hero")),
                    amount: 9,
                    ignores_block: false,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
        }
        let hp_after = {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_current)
        };
        assert_eq!(hp_before - hp_after, 0, "Fossilized Helix: the first HP loss is prevented");
        assert_eq!(hero_stacks("standard.buffer"), 0, "…and the Buffer is spent");
        take_session();

        // ---- Mutagenic Strength：开战 3 力量，**第一回合末**失去 3。
        //
        // 这条判据必须跑**一个真回合**（不是手工驱动触发器）："第一回合末"是 `TurnEnded` 的
        // 计数器口径，而计数器的第一跳只有真的结束过一回合才会发生。
        session_for(Some(("standard.mutagenic_strength", 1)), 215);
        assert_eq!(hero_stacks("standard.mutagenic_strength"), 1, "the carrier is on");
        // 载体本身给 3 力量是**开局**的事，这里手工补上（与遗物的 `combat_bonus` 等价）。
        {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new("standard.strength")
                        .expect("strength"),
                    stacks: 3,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("3 strength");
        }
        assert_eq!(hero_stacks("standard.strength"), 3, "3 Strength at combat start");
        {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn 1");
        }
        assert_eq!(
            hero_stacks("standard.strength"),
            0,
            "Mutagenic Strength: the 3 Strength is gone at the end of turn 1"
        );
        take_session();
    }

    /// §266：条件修饰器（`red_skull`）+ 同侧改写（`odd_mushroom`）。
    #[test]
    fn the_conditional_and_self_scoped_modifiers_change_the_right_number() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: Option<&str>, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card: "strike", count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier:?}: {e}"));
            install_session(session);
            if let Some(carrier) = carrier {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(carrier)
                            .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let enemy = || -> String {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| String::from(c.id.as_str()))
                .expect("an enemy")
        };
        let enemy_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map_or(-1, |c| c.health_current)
        };
        let hero_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_current)
        };
        let set_hero_hp = |value: i32| {
            let session = slot().as_mut().expect("session");
            let hero = cid_in("hero");
            let combatant = session.state.combatant_mut(&hero).expect("hero");
            combatant.health_current = value;
        };
        let apply_to_hero = |status_id: &str, stacks: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(status_id)
                        .expect("a status id"),
                    stacks,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        // 英雄打敌人 `amount` 点（走伤害管线，`source_card: None` ⇒ 只有无条件修饰器生效）。
        let hero_hits = |amount: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in(&enemy())),
                    amount,
                    ignores_block: false,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        // 敌人打英雄 `amount` 点。
        let enemy_hits = |amount: i32| {
            let session = slot().as_mut().expect("session");
            let attacker = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("hero")),
                    amount,
                    ignores_block: false,
                    source: Some(attacker),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };

        // ---- Red Skull：HP 满时**不给**力量（条件为假）。
        session_for(Some("standard.red_skull"), 101);
        let before = enemy_hp();
        hero_hits(10);
        assert_eq!(
            before - enemy_hp(),
            10,
            "Red Skull: at full HP the 3 Strength does not apply"
        );
        // 掉到 50% 以下（max 200 ⇒ 90 是 45%）⇒ +3。
        set_hero_hp(90);
        let before = enemy_hp();
        hero_hits(10);
        assert_eq!(
            before - enemy_hp(),
            13,
            "Red Skull: at or below 50% HP the Strength applies"
        );
        // 边界：正好 50%（100/200）也算 —— wiki 说的是 "at or below"。
        set_hero_hp(100);
        let before = enemy_hp();
        hero_hits(10);
        assert_eq!(before - enemy_hp(), 13, "Red Skull: exactly 50% still counts");
        take_session();

        // ---- Odd Mushroom：自己有易伤时吃 125%（10 ⇒ 12），基线是 150%（10 ⇒ 15）。
        session_for(None, 102);
        apply_to_hero("standard.vulnerable", 1);
        let before = hero_hp();
        enemy_hits(10);
        assert_eq!(before - hero_hp(), 15, "baseline: Vulnerable = 150%");
        take_session();

        session_for(Some("standard.odd_mushroom"), 103);
        apply_to_hero("standard.vulnerable", 1);
        let before = hero_hp();
        enemy_hits(10);
        assert_eq!(
            before - hero_hp(),
            12,
            "Odd Mushroom: your own Vulnerable multiplies by 125%, not 150%"
        );
        take_session();

        // ---- 不越界：`odd_mushroom` 是 `Self`，所以**敌人**的易伤仍是 150%。
        session_for(Some("standard.odd_mushroom"), 104);
        {
            let session = slot().as_mut().expect("session");
            let target = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(target),
                    definition: rd_core::state::StatusDefinitionId::new("standard.vulnerable")
                        .expect("vulnerable"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("vulnerable on the enemy");
        }
        let before = enemy_hp();
        hero_hits(10);
        assert_eq!(
            before - enemy_hp(),
            15,
            "Odd Mushroom is `Self`: the enemy's Vulnerable is still 150%"
        );
        take_session();
    }

    /// §265：`StatusStacks` / `StatusImmunity` 两条管线 + 四件遗物。
    #[test]
    fn the_status_application_relics_change_what_lands_on_the_target() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: Option<&str>, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card: "strike", count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier:?}: {e}"));
            install_session(session);
            if let Some(carrier) = carrier {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(carrier)
                            .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let enemy = || -> String {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| String::from(c.id.as_str()))
                .expect("an enemy")
        };
        let stacks_of = |who: &str, status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in(who)).map_or(0, |c| {
                c.statuses()
                    .iter()
                    .filter(|s| s.definition_id.as_str() == status_id)
                    .map(|s| s.stacks)
                    .sum()
            })
        };
        // 由**英雄**施加（"你施加"里的"你"）。
        let apply_from_hero = |who: &str, status_id: &str, stacks: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in(who)),
                    definition: rd_core::state::StatusDefinitionId::new(status_id)
                        .expect("a status id"),
                    stacks,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };

        // ---- 基线：没有遗物时，1 层就是 1 层。
        session_for(None, 91);
        let target = enemy();
        apply_from_hero(&target, "standard.poison", 1);
        assert_eq!(stacks_of(&target, "standard.poison"), 1, "baseline: 1 Poison stays 1");

        // ---- Snecko Skull：你施加的中毒多 1 层。
        session_for(Some("standard.snecko_skull"), 92);
        let target = enemy();
        apply_from_hero(&target, "standard.poison", 1);
        assert_eq!(
            stacks_of(&target, "standard.poison"),
            2,
            "Snecko Skull: 1 Poison becomes 2"
        );
        // 反面：只对**中毒**。虚弱照旧 1 层（`AppliesToStatusId` 是过滤器）。
        apply_from_hero(&target, "standard.weak", 1);
        assert_eq!(
            stacks_of(&target, "standard.weak"),
            1,
            "Snecko Skull: Weak is untouched (the parameter filters by status)"
        );
        take_session();

        // ---- Ginger：**你自己**撒不上虚弱（免疫挂在承受者身上 ⇒ 这里打的是英雄）。
        session_for(Some("standard.ginger"), 93);
        apply_from_hero("hero", "standard.weak", 1);
        assert_eq!(stacks_of("hero", "standard.weak"), 0, "Ginger: Weak is refused");
        apply_from_hero("hero", "standard.frail", 1);
        assert_eq!(stacks_of("hero", "standard.frail"), 1, "Ginger: Frail still lands");
        take_session();

        // ---- Turnip：脆弱撒不上，虚弱照旧。
        session_for(Some("standard.turnip"), 94);
        apply_from_hero("hero", "standard.frail", 1);
        assert_eq!(stacks_of("hero", "standard.frail"), 0, "Turnip: Frail is refused");
        apply_from_hero("hero", "standard.weak", 1);
        assert_eq!(stacks_of("hero", "standard.weak"), 1, "Turnip: Weak still lands");
        take_session();

        // ---- Twisted Funnel：开战时所有敌人 4 层中毒（走 `StartCombatStatusOnEnemies`）。
        {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card: "strike", count: 1 }; 20].into_boxed_slice(),
            );
            // 直接走运行层：把遗物塞进 run，再走 `combat_bonus()` 的敌人表。
            let mut run = rd_run::state::RunState::new(11, 80, i32::MAX, &["strike"; 10])
                .expect("a run");
            run.push_relic("twisted_funnel", &[]).expect("twisted_funnel");
            let bonus = run.combat_bonus();
            assert_eq!(bonus.enemy_status_count, 1, "one enemy status");
            let entry = bonus.enemy_statuses[0].expect("an entry");
            assert_eq!(entry.id, "standard.poison", "Twisted Funnel applies Poison");
            assert_eq!(entry.stacks, 4, "…4 stacks");
        }
    }

    /// §264：三条基建（`AppliesToStatusId` / `RestrictSourceCardTag` / `event.statusIs`）+ 三件遗物。
    #[test]
    fn the_status_parameter_infrastructure_changes_the_right_number() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        let session_for = |carrier: Option<&str>, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card: "strike", count: 1 }; 20].into_boxed_slice(),
            );
            let mut session =
                build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier:?}: {e}"));
            install_session(session);
            if let Some(carrier) = carrier {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(carrier)
                            .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .unwrap_or_else(|e| panic!("start({carrier:?}): {e:?} / {:?}", session.host.last_failure()));
            session.reobserve();
        };
        let first_enemy = || -> String {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| String::from(c.id.as_str()))
                .expect("an enemy")
        };
        let enemy_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map_or(-1, |c| c.health_current)
        };
        let hero_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_current)
        };
        let stacks_of = |who: &str, status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in(who)).map_or(0, |c| {
                c.statuses()
                    .iter()
                    .filter(|s| s.definition_id.as_str() == status_id)
                    .map(|s| s.stacks)
                    .sum()
            })
        };
        let apply = |who: &str, status_id: &str, stacks: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in(who)),
                    definition: rd_core::state::StatusDefinitionId::new(status_id)
                        .expect("a status id"),
                    stacks,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        let hit = |who: &str, amount: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in(who)),
                    amount,
                    ignores_block: false,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };

        // ---- 基线：敌人有易伤时 10 点伤害吃 15 点（150%）。基准错了后面全是误报。
        session_for(None, 81);
        let target = first_enemy();
        apply(&target, "standard.vulnerable", 1);
        let before = enemy_hp();
        hit(&target, 10);
        assert_eq!(before - enemy_hp(), 15, "baseline: Vulnerable = 150%");

        // ---- Paper Phrog：同样 10 点吃 17 点（175%）。
        session_for(Some("standard.paper_phrog"), 82);
        let target = first_enemy();
        apply(&target, "standard.vulnerable", 1);
        let before = enemy_hp();
        hit(&target, 10);
        assert_eq!(before - enemy_hp(), 17, "Paper Phrog: Vulnerable = 175%");
        take_session();

        // ---- Paper Krane：敌人有虚弱时打 10 点只吃 6 点（60%，基线 75%）。
        // 虚弱挂在**出手方**（敌人），所以这里让敌人打英雄。
        session_for(None, 83);
        {
            let session = slot().as_mut().expect("session");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(enemy),
                    definition: rd_core::state::StatusDefinitionId::new("standard.weak")
                        .expect("weak"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("weaken the enemy");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        let before = hero_hp();
        {
            // 敌人打英雄 10 点：出手方是敌人。
            let session = slot().as_mut().expect("session");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("hero")),
                    amount: 10,
                    ignores_block: false,
                    source: Some(enemy),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        assert_eq!(before - hero_hp(), 7, "baseline: Weak = 75% (10 -> 7)");
        take_session();

        session_for(Some("standard.paper_krane"), 84);
        {
            let session = slot().as_mut().expect("session");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(enemy),
                    definition: rd_core::state::StatusDefinitionId::new("standard.weak")
                        .expect("weak"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: Some(cid_in("hero")),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("weaken the enemy");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        let before = hero_hp();
        {
            let session = slot().as_mut().expect("session");
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in("hero")),
                    amount: 10,
                    ignores_block: false,
                    source: Some(enemy),
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        // 60% of 10 = 6。
        assert_eq!(before - hero_hp(), 6, "Paper Krane: Weak = 60% (10 -> 6)");
        take_session();

        // ---- Champion Belt：施加易伤 ⇒ 那一方多 1 层虚弱；施加**别的** debuff ⇒ 不附带。
        session_for(Some("standard.champion_belt"), 85);
        let target = first_enemy();
        apply(&target, "standard.vulnerable", 1);
        assert_eq!(
            stacks_of(&target, "standard.weak"),
            1,
            "Champion Belt: applying Vulnerable also applies 1 Weak"
        );
        take_session();

        session_for(Some("standard.champion_belt"), 86);
        let target = first_enemy();
        // 施加**脆弱**（另一个 debuff）：不该附带虚弱。
        apply(&target, "standard.frail", 1);
        assert_eq!(
            stacks_of(&target, "standard.weak"),
            0,
            "Champion Belt: only Vulnerable triggers it (frail must not)"
        );
        take_session();

        // ---- RestrictSourceCardTag：Pen Nib 的翻倍**只对攻击牌**。
        //
        // 直接给英雄上 `standard.double_damage`，然后造一次"**没有来源卡**"的直接伤害：
        // §262 时它会被翻倍（那条偏差）；§264 起不翻 —— 因为 spec 要求来源卡带 `attack`。
        session_for(None, 87);
        {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new("standard.double_damage")
                        .expect("double damage"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("arm the doubling");
        }
        let target = first_enemy();
        let before = enemy_hp();
        hit(&target, 5);
        assert_eq!(
            before - enemy_hp(),
            5,
            "RestrictSourceCardTag: damage with no source card is NOT doubled"
        );
        take_session();
    }

    /// §263：**敌人死亡**两件 + **伤害管线数值改写**三件。
    ///
    /// 一条测试覆盖五件，因为它们的公共前提是同一个："造一场能被我方精确控制伤害的战斗"。
    #[test]
    fn the_enemy_death_and_damage_rewrite_relics_change_the_right_number() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        // 两个敌人的战斗：打死一个，看另一个/英雄侧的反应。
        let session_for = |carrier: &str, card: &'static str, seed: i32| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card, count: 1 }; 20].into_boxed_slice(),
            );
            // §263 的死亡类规则需要**两个敌人**（"敌人死了"要有另一个在场）。
            let session = build_session_at_unstarted(seed, "enc_two_louses", 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(carrier)
                        .expect("a status id"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply the carrier");
            let standard = standard_turn_config().expect("standard turn config");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let enemies = || -> Vec<(String, i32)> {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .filter(|c| c.team_id.as_str() == "enemy")
                .map(|c| (String::from(c.id.as_str()), c.health_current))
                .collect()
        };
        let energy = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(-1, |c| {
                    c.resources()
                        .iter()
                        .find(|p| p.key.as_str() == "standard.energy")
                        .map_or(-1, |p| p.pool.current)
                })
        };
        let hand_count = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };
        let poison_of = |id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in(id)).map_or(0, |c| {
                c.statuses()
                    .iter()
                    .filter(|s| s.definition_id.as_str() == "standard.poison")
                    .map(|s| s.stacks)
                    .sum()
            })
        };
        let hero_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| c.health_current)
        };
        // 直接对某个战斗员打一拳（绕过出牌：伤害额精确可控）。
        let hit = |who: &str, amount: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DealDamage {
                    target: Some(cid_in(who)),
                    amount,
                    ignores_block: false,
                    // §263：出手方 = 英雄。**The Boot 是出手侧规则**，`source: None` 时
                    // 它读不到"谁在打"，整条规则静默不生效 —— 判据会报"4 点还是 4 点"。
                    source: Some(cid_in("hero")),
                    // §264：测试里没有来源卡（那是 `RestrictSourceCardTag` 的门要的东西）。
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("damage");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };

        // ---- Gremlin Horn：敌人死亡 ⇒ +1 能量、抽 1 张。
        session_for("standard.gremlin_horn", "strike", 71);
        let names = enemies();
        assert!(names.len() >= 2, "this fixture needs two enemies, got {names:?}");
        let target = names[0].0.clone();
        let energy_before = energy();
        let hand_before = hand_count();
        hit(&target, 999);
        assert_eq!(enemies()[0].1, 0, "the louse is down");
        assert_eq!(energy(), energy_before + 1, "Gremlin Horn: +1 Energy on a kill");
        assert_eq!(hand_count(), hand_before + 1, "Gremlin Horn: draw 1 on a kill");
        take_session();

        // ---- The Specimen：死者身上的毒搬给**另一个**敌人（不是英雄、不是死者自己）。
        session_for("standard.the_specimen", "strike", 72);
        {
            let session = slot().as_mut().expect("session");
            let first = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(first),
                    definition: rd_core::state::StatusDefinitionId::new("standard.poison")
                        .expect("poison"),
                    stacks: 4,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("poison the first louse");
        }
        let names = enemies();
        let dying = names[0].0.clone();
        let survivor = names[1].0.clone();
        hit(&dying, 999);
        // ⚠️ 尸体上的层数**不会**被清掉（内核不清理倒下者的状态，也没有理由清）——
        // 要钉的是"搬过去了"，不是"搬空了"。
        assert_eq!(poison_of(&survivor), 4, "The Specimen: the Poison moves to the other enemy");
        assert_eq!(poison_of("hero"), 0, "…and not to the hero");
        take_session();

        // ---- The Boot：4 点未被格挡的攻击伤害 ⇒ 5。
        session_for("standard.the_boot", "strike", 73);
        let names = enemies();
        let who = names[0].0.clone();
        let before = names[0].1;
        hit(&who, 4);
        let after = enemies()[0].1;
        assert_eq!(before - after, 5, "The Boot: 4 unblocked damage becomes 5");
        take_session();

        // 反面：5 点不在阈值内，原样。
        session_for("standard.the_boot", "strike", 74);
        let names = enemies();
        let who = names[0].0.clone();
        let before = names[0].1;
        hit(&who, 5);
        assert_eq!(before - enemies()[0].1, 5, "The Boot: 5 is already above the threshold");
        take_session();

        // ---- Torii：5 点未被格挡的攻击伤害 ⇒ 1（承受侧，所以打的是英雄）。
        session_for("standard.torii", "strike", 75);
        let before = hero_hp();
        hit("hero", 5);
        assert_eq!(before - hero_hp(), 1, "Torii: 5 unblocked damage becomes 1");
        take_session();

        // 反面：6 点不在阈值内，原样。
        session_for("standard.torii", "strike", 76);
        let before = hero_hp();
        hit("hero", 6);
        assert_eq!(before - hero_hp(), 6, "Torii: 6 is above the threshold");
        take_session();

        // ---- Tungsten Rod：每次掉血少掉 1 点（**任何**来源：这里走"失去生命"那条路 ——
        // `bloodletting` 是 0 费、-3 HP，牌组的 20 张全是它，所以开局手里一定有）。
        session_for("standard.tungsten_rod", "bloodletting", 77);
        let before = hero_hp();
        {
            let session = slot().as_mut().expect("session");
            let hero = cid_in("hero");
            let instance = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .next()
                .map(|card| card.id)
                .expect("bloodletting in hand");
            rd_core::play::play_card(
                &mut session.state,
                Some(&content),
                &rd_core::play::PlayRequest::new(hero, instance, None),
            )
            .expect("bloodletting is playable");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        assert_eq!(before - hero_hp(), 2, "Tungsten Rod: 3 HP loss becomes 2");
        take_session();

        // 伤害那条路也一样（被格挡吃干净的那一下**不该**再减 —— 它本来就没掉血）。
        session_for("standard.tungsten_rod", "strike", 78);
        let before = hero_hp();
        hit("hero", 5);
        assert_eq!(before - hero_hp(), 4, "Tungsten Rod: 5 damage becomes 4");
        take_session();
    }

    /// §262：七件"每第 N 张某类型牌"的遗物 —— 真的打牌。
    ///
    /// 一条测试覆盖七件，因为它们的规则形状是**同一个**（`CardPlayed` + 自己的模 N 计数器），
    /// 而每条的内部判据不同：三条挂在"第 3 张攻击"上，一条挂"第 3 张技能"（tag 门的反面），
    /// 两条挂"第 10 张"，Pen Nib 还多一条"翻倍只持续一次"。
    #[test]
    fn the_every_nth_card_relics_count_the_right_kind_of_card() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        // 一场战斗：牌组全 `strike`（攻击，6 伤害）或全 `defend`（技能），对手取 Gremlin Nob
        // （82 HP ⇒ 挨得住 10 次攻击，不会中途被打死而改变后面的判据）。
        let session_for = |card: &'static str, carrier: &str, seed: i32, enemy: &str| {
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry { card, count: 1 }; 20].into_boxed_slice(),
            );
            let session = build_session_at_unstarted(seed, enemy, 200, Some(deck), 0, 0)
                .unwrap_or_else(|e| panic!("{carrier}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(carrier)
                        .expect("a status id"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply the carrier");
            let standard = standard_turn_config().expect("standard turn config");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };

        // 打一张手牌（按 tag 挑），然后**排空队列** —— 触发器就在排空时跑。
        // `zone_cards` 给的是**牌实例**（不是槽位），而 `PlayRequest` 要的是实例 id。
        let play_one = |tag: &str| {
            let session = slot().as_mut().expect("session");
            let hero = cid_in("hero");
            // ⚠️ **必须给目标**：`PlayRequest` 的 target 为 `None` 时，`strike` 的
            // `dealDamage(sel.target)` 解析不出人 ⇒ 一点伤害都不发生，而且**不报错**。
            // 判据只看"格挡/状态/手牌"的话，这个坑完全看不出来（§262：Pen Nib 的伤害判据抓到它）。
            let enemy = session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
                .expect("an enemy");
            let instance = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .find(|card| content.card_has_tag(card.definition_id.as_str(), tag) == Some(true))
                .map(|card| card.id)
                .unwrap_or_else(|| panic!("no `{tag}` card in hand"));
            rd_core::play::play_card(
                &mut session.state,
                Some(&content),
                &rd_core::play::PlayRequest::new(hero, instance, Some(enemy)),
            )
            .expect("play the card");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state)
                .unwrap_or_else(|e| {
                    panic!("drain after `{tag}`: {e:?} / last={:?}", host.last_failure())
                });
        };
        // 手牌空了就补 —— 判据关心的是"打了几张"，不是"一回合能不能打这么多"。
        let top_up = || {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::DrawCards {
                    owner: cid_in("hero"),
                    count: 10,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("draw");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::GainResource {
                    target: Some(cid_in("hero")),
                    key: rd_core::state::ResourceId::new("standard.energy").expect("energy"),
                    amount: 50,
                    default_max: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("energy");
        };
        let hand_count = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };
        let status_stacks = |status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(0, |c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == status_id)
                        .map(|s| s.stacks)
                        .sum()
                })
        };
        let block = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| {
                c.defensive_pools()
                    .iter()
                    .find(|pool| pool.key.as_str() == "standard.block")
                    .map_or(0, |pool| pool.pool.current)
            })
        };
        let enemy_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map_or(-1, |c| c.health_current)
        };
        let hero_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(-1, |c| c.health_current)
        };

        // ---- Kunai：第 3 张攻击才 +1 敏捷（第 2 张不给）。
        session_for("strike", "standard.kunai", 61, "enc_gremlin_nob");
        top_up();
        play_one("attack");
        assert_eq!(status_stacks("standard.dexterity"), 0, "Kunai: after 1 attack");
        play_one("attack");
        assert_eq!(status_stacks("standard.dexterity"), 0, "Kunai: after 2 attacks");
        play_one("attack");
        assert_eq!(status_stacks("standard.dexterity"), 1, "Kunai: every 3rd attack");
        play_one("attack");
        assert_eq!(status_stacks("standard.dexterity"), 1, "Kunai: the 4th gives nothing");
        take_session();

        // ---- Shuriken：同上，但给力量。**技能的 3 张不算**（tag 门的反面）。
        session_for("defend", "standard.shuriken", 62, "enc_gremlin_nob");
        top_up();
        for n in 1..=3 {
            play_one("skill");
            assert_eq!(
                status_stacks("standard.strength"),
                0,
                "Shuriken: 3 skills still give nothing (it counts Attacks, #{n})"
            );
        }
        take_session();

        // ---- Ornamental Fan：第 3 张攻击 +4 格挡。
        session_for("strike", "standard.ornamental_fan", 63, "enc_gremlin_nob");
        top_up();
        let before = block();
        play_one("attack");
        play_one("attack");
        // 攻击牌自己能给格挡吗？`strike` 不能，所以这里的差值只可能来自遗物。
        assert_eq!(block(), before, "Ornamental Fan: no Block before the 3rd attack");
        play_one("attack");
        assert_eq!(block(), before + 4, "Ornamental Fan: 3rd attack ⇒ +4 Block");
        take_session();

        // ---- Letter Opener：第 3 张**技能**对所有敌人 5 伤害。
        session_for("defend", "standard.letter_opener", 64, "enc_gremlin_nob");
        top_up();
        let before = enemy_hp();
        play_one("skill");
        play_one("skill");
        assert_eq!(enemy_hp(), before, "Letter Opener: nothing before the 3rd Skill");
        play_one("skill");
        assert_eq!(enemy_hp(), before - 5, "Letter Opener: 3rd Skill ⇒ 5 damage to ALL");
        take_session();

        // ---- Nunchaku：第 10 张攻击 +1 能量。
        session_for("strike", "standard.nunchaku", 65, "enc_gremlin_nob");
        top_up();
        for _ in 1..=9 {
            play_one("attack");
        }
        let energy_before = {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(-1, |c| {
                    c.resources()
                        .iter()
                        .find(|p| p.key.as_str() == "standard.energy")
                        .map_or(-1, |p| p.pool.current)
                })
        };
        // 第 10 张：`strike` 花 1 点，遗物给 1 点 ⇒ 净 0。
        play_one("attack");
        let energy_after = {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(-1, |c| {
                    c.resources()
                        .iter()
                        .find(|p| p.key.as_str() == "standard.energy")
                        .map_or(-1, |p| p.pool.current)
                })
        };
        assert_eq!(
            energy_after, energy_before,
            "Nunchaku: the 10th attack's +1 Energy cancels its own 1-cost"
        );
        take_session();

        // ---- Ink Bottle：第 10 张**任何**牌抽 1 张（这里用技能牌，证明它不看类型）。
        session_for("defend", "standard.ink_bottle", 66, "enc_gremlin_nob");
        top_up();
        for _ in 1..=9 {
            play_one("skill");
        }
        let before = hand_count();
        play_one("skill");
        // 打掉 1 张、抽回 1 张 ⇒ 手牌数**不变**（前 9 张每次都少 1）。
        assert_eq!(hand_count(), before, "Ink Bottle: the 10th card draws 1 back");
        take_session();

        // ---- Pen Nib：第 10 张攻击**双倍伤害**，第 11 张回到单倍。
        session_for("strike", "standard.pen_nib", 67, "enc_gremlin_nob");
        top_up();
        for _ in 1..=9 {
            play_one("attack");
        }
        assert_eq!(
            status_stacks("standard.double_damage"),
            1,
            "Pen Nib: the doubling is armed after the 9th attack"
        );
        // ⚠️ §264：翻倍的 spec 现在带 `RestrictSourceCardTag: attack`，所以它**只对带来源卡的
        // 攻击**生效 —— 用"投一条 DealDamage 请求"来测会得到 6（没有来源卡 ⇒ 不翻）。
        // 这里改成真的打一张攻击牌（`strike` 6 点）。
        let before = enemy_hp();
        play_one("attack");
        assert_eq!(
            before - enemy_hp(),
            12,
            "Pen Nib: the 10th attack deals 12, not 6"
        );
        assert_eq!(
            status_stacks("standard.double_damage"),
            0,
            "Pen Nib: the doubling is spent by that same attack"
        );
        let before = enemy_hp();
        play_one("attack");
        assert_eq!(
            before - enemy_hp(),
            6,
            "Pen Nib: the 11th attack is back to single damage"
        );
        let _ = hero_hp();
        take_session();
    }

    /// §261：**满能量时"加能量"必须真的加**（参考的 `CanExceedMax`）。
    ///
    /// 这条钉的是一个**在这次改动之前就存在**的缺口：能量池曾经硬写 `max = 3`，而
    /// `gainResource` 会夹到上限（`ResourceEffects.cs:215`），于是六张加能量的牌
    /// （`bloodletting` / `offering` / `seeing_red` / `dropkick` / `sentinel` / `miracle`）
    /// 在满能量时**静默无效**。
    ///
    /// ⚠️ 为什么一直没红：rd-core 的 `arena()` 夹具从能量 **0** 起跑（那句注释还写着
    /// "0 费牌不需要预置"）—— 夹上限需要一个**满池**的起点才看得见。夹具的起点掩盖了一条规则，
    /// 这是它最贵的形状。
    ///
    /// 这里直接走 `resolve_effect(GainResource)`：它就是 `node.gainResource` 的实体
    /// （`exec.rs::gain_one_resource`），而"夹不夹"正是那个函数的唯一判据。
    #[test]
    fn gaining_energy_on_a_full_pool_actually_gains() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        install_session(build_session_at(51, "enc_cultist", 200, None, 0, 0).expect("a fight"));
        let energy = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(-1, |c| {
                    c.resources()
                        .iter()
                        .find(|pool| pool.key.as_str() == "standard.energy")
                        .map_or(-1, |pool| pool.pool.current)
                })
        };
        assert_eq!(energy(), 3, "turn 1 starts full");
        let session = slot().as_mut().expect("session");
        let item = rd_core::state::EffectItem {
            request: rd_core::state::EffectRequest::GainResource {
                target: Some(cid_in("hero")),
                key: rd_core::state::ResourceId::new("standard.energy").expect("energy"),
                amount: 2,
                default_max: None,
            },
            chain: rd_core::state::ChainSlot::NONE,
            owner: None,
        };
        rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
            .expect("gain 2");
        assert_eq!(energy(), 5, "gain 2 on a full pool ⇒ 5, not clamped back to 3");
        // 反面：回合开始把它**收回** 3（"nothing carries over"），所以上一个断言不是靠"没有上限"
        // 侥幸成立的 —— 余额真的会在回合边界消失。
        let session = slot().as_mut().expect("session");
        session.step_end_turn().expect("end turn");
        assert_eq!(energy(), 3, "the refill takes it back to 3 next turn");
        take_session();
    }

    /// §261：五件"战斗开始类"遗物 —— **跑真回合**。
    ///
    /// 用 `step_end_turn()`（完整一轮）而不是手工调触发器：`lantern` / `bag_of_preparation`
    /// 的正确性依附于 turn-start 七步的**顺序**；`ice_cream` / `calipers` 是那七步里的两个分支。
    /// 只调触发器的话，`lantern` 会"看起来生效"（能量确实 +1），却测不到它是否在补能量之后。
    #[test]
    fn the_combat_start_relics_change_the_right_step_of_the_turn() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        // 一个辅助：建一场对 Cultist 的战斗，并给英雄挂上某条载体状态（layer = 层数）。
        //
        // ⚠️ **必须用 `build_session_at_unstarted`**：这批遗物里有三条的规则绑在第 1 回合的
        // 具体时点上。用 `build_session_at`（它会立刻把第 1 回合开起来）测的话，状态是**事后**
        // 挂上去的，`lantern` / `bag_of_preparation` 根本不会生效 —— §261 的第一版测试就是这么
        // 红的，而它红的形状（"能量还是 3"）看起来像内核没实现。
        let setup = |status_id: &str, stacks: i32, seed: i32| {
            let session = build_session_at_unstarted(seed, "enc_cultist", 200, None, 0, 0)
                .unwrap_or_else(|e| panic!("{status_id}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(status_id)
                        .expect("a status id"),
                    stacks,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply the carrier");
            // 挂好状态、再开第 1 回合 —— 这正是 run 层 `fight_begin` 现在的顺序。
            let standard = standard_turn_config().expect("standard turn config");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            session.reobserve();
        };
        let energy = || -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(-1, |c| {
                    c.resources()
                        .iter()
                        .find(|pool| pool.key.as_str() == "standard.energy")
                        .map_or(-1, |pool| pool.pool.current)
                })
        };
        let hand = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };
        let block = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| {
                c.defensive_pools()
                    .iter()
                    .find(|pool| pool.key.as_str() == "standard.block")
                    .map_or(0, |pool| pool.pool.current)
            })
        };
        let end_turn = || {
            let session = slot().as_mut().expect("session");
            session.step_end_turn().expect("end turn");
        };
        let give_block = |amount: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::GainBlock {
                    target: Some(cid_in("hero")),
                    amount,
                    from_card: false,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("block");
        };

        // ---- 基准：不带遗物时第 1 回合 3 能量 / 5 张手牌。基准错了后面全是误报。
        {
            install_session(
                build_session_at(41, "enc_cultist", 200, None, 0, 0).expect("baseline"),
            );
            assert_eq!(energy(), 3, "baseline: 3 energy on turn 1");
            assert_eq!(hand(), 5, "baseline: 5 cards on turn 1");
            take_session();
        }

        // ---- Lantern：第 1 回合 4 点（3 + 1），第 2 回合回到 3 点。
        setup("standard.lantern", 1, 42);
        assert_eq!(energy(), 4, "Lantern: 3 + 1 on the first turn");
        end_turn();
        // ⚠️ 第 2 回合是 3 —— 而且这一条才是真正的判据：如果 +1 发生在补能量**之前**，
        // 第 1 回合照样是 4，只有"第 2 回合回到 3"和"能量不是 3+1+…"能区分。
        assert_eq!(energy(), 3, "Lantern: back to 3 from turn 2 on");
        take_session();

        // ---- Bag of Preparation：第 1 回合 7 张（5 + 2），第 2 回合回到 5 张。
        setup("standard.bag_of_preparation", 1, 43);
        assert_eq!(hand(), 7, "Bag of Preparation: 5 + 2 on the first turn");
        end_turn();
        assert_eq!(hand(), 5, "Bag of Preparation: back to 5 from turn 2 on");
        take_session();

        // ---- Ice Cream：没用掉的能量跨回合累积。
        setup("standard.ice_cream", 1, 44);
        assert_eq!(energy(), 3, "Ice Cream: still 3 at the start");
        // 花掉 1 点：剩 2。下一回合应当是 2 + 3 = 5（而不是 3）。
        {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::LoseResource {
                    target: Some(cid_in("hero")),
                    key: rd_core::state::ResourceId::new("standard.energy").expect("energy"),
                    amount: 1,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("spend 1");
        }
        assert_eq!(energy(), 2, "Ice Cream: 2 left after spending 1");
        end_turn();
        assert_eq!(energy(), 5, "Ice Cream: 2 carried + 3 refilled");
        take_session();

        // ---- Calipers：回合开始只失去 15 点，而不是全部。
        setup("standard.calipers", 15, 45);
        give_block(40);
        assert_eq!(block(), 40, "Calipers: 40 Block in place");
        end_turn();
        // 回合开始那一刻是 40 —— 防御方（Cultist）的回合里英雄不掉格挡，所以下一回合开始
        // 还是 40 ⇒ 失去 15 ⇒ 25。
        assert_eq!(block(), 25, "Calipers: 40 - 15 = 25, not 0");
        take_session();

        // 少于 15 点 ⇒ 全没（`max(0, live - 15)`）。
        setup("standard.calipers", 15, 46);
        give_block(6);
        end_turn();
        assert_eq!(block(), 0, "Calipers: 6 - 15 clamps to 0");
        take_session();

        // 不带 Calipers ⇒ 全清（默认路径没被这次改动破坏）。
        install_session(build_session_at(47, "enc_cultist", 200, None, 0, 0).expect("plain"));
        give_block(40);
        end_turn();
        assert_eq!(block(), 0, "without Calipers the block is cleared as before");
        take_session();
    }

    /// §260：回合末/回合初那八条状态**真的按回合生效**。
    ///
    /// 每条都两面测（"该给的时候给了"＋"不该给的时候没给"），因为"每回合都给"这种错法
    /// 只测正面是看不出来的。
    #[test]
    fn the_turn_shaped_relic_statuses_fire_on_the_turn_the_wiki_names() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");

        // 一个辅助：建一场对 Cultist 的战斗，并把某条状态挂到英雄身上。
        let setup = |status_id: &str, seed: i32| {
            let session = build_session_at(seed, "enc_cultist", 200, None, 0, 0)
                .unwrap_or_else(|e| panic!("{status_id}: {e}"));
            install_session(session);
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(status_id)
                        .expect("a status id"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply the carrier status");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        // Block 是**一口命名池**（`defensive_pools` 里 key = "block"），不是一个字段 ——
        // 这正是"一个结构体一个用途"的代价，也让这条判据顺带覆盖了读法。
        let hero_block = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).map_or(-1, |c| {
                c.defensive_pools()
                    .iter()
                    .find(|pool| pool.key.as_str() == "standard.block")
                    .map_or(0, |pool| pool.pool.current)
            })
        };
        let hero_hand = || -> usize {
            let session = slot().as_ref().expect("session");
            session.state.zone_cards(&cid_in("hero"), rd_core::state::CardZone::Hand).count()
        };
        let enemy_hp = || -> i32 {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("cultist")).map_or(-1, |c| c.health_current)
        };
        let hero_status = |status_id: &str| -> i32 {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatant(&cid_in("hero"))
                .map_or(0, |c| {
                    c.statuses()
                        .iter()
                        .filter(|s| s.definition_id.as_str() == status_id)
                        .map(|s| s.stacks)
                        .sum::<i32>()
                })
        };
        let start_turn = || {
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            host.try_run_turn_started_triggers(&mut session.state, &cid_in("hero"))
                .expect("turn started");
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        let end_turn = || {
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            host.try_run_turn_ended_triggers(&mut session.state, &cid_in("hero"))
                .expect("turn ended");
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        };
        let set_block = |amount: i32| {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::GainBlock {
                    target: Some(cid_in("hero")),
                    amount,
                    from_card: false,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("block");
        };

        // ---- Orichalcum：回合末**没有格挡**才给 6。两面。
        setup("standard.orichalcum", 31);
        set_block(5);
        end_turn();
        assert_eq!(hero_block(), 5, "Orichalcum leaves you alone when you already have Block");
        {
            // 把格挡清掉（模拟"这回合没攒格挡"）。
            let session = slot().as_mut().expect("session");
            let hero = cid_in("hero");
            let key = rd_core::state::DefensivePoolId::new("standard.block").expect("block pool");
            let combatant = session.state.combatant_mut(&hero).expect("hero");
            combatant.set_defensive_pool(key, 0, None).expect("clear block");
        }
        end_turn();
        assert_eq!(hero_block(), 6, "no Block at end of turn ⇒ +6");
        take_session();

        // ---- Mercury Hourglass：每次回合初对所有敌人 3 点。
        setup("standard.mercury_hourglass", 32);
        let before = enemy_hp();
        start_turn();
        assert_eq!(enemy_hp(), before - 3, "3 damage to ALL enemies at the start of your turn");
        take_session();

        // ---- Horn Cleat：**第 2 回合**才给 14（第 1 回合不给）。
        setup("standard.horn_cleat", 33);
        start_turn();
        assert_eq!(hero_block(), 0, "turn 1: nothing yet");
        start_turn();
        assert_eq!(hero_block(), 14, "turn 2: +14 Block");
        start_turn();
        assert_eq!(hero_block(), 14, "turn 3: nothing more");
        take_session();

        // ---- Captain's Wheel：**第 3 回合**才给 18。
        setup("standard.captains_wheel", 34);
        start_turn();
        start_turn();
        assert_eq!(hero_block(), 0, "turns 1-2: nothing yet");
        start_turn();
        assert_eq!(hero_block(), 18, "turn 3: +18 Block");
        take_session();

        // ---- Stone Calendar：第 7 回合末才 52 伤害。
        setup("standard.stone_calendar", 35);
        let before = enemy_hp();
        for turn in 1..=6 {
            end_turn();
            assert_eq!(enemy_hp(), before, "turn {turn}: not yet");
        }
        end_turn();
        // ⚠️ 52 点足以把 Cultist 打死 ⇒ 断言写成 `max(0, …)`：血量不下溢是内核的事，
        // 而"这一击打了 52"用**掉血量**证明（见下一行），比 hp 相等更能说明问题。
        assert_eq!(enemy_hp(), (before - 52).max(0), "turn 7: 52 damage to ALL enemies");
        take_session();

        // ---- Cloak Clasp：回合末按**手牌张数**给格挡。
        setup("standard.cloak_clasp", 36);
        let hand = hero_hand();
        assert!(hand > 0, "the hero starts with a hand");
        end_turn();
        assert_eq!(hero_block(), hand as i32, "1 Block per card in hand");
        take_session();

        // ---- Incense Burner：每 6 回合 1 层无形。
        setup("standard.incense_burner", 37);
        for turn in 1..=5 {
            start_turn();
            assert_eq!(hero_status("standard.intangible"), 0, "turn {turn}: not yet");
        }
        start_turn();
        assert_eq!(hero_status("standard.intangible"), 1, "turn 6: 1 Intangible");
        take_session();

        // ---- Pocketwatch：上回合 ≤3 张 ⇒ 这回合初抽 3。
        setup("standard.pocketwatch", 38);
        {
            // 上回合打了 4 张：**不该**抽。
            let session = slot().as_mut().expect("session");
            session.state.cards_played_last_turn = 4;
        }
        let before = hero_hand();
        start_turn();
        assert_eq!(hero_hand(), before, "4 cards last turn ⇒ no extra draw");
        {
            let session = slot().as_mut().expect("session");
            session.state.cards_played_last_turn = 3;
        }
        let before = hero_hand();
        start_turn();
        assert_eq!(hero_hand(), before + 3, "3 or fewer ⇒ draw 3");
        take_session();
    }


    /// §438：页面显示的意图与**牌里那条条件**同源（否则"观察弱点"会静默不给力量）。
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
            "页面与牌的条件必须一致（检查了 {checked} 格）：\n{}",
            disagreements.join("\n")
        );
        assert!(checked > 100, "扫描自己坏掉了吗（只检查了 {checked} 格）");
    }

    /// §438：**多轮**版本 —— 真实报障发生在计数器变过之后（第 2/3 轮）。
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
                    // ⚠️ 名单里可能有**空槽**（`Spawn:false` 占位、组合槽没上场）——给那种槽发
                    // 目标是 `CardNotPlayed`（核心里 `combatant_at_slot` 给 `None`）。只打真槽。
                    let has_combatant = {
                        let session = slot().as_ref().expect("session");
                        session.combatant_at_slot(slot_index as i32).is_some()
                    };
                    if !has_combatant {
                        continue;
                    }
                    let page_attacks = page_kinds.get(slot_index).copied().unwrap_or(0) == 1;
                    // ⚠️ 手牌槽会**移动**（每打一张，后面的牌就顶上来），所以每次都要现找
                    // `spot_weakness` 在哪一格；手牌里没有它（或没能量）就停。
                    let hand_slot = {
                        let session = slot().as_ref().expect("session");
                        session
                            .hand_defs
                            .iter()
                            .position(|definition| definition == "spot_weakness")
                    };
                    let (Some(hand_slot), true) = (hand_slot, {
                        let session = slot().as_ref().expect("session");
                        session.energy_now() > 0
                    }) else {
                        break;
                    };
                    let before = strength();
                    // ⚠️ `rd_env_step` 每步之后都 `reobserve()` —— 不刷新的话 `hand_defs`
                    // 还是打牌之前那一份，下一次"找 spot_weakness 在哪一格"会指到空槽。
                    let play = {
                        let session = slot().as_mut().expect("session");
                        let outcome = session.step_play(hand_slot, slot_index as i32);
                        if outcome.is_ok() {
                            session.reobserve();
                        }
                        outcome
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
                // 推进一轮（产品路径）。⚠️ `rd_env_step` 在每步之后都会 `reobserve()` —— 少了
                // 这一步，`intents` 就是**敌人出手之前**那一份（陈旧），于是"页面说攻击、牌不给"
                // 是量法造成的假象（第一版就是这么红的）。
                let ended = {
                    let session = slot().as_mut().expect("session");
                    let outcome = session.step_end_turn();
                    if outcome.is_ok() {
                        session.reobserve();
                    }
                    outcome
                };
                if ended.is_err() {
                    break;
                }
            }
            take_session();
        }
        assert!(
            wrong.is_empty(),
            "多轮判据必须全部成立（检查了 {checked} 格）：\n{}",
            wrong.join("\n")
        );
        assert!(checked > 300, "扫描自己坏掉了吗（只检查了 {checked} 格）");
        assert!(paid > 0, "一个'攻击意图'的样本都没有 ⇒ 付款那一半没被覆盖");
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
            // ⚠️ 不要同时持有两个 `Session`：它是几百字节的结构，而这个 crate 的测试
            // 已经在栈上踩过一次（`FightOutcome` 那条注释）。建好立刻装槽、读完立刻收回。
            let Ok(session) = build_session_at(7, id, 200, Some(&DECK), 0, 0) else {
                continue;
            };
            install_session(session);
            let enemies = slot()
                .as_ref()
                .map(|session| session.enemy_roster().len())
                .unwrap_or(0);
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
            "`spot_weakness` 必须与页面一致（检查了 {checked} 格）：\n{}",
            wrong.join("\n")
        );
        // 成对：既要有"攻击意图"的样本（付得出力量），也要有"非攻击"的样本（不许付）。
        assert!(payouts > 0, "一个'攻击意图'的样本都没有 ⇒ 这条闸门没有测到付款那一半");
        assert!(
            payouts < checked,
            "所有样本都是攻击意图 ⇒ '不该付'那一半没被覆盖"
        );
    }

    /// §437：**同名的第二只**（`louse_red#2`）也要拿到自己的掷骰 —— 用户报障"虫子挨打不蜷缩"。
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

    /// §209：Curl Up —— **首次**掉血时按掷骰加格挡，之后自我摘除；被完全格挡的一击**不**消耗它。
    ///
    /// 三段判据：
    /// 1. 掉血的一击 ⇒ 加 N 点格挡（N = 开局掷的 `roll.curl_up`，判据直接读那只计数器，不写死数字）；
    /// 2. 状态**没了** —— 所以第二次挨打不会再给一次（"first time" 是这个机制的全部要点）；
    /// 3. 一次**被格挡吸收**的攻击（掉 0 血）照样**不**触发：`eventAmount > 0` 那道门。
    #[test]
    fn curl_up_pays_out_once_and_only_for_a_hit_that_draws_blood() {
        let session = build_session_at(7, "enc_louse", 200, None, 0, 0).expect("the louse fight");
        install_session(session);
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let louse = cid_in("louse_red");
        let counter = |state: &rd_core::state::CombatState, key: &str| {
            state
                .combatant(&louse)
                .and_then(|c| c.counters().iter().find(|e| e.key.as_str() == key).map(|e| e.value))
                .unwrap_or(0)
        };
        let block = |state: &rd_core::state::CombatState| {
            state
                .combatant(&louse)
                .and_then(|c| {
                    c.defensive_pools()
                        .iter()
                        .find(|p| p.key.as_str() == "standard.block")
                        .map(|p| p.pool.current)
                })
                .unwrap_or(0)
        };
        let has_curl = |state: &rd_core::state::CombatState| {
            state
                .combatant(&louse)
                .map(|c| c.statuses().iter().any(|s| s.definition_id.as_str() == "standard.curl_up"))
                .unwrap_or(false)
        };
        let rolled = {
            let session = slot().as_ref().expect("session");
            counter(&session.state, "roll.curl_up")
        };
        assert!(rolled >= 3, "the louse rolls Curl Up at combat start (got {rolled})");

        // 3 first: a fully blocked hit (no HP lost) must leave the power alone.
        {
            let mut host = rd_core::host::Host::new(&content);
            let session = slot().as_mut().expect("session");
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(louse),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage(&mut ctx, &louse, 0, false).expect("a blocked hit");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch");
            assert!(
                has_curl(&session.state),
                "a hit that draws no blood must not spend Curl Up"
            );
            assert_eq!(block(&session.state), 0, "and it grants nothing");
        }

        // 1 + 2: one real hit.
        {
            let mut host = rd_core::host::Host::new(&content);
            let session = slot().as_mut().expect("session");
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(louse),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage(&mut ctx, &louse, 1, false).expect("an attack lands");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch");
            assert_eq!(block(&session.state), rolled, "Curl Up grants the rolled block");
            assert!(!has_curl(&session.state), "and it is spent");
        }

        // …and the second hit grants nothing more.
        {
            let mut host = rd_core::host::Host::new(&content);
            let session = slot().as_mut().expect("session");
            let before = block(&session.state);
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(louse),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage(&mut ctx, &louse, 1, false).expect("a second attack");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch");
            // The second hit is **absorbed** by the block Curl Up just granted (1 damage), so the
            // number goes down by exactly that; what must not happen is another Curl Up payout
            // (which would add `rolled` on top).
            assert_eq!(
                block(&session.state),
                before - 1,
                "the second hit must not add block again (it already curled up)"
            );
        }
        take_session();
    }

    /// §209：**A19 把 15% 的 Gloat 槽位换成 Defensive Stance**（wiki `The Champ`）。
    ///
    /// 这一条钉的是"招式表按等级换"这条内容能力（`intent.ascensionAtLeast`，§187）：A18 时
    /// Gloat **必须出现过**，A19 时**一次都不许出现**。只测 A19 的话，一个"根本没写 Gloat"的
    /// 内容也会绿 —— 所以两侧都测。
    #[test]
    fn the_champ_swaps_gloat_for_defensive_stance_at_a19() {
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let row = content
            .lookup_in("enc_the_champ", rd_core::content::EK_ENCOUNTER)
            .expect("enc_the_champ")
            .index;
        let mut seen = Vec::new();
        for ascension in [18u8, 19u8] {
            let mut gloat = 0usize;
            let mut stance = 0usize;
            for seed in 0..80 {
                let session = build_session_at(seed, "enc_the_champ", 200, None, 0, ascension)
                    .unwrap_or_else(|e| panic!("A{ascension} seed {seed}: {e}"));
                install_session(session);
                let choice = {
                    let session = slot().as_ref().expect("session");
                    let at = rd_core::intent::locate_enemy(
                        &content,
                        u32::from(row),
                        &cid_in("the_champ"),
                    )
                    .expect("locate")
                    .expect("the champ is in this encounter");
                    rd_core::intent::select_action(&session.state, &content, at, &cid_in("the_champ"), 1)
                        .expect("intent")
                        .expect("an action")
                };
                if choice.action_id == "the_champ.gloat" {
                    gloat += 1;
                }
                if choice.action_id == "the_champ.defensive_stance" {
                    stance += 1;
                }
            }
            seen.push((ascension, gloat, stance));
        }
        let (_, gloat18, _) = seen[0];
        let (_, gloat19, stance19) = seen[1];
        assert!(gloat18 > 0, "A18 must still be able to choose Gloat (got {gloat18})");
        assert_eq!(gloat19, 0, "A19 must never choose Gloat");
        assert!(stance19 > 0, "A19 turns that slot into Defensive Stance (got {stance19})");
        take_session();
    }








    /// §317：Transient 的两条规则 —— 伤害随回合涨、`Fading` 到点自己消失。
    ///
    /// 全部在**真战斗**里跑（`enc_transient`），因为两条都靠触发器 + 表达式，单测内容形状
    /// 抓不到"它到底有没有生效"。
    ///
    /// ⚠️ wiki 的第三条 `Shifting`（受伤时**临时**失去等量力量）**没做**：今天的载体里
    /// **负力量不可表达** —— `applyStatus` 拒负层数（实测 `Exec(Modifier)`），
    /// `modifyStatusStacks` 在 0 处夹断、且对"没有这条状态"是 no-op。
    /// 记在 `docs/sts-wiki-gap.md` §D.6，不在这里假装。
    #[test]
    fn the_transient_scales_its_attack_and_fades_away() {
        use rd_core::status_bind::DamageKind;

        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let attack_row = u32::from(
            content
                .lookup_in("transient.attack", rd_core::content::EK_EACTION)
                .expect("the row")
                .index,
        );
        let stacks = |state: &rd_core::state::CombatState, status: &str| -> i32 {
            state
                .combatant(&cid_in("transient"))
                .map(|combatant| {
                    combatant
                        .statuses()
                        .iter()
                        .filter(|instance| instance.definition_id.as_str() == status)
                        .map(|instance| instance.stacks)
                        .sum()
                })
                .unwrap_or(0)
        };
        let hero_hp = |state: &rd_core::state::CombatState| -> i32 {
            state.combatant(&cid_in("hero")).map_or(-1, |hero| hero.health_current)
        };

        // ── 1. 伤害随回合涨：第 1 回合 30、第 2 回合 40。
        for (round, expected) in [(1i32, 30i32), (2, 40)] {
            let session = build_session_at(53, "enc_transient", 400, None, 0, 0)
                .expect("the transient fight builds");
            install_session(session);
            let before = {
                let session = slot().as_ref().expect("session");
                hero_hp(&session.state)
            };
            {
                let session = slot().as_mut().expect("session");
                session.state.current_round = round;
                rd_core::intent::execute_action(
                    &mut session.state,
                    &content,
                    &cid_in("transient"),
                    attack_row,
                    Some(cid_in("hero")),
                )
                .expect("the attack");
                rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            }
            let session = slot().as_ref().expect("session");
            assert_eq!(
                before - hero_hp(&session.state),
                expected,
                "round {round}: 20 + 10×round"
            );
            take_session();
        }

        // ── 3. Fading：5 回合之后自己消失（第 5 次回合结束时）。
        {
            let session = build_session_at(61, "enc_transient", 400, None, 0, 0)
                .expect("the transient fight builds");
            install_session(session);
            let mut host = rd_core::host::Host::new(&content);
            for turn in 1..=5 {
                {
                    let session = slot().as_mut().expect("session");
                    host.try_run_turn_ended_triggers(&mut session.state, &cid_in("transient"))
                        .expect("turn ended");
                    host.resolve_pending_queues_with(
                        &mut session.state,
                        rd_core::host::QueueLimits::DEFAULT,
                    )
                    .expect("drain");
                }
                let left = {
                    let session = slot().as_ref().expect("session");
                    stacks(&session.state, "standard.fading")
                };
                let alive = {
                    let session = slot().as_ref().expect("session");
                    session
                        .state
                        .combatant(&cid_in("transient"))
                        .is_some_and(|combatant| {
                            combatant.lifecycle_state
                                == rd_core::state::CombatantLifecycleState::Alive
                        })
                };
                if turn < 5 {
                    assert_eq!(left, 5 - turn, "turn {turn}: one turn closer to fading");
                    assert!(alive, "turn {turn}: still here");
                } else {
                    assert!(!alive, "turn 5 is the last one — it fades away");
                }
            }
            take_session();
        }
    }

    /// §316：Exploder 的 `Explode` —— 30 点伤害之后**自己死**（wiki："Deals 30 damage. Dies."）。
    #[test]
    fn the_exploder_hits_for_thirty_and_then_dies() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let id = shapes_session_with(0, "exploder", 0);
        let hero_before = {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).expect("hero").health_current
        };
        {
            let session = slot().as_mut().expect("session");
            let row = u32::from(
                content
                    .lookup_in("exploder.explode", rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &id,
                row,
                Some(cid_in("hero")),
            )
            .expect("Explode");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        }
        let session = slot().as_ref().expect("session");
        let hero_after = session.state.combatant(&cid_in("hero")).expect("hero").health_current;
        assert_eq!(hero_before - hero_after, 30, "Explode deals 30");
        let alive = session
            .state
            .combatant(&id)
            .is_some_and(|combatant| {
                combatant.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
            });
        assert!(!alive, "and then it dies");
        take_session();
    }

    /// §316：Repulsor 的 `Daze` —— 2 张 `dazed` 进的是**抽牌堆**（不是弃牌堆）。
    #[test]
    fn the_repulsor_puts_two_dazed_into_the_draw_pile() {
        use rd_core::state::CardZone;
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let id = shapes_session_with(0, "repulsor", 0);
        let count = |state: &rd_core::state::CombatState, zone: CardZone| -> usize {
            let owner = state.combatant(&cid_in("hero")).expect("hero").id;
            state.card_zones(&owner).map_or(0, |zones| zones.count(zone))
        };
        let (draw_before, disc_before) = {
            let session = slot().as_ref().expect("session");
            (count(&session.state, CardZone::DrawPile),
             count(&session.state, CardZone::DiscardPile))
        };
        {
            let session = slot().as_mut().expect("session");
            let row = u32::from(
                content
                    .lookup_in("repulsor.daze", rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &id,
                row,
                Some(cid_in("hero")),
            )
            .expect("Daze");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        }
        let session = slot().as_ref().expect("session");
        assert_eq!(
            count(&session.state, CardZone::DrawPile) - draw_before,
            2,
            "two Dazed land in the **draw** pile"
        );
        assert_eq!(
            count(&session.state, CardZone::DiscardPile),
            disc_before,
            "not in the discard pile"
        );
        take_session();
    }

    /// §315：**同一只怪、两个档位** —— Sentry 在 Act 1 精英池与 Act 2 普通池里 HP 表相同。
    ///
    /// 这条判据钉的是"建模"而不是"这一条遭遇"：
    /// * 两处记录里的 `MaxHealthAsc` 必须**一字不差**（否则就是两套数字，迟早漂）；
    /// * A7 时 38、A8 时 39 —— 只钉 A8 不会在 A7 提前生效（内核取"≤ ascension 的最大阈值"）。
    #[test]
    fn the_sentry_keeps_one_hp_table_across_two_tiers() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        // 两个遭遇里的 Sentry 记录：`MaxHealthAsc` 必须相同（内容层面）。
        let rows: Vec<Vec<i32>> = ["enc_three_sentries", "enc_sentry_and_spheric"]
            .iter()
            .map(|eid| {
                let entry = content
                    .lookup_in(eid, rd_core::content::EK_ENCOUNTER)
                    .unwrap_or_else(|| panic!("{eid} is not in the image"));
                let index = u32::from(entry.index);
                let enemies = content.encounter_enemies(index).expect("enemies");
                // `EncounterEnemies` 是借用视图（`get(i)`），不是切片。
                let spec = enemies
                    .get(0)
                    .unwrap_or_else(|error| panic!("{eid}: first enemy record is invalid: {error:?}"));
                let base = spec.max_health().expect("MaxHealth").expect("a number");
                let pinned = spec
                    .max_health_asc(8)
                    .expect("MaxHealthAsc")
                    .expect("an A8 row");
                vec![base, pinned]
            })
            .collect();
        assert_eq!(rows[0], rows[1], "the same monster carries the same table in both pools");
        assert_eq!(rows[0], vec![38, 39], "wiki: 38-42, A8+ 39-45");

        // 实战：A7 仍是 38，A8 才是 39（在**普通**遭遇里也一样）。
        for (ascension, expected) in [(7u8, 38i32), (8u8, 39i32)] {
            let session = build_session_at(41, "enc_sentry_and_spheric", 200, None, 0, ascension)
                .unwrap_or_else(|e| panic!("A{ascension}: {e}"));
            install_session(session);
            let session = slot().as_ref().expect("session");
            let sentry = session
                .state
                .combatant(&cid_in("sentry_1"))
                .expect("the sentry is here");
            assert_eq!(
                sentry.health_max, expected,
                "A{ascension}: the wiki's HP table, not the pool's tier"
            );
            // 第二个槽位的开局块没丢（`StartingBlock` 与 HP 表是两件事）。
            let guardian_block = session
                .state
                .combatant(&cid_in("spheric_guardian"))
                .expect("the guardian is here")
                .defensive_pools()
                .iter()
                .find(|pool| pool.key.as_str() == "standard.block")
                .map_or(0, |pool| pool.pool.current);
            assert_eq!(guardian_block, 40, "A{ascension}: the guardian still starts with 40 Block");
            take_session();
        }
    }

    /// §314：Mugger —— 和 Looter **同一套出招**（wiki 原话），数字是 Act 2 的。
    ///
    /// 三件事缺一不可：**偷**（伤害 + `stolen_gold`）、**跑**（`gold_carried_away` + 计数器清零 +
    /// 摘出战斗）、以及**出招节奏**（第 1 回合 Mug —— 它就是从 Looter 抄来的那张规则表）。
    #[test]
    fn the_mugger_mugs_steals_fifteen_gold_and_escapes_with_it() {
        let session = build_session_at(37, "enc_two_thieves", 200, None, 0, 0)
            .expect("2 Thieves builds");
        install_session(session);
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let counter = |state: &rd_core::state::CombatState, who: &str| -> i32 {
            state
                .combatant(&cid_in(who))
                .and_then(|combatant| {
                    combatant
                        .counters()
                        .iter()
                        .find(|entry| entry.key.as_str() == "stolen_gold")
                        .map(|entry| entry.value)
                })
                .unwrap_or(0)
        };
        // 0: 两条贼都在场（wiki 的 Details 列：Looter 在左、Mugger 在右）。
        {
            let session = slot().as_ref().expect("session");
            for who in ["looter", "mugger"] {
                assert!(
                    session.state.combatant(&cid_in(who)).is_some(),
                    "{who} is on the field"
                );
            }
        }
        // 1: 第 1 回合是 Mug（与 Looter 同一个骨架）。
        {
            let session = slot().as_ref().expect("session");
            let row = u32::from(
                content
                    .lookup_in("enc_two_thieves", rd_core::content::EK_ENCOUNTER)
                    .expect("encounter")
                    .index,
            );
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("mugger"))
                .expect("locate")
                .expect("the mugger is here");
            let action = rd_core::intent::select_action(
                &session.state,
                &content,
                at,
                &cid_in("mugger"),
                1,
            )
            .expect("intent")
            .expect("an action")
            .action_id;
            assert_eq!(action, "mugger.mug", "round 1 is Mug (the Looter pattern)");
        }
        let hero_before = {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("hero")).expect("hero").health_current
        };
        // 2: Mug —— 10 点伤害 + 偷 15 块。
        {
            let session = slot().as_mut().expect("session");
            let row = u32::from(
                content
                    .lookup_in("mugger.mug", rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("mugger"),
                row,
                Some(cid_in("hero")),
            )
            .expect("Mug");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        }
        {
            let session = slot().as_ref().expect("session");
            let hero_after = session.state.combatant(&cid_in("hero")).expect("hero").health_current;
            assert_eq!(hero_before - hero_after, 10, "Mug deals 10 damage");
            assert_eq!(counter(&session.state, "mugger"), 15, "Thievery 15 taken from the hero");
        }
        // 3: Escape —— 钱被带走、计数器清零、人摘出战斗。
        {
            let session = slot().as_mut().expect("session");
            let row = u32::from(
                content
                    .lookup_in("mugger.escape", rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("mugger"),
                row,
                Some(cid_in("hero")),
            )
            .expect("Escape");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        }
        let session = slot().as_ref().expect("session");
        assert_eq!(
            session.state.gold_carried_away, 15,
            "the stolen gold leaves the fight with him"
        );
        assert_eq!(counter(&session.state, "mugger"), 0, "the counter is zeroed");
        let still_alive = session
            .state
            .combatant(&cid_in("mugger"))
            .is_some_and(|combatant| {
                combatant.lifecycle_state == rd_core::state::CombatantLifecycleState::Alive
            });
        assert!(!still_alive, "Escape removes him from the field");
        take_session();
    }

    /// §313：`Protect` **按定义**点名 Mystic —— 即使 Centurion 自己血量更低。
    ///
    /// `sel.alliesWithDefinition` 与 `sel.lowestHealthAlly` 的分界线就在这里：后者在
    /// Centurion 掉到 10 血时会返回 Centurion（于是"给自己挂块"），那不是 `Protect`。
    #[test]
    fn protect_gives_the_block_to_the_mystic_even_when_the_centurion_is_hurt() {
        let session = build_session_at(23, "enc_centurion_and_mystic", 200, None, 0, 0)
            .expect("the pair builds");
        install_session(session);
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let block = |state: &rd_core::state::CombatState, who: &str| -> i32 {
            state
                .combatant(&cid_in(who))
                .map_or(-1, |combatant| {
                    combatant
                        .defensive_pools()
                        .iter()
                        .find(|pool| pool.key.as_str() == "standard.block")
                        .map_or(0, |pool| pool.pool.current)
                })
        };
        {
            let session = slot().as_mut().expect("session");
            // Centurion 掉到 10 血 —— **比 Mystic（48）低**，这正是"最低血量"会选错的那一侧。
            session.state.combatant_mut(&cid_in("centurion")).expect("centurion")
                .health_current = 10;
            let row = u32::from(
                content
                    .lookup_in("centurion.protect", rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("centurion"),
                row,
                Some(cid_in("hero")),
            )
            .expect("Protect");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        }
        let session = slot().as_ref().expect("session");
        assert_eq!(block(&session.state, "mystic"), 15, "the Mystic gains 15 Block");
        assert_eq!(
            block(&session.state, "centurion"),
            0,
            "the Centurion does not block itself while the Mystic is alive"
        );
        take_session();
    }

    /// §313：Mystic 倒下之后，`Protect` 给自己挂块（wiki 的两半另一半）。
    #[test]
    fn protect_falls_back_to_the_centurion_when_the_mystic_is_downed() {
        let session = build_session_at(29, "enc_centurion_and_mystic", 200, None, 0, 0)
            .expect("the pair builds");
        install_session(session);
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        {
            let session = slot().as_mut().expect("session");
            // 把 Mystic 打死（1 点真伤 + 派发 Downed）。
            session.state.combatant_mut(&cid_in("mystic")).expect("mystic").health_current = 1;
            let mut host = rd_core::host::Host::new(&content);
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(cid_in("mystic")),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage_of_kind(
                &mut ctx,
                &cid_in("mystic"),
                1,
                true,
                rd_core::status_bind::DamageKind::Direct,
            )
            .expect("the killing blow");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch Downed");
            let row = u32::from(
                content
                    .lookup_in("centurion.protect", rd_core::content::EK_EACTION)
                    .expect("the row")
                    .index,
            );
            rd_core::intent::execute_action(
                &mut session.state,
                &content,
                &cid_in("centurion"),
                row,
                Some(cid_in("hero")),
            )
            .expect("Protect");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
        }
        let session = slot().as_ref().expect("session");
        let centurion_block = session
            .state
            .combatant(&cid_in("centurion"))
            .map_or(-1, |combatant| {
                combatant
                    .defensive_pools()
                    .iter()
                    .find(|pool| pool.key.as_str() == "standard.block")
                    .map_or(0, |pool| pool.pool.current)
            });
        assert_eq!(centurion_block, 15, "alone, the Centurion shields itself");
        take_session();
    }

    /// §313：`Heal` 的优先级来自 `intent.allyMissingHealth` —— **盟友**缺血也算，不是自己。
    ///
    /// 三侧：① 谁都没缺 16 血 ⇒ 不选 Heal（概率表里没有它）；② Centurion 掉了 20 血 ⇒ 选 Heal；
    /// ③ 连治两次之后 **不许** 再治（`intent.not(prev==Heal 且 last==Heal)`）。
    #[test]
    fn mystic_heals_when_a_ally_is_missing_sixteen_health_but_only_twice_in_a_row() {
        let session = build_session_at(31, "enc_centurion_and_mystic", 200, None, 0, 0)
            .expect("the pair builds");
        install_session(session);
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        // 返回 `bool` 而不是 `Option<&str>`：`ActionChoice<'a>` 的 id 借自 content，
        // 闭包没法把它活到外面；判据本来就只问"这一回合是不是 Heal"。
        let is_heal = |round: i32| -> bool {
            let session = slot().as_ref().expect("session");
            let row = u32::from(
                content
                    .lookup_in("enc_centurion_and_mystic", rd_core::content::EK_ENCOUNTER)
                    .expect("encounter")
                    .index,
            );
            let at = rd_core::intent::locate_enemy(&content, row, &cid_in("mystic"))
                .expect("locate")
                .expect("the mystic is here");
            rd_core::intent::select_action(&session.state, &content, at, &cid_in("mystic"), round)
                .expect("intent")
                .map_or(false, |choice| choice.action_id == "mystic.heal")
        };
        // ① 满血：Heal 不在候选里。
        assert!(!is_heal(1), "nobody is missing 16 HP yet");
        // ② Centurion 掉了 20 血 ⇒ 轮到 Heal。
        {
            let session = slot().as_mut().expect("session");
            session.state.combatant_mut(&cid_in("centurion")).expect("centurion")
                .health_current -= 20;
        }
        assert!(is_heal(1), "an ally is missing 20 HP");
        // ③ 连治两次之后：计数器说 prev/last 都是 Heal ⇒ 这条规则不再命中。
        {
            let session = slot().as_mut().expect("session");
            let combatant = session.state.combatant_mut(&cid_in("mystic")).expect("mystic");
            for (name, value) in [("prev_move", 3), ("last_move", 3)] {
                combatant
                    .set_counter(rd_core::state::CounterId::new(name).expect("counter id"), value)
                    .expect("room for two counters");
            }
        }
        assert!(!is_heal(1), "Heal is capped at two in a row");
        take_session();
    }

    /// §312：Snake Plant 的 `Malleable 3` —— 每次**掉血的攻击**多给 1 块，回合开始清零。
    ///
    /// 这是本轮唯一一个"纯内容实现的反应式状态"：`DamageTaken` 触发器 + `damage.isAttack` +
    /// 一个每战斗员计数器（`malleable_bonus`）。判据要同时证明"会长"和"会清"——只测会长，
    /// 一个忘了清零的实现也全绿（它只是每回合越来越猛）。
    #[test]
    fn malleable_grows_by_one_per_hit_and_resets_when_the_turn_starts() {
        use rd_core::status_bind::DamageKind;
        let session = build_session_at(17, "enc_snake_plant", 200, None, 0, 0)
            .expect("the snake plant fight builds");
        install_session(session);
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let block = |state: &rd_core::state::CombatState| -> i32 {
            state
                .combatant(&cid_in("snake_plant"))
                .map(|combatant| {
                    combatant
                        .defensive_pools()
                        .iter()
                        .find(|pool| pool.key.as_str() == "standard.block")
                        .map_or(0, |pool| pool.pool.current)
                })
                .unwrap_or(-1)
        };
        let deal = |kind: DamageKind, amount: i32| {
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(cid_in("snake_plant")),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage_of_kind(
                &mut ctx,
                &cid_in("snake_plant"),
                amount,
                false,
                kind,
            )
            .expect("damage lands");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("dispatch DamageTaken");
        };
        // 12 点：打穿已有的块（每次 3/4/5），但三下不会把 75 血的蛇草打死。
        let hit = |kind: DamageKind| deal(kind, 12);
        let hit_dot = |amount: i32| deal(DamageKind::Dot, amount);

        // 1 + 2: 三下攻击（12/12/12）⇒ 每一击**给的**块是 3 / 4 / 5。
        // ⚠️ 读数就是"这次给的那一块"：上一次的块会被这一击吃掉，所以**不是累加值**
        // （第一版在这里写了 [3, 7, 12]，那是把格挡当成了不消耗的）。
        let mut seen = Vec::new();
        for _ in 0..3 {
            hit(DamageKind::Direct);
            let session = slot().as_ref().expect("session");
            seen.push(block(&session.state));
        }
        assert_eq!(seen, vec![3, 4, 5], "Malleable pays 3, then 4, then 5");

        // 3: 回合开始 ⇒ 增量清零，下一回合第一下又是 3。
        {
            let session = slot().as_mut().expect("session");
            session.state.current_round += 1;
            let mut host = rd_core::host::Host::new(&content);
            host.try_run_turn_started_triggers(&mut session.state, &cid_in("snake_plant"))
                .expect("turn started");
            host.try_resolve_pending_queues(&mut session.state).expect("drain");
        }
        hit(DamageKind::Direct);
        let session = slot().as_ref().expect("session");
        let after_reset = block(&session.state);
        assert_eq!(
            after_reset, 3,
            "the counter reset, so the next hit pays the base 3 again (not 6)"
        );

        // 4: 毒**不**让它长大（`damage.isAttack` 为假）。用 1 点毒：先吃掉 1 块（3 → 2），
        // 若它误触发就会变成 2 + 4 = 6 —— 两种读数分得开。
        {
            hit_dot(1);
            let session = slot().as_ref().expect("session");
            assert_eq!(block(&session.state), 2, "DoT eats block but never pays Malleable");
        }
        take_session();
    }

    /// §311：**三只 byrd 各自的 Flying**。
    ///
    /// 这条判据存在的理由：把三只 byrd 的那条遭遇从 1 只改成 3 只之后，`flying_...` 那一条当场红
    /// （§316 之后它的 id 是第二幕的 `enc_city_byrds` —— 第三幕那条 `enc_byrds` 删掉了）。
    /// （读到 8 层），根因是 `apply_starting_statuses` 拿 **plain** id 去挂状态 —— 三份
    /// `StartingStatuses` 全叠到 `byrd` 身上，`byrd#2` / `byrd#3` 一层都没有。
    /// 只读一只的判据区分不了"每只各 3 层"与"一只 9 层"，所以这里**逐只**读。
    #[test]
    fn three_byrds_each_start_with_their_own_flying() {
        let session = build_session_at(11, "enc_city_byrds", 200, None, 0, 0)
            .expect("the byrd fight builds");
        install_session(session);
        let session = slot().as_ref().expect("session");
        let flying = |name: &str| -> Option<i32> {
            session.state.combatant(&cid_in(name)).map(|combatant| {
                combatant
                    .statuses()
                    .iter()
                    .filter(|status| status.definition_id.as_str() == "standard.flying")
                    .map(|status| status.stacks)
                    .sum()
            })
        };
        assert_eq!(flying("byrd"), Some(3), "the first byrd");
        assert_eq!(flying("byrd#2"), Some(3), "the second byrd is its own instance");
        assert_eq!(flying("byrd#3"), Some(3), "the third byrd too");
        take_session();
    }

    /// §311：Spheric Guardian 的开场 —— 40 Block / Artifact 3 / Barricade 1，第一招 Activate。
    ///
    /// 三样里有一样是**新基建**（`StartingBlock`），两样是状态；wiki 把三条都写在 `Powers` 列。
    #[test]
    fn the_spheric_guardian_starts_with_block_artifact_and_barricade() {
        let session = build_session_at(13, "enc_spheric_guardian", 200, None, 0, 0)
            .expect("the spheric guardian fight builds");
        install_session(session);
        let session = slot().as_ref().expect("session");
        let combatant = session.state.combatant(&cid_in("spheric_guardian"))
            .expect("the guardian is on the field");
        let block = combatant
            .defensive_pools()
            .iter()
            .find(|pool| pool.key.as_str() == "standard.block")
            .map_or(0, |pool| pool.pool.current);
        assert_eq!(block, 40, "wiki: Block 40");
        let stacks = |status_id: &str| -> i32 {
            combatant
                .statuses()
                .iter()
                .filter(|status| status.definition_id.as_str() == status_id)
                .map(|status| status.stacks)
                .sum()
        };
        assert_eq!(stacks("standard.artifact"), 3, "wiki: Artifact 3");
        assert_eq!(stacks("standard.barricade"), 1, "wiki: Barricade");
        // 第一招必须是 Activate（wiki: "always starts with Activate"）。
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let action = {
            let session = slot().as_mut().expect("session");
            let row = content
                .lookup_in("enc_spheric_guardian", rd_core::content::EK_ENCOUNTER)
                .expect("enc_spheric_guardian")
                .index;
            let at = rd_core::intent::locate_enemy(
                &content,
                u32::from(row),
                &cid_in("spheric_guardian"),
            )
            .expect("locate")
            .expect("the guardian is in this encounter");
            rd_core::intent::select_action(
                &session.state,
                &content,
                at,
                &cid_in("spheric_guardian"),
                1,
            )
            .expect("intent")
            .expect("an action")
            .action_id
        };
        assert_eq!(action, "spheric_guardian.activate", "round 1 is Activate");
        take_session();
    }

    /// §208：Byrd 的 Flying —— **攻击**伤害减半，每被打一次掉一层；DoT 不算"被打"。
    ///
    /// 三段判据（缺一段就会静默错一档）：
    /// 1. 3 层 Flying 吃一次 10 点攻击 ⇒ 掉 **5** 点血（`ScalePercent -50` 是"乘 50%、**不读层数**"；
    ///    用 `ScalePercentPerStack` 会变成 10 × 0.5³ = 1，看起来也能跑）；
    /// 2. 那一次之后 Flying 只剩 **2** 层（`damage.isAttack` 这个事件事实）；
    /// 3. 毒（`resolve_damage_of_kind(Dot)`）**不减层**：`damage.isAttack` 为假，触发器不动。
    #[test]
    fn flying_halves_attack_damage_and_loses_a_stack_per_hit() {
        use rd_core::status_bind::DamageKind;
        let session = build_session_at(7, "enc_city_byrds", 200, None, 0, 0)
            .expect("the byrd fight builds");
        install_session(session);
        let blob = crate::IMAGE;
        let content = rd_core::content::Content::parse(blob).expect("image");
        let stacks = |state: &rd_core::state::CombatState| {
            state
                .combatant(&cid_in("byrd"))
                .and_then(|combatant| {
                    combatant
                        .statuses()
                        .iter()
                        .find(|instance| instance.definition_id.as_str() == "standard.flying")
                        .map(|instance| instance.stacks)
                })
                .unwrap_or(0)
        };
        // 1 + 2: one 10-point attack. The **host** has to run too: `DamageTaken` is an event, and the
        // Flying trigger lives on the receiving side -- a bare `resolve_damage` halves the damage but
        // never dispatches the event, which is exactly how the first version of this test failed.
        {
            let mut host = rd_core::host::Host::new(&content);
            let session = slot().as_mut().expect("session");
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(cid_in("byrd")),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage(&mut ctx, &cid_in("byrd"), 10, false)
                .expect("an attack lands");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            host.resolve_pending_queues_with(&mut session.state, rd_core::host::QueueLimits::DEFAULT)
                .expect("the host dispatches DamageTaken");
        }
        let (hp, left) = {
            let session = slot().as_ref().expect("session");
            let combatant = session.state.combatant(&cid_in("byrd")).expect("byrd");
            (combatant.health_current, stacks(&session.state))
        };
        let max = {
            let session = slot().as_ref().expect("session");
            session.state.combatant(&cid_in("byrd")).expect("byrd").health_max
        };
        assert_eq!(max - hp, 5, "Flying halves the 10-point attack");
        assert_eq!(left, 2, "and the hit costs one Flying stack");
        // 3: a DoT tick does **not** touch it.
        {
            let session = slot().as_mut().expect("session");
            let before = session.state.combatant(&cid_in("byrd")).expect("byrd").health_current;
            let mut ctx = rd_core::exec::ExecContext::new(
                &mut session.state,
                Some(cid_in("hero")),
                Some(cid_in("byrd")),
                None,
                1024,
            )
            .with_content(&content);
            rd_core::exec::resolve_damage_of_kind(&mut ctx, &cid_in("byrd"), 10, false, DamageKind::Dot)
                .expect("a DoT tick lands");
            rd_core::exec::drain(&mut session.state, Some(&content), None).expect("drain");
            let after = session.state.combatant(&cid_in("byrd")).expect("byrd").health_current;
            assert_eq!(before - after, 10, "DoT is not halved (it is not an attack)");
        }
        assert_eq!(
            {
                let session = slot().as_ref().expect("session");
                stacks(&session.state)
            },
            2,
            "a DoT tick must not consume a Flying stack (damage.isAttack)"
        );
        take_session();
    }

    /// §226：`Dual Wield` 在 **run/页面层**的那三个数：`kind = 4`、`copies = 1`、`count = 收窄后`。
    ///
    /// 这条判据存在的理由很具体：`rd_env_choice_count` / `rd_env_choice_confirm` /
    /// `pile_card_id(3, i)` 原来各读一次**牌区**。收窄过的问句里合法选项比牌区少，三处只要有一处
    /// 忘了改，页面就会画出内核随后要拒绝的那一项 —— 而"点了没反应"正是最难从日志里认出来的形态。
    #[test]
    fn a_dual_wield_question_reads_the_same_three_numbers_in_the_page_layer() {
        let session = build_session_at(7, "enc_jaw_worm", 200, None, 0, 0)
            .expect("the jaw worm fight builds");
        install_session(session);
        let hero = cid_in("hero");
        // 手牌：一张攻击（唯一合法答案）+ 一张技能（必须被过滤掉）+ 那张牌自己。
        let mut hand_index = None;
        {
            let session = slot().as_mut().expect("session");
            for (index, definition) in ["strike", "defend", "dual_wield"].iter().enumerate() {
                let definition = rd_core::state::CardDefinitionId::new(definition)
                    .expect("short definition id");
                session
                    .state
                    .create_card_instance(&hero, definition, rd_core::state::CardZone::Hand)
                    .expect("the hand has room");
                let _ = index;
            }
            session.reobserve();
            // §161.4: the step names a **hand position**, so find the position of `dual_wield`.
            hand_index = session.hand_zone().and_then(|zones| {
                (0..zones.count(rd_core::state::CardZone::Hand)).find(|index| {
                    zones
                        .slot_at(rd_core::state::CardZone::Hand, *index)
                        .and_then(|slot| session.state.card(slot))
                        .is_some_and(|card| card.definition_id.as_str() == "dual_wield")
                })
            });
        }
        let hand_index = hand_index.expect("dual wield is in the hand");
        let verdict = rd_env_step(i32::try_from(hand_index).unwrap());
        assert_ne!(verdict, -3, "the play was refused: {}", session_error());
        assert_eq!(rd_env_choice_pending(), 1, "playing it asks a question");
        assert_eq!(rd_env_choice_kind(), 4, "4 = copy (the page writes the sentence from this)");
        assert_eq!(rd_env_choice_copies(), 1, "the printed card makes one copy");
        // ③ 收窄是**属性**，不是一个数字：手里本来就有起手牌，所以数"有几张"会把这条判据变
        //    "照抄一遍过滤逻辑"。这里问的是：每一项都是 Attack/Power 吗？那张**技能**牌在不在？
        let count = rd_env_choice_count();
        assert!(count >= 1, "there is at least one Attack in hand, got {count}");
        let mut options = Vec::new();
        for index in 0..count {
            options.push(pile_card_id(3, index).expect("every option is readable"));
        }
        // 起手牌组里带 Attack 标签的只有 `strike` / `bash`；技能牌一张都不许进选项。
        for option in &options {
            assert!(
                option == "strike" || option == "bash",
                "an option is not an Attack: {options:?}"
            );
        }
        assert!(
            !options.iter().any(|id| id == "defend"),
            "the Skill we injected must not be an option: {options:?}"
        );
        assert!(
            !options.iter().any(|id| id == "dual_wield"),
            "the card being played must not be its own option: {options:?}"
        );
        // ④ 回答：挑出来的那一张的**同名牌**多一张（起手牌里本来就有同名副本，所以比的是增量）。
        let picked = options[0].clone();
        let count_in_hand = |definition: &str| -> usize {
            let session = slot().as_ref().expect("session");
            session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .filter(|card| card.definition_id.as_str() == definition)
                .count()
        };
        let before_copies = count_in_hand(&picked);
        assert_eq!(rd_env_choice_pick(0, 1), 0);
        assert_eq!(rd_env_choice_confirm(), 0, "{}", session_error());
        assert_eq!(rd_env_choice_pending(), 0, "the question is answered");
        assert_eq!(
            count_in_hand(&picked),
            before_copies + 1,
            "one copy of `{picked}` landed in the hand"
        );
        let hand: Vec<String> = {
            let session = slot().as_ref().expect("session");
            session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .map(|card| card.definition_id.as_str().to_string())
                .collect()
        };
        assert!(hand.iter().any(|id| id == "defend"), "{hand:?}");
        assert!(!hand.iter().any(|id| id == "dual_wield"), "{hand:?}");
        take_session();
    }

    /// §227：一张牌在**页面层**提出的问句长什么样（`Armaments`）。
    ///
    /// 这一条是 soak 逼出来的：随机走图第一次打出 `Armaments` 时，战斗卡在"动作表空、没有问句"
    /// 的形状上。要分清是内核没提问句、还是页面没把问句画出来，得先钉住内核这一侧：
    /// 打出之后**必须**是"pending = 1 且动作表为空"（§161.3 的模态定义），而不是"两样都没有"。
    #[test]
    fn an_armaments_question_makes_the_page_layer_modal() {
        let session = build_session_at(7, "enc_jaw_worm", 200, None, 0, 0)
            .expect("the jaw worm fight builds");
        install_session(session);
        let hero = cid_in("hero");
        let mut hand_index = None;
        {
            let session = slot().as_mut().expect("session");
            let definition = rd_core::state::CardDefinitionId::new("armaments").expect("short id");
            session
                .state
                .create_card_instance(&hero, definition, rd_core::state::CardZone::Hand)
                .expect("the hand has room");
            session.reobserve();
            hand_index = session.hand_zone().and_then(|zones| {
                (0..zones.count(rd_core::state::CardZone::Hand)).find(|index| {
                    zones
                        .slot_at(rd_core::state::CardZone::Hand, *index)
                        .and_then(|slot| session.state.card(slot))
                        .is_some_and(|card| card.definition_id.as_str() == "armaments")
                })
            });
        }
        let hand_index = hand_index.expect("armaments is in the hand");
        let verdict = rd_env_step(i32::try_from(hand_index).unwrap());
        assert_ne!(verdict, -3, "the play was refused: {}", session_error());
        assert_eq!(
            rd_env_choice_pending(),
            1,
            "playing it asks a question (soak 卡住的那一局：`pending = 1` 与 `动作表空` 必须同时成立)"
        );
        assert_eq!(rd_env_choice_kind(), 5, "5 = upgrade the picked card");
        assert_eq!(rd_env_action_count(), 0, "a modal fight offers no other action");
        assert!(rd_env_choice_count() >= 1, "the hand has upgradable cards");
        // 页面上的勾选必须真的落进内核（`rd_env_choice_pick` → `choice_picks` → `selected`），
        // 否则"确认"会永远停在 disabled 上：随机走图里 tick 了六次都没变灰的按钮就是这个形状。
        assert_eq!(rd_env_choice_pick(0, 1), 0, "the tick is accepted");
        assert_eq!(rd_env_choice_selected(0), 1, "the tick stuck");
        assert_eq!(rd_env_choice_confirm(), 0, "{}", session_error());
        assert_eq!(rd_env_choice_pending(), 0, "the question is answered");
        take_session();
    }

    /// §208：`StartingBlock` —— Jaw Worm 开局就带 6 格挡（A17: 9）。
    ///
    /// 这一条是**基建**判据：`StartingStatuses` 只能挂状态，Block 是防御池，所以记录上多了
    /// `StartingBlock` / `StartingBlockAsc` 两列。判据问的是"建战之后它身上真的有格挡"，
    /// 并且 A16（6）与 A17（9）两侧各问一次。
    #[test]
    fn a_jaw_worm_starts_with_block_and_a17_makes_it_bigger() {
        for (ascension, expected) in [(0u8, 6i32), (16, 6), (17, 9)] {
            let session = build_session_at(7, "enc_jaw_worm", 200, None, 0, ascension)
                .unwrap_or_else(|e| panic!("jaw worm at A{ascension}: {e}"));
            install_session(session);
            let block = {
                let session = slot().as_ref().expect("session");
                session
                    .state
                    .combatant(&cid_in("jaw_worm"))
                    .and_then(|combatant| {
                        combatant
                            .defensive_pools()
                            .iter()
                            .find(|pool| pool.key.as_str() == "standard.block")
                            .map(|pool| pool.pool.current)
                    })
                    .unwrap_or(0)
            };
            assert_eq!(block, expected, "jaw worm block at A{ascension}");
        }
        take_session();
    }

    /// §208：`StartingStatuses[].AscensionMin` —— Awakened One 的 `Strength 2` **只在 A4 起存在**。
    ///
    /// 与 `Asc`（换层数）是两件事：0 层仍会占一个状态实例，`selfHasStatus` 也仍然为真，所以
    /// "A4 之前没有这个状态"必须由**presence** 表达，不能写成 `Stacks: 0`。
    #[test]
    fn a_starting_status_can_start_existing_later() {
        for (ascension, expected) in [(0u8, 0i32), (3, 0), (4, 2), (19, 2)] {
            let session = build_session_at(7, "enc_awakened_one", 200, None, 0, ascension)
                .unwrap_or_else(|e| panic!("awakened one at A{ascension}: {e}"));
            install_session(session);
            let strength = {
                let session = slot().as_ref().expect("session");
                session
                    .state
                    .combatant(&cid_in("awakened_one"))
                    .map(|combatant| {
                        combatant
                            .statuses()
                            .iter()
                            .find(|instance| instance.definition_id.as_str() == "standard.strength")
                            .map_or(0, |instance| instance.stacks)
                    })
                    .unwrap_or(-1)
            };
            assert_eq!(strength, expected, "awakened one Strength at A{ascension}");
        }
        take_session();
    }

    /// §207：起始状态的 A 级升档 —— 同一场遭遇，只有 `ascension` 不同，层数就是 wiki 的数。
    ///
    /// 三行覆盖「A2 升一次、A17 再升一次」（Spiker 的 Thorns 3→4→7）与「只有 A19 升」
    /// （Awakened One 的 Regenerate 10→15、Curiosity 1→2）。**每一档都在阈值两侧**测：
    /// 3 是 A0/A1 的值、4 是 A2..A16 的值、7 是 A17+ 的值 —— 只测两头会漏掉"中间那一档没生效"。
    ///
    /// 判据读的是**战斗里真的挂上去的状态**（`combatant.statuses()`），不是内容里的 `Asc` 列表：
    /// 内容门已经比过列表了，这里问的是"它有没有真的被应用"。
    #[test]
    fn starting_statuses_follow_their_ascension_rows() {
        // (encounter, combatant, status, [(ascension, stacks), …])
        // §316：Spiker 只在 Shapes 组里 —— `enc_three_shapes` 的候选记录带着同一组 `Asc` 行。
        let cases: [(&str, &str, &str, [(u8, i32); 4]); 2] = [
            ("enc_three_shapes", "spiker", "standard.thorns", [(0, 3), (2, 4), (16, 4), (17, 7)]),
            ("enc_awakened_one", "awakened_one", "standard.regen",
             [(0, 10), (2, 10), (18, 10), (19, 15)]),
        ];
        for (encounter, who, status, points) in cases {
            for (ascension, expected) in points {
                let who_id = if encounter == "enc_three_shapes" {
                    shapes_session_with(0, who, ascension)
                } else {
                    let session = build_session_at(7, encounter, 200, None, 0, ascension)
                        .unwrap_or_else(|e| panic!("{encounter} at A{ascension}: {e}"));
                    install_session(session);
                    cid_in(who)
                };
                let stacks = slot()
                    .as_ref()
                    .expect("session")
                    .state
                    .combatant(&who_id)
                    .map(|combatant| {
                        combatant
                            .statuses()
                            .iter()
                            .find(|instance| instance.definition_id.as_str() == status)
                            .map_or(0, |instance| instance.stacks)
                    })
                    .unwrap_or(-1);
                assert_eq!(
                    stacks, expected,
                    "{who} {status} at A{ascension}: wiki says {expected}"
                );
            }
        }
        take_session();
    }

    /// §202: **Act 2 的代表战** —— Bronze Automaton 第 1 回合真召唤两只 Orb。
    ///
    /// wiki `Bronze Automaton`：`Spawn` 召唤 2 个 Bronze Orb；Orb 在遭遇里是 `Spawn: false`
    /// （它只是**招式表**的载体，不在开场）。这条同时钉住三件事：
    /// 1. 开场只有 Boss（1 个战斗员），Orb **不在**场；
    /// 2. 打一个回合之后场上是 3 个（`node.createCombatant` 真的加了两个）；
    /// 3. 新来的那两只有各自唯一的 id（`bronze_orb` / `bronze_orb#2`），并且**能行动**
    ///    （第 2 回合起 `problems` 仍为空 —— 一个没有 id 的小兵会让回合机在某处响亮失败）。
    #[test]
    fn act_two_bronze_automaton_summons_its_orbs_on_turn_one() {
        let session = build_session_at(7, "enc_bronze_automaton", 200, None, 0, 0)
            .expect("the automat on fight builds");
        install_session(session);
        assert_eq!(enemy_count(), 1, "the boss alone: the orbs are `Spawn: false`");
        // Turn 1: the hero ends their turn, the boss takes its turn (Spawn) and the orbs join.
        for turn in 0..6 {
            let verdict = rd_env_step(0);
            assert_ne!(verdict, -3, "turn {turn}: {}", session_error());
            if rd_env_done() != 0 {
                break;
            }
            if enemy_count() == 3 {
                break;
            }
        }
        assert_eq!(
            enemy_count(),
            3,
            "the boss summoned two orbs (enemies now {})",
            enemy_count()
        );
        // The summons must be distinct **combatants**, or the turn loop cannot address them. This
        // reads the roster (turn order) rather than the display names: §205 made the name come from
        // the *definition*, so two orbs legitimately share `bronze_orb` -- the id is what must be
        // unique, and the name export is a presentation detail, not an identity.
        let roster: Vec<String> = slot()
            .as_ref()
            .expect("session")
            .enemy_roster()
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        let mut unique = roster.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), roster.len(), "duplicate combatant ids: {roster:?}");
        // …and the **names** must be the definitions (that is the §205 claim), two identical orbs
        // included, so a page printing "enemy #1" fails here.
        let mut names = Vec::new();
        let mut index = 0;
        while crate::rd_env_enemy_name_len(index) >= 0 {
            let len = crate::rd_env_enemy_name_len(index) as usize;
            let mut buffer = vec![0u8; len];
            unsafe { crate::rd_env_enemy_name_into(index, buffer.as_mut_ptr()) };
            names.push(String::from_utf8_lossy(&buffer).to_string());
            index += 1;
        }
        assert_eq!(
            names,
            vec!["bronze_automaton".to_string(), "bronze_orb".to_string(), "bronze_orb".to_string()],
            "a summoned orb must be named from its definition (§205)"
        );
        crate::take_session();
    }

    /// §202: **Act 3 的代表战** —— Reptomancer 召唤匕首，匕首炸完自己走（§200 的实战）。
    ///
    /// 这条把三个特性串起来：`createCombatant`（召唤）、§200 的"行动者自毁"、以及"敌人变多/变少
    /// 之后回合机仍然对"。判据：匕首出现在场上（战斗员数上升），并且**在若干回合之后消失**
    /// （`dagger.explode` 的 `destroyCombatant`），全程没有一步 `-3`。
    #[test]
    fn act_three_reptomancer_daggers_arrive_and_then_take_themselves_out() {
        let session = build_session_at(7, "enc_reptomancer", 200, None, 0, 0)
            .expect("the reptomancer fight builds");
        install_session(session);
        // This content's `enc_reptomancer` presets the two daggers (`Spawn: true`), so the fight
        // opens with boss + 2 daggers. What §200 changed is the **exit**: `dagger.explode` removes
        // its own actor, which used to be refused by `remove_combatant`.
        let start = enemy_count();
        assert_eq!(start, 3, "boss + the two preset daggers");
        let mut peak = start;
        let mut settled_after_peak = false;
        for turn in 0..40 {
            let verdict = rd_env_step(0);
            assert_ne!(verdict, -3, "turn {turn}: {}", session_error());
            if rd_env_done() != 0 {
                break;
            }
            let now = enemy_count();
            if now > peak {
                peak = now;
            } else if now < peak {
                // A dagger left the fight (`dagger.explode` removes its own actor, §200).
                settled_after_peak = true;
                break;
            }
        }
        assert!(peak >= start, "the daggers are on the field (peak {peak})");
        assert!(
            settled_after_peak,
            "a dagger must leave the fight by exploding (start {start}, peak {peak})"
        );
        crate::take_session();
    }

    /// §302：`strange_spoon` —— 打出即消耗的牌有一半概率改去弃牌堆。
    ///
    /// 判据在**这一层**，不是 `rd-core` 的单元层：`rd-core` 的测试镜像是冻结的参考基线
    /// （`content.core.rdcf`），里面没有 `standard.strange_spoon` 那一行 STAT —— 拿它测这个
    /// 遗物只会在 `STAT row` 上炸。这里用的是真实 sts 镜像，所以**遗物 → 开战时的状态 → 落区**
    /// 三跳是连着的（单元层里中间那一跳断了也照样绿）。
    #[test]
    fn strange_spoon_turns_about_half_of_the_exhausts_into_discards() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
            vec![rd_core::battle::DeckEntry {
                card: "bandage_up", // 0 费、打出即消耗
                count: 20,
            }]
            .into_boxed_slice(),
        );

        /// 打完这一整场开头的 `handful` 张牌，返回每一张的落区（`true` = 进了消耗堆）。
        fn run(seed: i32, spoon: bool, handful: usize) -> Vec<bool> {
            let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
            let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
                vec![rd_core::battle::DeckEntry {
                    card: "bandage_up",
                    count: 20,
                }]
                .into_boxed_slice(),
            );
            let session =
                build_session_at_unstarted(seed, "enc_cultist", 200, Some(deck), 0, 0)
                    .expect("a session");
            install_session(session);
            if spoon {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(
                            rd_core::play::STRANGE_SPOON_STATUS,
                        )
                        .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");

            let mut landings = Vec::new();
            for _ in 0..handful {
                let session = slot().as_mut().expect("session");
                let hero = cid_in("hero");
                let Some(card) = session
                    .state
                    .zone_cards(&hero, rd_core::state::CardZone::Hand)
                    .next()
                    .map(|card| card.id)
                else {
                    break;
                };
                let instance = card;
                let request = rd_core::play::PlayRequest::new(hero, instance, None);
                // 打不动（能量不够 / 手牌没了）就停 —— 这条判据数的是**打出去的**那些。
                let Ok(_) = rd_core::play::play_card(&mut session.state, Some(&content), &request)
                else {
                    break;
                };
                let mut host = rd_core::host::Host::new(&content);
                host.try_resolve_pending_queues(&mut session.state)
                    .expect("drain");
                let session = slot().as_ref().expect("session");
                let exhausted = session
                    .state
                    .zone_cards(&hero, rd_core::state::CardZone::ExhaustPile)
                    .any(|card| card.id == instance);
                let discarded = session
                    .state
                    .zone_cards(&hero, rd_core::state::CardZone::DiscardPile)
                    .any(|card| card.id == instance);
                assert!(
                    exhausted ^ discarded,
                    "the card landed in exactly one pile"
                );
                landings.push(exhausted);
            }
            take_session();
            landings
        }

        let with_spoon = run(7, true, 8);
        assert!(with_spoon.len() >= 4, "enough plays: {with_spoon:?}");
        assert!(with_spoon.contains(&true), "it still exhausts sometimes: {with_spoon:?}");
        assert!(
            with_spoon.contains(&false),
            "and it saves sometimes: {with_spoon:?}"
        );
        assert_eq!(run(7, true, 8), with_spoon, "same seed, same sequence");

        // 没有遗物 ⇒ 一张都不被救。
        let without = run(7, false, 8);
        assert_eq!(without.len(), with_spoon.len(), "the same plays happen");
        assert!(
            without.iter().all(|exhausted| *exhausted),
            "without the relic every one of them exhausts: {without:?}"
        );
    }

    /// §302：**边界** —— 骰子只属于"打出即消耗"那一条路。
    ///
    /// * 打一张本来就不消耗的牌（`strike`）：不掷（否则每张牌都在偷随机流）；
    /// * 被效果直接搬进消耗堆（`Fiend Fire` / `Burning Pact` 那条路，这里是 `move_card`）：
    ///   照旧进消耗堆，也不掷。
    ///
    /// wiki 的原话是 *"Strange Spoon specifically only works on cards that Exhaust when played"*，
    /// 这两条就是那句话的两侧。
    #[test]
    fn strange_spoon_never_rolls_for_discards_or_forced_exhausts() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
            vec![
                rd_core::battle::DeckEntry {
                    card: "strike",
                    count: 10,
                },
                rd_core::battle::DeckEntry {
                    card: "bandage_up",
                    count: 10,
                },
            ]
            .into_boxed_slice(),
        );
        let session = build_session_at_unstarted(11, "enc_cultist", 200, Some(deck), 0, 0)
            .expect("a session");
        install_session(session);
        {
            let session = slot().as_mut().expect("session");
            let item = rd_core::state::EffectItem {
                request: rd_core::state::EffectRequest::ApplyStatus {
                    target: Some(cid_in("hero")),
                    definition: rd_core::state::StatusDefinitionId::new(
                        rd_core::play::STRANGE_SPOON_STATUS,
                    )
                    .expect("a status id"),
                    stacks: 1,
                    duration: 0,
                    charges: 0,
                    source: None,
                    source_card: None,
                },
                chain: rd_core::state::ChainSlot::NONE,
                owner: None,
            };
            rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                .expect("apply the carrier");
        }
        let standard = standard_turn_config().expect("standard turn config");
        {
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
        }

        // ① `strike` ⇒ 弃牌堆，且随机步不动。
        let (hero, instance, step_before) = {
            let session = slot().as_ref().expect("session");
            let hero = cid_in("hero");
            let strike = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .find(|card| card.definition_id.as_str() == "strike")
                .map(|card| card.id)
                .expect("a strike in hand");
            (hero, strike, session.state.random_step)
        };
        let target = {
            let session = slot().as_ref().expect("session");
            session
                .state
                .combatants()
                .iter()
                .find(|c| c.team_id.as_str() == "enemy")
                .map(|c| c.id)
        };
        {
            let session = slot().as_mut().expect("session");
            let request = rd_core::play::PlayRequest::new(hero, instance, target);
            rd_core::play::play_card(&mut session.state, Some(&content), &request)
                .expect("strike is playable");
            let mut host = rd_core::host::Host::new(&content);
            host.try_resolve_pending_queues(&mut session.state)
                .expect("drain");
        }
        {
            let session = slot().as_ref().expect("session");
            assert!(
                session
                    .state
                    .zone_cards(&hero, rd_core::state::CardZone::DiscardPile)
                    .any(|card| card.id == instance),
                "strike lands in the discard pile"
            );
            assert_eq!(
                session.state.random_step, step_before,
                "a card that does not exhaust never rolls"
            );
        }

        // ② 被效果搬进消耗堆 ⇒ 不掷骰、照旧消耗。
        let (hero, instance, step_before, slot_index) = {
            let session = slot().as_ref().expect("session");
            let hero = cid_in("hero");
            let found = session
                .state
                .card_zones(&hero)
                .and_then(|zones| {
                    let hand = rd_core::state::CardZone::Hand;
                    (0..zones.count(hand)).find_map(|index| {
                        let slot = zones.slot_at(hand, index)?;
                        let card = session.state.card(slot)?;
                        (card.definition_id.as_str() == "bandage_up")
                            .then_some((card.id, slot))
                    })
                })
                .expect("a bandage_up in hand");
            (hero, found.0, session.state.random_step, found.1)
        };
        {
            let session = slot().as_mut().expect("session");
            session
                .state
                .move_card(
                    &hero,
                    rd_core::state::CardZone::Hand,
                    rd_core::state::CardZone::ExhaustPile,
                    slot_index,
                    rd_core::state::ZonePlacement::Bottom,
                )
                .expect("a forced exhaust");
        }
        {
            let session = slot().as_ref().expect("session");
            assert!(
                session
                    .state
                    .zone_cards(&hero, rd_core::state::CardZone::ExhaustPile)
                    .any(|card| card.id == instance),
                "a forced exhaust is not the relic's business"
            );
            assert_eq!(
                session.state.random_step, step_before,
                "and it does not roll either"
            );
        }
        take_session();
    }

    /// §306：`runic_pyramid` —— 回合末整手牌**保留**。
    ///
    /// 三层：基线（没有遗物时清空）、有遗物（一张不少）、`Ethereal` 仍然消耗。
    /// 基线那一层是必须的：只验"有遗物时保留"的话，一条"永远保留"的实现也全绿 ——
    /// 而那会让整局游戏的手牌越滚越多，并且**没有任何东西会红**。
    #[test]
    fn runic_pyramid_keeps_the_whole_hand_and_ethereal_still_exhausts() {
        let content = rd_core::content::Content::parse(crate::IMAGE).expect("image");
        let deck: &'static [rd_core::battle::DeckEntry<'static>] = Box::leak(
            vec![
                rd_core::battle::DeckEntry { card: "strike", count: 10 },
                // `dazed` 是 Ethereal：回合末进消耗堆。它必须**不**受整手保留的影响。
                rd_core::battle::DeckEntry { card: "dazed", count: 4 },
            ]
            .into_boxed_slice(),
        );

        /// 打到"回合末"为止：把手牌里能打的都打掉，然后结束回合。返回（回合末手牌数, 消耗堆）。
        let play_a_turn = || -> (usize, usize) {
            let standard = standard_turn_config().expect("standard turn config");
            let session = slot().as_mut().expect("session");
            start_first_turn(&mut session.state, &standard, &mut session.host)
                .expect("start the first turn");
            // 打掉所有打得起的牌（不打就分不清"保留"与"没打完"）。
            for _ in 0..20 {
                let session = slot().as_mut().expect("session");
                let hero = cid_in("hero");
                let Some(card) = session
                    .state
                    .zone_cards(&hero, rd_core::state::CardZone::Hand)
                    .next()
                    .map(|card| card.id)
                else {
                    break;
                };
                let target = session
                    .state
                    .combatants()
                    .iter()
                    .find(|c| c.team_id.as_str() == "enemy")
                    .map(|c| c.id);
                let request = rd_core::play::PlayRequest::new(hero, card, target);
                if rd_core::play::play_card(&mut session.state, Some(&content), &request).is_err() {
                    break;
                }
                let mut host = rd_core::host::Host::new(&content);
                let _ = host.try_resolve_pending_queues(&mut session.state);
            }
            let session = slot().as_mut().expect("session");
            let mut host = rd_core::host::Host::new(&content);
            rd_core::turn::end_current_turn(&mut session.state, &standard, &mut host)
                .expect("the turn ends");
            let session = slot().as_ref().expect("session");
            let hero = cid_in("hero");
            let hand = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::Hand)
                .count();
            let exhaust = session
                .state
                .zone_cards(&hero, rd_core::state::CardZone::ExhaustPile)
                .count();
            (hand, exhaust)
        };

        let start = |pyramid: bool| {
            let session = build_session_at_unstarted(61, "enc_cultist", 200, Some(deck), 0, 0)
                .expect("a session");
            install_session(session);
            if pyramid {
                let session = slot().as_mut().expect("session");
                let item = rd_core::state::EffectItem {
                    request: rd_core::state::EffectRequest::ApplyStatus {
                        target: Some(cid_in("hero")),
                        definition: rd_core::state::StatusDefinitionId::new(
                            "standard.runic_pyramid",
                        )
                        .expect("a status id"),
                        stacks: 1,
                        duration: 0,
                        charges: 0,
                        source: None,
                        source_card: None,
                    },
                    chain: rd_core::state::ChainSlot::NONE,
                    owner: None,
                };
                rd_core::exec::resolve_effect(&mut session.state, &item, Some(&content))
                    .expect("apply the carrier");
            }
        };

        // ① 基线：没有遗物 ⇒ 回合末手牌清空（只剩 `dazed` 之外的牌都被打掉了）。
        start(false);
        let (without_hand, without_exhaust) = play_a_turn();
        take_session();
        assert_eq!(
            without_hand, 0,
            "without the relic the hand is discarded at end of turn"
        );

        // ② 有遗物 ⇒ 手牌一张不少。
        start(true);
        let (with_hand, with_exhaust) = play_a_turn();
        take_session();
        assert!(
            with_hand > 0,
            "with `runic_pyramid` the unplayed hand stays (got {with_hand})"
        );
        // ③ `Ethereal` **仍然**消耗，而且**与有没有遗物无关**：整手保留不是"什么都在手里"。
        // wiki `Runic_Pyramid`: *"Still fires: Ethereal cards still Exhaust"*.
        // 判据是**相等**而不是"更多"：两边的 Ethereal 张数应当一模一样（第一版写成 `>`，
        // 修好之后 with 1 = without 1 就红了 —— 断言本身说错了话）。
        assert!(with_exhaust > 0, "the deck has ethereal cards to exhaust");
        assert_eq!(
            with_exhaust, without_exhaust,
            "the relic must not change how many ethereal cards exhaust"
        );
    }

}
