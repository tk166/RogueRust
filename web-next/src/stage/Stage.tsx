// 3D 场景：地台 + 低多边形英雄 + 两个敌人 + 手牌。
//
// 全部用**原始几何体**（plan P1 的明确要求："原始几何体即可"），不引入模型资产 —— 这一阶段的
// 问题是"三维里能不能拖牌"，不是"角色好不好看"。
//
// ## 两条纪律
//
// 1. **网格的位置由这里每帧写，投影也读同一份。** 卡牌位置若由 JSX props 驱动（React state），
//    60Hz 重渲染会把 FPS 数字毁掉，而且"投影用的位置"与"渲染用的位置"会变成两份实现。
//    `useFrame` → 算目标变换 → 写 group → **再用 group 的世界坐标投影**。
//
// 2. **版面是"视图相对"的，不是世界坐标写死的。** 第一版把敌人放在 x=±1.35、牌放在 y=-1.62，
//    横屏好看，390×844 竖屏下敌人被切在两侧、整手牌压在底边外（截图一眼就看出来，而当时的
//    闸门只查"卡牌中心在视口内"——它甚至报了通过，因为牌心确实在视口里，只是牌身被裁掉了）。
//    所以：相机距离按宽高比拉远，所有元素的位置由 `halfH`（可见半高）算出来。

import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef } from "react";
import * as THREE from "three";
import type { CombatView } from "../view/combatView";
import { layout, type CardScreen, type EnemyScreen } from "./layout";
import { computeCombatFormation } from "./formation";
import { EnemyFigure } from "./EnemyFigure";
import { enemyLook } from "../assets/registry";
import {
  CARD_H,
  CARD_W,
  FAN_Z,
  LIFT_Z,
  computeCombatLayout,
  type CombatLayout,
} from "./combatLayout";
import type { Phase } from "../input/pointerMachine";

/**
 * 扇形排布：返回第 `index` 张牌（共 `count` 张）的局部变换。
 *
 * 宽度与中心高度都来自 `computeCombatLayout`（区域模型的唯一来源），这里只负责"怎么摆"：
 * 中间略低、两端略高的弧线，以及**按序号单调递增的 z**。
 */
/** 牌面四个角的单位偏移（顺序：左下、右下、右上、左上 —— 上/下两条边相邻即可）。 */
const CORNERS: readonly (readonly [number, number])[] = [
  [-1, -1],
  [1, -1],
  [1, 1],
  [-1, 1],
];

export function fanTransform(index: number, count: number, layout: CombatLayout) {
  const t = count <= 1 ? 0 : (index - (count - 1) / 2) / ((count - 1) / 2);
  return {
    x: t * layout.fanSpread,
    y: layout.fanCenterY + Math.abs(t) * layout.fanArc,
    // ⚠️ z **只随序号单调递增**（越靠右越靠前），**不要**写成 `FAN_Z + |t| * 0.12`：
    // 那样是对称的，两端在最前、中间 z 最小，窄屏互相压住时中间那张会被完全盖住，
    // 于是"看不见的牌也点不到"（闸门 25 抓到的就是这一条）。
    z: FAN_Z + index * 0.008,
    angle: -t * 0.26,
    t,
  };
}

export interface StageProps {
  /** 渲染层只认识 `CombatView`：Mock 与真 wasm 都由生产者适配成这个形状。 */
  scene: CombatView;
  /** 抬起的牌（拖拽/选中中）；其余牌回落到手牌位置。 */
  liftedSlot: number;
  hoverSlot: number;
  /** [P1-UX] 视觉上悬停与业务上的目标选择是两种正交状态。 */
  hoverCardSlot: number;
  hoveredEnemySlot: number;
  phase: Phase;
  followPointer: boolean;
  legalTargets: readonly number[];
  onCardDown: (slot: number, pointer: { id: number; type: string; x: number; y: number }) => void;
}
export function Stage({
  scene, liftedSlot, hoverSlot, hoverCardSlot, hoveredEnemySlot, phase, followPointer,
  legalTargets, onCardDown,
}: StageProps) {
  const { camera, size, pointer, gl } = useThree();
  // `?still`：冻结呼吸与插值，让证据截图逐字节可复现（见文件头）。
  const still = typeof window !== "undefined" && window.location.search.includes("still");
  const heroRef = useRef<THREE.Group>(null);
  const groundRef = useRef<THREE.Mesh>(null);
  const enemyRefs = useRef<(THREE.Group | null)[]>([]);
  const cardRefs = useRef<(THREE.Group | null)[]>([]);
  const hitRefs = useRef<(THREE.Mesh | null)[]>([]);

  const scratch = useMemo(
    () => ({
      world: new THREE.Vector3(),
      projected: new THREE.Vector3(),
      corner: new THREE.Vector3(),
      pointerWorld: new THREE.Vector3(),
      cameraDir: new THREE.Vector3(),
      offset: new THREE.Vector3(),
      /** 四个角的屏幕坐标（x0,y0,x1,y1,...），复用避免每帧分配。 */
      screen: [] as number[],
    }),
    []
  );

  // [P1-UX] 瞄准连线只有 2 个顶点；每帧改 BufferAttribute，不创建新 Mesh/React 节点。
  // 线只是演出，不参与射线，不改变 WASM 的目标选择与命中判定。
  const aimLine = useMemo(() => {
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(new Float32Array(6), 3));
    const material = new THREE.LineBasicMaterial({
      color: "#8dffcb", transparent: true, opacity: 0.90,
      depthTest: false, depthWrite: false,
    });
    const beam = new THREE.Line(geometry, material);
    beam.renderOrder = 19;
    beam.frustumCulled = false;
    beam.visible = false;
    beam.raycast = () => {}; // 从不遮挡敌人或手牌射线。
    return beam;
  }, []);
  useEffect(() => () => {
    aimLine.geometry.dispose();
    (aimLine.material as THREE.Material).dispose();
  }, [aimLine]);

  useFrame(({ clock }, delta) => {
    const t = still ? 0 : clock.getElapsedTime();

    // ── 画布在**页面**里的原点 ────────────────────────────────────────────────
    //
    // `layout` 里的屏幕坐标必须是**视口**坐标（与 `event.clientX/clientY` 同一套），
    // 否则"画布不在视口左上角"的页面里所有命中都会偏。
    // 这正是 P3 的运行层外壳暴露出来的：顶栏占了 44px，画布从 y=44 开始，
    // 于是 `hitX/hitY` 全是画布局部坐标 ⇒ 真玩家的拖拽、闸门的 3D 拾取都差 44px
    // （P1/P2 的回归页画布铺满视口，所以一直没发现）。
    const canvasRect = gl.domElement.getBoundingClientRect();
    const originX = canvasRect.left;
    const originY = canvasRect.top;

    // ── 版面：**一个**纯函数决定相机距离、可见范围、手牌位置与各区域边界 ────────
    const view = computeCombatLayout(
      { width: size.width, height: size.height, safeTop: 0, safeBottom: 0 },
      scene.hand.length
    );
    const distance = view.cameraDistance;
    if (Math.abs(camera.position.z - distance) > 0.005) {
      camera.position.set(0, 0.6, distance);
      camera.lookAt(0, 0, 0);
      camera.updateProjectionMatrix();
    }
    const halfH = view.halfH;
    const halfW = view.halfW;

    // [P1-LAYOUT] 队形由纯函数统一计算。以后接真实 WASM 时替换数据源即可；
    // 战场仍然是 "我方在左、敌人在右"，竖屏右侧单列，横屏右侧两行（每行至多三名）。
    const formation = computeCombatFormation(
      scene.enemies.map((enemy) => enemy.slot),
      { width: size.width, height: size.height, halfW, halfH }
    );
    const groundY = -halfH * 0.5;
    if (groundRef.current) groundRef.current.position.y = groundY;
    if (heroRef.current) {
      heroRef.current.position.set(
        formation.hero.x, formation.hero.y + 0.025 * Math.sin(t * 1.6), formation.hero.z
      );
    }
    for (const [index, group] of enemyRefs.current.entries()) {
      const place = formation.enemies[index];
      if (!group || !place) continue;
      group.position.set(place.x, place.y + 0.025 * Math.sin(t * 1.3 + index * 1.7), place.z);
      group.scale.setScalar(place.scale);
    }

    // ── 指针在 LIFT_Z 平面上的世界坐标（拖起的牌跟随它）──────────────────────
    scratch.projected.set(pointer.x, pointer.y, 0.5).unproject(camera);
    scratch.cameraDir.copy(scratch.projected).sub(camera.position).normalize();
    const liftDistance = (LIFT_Z - camera.position.z) / scratch.cameraDir.z;
    scratch.pointerWorld.copy(camera.position).addScaledVector(scratch.cameraDir, liftDistance);

    // ── 卡牌：写网格变换，然后用**网格自己的世界坐标**投影 ───────────────────
    const cards: CardScreen[] = [];
    scene.hand.forEach((_, index) => {
      const group = cardRefs.current[index];
      if (!group) return;
      const local = fanTransform(index, scene.hand.length, view);
      const lifted = index === liftedSlot;
      const hovered = index === hoverCardSlot && phase === "idle";
      // [P1-UX] 鼠标悬停轻抬；按下/拖拽显著抬起；点按目标牌后，预览固定在战场偏左下，
      // 不会在松开手指后继续粘着上一指针位置，从而挡住右侧敌人。
      const previewX = formation.portrait ? -halfW * 0.16 : -halfW * 0.22;
      const previewY = -halfH * 0.28;
      const targetX = lifted ? (followPointer ? scratch.pointerWorld.x : previewX) : local.x;
      const targetY = lifted ? (followPointer ? scratch.pointerWorld.y - 0.1 : previewY)
        : local.y + (hovered ? 0.11 : 0);
      // ⚠️ hover **不改 z**：手牌 `depthTest=false` + 固定 renderOrder ⇒ 绘制顺序与 z 无关，
      // 而透视下 z 变大只会让牌更大更低（"轻抬"变成"放大并往下掉"，底边直接掉出视口）。
      // 叠放顺序交给下面的 per-card renderOrder。
      const targetZ = lifted ? LIFT_Z : local.z;
      const targetAngle = lifted ? 0 : local.angle;
      const targetScale = lifted ? 1.32 : hovered ? 1.11 : 1;
      // [P1-UX] 用 deltaTime 而非每帧固定系数，避免 30 / 60 / 120 Hz 手感不同。
      const k = still ? 1 : 1 - Math.exp(-(lifted ? 22 : hovered ? 16 : 13) * Math.min(delta, 0.1));
      group.position.x += (targetX - group.position.x) * k;
      group.position.y += (targetY - group.position.y) * k;
      group.position.z += (targetZ - group.position.z) * k;
      group.rotation.z += (targetAngle - group.rotation.z) * k;
      const scale = group.scale.x + (targetScale - group.scale.x) * k;
      group.scale.setScalar(scale);

      // 命中面：**静止**（不跟着拖拽动画走），位置就是扇形位。视觉是装饰，命中要有静止目标。
      const hit = hitRefs.current[index];
      if (hit) {
        // §420：命中面必须与**牌面同深**、且与**外接矩形同形**。
        //
        // 两个实测出来的坑（都是"点在牌上没反应，再点一下才行"）：
        // ① 以前这里写死 `z = 1.2`，而牌面在 `FAN_Z`（≈0.5）——差 0.7 个世界单位，透视投影
        //    就错开：牌 0 的命中矩形 [161,296] 而牌面 [189,315]，**外缘约 24px 是死区**；
        // ② 牌是**斜着**摆的（±15°），而 `layout.cards` 的 `w/h` 是**外接矩形**。斜矩形在
        //    中间那一行比外接矩形窄约 19%，所以"外接矩形的边缘"本来就落在牌外面 ——
        //    悬停（按外接矩形判）会亮，点下去（按斜矩形判）却什么都没有。
        // ⇒ 命中面直接用**外接矩形**（不旋转、尺寸按角度算），于是"悬停亮的地方"就是
        //    "点得中的地方"，也正好等于 `layout.cards` 报给闸门/`cardAtScreen` 的那个矩形。
        // z 随序号单调递增（`fanTransform`），叠放顺序仍然是右压左。
        hit.position.set(local.x, local.y, local.z);
        hit.rotation.z = 0;
        const cos = Math.abs(Math.cos(local.angle));
        const sin = Math.abs(Math.sin(local.angle));
        hit.scale.set(
          (CARD_W * cos + CARD_H * sin) / CARD_W,
          (CARD_W * sin + CARD_H * cos) / CARD_H,
          1
        );
      }

      // 投影：**四个角**取屏幕外接矩形（Review P2-D）。
      // 原来只投"中心 + 一个未旋转的角"，牌旋转 ±15° 时宽高会偏 —— 手牌是斜着摆的，
      // 那点偏差在窄屏上正好决定"文字压不压到邻牌"。
      group.updateMatrixWorld();
      let minX = Infinity;
      let maxX = -Infinity;
      let minY = Infinity;
      let maxY = -Infinity;
      const cardHalfW = (CARD_W * scale) / 2;
      const cardHalfH = (CARD_H * scale) / 2;
      for (const [sx, sy] of CORNERS) {
        scratch.offset.set(sx * cardHalfW, sy * cardHalfH, 0);
        scratch.corner.copy(scratch.offset).applyMatrix4(group.matrixWorld).project(camera);
        const px = (scratch.corner.x * 0.5 + 0.5) * size.width + originX;
        const py = (-scratch.corner.y * 0.5 + 0.5) * size.height + originY;
        if (px < minX) minX = px;
        if (px > maxX) maxX = px;
        if (py < minY) minY = py;
        if (py > maxY) maxY = py;
        scratch.screen.push(px, py);
      }
      // 牌面**看起来**有多宽：上、下两条边投影长度的均值。旋转时它比外接矩形窄，
      // 文字应该落在这个宽度里（外接矩形是"占位"，牌面才是"能写字的地方"）。
      const faceW =
        (Math.hypot(scratch.screen[2] - scratch.screen[0], scratch.screen[3] - scratch.screen[1]) +
          Math.hypot(scratch.screen[6] - scratch.screen[4], scratch.screen[7] - scratch.screen[5])) /
        2;
      scratch.screen.length = 0;
      cards.push({
        slot: index,
        x: (minX + maxX) / 2,
        y: (minY + maxY) / 2,
        w: maxX - minX,
        h: maxY - minY,
        faceW,
        visibleW: maxX - minX,
        hitX: (minX + maxX) / 2,
        hitY: (minY + maxY) / 2,
        lifted,
      });
    });
    // 露出来的宽度 = min(牌宽, 与右邻中心的间距)；最右那张没有右邻 ⇒ 整张都露着。
    // 命中点往**左**挪半个被压住的量：露出的是左边那条。
    for (let index = 0; index < cards.length; index += 1) {
      const card = cards[index];
      const neighbour = cards[index + 1];
      const stride = neighbour ? Math.abs(neighbour.x - card.x) : card.w;
      // 抬起的牌在最前面，整张都露着 ⇒ 文字用整张牌宽（否则规则会被压成很窄的一列）。
      card.visibleW = (card.lifted || card.slot === hoverCardSlot) ? card.w : Math.min(card.w, Math.max(stride, 1));
      card.hitX = card.x - (card.w - card.visibleW) / 2;
      card.hitY = card.y;
    }
    layout.cards = cards;
    // ── 敌人：投影中心 + 半径 ────────────────────────────────────────────────
    const enemies: EnemyScreen[] = [];
    scene.enemies.forEach((enemy, index) => {
      const group = enemyRefs.current[index];
      if (!group) return;
      group.getWorldPosition(scratch.world);
      scratch.projected.copy(scratch.world).project(camera);
      const cx = (scratch.projected.x * 0.5 + 0.5) * size.width + originX;
      const cy = (-scratch.projected.y * 0.5 + 0.5) * size.height + originY;
      scratch.offset.set(0.44 * (formation.enemies[index]?.scale ?? 1), 0, 0);
      scratch.corner.copy(scratch.world).add(scratch.offset).project(camera);
      const rx = (scratch.corner.x * 0.5 + 0.5) * size.width + originX;
      enemies.push({ slot: enemy.slot, x: cx, y: cy, r: Math.abs(rx - cx) });
    });
    layout.enemies = enemies;

    // 英雄也投一次（Beat 飘字落在"被作用的人头上"，英雄那侧同样要是真值）。
    if (heroRef.current) {
      heroRef.current.getWorldPosition(scratch.world);
      scratch.projected.copy(scratch.world).project(camera);
      layout.hero = {
        x: (scratch.projected.x * 0.5 + 0.5) * size.width + originX,
        y: (-scratch.projected.y * 0.5 + 0.5) * size.height + originY,
      };
    }
    layout.regions = view.regions;
    layout.width = size.width;
    layout.height = size.height;
    // 画布原点（视口坐标）。消费方要把"视口坐标 ↔ 画布局部坐标"互转时用它，
    // 不要假设画布在 (0,0)。
    layout.originX = originX;
    layout.originY = originY;
    // [P1-UX] 只在 "目标合法且真的被指向" 时画瞄准线，避免误导玩家。
    const aimTarget = formation.enemies.find((p) => p.slot === hoverSlot);
    const aimCard = liftedSlot >= 0 ? cardRefs.current[liftedSlot] : null;
    const aimActive = phase === "targeting" && legalTargets.includes(hoverSlot) && !!aimTarget && !!aimCard;
    aimLine.visible = aimActive;
    if (aimActive && aimTarget && aimCard) {
      const pos = aimLine.geometry.getAttribute("position") as THREE.BufferAttribute;
      pos.setXYZ(0, aimCard.position.x, aimCard.position.y, 1.7);
      pos.setXYZ(1, aimTarget.x, aimTarget.y, 0.52);
      pos.needsUpdate = true;
    }
    layout.frames += 1;
  });

  return (
    <>
      <color attach="background" args={["#0b0f14"]} />
      {/* [P1-UX] 瞄准连线共享整个场景的坐标系，目标被遮挡也不会错误发动作。 */}
      <primitive object={aimLine} />
      <ambientLight intensity={0.55} />
      <directionalLight position={[3, 6, 4]} intensity={1.15} />
      <directionalLight position={[-4, 3, -2]} intensity={0.35} color="#7fb0ff" />

      {/* 地台（位置每帧写） */}
      <mesh ref={groundRef} rotation={[-Math.PI / 2, 0, 0]} position={[0, -1.5, -0.6]}>
        <circleGeometry args={[6, 48]} />
        <meshStandardMaterial color="#16202b" roughness={0.95} metalness={0.05} />
      </mesh>

      {/* 英雄：低多边形（胶囊身体 + 二十面体头 + 方块肩） */}
      <group ref={heroRef}>
        <mesh position={[0, -0.35, 0]}>
          <capsuleGeometry args={[0.34, 0.72, 4, 10]} />
          <meshStandardMaterial color="#c8543c" roughness={0.6} flatShading />
        </mesh>
        <mesh position={[0, 0.46, 0]}>
          <icosahedronGeometry args={[0.27, 0]} />
          <meshStandardMaterial color="#e8c9a0" roughness={0.7} flatShading />
        </mesh>
        <mesh position={[-0.36, 0.06, 0]} rotation={[0, 0, 0.3]}>
          <boxGeometry args={[0.2, 0.44, 0.24]} />
          <meshStandardMaterial color="#8c3a2a" roughness={0.7} flatShading />
        </mesh>
        <mesh position={[0.36, 0.06, 0]} rotation={[0, 0, -0.3]}>
          <boxGeometry args={[0.2, 0.44, 0.24]} />
          <meshStandardMaterial color="#8c3a2a" roughness={0.7} flatShading />
        </mesh>
      </group>

      {/* 敌人：两个不同形状，证明"不同敌人"在 3D 里是可见的 */}
      {scene.enemies.map((enemy, index) => {
        const dead = enemy.hp <= 0;
        // [P1-UX] "可选目标"与"已命中目标"分别提示；死亡/非法目标不显示绿色。
        const eligible = phase === "targeting" && legalTargets.includes(enemy.slot) && !dead;
        const targeted = eligible && hoverSlot === enemy.slot;
        const hovered = hoveredEnemySlot === enemy.slot;
        const illegalHover = phase === "targeting" && hovered && !eligible && !dead;
        // ⚠️ 敌人身上**不再挂** onPointerMove / onPointerUp：hover 与落点都由 `App` 的
        // window 监听经 `hitTest`（屏幕命中）统一算。这里再挂一份就是"同一个事实两个来源"
        // —— 两者几何不同（真 mesh vs 半径+14px），边缘会出现"绿环亮着但没有 hover 高亮"。
        return (
          <group
            key={`${enemy.id}-${enemy.slot}`}
            ref={(node) => {
              enemyRefs.current[index] = node;
            }}
          >
            {/*
              敌人外观来自**素材注册表**（`assets/registry.ts` → 清单 → 16 种几何原型）。
              ⚠️ 以前这里按 `index % 2` 挑球/十二面体 —— 那只证明"两个敌人长得不一样"，
              而真正的需求是"每个敌人都有**它自己**的样子"。现在加敌人只改清单。
              死亡时压暗而不是换几何：形状是身份，不该因为倒下而变。
            */}
            <EnemyFigure
              look={enemyLook(enemy.defId)}
              opacity={dead ? 0.35 : 1}
              yaw={index % 2 === 0 ? 0.18 : -0.22}
            />
            {/* [P1-UX] 用面向相机的轮廓环替代水平地面环：竖屏/固定镜头也明显可见。
                青色=可选，绿色=当前有效目标；这只是 UI 提示，动作合法性仍由 options 决定。 */}
            {(eligible || illegalHover) && (
              <mesh position={[0, 0, 0.40]} raycast={() => null}>
                <ringGeometry args={[0.49, 0.55, 36]} />
                <meshBasicMaterial
                  color={illegalHover ? "#ff917b" : targeted ? "#86ffba" : "#7cc9ff"}
                  transparent opacity={illegalHover || targeted ? 0.96 : 0.55}
                  side={THREE.DoubleSide} depthTest={false} depthWrite={false}
                />
              </mesh>
            )}
          </group>
        );
      })}

      {/* 手牌：牌身 + 边框。**文字不在这里**（见 `TextOverlay`）。 */}
      {scene.hand.map((card, index) => (
        <group
          key={`${card.id}-${index}`}
          ref={(node) => {
            cardRefs.current[index] = node;
          }}
          position={[0, -8, 0]}
        >
          {/* ⚠️ 视觉网格**完全不参与射线**。第一版让牌身自己接收 `onPointerDown`，结果是：
              被拖起的牌挡住敌人（目标永远命不中），而且**回弹动画途中**的牌会挡住下一次点击
              —— 闸门读到的是"按第 3 张却打出了第 2 张"。视觉是装饰，命中要有静止的目标。 */}
          {/* 手牌是 **UI**：depthTest=false + renderOrder 让牌永远画在世界之上。
              否则地台（水平面，一直延伸到相机前）会挡住牌的下半截 —— 截图里"牌只剩一条"。 */}
          <mesh
            raycast={() => null}
            renderOrder={index === liftedSlot ? 30 : index === hoverCardSlot ? 25 : 10 + index}
          >
            <boxGeometry args={[CARD_W, CARD_H, 0.03]} />
            {/* ⚠️ 卡面必须**亮过背景**：第一版用了 #3a2226 这类深色，在 #0b0f14 的背景上
                整手牌只剩几根边框线（截图里几乎看不见牌）。深色主题里"牌"要靠明度差立起来。 */}
            <meshStandardMaterial
              color={card.kind === "attack" ? "#8c4a52" : card.kind === "skill" ? "#4a6f93" : "#6b5b96"}
              emissive={card.kind === "attack" ? "#2a1216" : card.kind === "skill" ? "#12202e" : "#1d1830"}
              roughness={0.62}
              metalness={0.12}
              depthTest={false}
              depthWrite={false}
            />
          </mesh>
          <CardEdge
            order={index === liftedSlot ? 31 : index === hoverCardSlot ? 26 : 11 + index}
          />
        </group>
      ))}

      {/* 命中面：每个槽位一块**静止**的不可见平面（位置每帧由 `useFrame` 写）。
          槽位越靠右 z 越大 ⇒ 叠放顺序与视觉一致（右边的牌压在上面）。 */}
      {scene.hand.map((card, index) => (
        <mesh
          key={`hit-${card.id}-${index}`}
          ref={(node) => {
            hitRefs.current[index] = node;
          }}
          onPointerDown={(event) => {
            if (event.button !== 0) return; // 右键用于查看详情，不应进入出牌状态。
            event.stopPropagation();
            // [P1-UX] 保留 pointerId + CSS 像素原点供全局监听器计算真实拖动距离。
            onCardDown(index, {
              id: event.pointerId, type: event.pointerType,
              x: event.clientX, y: event.clientY,
            });
          }}
        >
          <planeGeometry args={[CARD_W, CARD_H]} />
          <meshBasicMaterial transparent opacity={0} depthWrite={false} />
        </mesh>
      ))}
    </>
  );
}

/**
 * 牌框几何体：**全手牌共享一份**（模块级懒单例）。
 *
 * 原来每个 `CardEdge` 实例各建一份 `EdgesGeometry`，注释却写着"只创建一次" —— 那是
 * "每次挂载一次"，十张牌就是十份（Review P2-E）。这里提成单例：进程内一份，不释放
 * （与共享材质的惯例一致；正式实现若要做多局/多 Canvas，应改由上下文注入并在卸载时 dispose）。
 */
let sharedCardEdge: THREE.EdgesGeometry | null = null;
function cardEdgeGeometry(): THREE.EdgesGeometry {
  if (!sharedCardEdge) {
    sharedCardEdge = new THREE.EdgesGeometry(new THREE.BoxGeometry(CARD_W, CARD_H, 0.03));
  }
  return sharedCardEdge;
}

function CardEdge({ order }: { order: number }) {
  return (
    <lineSegments geometry={cardEdgeGeometry()} raycast={() => null} renderOrder={order}>
      <lineBasicMaterial color="#c8dcf0" depthTest={false} depthWrite={false} />
    </lineSegments>
  );
}
