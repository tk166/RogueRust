// 3D Enemy Renderer: renders the authored cel-shaded GLB actor for all 61 real enemies
// (cached via `GlbActor` + `nprShader`), falling back gracefully to procedural archetype
// geometry for abstract archetype previews (`assets.html` archetypes tab) or while loading.

import { useMemo } from "react";
import * as THREE from "three";
import type { EnemyLook } from "../assets/registry";
import type { Shape } from "../assets/geometry";
import { enemyGlbUrl } from "../assets/artUrls";
import { GlbActor } from "./GlbActor";

/** 单位几何体（模块级共享；`size` 用 `scale` 表达）。 */
const UNIT: Record<Shape, () => THREE.BufferGeometry> = {
  sphere: () => new THREE.SphereGeometry(0.5, 18, 14),
  box: () => new THREE.BoxGeometry(1, 1, 1),
  cone: () => new THREE.ConeGeometry(0.5, 1, 14),
  cylinder: () => new THREE.CylinderGeometry(0.5, 0.5, 1, 14),
  torus: () => new THREE.TorusGeometry(0.5, 0.12, 8, 24),
  octahedron: () => new THREE.OctahedronGeometry(0.5),
  capsule: () => new THREE.CapsuleGeometry(0.5, 1, 6, 12),
};

const shared = new Map<Shape, THREE.BufferGeometry>();
function geometryFor(shape: Shape): THREE.BufferGeometry {
  let geometry = shared.get(shape);
  if (!geometry) {
    geometry = UNIT[shape]();
    shared.set(shape, geometry);
  }
  return geometry;
}

export interface EnemyFigureProps {
  readonly look: EnemyLook;
  /** 整体位置（世界坐标）。 */
  readonly position?: readonly [number, number, number];
  /** 整体朝向（弧度，绕 Y 轴）。 */
  readonly yaw?: number;
  /** 不参与射线（敌人命中仍由 `hitTest` 的圆形负责，网格不接事件）。 */
  readonly opacity?: number;
  /** 是否已被击败（触发死亡动画并压暗）。 */
  readonly dead?: boolean;
  /** 可选：受击/攻击等一次性战斗动画触发信号。 */
  readonly clipTrigger?: { readonly clip: string; readonly seq: number } | null;
  /** 强制使用程序化几何原型（素材库“原型”页用）。 */
  readonly forceProcedural?: boolean;
}

function ProceduralEnemy({ look, opacity }: { look: EnemyLook; opacity: number }) {
  const parts = look.figure.parts;
  const scale = look.scale * (look.boss ? 1.08 : 1);
  const materials = useMemo(() => {
    const make = (color: string) =>
      new THREE.MeshStandardMaterial({
        color,
        roughness: 0.72,
        metalness: 0.06,
        transparent: opacity < 1,
        opacity,
      });
    return {
      body: make(look.palette.body),
      accent: make(look.palette.accent),
      eye: new THREE.MeshBasicMaterial({ color: look.palette.eye }),
    };
  }, [look.palette.body, look.palette.accent, look.palette.eye, opacity]);

  return (
    <group scale={scale}>
      {parts.map((part, index) => (
        <mesh
          key={index}
          geometry={geometryFor(part.shape)}
          material={materials[part.role]}
          position={part.position as unknown as THREE.Vector3Tuple}
          rotation={(part.rotation ?? [0, 0, 0]) as unknown as THREE.Vector3Tuple}
          scale={part.size as unknown as THREE.Vector3Tuple}
          raycast={() => {}}
          castShadow={false}
          receiveShadow={false}
        />
      ))}
    </group>
  );
}

/**
 * 一个敌人 = 一个 group。
 * 真实敌人（清单 61 只）直接渲染预制三渲二 GLB 模型与骨骼动画；
 * 抽象原型预览（或加载瞬间）无缝回退到程序化几何体。
 *
 * ⚠️ 网格**不挂任何事件**（`raycast` 被清空）：命中判定统一走 `input/hitTest` 的屏幕圆形。
 */
export function EnemyFigure({
  look,
  position = [0, 0, 0],
  yaw = 0,
  opacity = 1,
  dead = false,
  clipTrigger = null,
  forceProcedural = false,
}: EnemyFigureProps) {
  const glbUrl = forceProcedural ? null : enemyGlbUrl(look.id);
  const procedural = <ProceduralEnemy look={look} opacity={opacity} />;

  return (
    <group position={position as unknown as THREE.Vector3Tuple} rotation={[0, yaw, 0]}>
      {glbUrl ? (
        <GlbActor
          url={glbUrl}
          scale={1.18}
          yOffset={-0.54}
          opacity={opacity}
          dead={dead}
          clipTrigger={clipTrigger}
          outlinePx={look.boss ? 2.8 : 2.5}
          fallback={procedural}
        />
      ) : (
        procedural
      )}
      {/* Boss 专属圣坛光环 */}
      {look.boss && (
        <mesh rotation={[1.57, 0, 0]} position={[0, -0.52, 0]} raycast={() => {}}>
          <torusGeometry args={[0.66, 0.028, 8, 36]} />
          <meshBasicMaterial color={look.palette.accent} transparent opacity={0.62} toneMapped={false} />
        </mesh>
      )}
    </group>
  );
}
