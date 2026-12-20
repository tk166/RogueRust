// 3D 战斗舞台：预制艺术渐变画布背景 + 竞技场地台 + 三渲二鲸鱼娘主角 + 61 敌人 GLB + 3D 手牌扇形。
//
// ## 两条核心纪律（与 P1-P8 完全保持一致）
//
// 1. **网格位置每帧由 `useFrame` 写，屏幕投影也读同一份。** 命中判定走 `layout` 的唯一真值。
// 2. **版面由 `computeCombatLayout` + `computeCombatFormation` 统一决定**，横屏/竖屏都自适应。

import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef } from "react";
import * as THREE from "three";
import type { CombatView } from "../view/combatView";
import { layout, type CardScreen, type EnemyScreen } from "./layout";
import { computeCombatFormation } from "./formation";
import { EnemyFigure } from "./EnemyFigure";
import { GlbActor } from "./GlbActor";
import { enemyLook } from "../assets/registry";
import { HERO_GLB_URL } from "../assets/artUrls";
import {
  inferCombatKindFromEnemies,
  resolveCombatBackdrop,
  type BackdropTheme,
  type CombatKind,
} from "./backdrops";
import {
  CARD_H,
  CARD_W,
  FAN_Z,
  LIFT_Z,
  computeCombatLayout,
  type CombatLayout,
} from "./combatLayout";
import type { Phase } from "../input/pointerMachine";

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
    z: FAN_Z + index * 0.008,
    angle: -t * 0.26,
    t,
  };
}

export interface ClipTrigger {
  readonly clip: string;
  readonly seq: number;
}

export interface StageProps {
  /** 渲染层只认识 `CombatView`：Mock 与真 wasm 都由生产者适配成这个形状。 */
  scene: CombatView;
  /** 抬起的牌（拖拽/选中中）；其余牌回落到手牌位置。 */
  liftedSlot: number;
  hoverSlot: number;
  hoverCardSlot: number;
  hoveredEnemySlot: number;
  phase: Phase;
  followPointer: boolean;
  legalTargets: readonly number[];
  onCardDown: (slot: number, pointer: { id: number; type: string; x: number; y: number }) => void;
  /** 当前幕数（1 / 2 / 3），决定战斗画布色调。 */
  act?: number;
  /** 战斗类型（普通 / 精英 / Boss）；未传时自动按敌人身份推断。 */
  combatKind?: CombatKind;
  /** 主角一次性战斗动作触发器。 */
  heroAnim?: ClipTrigger | null;
  /** 各槽位敌人一次性战斗动作触发器。 */
  enemyAnims?: Record<number, ClipTrigger>;
}

/** 预制艺术渐变天空画布（零外部贴图，toneMapped=false，带柔和地平线光晕与远景尖塔剪影）。 */
function CanvasBackdrop({ theme, isBoss, isElite }: { theme: BackdropTheme; isBoss: boolean; isElite: boolean }) {
  const material = useMemo(
    () =>
      new THREE.ShaderMaterial({
        toneMapped: false,
        depthWrite: false,
        depthTest: false,
        uniforms: {
          uTop: { value: new THREE.Color(theme.skyTop) },
          uMid: { value: new THREE.Color(theme.skyMid) },
          uHorizon: { value: new THREE.Color(theme.skyHorizon) },
          uGlow: { value: new THREE.Color(theme.glowColor) },
          uSilhouette: { value: new THREE.Color(theme.silhouetteColor) },
          uBoss: { value: isBoss ? 1.0 : 0.0 },
          uElite: { value: isElite ? 1.0 : 0.0 },
        },
        vertexShader: `
          varying vec2 vUv;
          void main() {
            vUv = uv;
            gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
          }
        `,
        fragmentShader: `
          uniform vec3 uTop;
          uniform vec3 uMid;
          uniform vec3 uHorizon;
          uniform vec3 uGlow;
          uniform vec3 uSilhouette;
          uniform float uBoss;
          uniform float uElite;
          varying vec2 vUv;

          void main() {
            float y = vUv.y;
            // 三段柔和画布渐变：天顶 -> 中景 -> 地平线
            vec3 sky = mix(uHorizon, uMid, smoothstep(0.18, 0.56, y));
            sky = mix(sky, uTop, smoothstep(0.56, 0.98, y));

            // 舞台后方的设计感柔和光晕（Boss 略偏中高光环，精英偏斜侧暖光，普通战柔和云雾）
            vec2 glowCenter = vec2(mix(0.52, 0.50, uBoss), mix(0.46, 0.54, uBoss));
            vec2 d = (vUv - glowCenter) * vec2(1.15, 1.55);
            float radial = exp(-dot(d, d) * mix(3.4, 2.4, max(uBoss, uElite)));
            sky = mix(sky, uGlow, radial * mix(0.32, 0.44, max(uBoss, uElite)));

            // 精致的几何远景高塔/拱门剪影层（低对比、不抢角色主体）
            float x = vUv.x;
            float arch = 0.25
              + 0.055 * sin(x * 9.42 + 0.4)
              + 0.032 * cos(x * 18.84 - 0.8)
              + 0.040 * exp(-pow((x - 0.16) / 0.055, 2.0))
              + 0.055 * exp(-pow((x - 0.84) / 0.065, 2.0))
              + 0.045 * uBoss * exp(-pow((x - 0.50) / 0.09, 2.0));
            float hillMask = 1.0 - smoothstep(arch - 0.006, arch + 0.008, y);
            sky = mix(sky, uSilhouette, hillMask * 0.58);

            // 极轻微的舞台暗角，增强画面聚焦感与卡牌可读性
            vec2 vig = (vUv - 0.5) * 1.45;
            float vignette = 1.0 - dot(vig, vig) * 0.16;
            sky *= clamp(vignette, 0.78, 1.04);

            gl_FragColor = vec4(sky, 1.0);
            #include <colorspace_fragment>
          }
        `,
      }),
    [theme, isBoss, isElite]
  );

  useEffect(() => () => material.dispose(), [material]);

  return (
    <mesh position={[0, 0.4, -18]} material={material} raycast={() => null} renderOrder={-10}>
      <planeGeometry args={[52, 32]} />
    </mesh>
  );
}

/** 风格化圆形竞技场地台（渐变石盘 + 发光装饰光环）。 */
function ArenaFloor({ theme, isBoss }: { theme: BackdropTheme; isBoss: boolean }) {
  const floorMat = useMemo(
    () =>
      new THREE.ShaderMaterial({
        toneMapped: false,
        uniforms: {
          uCenter: { value: new THREE.Color(theme.floorCenter) },
          uEdge: { value: new THREE.Color(theme.floorEdge) },
          uRing: { value: new THREE.Color(theme.ringColor) },
          uInner: { value: new THREE.Color(theme.ringInnerColor) },
          uBoss: { value: isBoss ? 1.0 : 0.0 },
        },
        vertexShader: `
          varying vec2 vUv;
          void main() {
            vUv = uv;
            gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
          }
        `,
        fragmentShader: `
          uniform vec3 uCenter;
          uniform vec3 uEdge;
          uniform vec3 uRing;
          uniform vec3 uInner;
          uniform float uBoss;
          varying vec2 vUv;
          void main() {
            float r = length(vUv - 0.5) * 2.0;
            vec3 col = mix(uCenter, uEdge, smoothstep(0.15, 0.96, r));
            // 外圈柔和描边环
            float outerBand = smoothstep(0.92, 0.955, r) * (1.0 - smoothstep(0.975, 1.0, r));
            // 内圈精致辅助圆环（Boss 战更清晰）
            float innerBand = smoothstep(0.62, 0.64, r) * (1.0 - smoothstep(0.655, 0.675, r));
            col = mix(col, uInner, innerBand * mix(0.28, 0.55, uBoss));
            col = mix(col, uRing, outerBand * 0.72);
            gl_FragColor = vec4(col, 1.0);
            #include <colorspace_fragment>
          }
        `,
      }),
    [theme, isBoss]
  );

  useEffect(() => () => floorMat.dispose(), [floorMat]);

  return (
    <mesh rotation={[-Math.PI / 2, 0, 0]} material={floorMat} raycast={() => null}>
      <circleGeometry args={[5.8, 64]} />
    </mesh>
  );
}

/** 角色脚底柔和接触投影（让三渲二角色稳稳“站”在彩色舞台上）。 */
function ActorShadow({ radius = 0.48 }: { radius?: number }) {
  const mat = useMemo(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 64;
    canvas.height = 64;
    const ctx = canvas.getContext("2d");
    if (ctx) {
      const g = ctx.createRadialGradient(32, 32, 4, 32, 32, 30);
      g.addColorStop(0, "rgba(12, 18, 30, 0.45)");
      g.addColorStop(0.65, "rgba(12, 18, 30, 0.18)");
      g.addColorStop(1, "rgba(12, 18, 30, 0.0)");
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, 64, 64);
    }
    const tex = new THREE.CanvasTexture(canvas);
    return new THREE.MeshBasicMaterial({
      map: tex,
      transparent: true,
      depthWrite: false,
      toneMapped: false,
    });
  }, []);

  useEffect(() => () => {
    mat.map?.dispose();
    mat.dispose();
  }, [mat]);

  return (
    <mesh rotation={[-Math.PI / 2, 0, 0]} position={[0, -0.54, 0]} material={mat} raycast={() => null}>
      <planeGeometry args={[radius * 2, radius * 2]} />
    </mesh>
  );
}

/** 柔和低饱和粉彩牌面色板（与 2D 透明矢量卡面插画配色协调，并与全站卡片背景统一）。 */
function cardBackingPalette(kind: string): { face: string; emissive: string; edge: string } {
  switch (kind) {
    case "attack":
      return { face: "#865a62", emissive: "#342126", edge: "#dfc2c7" };
    case "skill":
      return { face: "#53728c", emissive: "#1f2d3b", edge: "#bdd5e8" };
    case "power":
      return { face: "#70628a", emissive: "#292336", edge: "#d1c7e6" };
    default:
      return { face: "#5a6270", emissive: "#21252d", edge: "#c0c8d6" };
  }
}

export function Stage({
  scene,
  liftedSlot,
  hoverSlot,
  hoverCardSlot,
  hoveredEnemySlot,
  phase,
  followPointer,
  legalTargets,
  onCardDown,
  act = 1,
  combatKind,
  heroAnim = null,
  enemyAnims,
}: StageProps) {
  const { camera, size, pointer, gl } = useThree();
  const still = typeof window !== "undefined" && window.location.search.includes("still");
  const heroRef = useRef<THREE.Group>(null);
  const groundRef = useRef<THREE.Group>(null);
  const enemyRefs = useRef<(THREE.Group | null)[]>([]);
  const cardRefs = useRef<(THREE.Group | null)[]>([]);
  const hitRefs = useRef<(THREE.Mesh | null)[]>([]);

  const resolvedKind: CombatKind = useMemo(
    () => combatKind ?? inferCombatKindFromEnemies(scene.enemies.map((e) => e.defId)),
    [combatKind, scene.enemies]
  );
  const theme = useMemo(() => resolveCombatBackdrop(act, resolvedKind), [act, resolvedKind]);

  const scratch = useMemo(
    () => ({
      world: new THREE.Vector3(),
      projected: new THREE.Vector3(),
      corner: new THREE.Vector3(),
      pointerWorld: new THREE.Vector3(),
      cameraDir: new THREE.Vector3(),
      offset: new THREE.Vector3(),
      screen: [] as number[],
    }),
    []
  );

  const aimLine = useMemo(() => {
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(new Float32Array(6), 3));
    const material = new THREE.LineBasicMaterial({
      color: "#8dffcb",
      transparent: true,
      opacity: 0.92,
      depthTest: false,
      depthWrite: false,
    });
    const beam = new THREE.Line(geometry, material);
    beam.renderOrder = 19;
    beam.frustumCulled = false;
    beam.visible = false;
    beam.raycast = () => {};
    return beam;
  }, []);
  useEffect(
    () => () => {
      aimLine.geometry.dispose();
      (aimLine.material as THREE.Material).dispose();
    },
    [aimLine]
  );

  useFrame(({ clock }, delta) => {
    const t = still ? 0 : clock.getElapsedTime();
    const canvasRect = gl.domElement.getBoundingClientRect();
    const originX = canvasRect.left;
    const originY = canvasRect.top;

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

    const formation = computeCombatFormation(
      scene.enemies.map((enemy) => enemy.slot),
      { width: size.width, height: size.height, halfW, halfH }
    );
    // 地台贴在主角脚底平面（formation.hero.y - 0.56）
    const groundY = formation.hero.y - 0.57;
    if (groundRef.current) groundRef.current.position.y = groundY;
    if (heroRef.current) {
      heroRef.current.position.set(formation.hero.x, formation.hero.y, formation.hero.z);
    }
    for (const [index, group] of enemyRefs.current.entries()) {
      const place = formation.enemies[index];
      if (!group || !place) continue;
      group.position.set(place.x, place.y + 0.012 * Math.sin(t * 1.4 + index * 1.7), place.z);
      group.scale.setScalar(place.scale);
    }

    scratch.projected.set(pointer.x, pointer.y, 0.5).unproject(camera);
    scratch.cameraDir.copy(scratch.projected).sub(camera.position).normalize();
    const liftDistance = (LIFT_Z - camera.position.z) / scratch.cameraDir.z;
    scratch.pointerWorld.copy(camera.position).addScaledVector(scratch.cameraDir, liftDistance);

    const cards: CardScreen[] = [];
    scene.hand.forEach((_, index) => {
      const group = cardRefs.current[index];
      if (!group) return;
      const local = fanTransform(index, scene.hand.length, view);
      const lifted = index === liftedSlot;
      const hovered = index === hoverCardSlot && phase === "idle";
      const previewX = formation.portrait ? -halfW * 0.16 : -halfW * 0.22;
      const previewY = -halfH * 0.28;
      const targetX = lifted ? (followPointer ? scratch.pointerWorld.x : previewX) : local.x;
      const targetY = lifted
        ? followPointer
          ? scratch.pointerWorld.y - 0.1
          : previewY
        : local.y + (hovered ? 0.11 : 0);
      const targetZ = lifted ? LIFT_Z : local.z;
      const targetAngle = lifted ? 0 : local.angle;
      const targetScale = lifted ? 1.32 : hovered ? 1.11 : 1;
      const k =
        still || group.position.y < -5
          ? 1
          : 1 - Math.exp(-(lifted ? 22 : hovered ? 16 : 13) * Math.min(delta, 0.1));
      group.position.x += (targetX - group.position.x) * k;
      group.position.y += (targetY - group.position.y) * k;
      group.position.z += (targetZ - group.position.z) * k;
      group.rotation.z += (targetAngle - group.rotation.z) * k;
      const scale = group.scale.x + (targetScale - group.scale.x) * k;
      group.scale.setScalar(scale);

      const hit = hitRefs.current[index];
      if (hit) {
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
      const faceW =
        (Math.hypot(scratch.screen[2] - scratch.screen[0], scratch.screen[3] - scratch.screen[1]) +
          Math.hypot(scratch.screen[6] - scratch.screen[4], scratch.screen[7] - scratch.screen[5])) /
        2;
      const faceH =
        (Math.hypot(scratch.screen[6] - scratch.screen[0], scratch.screen[7] - scratch.screen[1]) +
          Math.hypot(scratch.screen[4] - scratch.screen[2], scratch.screen[5] - scratch.screen[3])) /
        2;
      scratch.screen.length = 0;
      cards.push({
        slot: index,
        x: (minX + maxX) / 2,
        y: (minY + maxY) / 2,
        w: maxX - minX,
        h: maxY - minY,
        faceW,
        faceH,
        angle: group.rotation.z,
        visibleW: maxX - minX,
        hitX: (minX + maxX) / 2,
        hitY: (minY + maxY) / 2,
        lifted,
      });
    });
    for (let index = 0; index < cards.length; index += 1) {
      const card = cards[index];
      const neighbour = cards[index + 1];
      const stride = neighbour ? Math.abs(neighbour.x - card.x) : card.w;
      card.visibleW =
        card.lifted || card.slot === hoverCardSlot
          ? card.w
          : Math.min(card.w, Math.max(stride, 1));
      card.hitX = card.x - (card.w - card.visibleW) / 2;
      card.hitY = card.y;
    }
    layout.cards = cards;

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
    layout.originX = originX;
    layout.originY = originY;

    const aimTarget = formation.enemies.find((p) => p.slot === hoverSlot);
    const aimCard = liftedSlot >= 0 ? cardRefs.current[liftedSlot] : null;
    const aimActive =
      phase === "targeting" && legalTargets.includes(hoverSlot) && !!aimTarget && !!aimCard;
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
      <color attach="background" args={[theme.skyTop]} />
      <CanvasBackdrop theme={theme} isBoss={resolvedKind === "boss"} isElite={resolvedKind === "elite"} />
      <primitive object={aimLine} />
      <ambientLight intensity={0.85} color="#eef4ff" />
      <directionalLight position={[3, 6, 4]} intensity={1.05} color="#fffbf2" />
      <directionalLight position={[-4, 3, -2]} intensity={0.45} color={theme.ringColor} />

      {/* 风格化圆形竞技场地台 */}
      <group ref={groundRef} position={[0, -1.2, -0.6]}>
        <ArenaFloor theme={theme} isBoss={resolvedKind === "boss"} />
      </group>

      {/* 主角：大肥鱼女仆（Ironclad 双手持铁勺三渲二 GLB） */}
      <group ref={heroRef}>
        <ActorShadow radius={0.54} />
        <GlbActor
          url={HERO_GLB_URL}
          scale={1.38}
          yaw={0.18}
          yOffset={-0.55}
          outlinePx={2.8}
          dead={scene.hero.hp <= 0 && scene.result === "defeat"}
          clipTrigger={heroAnim}
          fallback={
            <mesh position={[0, -0.1, 0]} raycast={() => null}>
              <capsuleGeometry args={[0.28, 0.52, 4, 10]} />
              <meshStandardMaterial color="#6aa8df" roughness={0.6} />
            </mesh>
          }
        />
      </group>

      {/* 敌人：全量 61 种三渲二 GLB 角色 */}
      {scene.enemies.map((enemy, index) => {
        const dead = enemy.hp <= 0;
        const eligible = phase === "targeting" && legalTargets.includes(enemy.slot) && !dead;
        const targeted = eligible && hoverSlot === enemy.slot;
        const hovered = hoveredEnemySlot === enemy.slot;
        const illegalHover = phase === "targeting" && hovered && !eligible && !dead;
        return (
          <group
            key={`${enemy.id}-${enemy.slot}`}
            ref={(node) => {
              enemyRefs.current[index] = node;
            }}
          >
            <ActorShadow radius={enemyLook(enemy.defId).boss ? 0.68 : 0.44} />
            <EnemyFigure
              look={enemyLook(enemy.defId)}
              opacity={dead ? 0.42 : 1}
              dead={dead}
              yaw={-0.22 + (index % 2 === 0 ? 0.06 : -0.06)}
              clipTrigger={enemyAnims?.[enemy.slot] ?? null}
            />
            {(eligible || illegalHover) && (
              <mesh position={[0, 0, 0.42]} raycast={() => null}>
                <ringGeometry args={[0.49, 0.55, 36]} />
                <meshBasicMaterial
                  color={illegalHover ? "#ff917b" : targeted ? "#86ffba" : "#7cc9ff"}
                  transparent
                  opacity={illegalHover || targeted ? 0.96 : 0.55}
                  side={THREE.DoubleSide}
                  depthTest={false}
                  depthWrite={false}
                  toneMapped={false}
                />
              </mesh>
            )}
          </group>
        );
      })}

      {/* 手牌：3D 牌背与高亮外框；2D 矢量卡面与文字由 TextOverlay 精确贴合在牌面上 */}
      {scene.hand.map((card, index) => {
        const pal = cardBackingPalette(card.kind);
        return (
          <group
            key={`${card.id}-${index}`}
            ref={(node) => {
              cardRefs.current[index] = node;
            }}
            position={[0, -8, 0]}
          >
            <mesh
              raycast={() => null}
              renderOrder={index === liftedSlot ? 30 : index === hoverCardSlot ? 25 : 10 + index}
            >
              <boxGeometry args={[CARD_W, CARD_H, 0.03]} />
              <meshStandardMaterial
                color={pal.face}
                emissive={pal.emissive}
                roughness={0.55}
                metalness={0.08}
                depthTest={false}
                depthWrite={false}
              />
            </mesh>
            <CardEdge
              color={pal.edge}
              order={index === liftedSlot ? 31 : index === hoverCardSlot ? 26 : 11 + index}
            />
          </group>
        );
      })}

      {/* 命中面：静止不可见拾取平面 */}
      {scene.hand.map((card, index) => (
        <mesh
          key={`hit-${card.id}-${index}`}
          ref={(node) => {
            hitRefs.current[index] = node;
          }}
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            event.stopPropagation();
            onCardDown(index, {
              id: event.pointerId,
              type: event.pointerType,
              x: event.clientX,
              y: event.clientY,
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

let sharedCardEdge: THREE.EdgesGeometry | null = null;
function cardEdgeGeometry(): THREE.EdgesGeometry {
  if (!sharedCardEdge) {
    sharedCardEdge = new THREE.EdgesGeometry(new THREE.BoxGeometry(CARD_W, CARD_H, 0.03));
  }
  return sharedCardEdge;
}

function CardEdge({ order, color }: { order: number; color: string }) {
  return (
    <lineSegments geometry={cardEdgeGeometry()} raycast={() => null} renderOrder={order}>
      <lineBasicMaterial color={color} depthTest={false} depthWrite={false} />
    </lineSegments>
  );
}
