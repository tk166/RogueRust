// **战斗屏**：Canvas + HUD + DOM 覆盖层 + 模态。
//
// 从 `App.tsx` 抽出来的（P3）。抽的理由是**闸门必须测到玩家真正在用的那一份**：
// P2 的闸门 28–32 打的是这个组件，P3 的玩家用的也是这个组件 —— 如果 P3 另写一份手势接线，
// 闸门就变成了"测另一份代码"，那是最坏的一种假绿（见 docs/port-plan.md §4 的工具形态）。
//
// **唯一权威是 `MachineStore`**：所有输入（鼠标/触摸/键盘/取消）都归一化成状态机事件再进去，
// 3D 组件不直接改局面（§纪律 2：一个元素一个写者；plan P1 的退出条件也要求
// "3D Card 渲染组件不直接调用 ex.rd_env_step"，P1 里对应的是"不直接改 scene"）。
//
// ## 两种用法
//
// | 用法 | `mode` | 谁提供 host | 行为 |
// |---|---|---|---|
// | P1/P2 回归（`index.html`） | `"auto"` / `"mock"` | 组件自己装载并走到第一场战斗 | 与 P2 完全一致 |
// | P3 运行层（`run.html`） | `"wasm"` | 外层 `RunStore` 给 | 不自动装载、不自动走路，战斗结束由外层收尾 |

import { Canvas } from "@react-three/fiber";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Hud } from "../hud/Hud";
import { initialScene, liveEnemySlots, type MockCard, type MockScene } from "../mock/scene";
import { viewFromMock, viewFromWasm, type CombatView } from "../view/combatView";
import { ChoiceModal } from "../overlay/ChoiceModal";
import { describeBeats } from "../view/beatText";
import type { PendingChoice } from "../wasm/snapshot";
import { WasmHost } from "../wasm/host";
import { GameStore } from "../wasm/store";
import { TextOverlay } from "../overlay/TextOverlay";
import { Stage, type ClipTrigger } from "../stage/Stage";
import { inferCombatKindFromEnemies, resolveCombatBackdrop, type CombatKind } from "../stage/backdrops";
import { layout } from "../stage/layout";
import { enemyAtScreen, cardAtScreen } from "../input/hitTest";
import { MachineStore } from "../store";
import {
  advance as advanceBeats,
  createDirector,
  describeDirector,
  enqueue as enqueueBeats,
  isBusy as beatsBusy,
  planBeats,
  skipAll as skipBeats,
  type DirectorState,
} from "./beats";
import { BeatLayer } from "./BeatLayer";
import { dprCapFor } from "../stage/perf";
import type { DropOption } from "../input/pointerMachine";
import { installProbe } from "../probe";

/** 一张牌此刻的合法落点表（P2 换成真实 `rd_env_action_*`）。 */
export function optionsFor(card: MockCard, scene: MockScene, handSlot: number): DropOption[] {
  if (!card.targeted) {
    return [{ slot: -1, actionIndex: handSlot * 10, label: `打出 ${card.name}` }];
  }
  return liveEnemySlots(scene).map((slot) => ({
    slot,
    actionIndex: handSlot * 10 + slot + 1,
    label: `${card.name} → 敌人 ${slot}`,
  }));
}

/**
 * `?debug` 下的测试局面：`enemies=N`（1..6）与 `hand=N`（1..12）。
 *
 * ⚠️ 两个参数**各自独立**判断。第一版写成"先看 enemies，没有就 return"，而 hand 的处理在
 * 那个早退之后 —— 于是 `?debug&hand=12`（不带 enemies）永远执行不到（§4.19 的
 * "守卫装在切口下游"）。抽成纯函数也是为了能单测"URL 怎么解释"。
 *
 * 只在 `?debug` 存在时生效；正式路径不暴露造怪/造牌。
 */
export function debugScene(search: string): MockScene {
  const base = initialScene();
  const query = new URLSearchParams(search);
  if (!query.has("debug")) return base;

  let scene = base;
  const handRaw = query.get("hand");
  if (handRaw !== null) {
    const handCount = Number(handRaw);
    if (Number.isInteger(handCount) && handCount >= 1 && handCount <= 12) {
      scene = {
        ...scene,
        hand: Array.from({ length: handCount }, (_, i) => scene.hand[i % scene.hand.length]),
      };
    }
  }
  const enemyRaw = query.get("enemies");
  if (enemyRaw !== null) {
    const count = Number(enemyRaw);
    if (Number.isInteger(count) && count >= 1 && count <= 6) {
      scene = {
        ...scene,
        enemies: Array.from({ length: count }, (_, i) => ({
          ...scene.enemies[i % scene.enemies.length],
          slot: i,
          id: `debug_enemy_${i}`,
          name: `演示敌人 ${i + 1}`,
          hp: 25 + i * 4,
          maxHp: 25 + i * 4,
          intent: `攻击 ${6 + i}`,
        })),
      };
    }
  }
  return scene;
}

export interface CommitLogEntry {
  readonly handSlot: number;
  readonly actionIndex: number;
  readonly targetSlot: number;
  readonly card: string;
}

/** `?mock` ⇒ 确定局面（P1 的渲染/手势回归）；默认 ⇒ 真 wasm（P2 的数据源回归）。 */
const URL_SAYS_MOCK = new URLSearchParams(window.location.search).has("mock");

/**
 * 装载期间的**空局面**。
 *
 * ⚠️ 为什么不回退到 Mock：plan P2 要求"失配时显示诊断，不进入半可用状态"。第一版在
 * `wasmView === null` 时静默用 Mock，于是闸门 29 看到的是 10 张演示牌 + 72 血 —— 一副能拖能打
 * 却与内核毫无关系的牌。宁可空屏 + 状态条。
 */
const EMPTY_VIEW: CombatView = {
  mode: "wasm",
  hero: { name: "铁甲战士", hp: 0, hpMax: 0, block: 0, energy: 0, maxEnergy: 0, statuses: [] },
  enemies: [],
  hand: [],
  turn: 0,
  round: 0,
  result: "ongoing",
  epoch: -1,
  optionsFor: () => [],
  endTurnOption: () => null,
};

export interface CombatScreenProps {
  /**
   * `"auto"`：自己装载 wasm 并走到第一场战斗（P2 的回归行为，**不要改**）。
   * `"mock"`：确定局面（P1 的渲染/手势回归）。
   * `"wasm"`：由外层提供 `host` / `game`（P3 的运行层），本组件只负责这一场战斗。
   */
  readonly mode: "auto" | "mock" | "wasm";
  /** `mode === "wasm"` 时必须给：运行层的宿主（同一个 wasm 实例）。 */
  readonly host?: WasmHost;
  /** `mode === "wasm"` 时必须给：`RunStore` 持有的那个 `GameStore`。 */
  readonly game?: GameStore;
  /** `?mock` 的确定局面（P1 闸门用）；不给就是 `initialScene()`。 */
  readonly mockScene?: MockScene;
  /**
   * 运行层已冻结（对账失败）：战斗屏必须**一起**停下来。
   *
   * ⚠️ 这条 prop 存在的理由：`CombatScreen` 是**直接**调 `GameStore.dispatch` 的，
   * 只守 `RunStore` 的动作方法挡不住它（第十五轮 Review §2）。真正的闸门在
   * `GameStore.setDispatchGuard`，这条 prop 只负责"把原因显示出来 + 不再接手势"。
   */
  readonly frozen?: boolean;
  /**
   * 战斗有结果之后玩家点"继续"时调用（P3 用它 `fight_end()` → 奖励屏）。
   *
   * ⚠️ 不给这个回调时**不显示**"继续"按钮：P2 的回归页没有下一屏，画一个死按钮
   * 就是 §4.22 那种"按类型点名的接口"。
   */
  readonly onFinish?: () => void;
  /**
   * §411：正在等玩家选敌人的**药水槽**（`-1` = 没在选）。
   *
   * ⚠️ 这个值以前只在 `RunApp` 里用来显示一行提示文字，**战斗屏根本没消费它** ⇒
   * 玩家点"选目标"之后点敌人毫无反应（实机报的"恐惧药水选目标卡住了"）。
   */
  readonly potionTargeting?: number;
  /** 选中了哪个敌人（墙位槽）。由外壳调 `store.usePotion(slot, target)`。 */
  readonly onPotionTarget?: (slot: number, enemySlot: number) => void;
  /** 取消选目标（Esc / 点空白）。 */
  readonly onPotionCancel?: () => void;
  /** 当前幕数（1 / 2 / 3），决定 3D 战斗背景画布色调。 */
  readonly act?: number;
  /** 战斗类型（normal / elite / boss），决定 3D 战斗画布主题。 */
  readonly combatKind?: CombatKind;
}

export function CombatScreen(props: CombatScreenProps) {
  const potionTargeting = props.potionTargeting ?? -1;
  const onPotionTarget = props.onPotionTarget;
  const onPotionCancel = props.onPotionCancel;
  const store = useMemo(() => new MachineStore(), []);
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  /** Mock 侧的局面。`mode === "mock"` 时由 URL 造（P1 的 `?debug&enemies=N`）。 */
  const MOCK_MODE = props.mode === "mock" || (props.mode === "auto" && URL_SAYS_MOCK);
  const [scene, setScene] = useState<MockScene>(() =>
    props.mockScene ?? debugScene(window.location.search)
  );
  /** 真 wasm 的宿主与商店；`null` = 还没装载好（或装载失败）。 */
  const [wasm, setWasm] = useState<{ host: WasmHost; game: GameStore } | null>(null);
  const [wasmError, setWasmError] = useState<string | null>(null);
  /** 待决选牌的问句（`rd_env_choice_*`）。`null` = 没有问句。 */
  const [choice, setChoice] = useState<PendingChoice | null>(null);
  /** 致命错误（ABI 违约 / 驱动损坏）：一旦设置就冻结操作并显示诊断。 */
  const [fatal, setFatal] = useState<string | null>(null);
  /** 上一次"确认"被拒的原因（内核 `-2`：数量不对）。 */
  const [choiceRefusal, setChoiceRefusal] = useState<string | null>(null);
  /** wasm 侧的视图；Mock 侧由 `scene` 派生。 */
  const [wasmView, setWasmView] = useState<CombatView | null>(null);
  /** §399：最新视图的 ref —— 演出 effect 的闭包要读"槽位当前是谁"，不能依赖 state 时序。 */
  const wasmViewRef = useRef<CombatView | null>(null);
  wasmViewRef.current = wasmView;
  const [modalOpen, setModalOpen] = useState(false);
  /**
   * 关掉动画的两个来源：`?motion=off`（闸门/玩家显式）与系统 `prefers-reduced-motion`。
   *
   * ⚠️ 关掉动画**不是另一条代码路径**：导演只是"一条都不播"，局面仍然完全由内核快照驱动，
   * 所以"关闭动画也能完整游戏"是结构上成立的（plan P5 的退出条件）。
   */
  const motionOff = useMemo(() => {
    // 优先级：URL 参数（闸门/临时覆盖）> 玩家在设置里选的（localStorage）> 系统偏好。
    // ⚠️ 无头 Chrome 的 `prefers-reduced-motion` 实测是 `reduce` ⇒ 闸门里默认**不播**动画，
    // 所以"动画开着"必须由 `?motion=on` 显式要求，不能靠默认值。
    const param = new URLSearchParams(window.location.search).get("motion");
    if (param === "off") return true;
    if (param === "on") return false;
    try {
      const stored = window.localStorage.getItem("rd.motion");
      if (stored === "off") return true;
      if (stored === "on") return false;
    } catch {
      // 隐私模式/禁用 storage：忽略，回落到系统偏好。
    }
    return typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
      : false;
  }, []);

  /**
   * WebGL 上下文丢失（P6 的稳定性要求）。
   *
   * 真机上这会发生（切后台、GPU 重置、驱动崩溃）。**不能什么都不做**：canvas 会变成一片黑，
   * 而玩家会以为游戏卡死。这里做两件事：挂一条诊断横幅 + 给一个"重新初始化"按钮（换 key
   * 重挂 Canvas）。局面在内核里，所以重挂之后**不需要重打**。
   */
  const [contextLost, setContextLost] = useState(false);
  const [canvasKey, setCanvasKey] = useState(0);

  /**
   * 窄屏把 DPR 上限压到 1.5（P6 的性能项）。
   *
   * 390×700 的画布：dpr 2 ⇒ 780×1400 ≈ 1.09M 像素；dpr 1.5 ⇒ 585×1050 ≈ 0.61M（**-44%**）。
   * 手机 GPU 上这是最直接的一刀，而且肉眼看不出差别（390 CSS px 宽、1.5 倍已经超过 1080p 的
   * 横向采样）。宽屏保持 2（桌面字更锐）。
   */
  // 规则在 `stage/perf.ts`（探针读同一份，避免"闸门测的是另一份"）。
  const dprCap = useMemo(
    () => dprCapFor(typeof window === "undefined" ? 1280 : window.innerWidth),
    []
  );
  const [director, setDirector] = useState<DirectorState>(() =>
    createDirector({ reducedMotion: motionOff })
  );
  /** 已经消费到 `GameStore.beats.seq` 的哪一号。 */
  const beatId = useRef(0);
  /** 上一帧的时间戳（跨 effect 重建保留，见 rAF effect 的注释）。 */
  const beatClock = useRef(0);
  /** 导演状态的**最新**值（探针读它，见 `beats()` 的注释）。 */
  const directorRef = useRef(director);
  directorRef.current = director;
  const [detailSlot, setDetailSlot] = useState(-1);
  const [heroAnim, setHeroAnim] = useState<ClipTrigger | null>(null);
  const [enemyAnims, setEnemyAnims] = useState<Record<number, ClipTrigger>>({});
  const animSeqRef = useRef(0);
  const triggerHeroAnim = useCallback((clip: string) => {
    animSeqRef.current += 1;
    setHeroAnim({ clip, seq: animSeqRef.current });
  }, []);
  const triggerEnemyAnim = useCallback((slot: number, clip: string) => {
    animSeqRef.current += 1;
    const seq = animSeqRef.current;
    setEnemyAnims((prev) => ({ ...prev, [slot]: { clip, seq } }));
  }, []);
  // [P1-UX] Hover 仅为表现层状态，不影响游戏规则与 Action 列表。
  const [hoverCardSlot, setHoverCardSlot] = useState(-1);
  const [hoveredEnemySlot, setHoveredEnemySlot] = useState(-1);
  const [notice, setNotice] = useState("");
  const [noticeKind, setNoticeKind] = useState<"success" | "warning" | null>(null);
  const activePointer = useRef<{
    id: number; type: string; startX: number; startY: number;
    longPressTimer: number | null; handSlot: number;
  } | null>(null);
  const noticeTimer = useRef<number | null>(null);
  const flash = useCallback((message: string, kind: "success" | "warning" | null = null) => {
    setNotice(message);
    setNoticeKind(kind);
    if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => { setNotice(""); setNoticeKind(null); }, 850);
  }, []);
  /** 按下那一刻的动作表版本号（P1-B：松手时若变了，这次手势作废）。 */
  const pressEpoch = useRef(0);
  const commits = useRef<CommitLogEntry[]>([]);
  const rebounds = useRef<string[]>([]);

  const liftedSlot = state.phase === "idle" ? -1 : state.handSlot;

  // ── 视图：渲染层只认识 `CombatView`，不关心数据来自 Mock 还是 wasm ─────────
  const view: CombatView = useMemo(
    () => (MOCK_MODE ? viewFromMock(scene) : (wasmView ?? EMPTY_VIEW)),
    [scene, wasmView]
  );

  // 装载真 wasm：开局 → 走到战斗 → 建 store。失败就把诊断显示出来（**不进入半可用**）。
  useEffect(() => {
    if (MOCK_MODE) return;
    // P3：外层（`RunStore`）已经装好并走到了战斗，这里**不**再装载、不再走路。
    if (props.mode === "wasm") {
      if (!props.host || !props.game) {
        setWasmError("运行层没有给 host/game：这是接线错误，不是内核问题");
        return;
      }
      setWasm({ host: props.host, game: props.game });
      return;
    }
    let cancelled = false;
    (async () => {
      try {
        const host = await WasmHost.load("./rd_wasm.wasm");
        if (cancelled) return;
        // 固定种子 + 固定的走路方式：同一个构建 ⇒ 同一场战斗（闸门要可复现）。
        host.startRun(1, 0);
        for (let hop = 0; hop < 40; hop += 1) {
          const raw = host.runRaw();
          if (raw.over === 1) break;
          if (raw.pending === 0) {
            if (raw.nodeKind >= 0 && raw.nodeResolved === 0) {
              const isFight = raw.nodeKind === 1 || raw.nodeKind === 2 || raw.nodeKind === 7;
              if (isFight) break;
              host.beginNode();
              continue;
            }
            if (host.runStep(0) !== 0) break;
            continue;
          }
          if (!host.settlePendingRun()) break;
        }
        if (host.fightBegin() !== 0) throw new Error("fight_begin 被拒绝");
        const game = new GameStore(host);
        if (cancelled) return;
        setWasm({ host, game });
        setWasmView(viewFromWasm(game.getSnapshot()!, host, game.epoch));
        setChoice(game.choice());
      } catch (error) {
        if (!cancelled) setWasmError(error instanceof Error ? error.message : String(error));
      }
    })();
    return () => {
      cancelled = true;
    };
    // `props.host` / `props.game` 在 P3 里是稳定的（由 RunStore 持有整个生命周期）。
  }, [props.mode, props.host, props.game, MOCK_MODE]);

  // 每次内核状态变化就重建视图（`dispatch` 之后 store 会通知）。
  useEffect(() => {
    if (!wasm) return;
    const rebuild = () => {
      const snapshot = wasm.game.getSnapshot();
      setWasmView(snapshot ? viewFromWasm(snapshot, wasm.host, wasm.game.epoch) : null);
      // 问句是**会话级**查询（不在 148 格里），与快照一起重读。
      setChoice(wasm.game.choice());
    };
    rebuild();
    return wasm.game.subscribe(rebuild);
  }, [wasm]);

  // ── 提交：Mock 侧结算，证明"拖动 → 权威动作"这条链是通的 ────────────────────
  const applyCommit = useCallback((entry: CommitLogEntry) => {
    // ⚠️ **不要**在这里 push 提交日志：effect 里统一记一次（两个引擎都走那条路）。
    // 第一版两边都 push ⇒ 每次出牌被记两次，闸门"恰好 1 次提交"立刻红。
    setScene((current) => {
      const card = current.hand[entry.handSlot];
      const hero = { ...current.hero };
      const enemies = current.enemies.map((enemy) => ({ ...enemy }));
      if (!card) return current;
      if (card.kind === "skill") hero.block += 5;
      if (card.kind === "power") hero.block += 0;
      if (card.targeted && entry.targetSlot >= 0) {
        const target = enemies.find((enemy) => enemy.slot === entry.targetSlot);
        if (target) target.hp = Math.max(0, target.hp - 6);
      }
      return { ...current, hero, enemies };
    });
  }, []);

  // [P1-UX] 相同卡牌 + 相同目标可以连续出两次：必须按事件序号而非 JSON 载荷去重。
  const lastResultSeq = useRef(0);
  useEffect(() => {
    const result = state.lastResult;
    if (!result) return;
    if (state.resultSeq === lastResultSeq.current) return;
    lastResultSeq.current = state.resultSeq;
    if (result.kind === "commit") {
      const card = view.hand[result.handSlot];
      if (MOCK_MODE || !wasm) {
        applyCommit({
          handSlot: result.handSlot,
          actionIndex: result.actionIndex,
          targetSlot: result.targetSlot,
          card: card ? card.id : "?",
        });
        if (card) {
          triggerHeroAnim(card.kind === "attack" ? "attack_light" : card.kind === "power" ? "cast" : "defend");
          if (card.targeted && result.targetSlot >= 0) triggerEnemyAnim(result.targetSlot, "hit");
        }
        flash("已出牌 · 动作已提交", "success");
      } else {
        // 真 wasm：动作表里的 `actionIndex` 就是 `rd_env_step` 的入参，**不要**自己再映射一层。
        //
        // ⚠️ `actionIndex` 是**数字位置**，不是身份：按住期间若动作表整体换了一份，同一个
        // `index` 可能是另一张牌 / 另一个敌人。所以先比版本号，再比四元组（P1-B）。
        // ⚠️ `targetSlot` 只对**定向牌**比：无目标牌的动作被内核过度指定了敌人槽
        // （防御的每条动作 targetSlot 是 0/1），而状态机的业务目标是 -1 —— 拿 -1 去比
        // 永远匹配不上，会把每一次正常出牌都判成"过期"（第一版就是这么红的）。
        const targetedCard = view.hand[result.handSlot]?.targeted ?? false;
        const stale =
          wasm.game.epoch !== pressEpoch.current ||
          !wasm.game.actions().some(
            (candidate) =>
              candidate.index === result.actionIndex &&
              candidate.kind === "play" &&
              candidate.handSlot === result.handSlot &&
              (!targetedCard || candidate.targetSlot === result.targetSlot)
          );
        const action = stale
          ? null
          : (wasm.game.actions().find((candidate) => candidate.index === result.actionIndex) ?? null);
        if (!action) {
          // 内核没给这条动作（或动作表已换版）⇒ 不是"玩家操作非法"，是"这次手势过期了"。
          flash("动作表已变化 · 这次操作取消", "warning");
        } else {
          const outcome = wasm.game.dispatch(action);
          if (outcome.accepted) {
            // 触发主角出牌时的 3D 战斗动作
            if (card) {
              const costNum = Number(card.cost);
              const heroClip =
                card.kind === "attack"
                  ? costNum >= 2
                    ? "attack_heavy"
                    : "attack_light"
                  : card.kind === "power"
                    ? "cast"
                    : "defend";
              triggerHeroAnim(heroClip);
            }
            // 演出文案来自内核的 beat（不再靠观察向量 diff 猜"发生了什么"）。
            const line = describeBeats(outcome.beats, outcome.beatsDropped);
            flash(line || "已出牌", "success");
          } else if (GameStore.isContractViolation(outcome)) {
            // ⚠️ 拒绝却改了观察向量 = **ABI 违约**，不是玩家操作非法。
            // 响亮失败并冻结操作，绝不显示"状态未改变"（第十四轮 Review P1-D）。
            setFatal(
              `ABI 违约：内核拒绝了这一步（code ${outcome.code}）却改变了观察向量。
` +
                "界面已冻结，避免继续在半可信状态下操作。"
            );
          } else if (GameStore.isFrozen(outcome)) {
            // 冻结不是"玩家操作非法"：内核那一步**根本没被调用**（见 GameStore.dispatch）。
            setFatal(`界面已冻结：${props.frozen ? "对账失败" : "契约违约"}。先重开一局。`);
          } else if (GameStore.isBroken(outcome)) {
            setFatal(`内核驱动坏了（code ${outcome.code}）：这不是玩家操作问题。`);
          } else if (outcome.code === -2) {
            // `-2` = 战斗已结束（不是"被拒绝"）。
            flash("战斗已经结束", "warning");
          } else {
            flash("动作被拒绝（状态未改变）", "warning");
          }
        }
      }
      commits.current.push({
        handSlot: result.handSlot,
        actionIndex: result.actionIndex,
        targetSlot: result.targetSlot,
        card: card ? card.id : "?",
      });
      setDetailSlot(-1);
    } else {
      rebounds.current.push(result.why);
      flash("已取消 · 卡牌返回手牌", "warning");
    }
  }, [state.lastResult, state.resultSeq, view.hand, applyCommit, flash, wasm]);

  // ── 输入接线：全部走同一个状态机 ────────────────────────────────────────────
  const onCardDown = useCallback(
    (slot: number, pointer: { id: number; type: string; x: number; y: number }) => {
      if (modalOpen || fatal || props.frozen) return;
      if (activePointer.current) return; // [P1-UX] 第一指针独占，第二根手指不可偷走当前牌。
      const card = view.hand[slot];
      if (!card) return;
      setDetailSlot(-1);
      setHoverCardSlot(-1);
      const gesture = {
        id: pointer.id, type: pointer.type, startX: pointer.x, startY: pointer.y,
        longPressTimer: null as number | null, handSlot: slot,
      };
      activePointer.current = gesture;
      // ⚠️ 落点表来自**视图**（wasm 那边就是内核动作表），UI 不自己推"能不能打这个敌人"。
      // 同时冻结动作表版本号：松手前若另一条路径改了状态，这次手势必须作废（P1-B）。
      pressEpoch.current = wasm?.game.epoch ?? 0;
      store.send({ type: "down", handSlot: slot, options: view.optionsFor(slot) });
      if (pointer.type === "touch" || pointer.type === "pen") {
        // [P1-UX] 450ms 长按展示详情；移动超过拖拽阈值即取消定时器。
        // detail 与 commit 互斥：先 dismiss 状态机，再展示详情，松手不会误出牌。
        gesture.longPressTimer = window.setTimeout(() => {
          if (activePointer.current !== gesture) return;
          activePointer.current = null;
          store.send({ type: "dismiss" });
          setDetailSlot(slot);
          flash("卡牌详情 · 点击关闭按钮或按 Esc");
        }, 450);
      }
    },
    [modalOpen, fatal, view, store, flash]
  );

  // [P1-UX] 全局指针跟踪：即使松开时已经离开 WebGL mesh，动作仍能完成或被正确取消。
  useEffect(() => {
    const clearPointer = () => {
      const p = activePointer.current;
      if (p?.longPressTimer !== null && p?.longPressTimer !== undefined)
        window.clearTimeout(p.longPressTimer);
      activePointer.current = null;
    };
    // [P1-UX] 命中范围由 Stage 的屏幕投影提供；不要复制三维队形公式。
    const legalSlots = () =>
      new Set(store.peek().options.filter((o) => o.slot >= 0).map((o) => o.slot));
    const allEnemySlots = () => new Set(layout.enemies.map((e) => e.slot));
    /** 指针下的敌人（**任意**敌人，视觉用）。 */
    const underPointer = (x: number, y: number) => enemyAtScreen(layout.enemies, x, y, allEnemySlots());
    /** 指针下是否是**合法目标**（提交与绿环用）。 */
    const currentTarget = (x: number, y: number) => enemyAtScreen(layout.enemies, x, y, legalSlots());

    const onMove = (event: PointerEvent) => {
      if (modalOpen) return;
      // ⚠️ 常驻（不再只在按住时跑）：hover 高亮也走**同一个**屏幕命中函数。
      // 以前 hover 来自 R3F 的射线、提交来自 hitTest，两者几何不同 ⇒ 边缘自相矛盾。
      setHoveredEnemySlot(underPointer(event.clientX, event.clientY));
      setHoverCardSlot(cardAtScreen(layout.cards, event.clientX, event.clientY));

      const p = activePointer.current;
      if (p && p.id !== event.pointerId) return; // 第二根手指不改变第一根的目标
      const distance = p
        ? Math.hypot(event.clientX - p.startX, event.clientY - p.startY)
        : 999; // 没有按住时"位移"无意义；只有 target 生效（点选后再点敌人）
      if (p && distance >= 8 && p.longPressTimer !== null) {
        window.clearTimeout(p.longPressTimer);
        p.longPressTimer = null;
      }
      if (store.peek().phase === "idle") return;
      store.send({
        type: "move",
        hoverSlot: currentTarget(event.clientX, event.clientY),
        distance,
      });
    };
    const onUp = (event: PointerEvent) => {
      if (modalOpen) return;
      const p = activePointer.current;
      if (p && p.id !== event.pointerId) return;
      if (p) clearPointer();
      const current = store.peek();
      if (current.phase === "idle") return; // 长按详情已经 dismiss，不得在松手时出牌。
      const target = currentTarget(event.clientX, event.clientY);
      const distance = p ? Math.hypot(event.clientX - p.startX, event.clientY - p.startY) : 999;
      // [P1-UX] 极快拖动可能没有中间 move 事件，抬起前补一次真实距离判定。
      if (current.phase === "pressed" && distance >= 8)
        store.send({ type: "move", hoverSlot: target, distance });
      store.send({ type: "up", hoverSlot: target, distance });
    };
    const cancel = () => {
      clearPointer();
      setHoveredEnemySlot(-1);
      if (store.peek().phase !== "idle") store.send({ type: "cancel" });
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // 演出在播时，Esc 先"跳过演出"（这是玩家最想要的那件事）。
        if (beatsBusy(director)) {
          setDirector((current) => skipBeats(current));
          return;
        }
        // ⚠️ 有问句时 Esc 什么都不做：动作表此时为空，关掉弹窗等于把玩家扔进"点不动"的界面。
        if (choice) return;
        // §411：药水在等目标时，Esc 先取消它（否则玩家没有任何退出路径）。
        if (potionTargeting >= 0) {
          onPotionCancel?.();
          return;
        }
        if (modalOpen) setModalOpen(false);
        else if (detailSlot >= 0) setDetailSlot(-1);
        else cancel();
      }
    };
    window.addEventListener("pointermove", onMove, { passive: true });
    window.addEventListener("pointerup", onUp);
    // 第二指针取消不能把第一指针的卡牌操作误撤销。
    const onCancel = (event: PointerEvent) => {
      if (activePointer.current && event.pointerId !== activePointer.current.id) return;
      cancel();
    };
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("blur", cancel);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("blur", cancel);
      window.removeEventListener("keydown", onKey);
    };
  }, [store, modalOpen, detailSlot]);
  useEffect(() => () => {
    if (activePointer.current?.longPressTimer != null) window.clearTimeout(activePointer.current.longPressTimer);
    if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
  }, []);

  // ── Beat 导演：来源是 `GameStore.beats`（**两条 dispatch 路径共用**）──────────
  useEffect(() => {
    if (!wasm) return;
    const consume = () => {
      const latest = wasm.game.beats;
      if (latest.seq === beatId.current) return;
      beatId.current = latest.seq;
      // 演出只读 beat：**不改变任何状态**（局面仍然来自内核快照）。
      //
      // §399：把"槽位当前是谁"一起交进去 —— Cue 会**冻结**这个身份，
      // 于是 Boss 分裂/召唤之后槽位被重用时，旧事件的飘字不会画在新对象头上。
      // ⚠️ 外观从**视图**里取（`wasmView` 是 React state，这个 effect 的闭包可能拿到旧的；
      // 拿不到就返回空串 —— 冻结锚点退化成"只有槽位"，不会画错人）。
      const appearanceOf = (slot: number): string => {
        if (slot < 0) return "hero";
        return wasmViewRef.current?.enemies.find((enemy) => enemy.slot === slot)?.defId ?? "";
      };
      const planned = planBeats(latest.beats, latest.dropped, { reducedMotion: motionOff }, {
        appearanceOf,
      });
      if (!motionOff) {
        for (const eff of planned.effects) {
          if (eff.tone === "damage" || eff.tone === "dot") {
            if (eff.at >= 0) triggerEnemyAnim(eff.at, "hit");
            else if (eff.at === -1) triggerHeroAnim("hit");
          } else if (eff.tone === "block" && eff.at >= 0) {
            triggerEnemyAnim(eff.at, "defend");
          } else if (eff.tone === "buff" && eff.at >= 0) {
            triggerEnemyAnim(eff.at, "cast");
          }
        }
        for (const rawBeat of latest.beats) {
          if (rawBeat.actor >= 0 && rawBeat.target === -1) {
            triggerEnemyAnim(rawBeat.actor, "attack_light");
          }
        }
      }
      setDirector((current) => enqueueBeats(current, planned));
    };
    consume();
    return wasm.game.subscribe(consume);
  }, [wasm, motionOff]);

  // ── Beat 导演：只在有东西在播时跑 rAF ───────────────────────────────────
  useEffect(() => {
    if (!beatsBusy(director)) return;
    let frame = 0;
    // ⚠️ `last` 必须放在 **ref** 里：这个 effect 的依赖是 `director`，而每一帧都会改它
    // ⇒ effect 每帧重建。第一版把 `last` 写在闭包里，于是每次重建都把它重置成"现在"，
    // `dt` 永远是 0、`elapsed` 一直是 0、动画看起来"卡在第一帧"（实测 `elapsed: 0`）。
    beatClock.current = performance.now();
    const tick = (now: number) => {
      const dt = now - beatClock.current;
      beatClock.current = now;
      setDirector((current) => advanceBeats(current, dt));
      frame = window.requestAnimationFrame(tick);
    };
    frame = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(frame);
  }, [director]);

  // ── 待决选牌：勾选 / 清空 / 确认 ─────────────────────────────────────────
  const onChoicePick = useCallback(
    (index: number, on: boolean) => {
      if (!wasm) return;
      wasm.game.pickChoice(index, on);
      setChoice(wasm.game.choice());
      setChoiceRefusal(null);
    },
    [wasm]
  );

  const onChoiceClear = useCallback(() => {
    if (!wasm) return;
    wasm.game.clearChoice();
    setChoice(wasm.game.choice());
    setChoiceRefusal(null);
  }, [wasm]);

  const onChoiceConfirm = useCallback(() => {
    if (!wasm) return;
    const outcome = wasm.game.confirmChoice();
    if (outcome.accepted) {
      setChoiceRefusal(null);
      setChoice(wasm.game.choice());
      flash("已确认选择", "success");
    } else if (outcome.code === -2) {
      // `-2` = 数量不对被拒（问句还在，选中的牌也还在）⇒ 让玩家继续勾，不要静默。
      setChoiceRefusal("数量不对：请按上面要求的张数选择");
    } else {
      setChoiceRefusal("内核拒绝了这次确认");
    }
  }, [wasm, flash]);

  // 点开详情：双击抬起（P1 的第三档可读性）
  const onDetail = useCallback(
    (slot: number) => {
      if (modalOpen) return;
      setDetailSlot((current) => (current === slot ? -1 : slot));
    },
    [modalOpen]
  );

  // ── 探针：闸门读这里（不读 DOM 内部结构，只读语义）──────────────────────────
  useEffect(() => {
    installProbe({
      store,
      layout,
      scene: () => scene,
      view: () => view,
      mode: () => (MOCK_MODE ? "mock" : "wasm"),
      wasmDiagnostics: () => (wasm ? wasm.host.diagnostics : null),
      wasmError: () => wasmError,
      endTurn: () => {
        if (MOCK_MODE || !wasm) {
          setScene((current) => ({ ...current, turn: current.turn + 1 }));
          return { accepted: true, code: 0 };
        }
        const option = wasm.game.findEndTurn();
        if (!option) return { accepted: false, code: null };
        const outcome = wasm.game.dispatch(option);
        return { accepted: outcome.accepted, code: outcome.code };
      },
      commits: () => commits.current,
      rebounds: () => rebounds.current,
      detailSlot: () => detailSlot,
      modalOpen: () => modalOpen,
      choice: () => choice,
      // 演出诊断：闸门 38 用它断言"播放动画不改变最终状态"与"关动画也能玩"。
      // ⚠️ 读 **ref** 而不是闭包里的 `director`：`installProbe` 只在依赖变化时重装，
      // 而 `director` 每帧都变 ⇒ 闭包会一直返回**安装那一刻**的旧值（实测 elapsed 恒 0，
      // 看起来像"动画没跑"，其实只是探针在读旧快照）。
      beats: () => ({ ...directorRef.current, summary: describeDirector(directorRef.current) }),
      // P6：移动端/性能的**可复现**度量（闸门 39/40 读它，不读像素）。
      metrics: () => ({
        width: window.innerWidth,
        height: window.innerHeight,
        dpr: window.devicePixelRatio,
        dprCap,
        canvas: (() => {
          const canvas = document.querySelector("canvas");
          if (!canvas) return null;
          const rect = canvas.getBoundingClientRect();
          return {
            cssWidth: Math.round(rect.width),
            cssHeight: Math.round(rect.height),
            backingWidth: canvas.width,
            backingHeight: canvas.height,
            backingPixels: canvas.width * canvas.height,
          };
        })(),
        contextLost,
        motionOff,
        overflowX: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      }),
      choicePick: onChoicePick,
      choiceConfirm: onChoiceConfirm,
      choiceClear: onChoiceClear,
      hoveredCard: () => hoverCardSlot,
      hoveredEnemy: () => hoveredEnemySlot,
      openDetail: onDetail,
      setModal: (open: boolean) => setModalOpen(open),
      // `?debug` 才装（闸门要造"只剩一个敌人"的局面）。生产路径没有这个钩子。
      debugSetEnemyHp: window.location.search.includes("debug")
        ? (slot: number, hp: number) => {
            setScene((current) => ({
              ...current,
              enemies: current.enemies.map((enemy) =>
                enemy.slot === slot ? { ...enemy, hp } : enemy
              ),
            }));
          }
        : undefined,
      // §422：`?debug` 才有 —— 闸门要造"敌人有格挡"的局面来断言界面把它画出来。
      // 走**视图**而不是内核：这条闸门测的是"画不画"，不是"规则对不对"。
      debugSetEnemyBlock: window.location.search.includes("debug")
        ? (slot: number, block: number) => {
            setScene((current) => ({
              ...current,
              enemies: current.enemies.map((enemy) =>
                enemy.slot === slot ? { ...enemy, block } : enemy
              ),
            }));
          }
        : undefined,
    });
  }, [store, scene, view, wasm, wasmError, detailSlot, modalOpen, hoverCardSlot, hoveredEnemySlot,
      onDetail, choice, onChoicePick, onChoiceConfirm, onChoiceClear]);

  const backdropTheme = useMemo(
    () =>
      resolveCombatBackdrop(
        props.act ?? 1,
        props.combatKind ?? inferCombatKindFromEnemies(view.enemies.map((e) => e.defId))
      ),
    [props.act, props.combatKind, view.enemies]
  );

  return (
    // `data-scene="SC-03b"`：闸门 34 用它断言"画出来的那一屏 == 算出来的那一屏"。
    <div
      className="app"
      data-scene="SC-03b"
      data-combat-theme={backdropTheme.id}
      style={{ background: backdropTheme.cssBackground }}
    >
      <Canvas
        key={canvasKey}
        className="stage"
        shadows={false}
        dpr={[1, dprCap]}
        camera={{ position: [0, 0.6, 6], fov: 45, near: 0.1, far: 80 }}
        onCreated={({ camera, gl }) => {
          camera.lookAt(0, 0.1, 0);
          // `webglcontextlost` 必须 `preventDefault()` 才有机会恢复；恢复交给"重新初始化"按钮。
          gl.domElement.addEventListener("webglcontextlost", (event) => {
            event.preventDefault();
            setContextLost(true);
          });
          gl.domElement.addEventListener("webglcontextrestored", () => setContextLost(false));
        }}
        // §411：药水在等目标时，点敌人 = 选它（这是"恐惧药水卡住"的修复点）。
        // 放在 Canvas 上而不是敌人 mesh 上：命中用**屏幕**布局（与拖牌同一套投影），
        // 免得"点得到牌、点不到药水目标"这种两套几何。
        onClick={(event) => {
          if (potionTargeting < 0) return;
          const slot = enemyAtScreen(
            layout.enemies,
            event.clientX,
            event.clientY,
            new Set(layout.enemies.map((enemy) => enemy.slot))
          );
          // ⚠️ `enemyAtScreen` 没命中时返回 **-1**（不是 null）—— 第一版写成 `=== null`，
          // 于是"点空白取消"永远不触发，而且会拿 -1 去当目标。
          if (slot < 0) {
            // 点空白 = 取消（与 Esc 同一条出口）。
            onPotionCancel?.();
            return;
          }
          onPotionTarget?.(potionTargeting, slot);
        }}
        // [P1-UX] 桌面右键详情，使用命中布局投影，避免 DOM 覆盖层拦截 3D 射线。
        onContextMenu={(event) => {
          event.preventDefault();
          const slot = cardAtScreen(layout.cards, event.clientX, event.clientY);
          if (slot >= 0 && !modalOpen) {
            store.send({ type: "dismiss" });
            onDetail(slot);
          }
        }}
        style={{ cursor: activePointer.current ? "grabbing" : hoverCardSlot >= 0 ? "grab" : "default" }}
      >
        <Stage
          scene={view}
          liftedSlot={liftedSlot}
          hoverSlot={state.hoverSlot}
          hoverCardSlot={hoverCardSlot}
          hoveredEnemySlot={hoveredEnemySlot}
          phase={state.phase}
          followPointer={activePointer.current !== null && state.phase !== "idle"}
          legalTargets={state.options.filter((o) => o.slot >= 0).map((o) => o.slot)}
          onCardDown={onCardDown}
          act={props.act ?? 1}
          combatKind={props.combatKind}
          heroAnim={heroAnim}
          enemyAnims={enemyAnims}
        />
        <Hud
          hp={view.hero.hp}
          maxHp={view.hero.hpMax}
          block={view.hero.block}
          energy={view.hero.energy}
          maxEnergy={view.hero.maxEnergy}
          turn={view.turn}
          phase={state.phase}
          onEndTurn={() => {
            if (MOCK_MODE || !wasm) {
              setScene((current) => ({ ...current, turn: current.turn + 1 }));
              return;
            }
            const option = wasm.game.findEndTurn();
            if (option) wasm.game.dispatch(option);
          }}
          onOpenModal={() => setModalOpen(true)}
        />
      </Canvas>

      {/* 运行层冻结：战斗屏也必须停下来（以前这里完全不知道外面冻了）。 */}
      {props.frozen && (
        <div className="wasm-status" data-combat-frozen>
          界面已冻结（运行层对账失败）：这一场不能再出牌。先重开一局。
        </div>
      )}

      {/* WebGL 上下文丢失：真机上会真的发生。给诊断 + 一键重新初始化。 */}
      {contextLost && (
        <div className="wasm-status" data-context-lost>
          <div>显卡上下文丢失了（切后台 / GPU 重置）。局面还在内核里，重新初始化就能继续。</div>
          <button
            type="button"
            data-context-retry
            onClick={() => {
              setContextLost(false);
              setCanvasKey((key) => key + 1);
            }}
          >
            重新初始化
          </button>
        </div>
      )}

      {/* 致命错误（ABI 违约 / 驱动损坏）：冻结操作并显示诊断，**不进半可用**。 */}
      {fatal && (
        <div className="wasm-status" data-fatal>
          {fatal}
        </div>
      )}

      {/* 装载中 / 装载失败：显示诊断，**不进半可用**。 */}
      {!MOCK_MODE && !wasmView && (
        <div className="wasm-status" data-wasm-status>
          {wasmError ? `内核装载失败：${wasmError}` : "正在装载内核…"}
        </div>
      )}

      {/* Beat 演出：DOM 飘字，坐标来自 `layout`（与 3D 同一套投影）。 */}
      <BeatLayer
        director={director}
        layout={layout}
        hero={layout.hero}
        onSkip={() => setDirector((current) => skipBeats(current))}
        // §399：让演出层能校验"冻结锚点还指向同一个对象"。
        appearanceOf={(slot) =>
          slot < 0 ? "hero" : (wasmView?.enemies.find((enemy) => enemy.slot === slot)?.defId ?? "")
        }
      />

      {/*
        战斗有结果：**只有**外层给了 `onFinish` 才画"继续"（P2 回归页没有下一屏）。
        文案来自内核的 `result` 判别值，不是"我猜打赢了"。
      */}
      {view.result !== "ongoing" && props.onFinish && (
        <div className="combat-finished" data-combat-finished={view.result}>
          <h2>{view.result === "victory" ? "战斗胜利" : view.result === "defeat" ? "战败" : "战斗结束"}</h2>
          <p className="combat-finished-hint">
            {view.result === "victory" ? "敌人已被击败。" : "这一局到此为止。"}
          </p>
          <button type="button" data-combat-continue onClick={() => props.onFinish?.()}>
            {view.result === "victory" ? "领取奖励" : "结束这一局"}
          </button>
        </div>
      )}

      <TextOverlay scene={view} liftedSlot={liftedSlot} hoverCardSlot={hoverCardSlot}
        detailSlot={detailSlot} modalOpen={modalOpen} onCloseDetail={() => setDetailSlot(-1)} />
      {/* [P1-UX] 文本反馈与颜色高亮并行：色弱/触屏用户也能理解当前目标状态。 */}
      {!modalOpen && view.result === "ongoing" && (
        <div className={`gesture-hint${noticeKind ? ` is-${noticeKind}` : ""}`} role="status" aria-live="polite">
          {notice || (detailSlot >= 0 ? "卡牌详情 · 点击关闭按钮或按 Esc" :
            state.phase === "targeting" && hoveredEnemySlot >= 0 &&
              !state.options.some((o) => o.slot === hoveredEnemySlot) ?
              "红圈表示无效目标 · 选择蓝圈敌人" :
            state.phase === "targeting" ? "选择右侧高亮敌人 · 拖动或点按 · Esc 取消" :
            state.phase === "dragging" ? "松开使用卡牌 · 移到空白可撤销目标" :
            state.phase === "pressed" ? "拖动出牌 · 触屏长按看详情" :
            hoverCardSlot >= 0 ? "左键选牌或拖动 · 右键查看详情" :
            "左侧为我方，右侧为敌人 · 点击或拖动手牌")}
        </div>
      )}

      {choice && !modalOpen && (
        <ChoiceModal
          choice={choice}
          onPick={onChoicePick}
          onConfirm={onChoiceConfirm}
          onClear={onChoiceClear}
          refusal={choiceRefusal}
        />
      )}

      {modalOpen && (
        <div className="modal-backdrop" data-modal onClick={() => setModalOpen(false)}>
          <div className="modal" onClick={(event) => event.stopPropagation()}>
            <h2>设置</h2>
            <p>模态打开时，拖牌与目标高亮都被隔离（点空白处关闭）。</p>
            <button type="button" data-modal-close onClick={() => setModalOpen(false)}>
              关闭
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
