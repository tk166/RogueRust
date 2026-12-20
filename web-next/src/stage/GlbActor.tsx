// Reusable R3F 3D Cel-Shaded GLB Actor (Hero Whale-Girl or any of the 61 Enemies).
// Uses cached GLTFLoader + SkeletonUtils.clone + 2.5-tone pastel cel shader + smooth outline
// + 24fps stepped animations (`idle`, `attack_light`, `attack_heavy`, `defend`, `cast`, `hit`, `death`).

import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useRef, useState, type ReactNode } from "react";
import * as THREE from "three";
import {
  cloneAndStylizeActor,
  loadActorGlb,
  setNprResolution,
  type StylizedActor,
} from "./nprShader";

export interface GlbActorProps {
  readonly url: string;
  /** World-space uniform scale applied to the normalized GLB (default 1.0). */
  readonly scale?: number;
  /** Y-axis rotation in radians (default 0). */
  readonly yaw?: number;
  /** Local vertical offset so feet align cleanly on the stage floor. */
  readonly yOffset?: number;
  /** Opacity (`0..1`, e.g. `0.42` when defeated). */
  readonly opacity?: number;
  /** Outline thickness in screen px (default 2.6). */
  readonly outlinePx?: number;
  /** Whether the actor is defeated (triggers `death` clip once). */
  readonly dead?: boolean;
  /** Optional one-shot animation trigger `{ clip, seq }` (e.g. `attack_light`, `hit`, `defend`). */
  readonly clipTrigger?: { readonly clip: string; readonly seq: number } | null;
  /** Optional fallback element rendered while GLB is loading or if loading fails. */
  readonly fallback?: ReactNode;
}

const STEP_24FPS = 1 / 24;

export function GlbActor({
  url,
  scale = 1,
  yaw = 0,
  yOffset = -0.56,
  opacity = 1,
  outlinePx = 2.6,
  dead = false,
  clipTrigger = null,
  fallback = null,
}: GlbActorProps) {
  const { size } = useThree();
  const still = typeof window !== "undefined" && window.location.search.includes("still");
  const [actor, setActor] = useState<StylizedActor | null>(null);
  const accumRef = useRef(0);
  const currentClipRef = useRef<string>("");
  const lastSeqRef = useRef(-1);
  const hitFlashRef = useRef(0);

  // Keep shared outline resolution synced with canvas size
  useEffect(() => {
    setNprResolution(size.width, size.height);
  }, [size.width, size.height]);

  // Load cached GLB and build an independent stylized clone
  useEffect(() => {
    let cancelled = false;
    let built: StylizedActor | null = null;
    setActor(null);
    loadActorGlb(url)
      .then((loaded) => {
        if (cancelled) return;
        built = cloneAndStylizeActor(loaded, { outlinePx, opacity });
        // Center feet cleanly at local (0, 0, 0) while preserving native authored proportions
        built.root.position.set(-loaded.bboxCenter.x, -loaded.bboxMinY, -loaded.bboxCenter.z);
        // Start idle clip immediately at frame 0 so even `?still` renders the authored idle pose!
        const idle = built.actions.idle ?? Object.values(built.actions)[0];
        if (idle) {
          idle.reset().setLoop(THREE.LoopRepeat, Infinity).play();
          built.mixer.update(0);
          currentClipRef.current = "idle";
        }
        setActor(built);
      })
      .catch(() => {
        if (!cancelled) setActor(null);
      });
    return () => {
      cancelled = true;
      if (built) built.dispose();
    };
  }, [url, outlinePx]);

  // Update material opacity smoothly without rebuilding the actor
  useEffect(() => {
    if (!actor) return;
    const isTrans = opacity < 0.99;
    for (const m of actor.toonMaterials) {
      m.transparent = isTrans;
      m.uniforms.uOpacity.value = opacity;
    }
    for (const m of actor.outlineMaterials) {
      m.transparent = isTrans;
      m.depthWrite = !isTrans;
      m.uniforms.uOpacity.value = opacity;
    }
  }, [actor, opacity]);

  // Play `death` once when defeated, or return to `idle` if revived/reset
  useEffect(() => {
    if (!actor) return;
    if (dead && currentClipRef.current !== "death") {
      const death = actor.actions.death;
      if (death) {
        for (const a of Object.values(actor.actions)) a.stop();
        death.reset().setLoop(THREE.LoopOnce, 1);
        death.clampWhenFinished = true;
        death.play();
        currentClipRef.current = "death";
        if (still) actor.mixer.update(0.8);
      }
    } else if (!dead && currentClipRef.current === "death") {
      const idle = actor.actions.idle;
      if (idle) {
        for (const a of Object.values(actor.actions)) a.stop();
        idle.reset().setLoop(THREE.LoopRepeat, Infinity).play();
        currentClipRef.current = "idle";
      }
    }
  }, [actor, dead, still]);

  // Trigger one-shot combat animation clip (`attack_light`, `attack_heavy`, `defend`, `cast`, `hit`)
  useEffect(() => {
    if (!actor || !clipTrigger || dead || still) return;
    if (clipTrigger.seq === lastSeqRef.current) return;
    lastSeqRef.current = clipTrigger.seq;
    const key = clipTrigger.clip.toLowerCase();
    const act = actor.actions[key];
    if (!act) return;
    if (key === "hit") hitFlashRef.current = 1.0;

    const prev = actor.actions[currentClipRef.current];
    act.reset().setLoop(THREE.LoopOnce, 1);
    act.clampWhenFinished = true;
    if (prev && prev !== act) {
      prev.fadeOut(0.08);
      act.fadeIn(0.06).play();
    } else {
      act.play();
    }
    currentClipRef.current = key;

    const onFinished = (ev: { action: THREE.AnimationAction }) => {
      if (ev.action !== act) return;
      actor.mixer.removeEventListener("finished", onFinished as never);
      const idle = actor.actions.idle;
      if (idle && !dead) {
        act.fadeOut(0.12);
        idle.reset().setLoop(THREE.LoopRepeat, Infinity).fadeIn(0.12).play();
        currentClipRef.current = "idle";
      }
    };
    actor.mixer.addEventListener("finished", onFinished as never);
    return () => {
      actor.mixer.removeEventListener("finished", onFinished as never);
    };
  }, [actor, clipTrigger, dead, still]);

  // 24fps comic stepped animation tick + hit flash decay
  useFrame((_, delta) => {
    if (!actor) return;
    if (!still) {
      accumRef.current += Math.min(delta, 0.1);
      if (accumRef.current >= STEP_24FPS) {
        const steps = Math.floor(accumRef.current / STEP_24FPS);
        actor.mixer.update(steps * STEP_24FPS);
        accumRef.current -= steps * STEP_24FPS;
      }
    }
    if (hitFlashRef.current > 0) {
      hitFlashRef.current = Math.max(0, hitFlashRef.current - delta * 5.0);
      for (const m of actor.toonMaterials) {
        m.uniforms.uHitFlash.value = hitFlashRef.current;
      }
    }
  });

  if (!actor) return <>{fallback}</>;

  return (
    <group position={[0, yOffset, 0]} rotation={[0, yaw, 0]} scale={scale}>
      <primitive object={actor.root} />
    </group>
  );
}
