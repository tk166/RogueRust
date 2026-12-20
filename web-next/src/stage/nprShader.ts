// Production Genshin × Blue Archive 2.5-tone Pastel Cel Shader + Welded Smooth-Normal Outline
// + Cached GLB Loader & SkeletonUtils Cloner for RogueRust 3D actors (`hero_whale_girl` + 61 enemies).

import * as THREE from "three";
import { GLTFLoader, type GLTF } from "three/examples/jsm/loaders/GLTFLoader.js";
import * as SkeletonUtils from "three/examples/jsm/utils/SkeletonUtils.js";

export interface LoadedGlb {
  readonly scene: THREE.Group;
  readonly animations: readonly THREE.AnimationClip[];
  readonly bboxSize: THREE.Vector3;
  readonly bboxCenter: THREE.Vector3;
  readonly bboxMinY: number;
}

export interface StylizedActor {
  readonly root: THREE.Group;
  readonly mixer: THREE.AnimationMixer;
  readonly actions: Record<string, THREE.AnimationAction>;
  readonly toonMaterials: THREE.ShaderMaterial[];
  readonly outlineMaterials: THREE.ShaderMaterial[];
  dispose: () => void;
}

const sharedResolution = new THREE.Vector2(1280, 800);
const keyLightDir = new THREE.Vector3(0.58, 0.44, 0.68).normalize();

export function setNprResolution(width: number, height: number): void {
  sharedResolution.set(Math.max(1, width), Math.max(1, height));
}

// ── Shared 256×4 Multi-Row Shadow Ramp LUT (Skin / Pastel Hair-Slime / White-Silver / Deep Navy) ──
let cachedRamp: THREE.DataTexture | null = null;
function getShadowRampTexture(): THREE.DataTexture {
  if (cachedRamp) return cachedRamp;
  const W = 256;
  const H = 4;
  const data = new Uint8Array(W * H * 4);
  const lerp3 = (a: readonly number[], b: readonly number[], t: number) => [
    a[0] + (b[0] - a[0]) * t,
    a[1] + (b[1] - a[1]) * t,
    a[2] + (b[2] - a[2]) * t,
  ];
  const sstep = (e0: number, e1: number, x: number) => {
    const t = Math.max(0, Math.min(1, (x - e0) / (e1 - e0)));
    return t * t * (3 - 2 * t);
  };

  for (let x = 0; x < W; x++) {
    const u = x / (W - 1);

    // Row 0: Skin — warm ivory lit -> coral-peach SSS red-edge -> airy rose-lavender shadow
    const skinShadow = lerp3([0.91, 0.82, 0.88], [0.87, 0.78, 0.85], sstep(0.0, 0.2, u));
    let c0 = lerp3(skinShadow, [1, 1, 1], sstep(0.465, 0.495, u));
    const redBand = Math.exp(-Math.pow((u - 0.48) / 0.026, 2));
    c0 = lerp3(c0, [1.0, 0.82, 0.76], redBand * 0.58);

    // Row 1: Hair / Pastel Cloth / Mint Slime — crisp cel cut + luminous cool periwinkle shadow
    const hairShadow = lerp3([0.82, 0.86, 0.96], [0.76, 0.81, 0.94], sstep(0.0, 0.16, u));
    let c1 = lerp3(hairShadow, [1, 1, 1], sstep(0.47, 0.496, u));
    const satBand = Math.exp(-Math.pow((u - 0.483) / 0.022, 2));
    c1 = lerp3(c1, [0.87, 0.84, 0.98], satBand * 0.36);

    // Row 2: White / Matte Silver — crisp cel cut into clean neutral silver-grey
    const whiteShadow = lerp3([0.86, 0.88, 0.91], [0.82, 0.84, 0.88], sstep(0.0, 0.18, u));
    const c2 = lerp3(whiteShadow, [1, 1, 1], sstep(0.465, 0.492, u));

    // Row 3: Deep Navy / Dark Cloth — lifted rich twilight-indigo shadow
    const darkShadow = lerp3([0.79, 0.83, 0.95], [0.74, 0.78, 0.93], sstep(0.0, 0.2, u));
    const c3 = lerp3(darkShadow, [1, 1, 1], sstep(0.46, 0.49, u));

    const rows = [c0, c1, c2, c3];
    for (let r = 0; r < H; r++) {
      const idx = (r * W + x) * 4;
      data[idx] = Math.round(Math.min(1, rows[r][0]) * 255);
      data[idx + 1] = Math.round(Math.min(1, rows[r][1]) * 255);
      data[idx + 2] = Math.round(Math.min(1, rows[r][2]) * 255);
      data[idx + 3] = 255;
    }
  }
  const tex = new THREE.DataTexture(data, W, H, THREE.RGBAFormat);
  tex.minFilter = THREE.LinearFilter;
  tex.magFilter = THREE.LinearFilter;
  tex.wrapS = THREE.ClampToEdgeWrapping;
  tex.wrapT = THREE.ClampToEdgeWrapping;
  tex.needsUpdate = true;
  cachedRamp = tex;
  return tex;
}

/** Welded float32 smooth normals + concave-dimple mask (ignores orphaned unreferenced vertices). */
function attachSmoothOutlineNormals(geometry: THREE.BufferGeometry): boolean {
  if (geometry.attributes.aSmoothNormal && geometry.attributes.aConcaveMask) return true;
  const pos = geometry.attributes.position;
  const nrm = geometry.attributes.normal;
  if (!pos || !nrm) return false;

  const vCount = pos.count;
  const idx = geometry.index;
  const usedVerts = new Uint8Array(vCount);
  if (idx) {
    for (let k = 0; k < idx.count; k++) usedVerts[idx.getX(k)] = 1;
  } else {
    usedVerts.fill(1);
  }

  type Acc = { nx: number; ny: number; nz: number; px: number; py: number; pz: number; dx: number; dy: number; dz: number; cnt: number };
  const map = new Map<string, Acc>();
  const vKey = new Array<string>(vCount);
  for (let i = 0; i < vCount; i++) {
    const key = `${Math.round(pos.getX(i) * 2000)},${Math.round(pos.getY(i) * 2000)},${Math.round(pos.getZ(i) * 2000)}`;
    vKey[i] = key;
    let acc = map.get(key);
    if (!acc) {
      acc = { nx: 0, ny: 0, nz: 0, px: pos.getX(i), py: pos.getY(i), pz: pos.getZ(i), dx: 0, dy: 0, dz: 0, cnt: 0 };
      map.set(key, acc);
    }
    if (usedVerts[i]) {
      acc.nx += nrm.getX(i);
      acc.ny += nrm.getY(i);
      acc.nz += nrm.getZ(i);
    }
  }

  const triCnt = idx ? idx.count / 3 : vCount / 3;
  for (let t = 0; t < triCnt; t++) {
    const i0 = idx ? idx.getX(t * 3) : t * 3;
    const i1 = idx ? idx.getX(t * 3 + 1) : t * 3 + 1;
    const i2 = idx ? idx.getX(t * 3 + 2) : t * 3 + 2;
    const a0 = map.get(vKey[i0])!;
    const a1 = map.get(vKey[i1])!;
    const a2 = map.get(vKey[i2])!;
    a0.dx += a1.px - a0.px + (a2.px - a0.px);
    a0.dy += a1.py - a0.py + (a2.py - a0.py);
    a0.dz += a1.pz - a0.pz + (a2.pz - a0.pz);
    a0.cnt += 2;
    a1.dx += a0.px - a1.px + (a2.px - a1.px);
    a1.dy += a0.py - a1.py + (a2.py - a1.py);
    a1.dz += a0.pz - a1.pz + (a2.pz - a1.pz);
    a1.cnt += 2;
    a2.dx += a0.px - a2.px + (a1.px - a2.px);
    a2.dy += a0.py - a2.py + (a1.py - a2.py);
    a2.dz += a0.pz - a2.pz + (a1.pz - a2.pz);
    a2.cnt += 2;
  }

  const out = new Float32Array(vCount * 3);
  const conc = new Float32Array(vCount);
  for (let i = 0; i < vCount; i++) {
    const acc = map.get(vKey[i])!;
    const len = Math.hypot(acc.nx, acc.ny, acc.nz) || 1.0;
    const sx = acc.nx / len;
    const sy = acc.ny / len;
    const sz = acc.nz / len;
    out[i * 3] = sx;
    out[i * 3 + 1] = sy;
    out[i * 3 + 2] = sz;
    if (acc.cnt > 0) {
      const lapDot = (acc.dx * sx + acc.dy * sy + acc.dz * sz) / acc.cnt;
      conc[i] = Math.max(0.0, Math.min(1.0, (lapDot - 0.00018) / 0.0032));
    }
  }
  geometry.setAttribute("aSmoothNormal", new THREE.BufferAttribute(out, 3));
  geometry.setAttribute("aConcaveMask", new THREE.BufferAttribute(conc, 1));
  return true;
}

function createPastelToonMaterial(
  srcMat: THREE.MeshStandardMaterial | THREE.Material | null,
  hasSmoothAttr: boolean,
  colorSize: number,
  headCenterLocal: THREE.Vector3,
  opacity: number
): THREE.ShaderMaterial {
  const std = srcMat as THREE.MeshStandardMaterial | null;
  const map = std?.map ?? null;
  if (map) {
    map.colorSpace = THREE.SRGBColorSpace;
  }
  const baseColor = std?.color ? std.color.clone() : new THREE.Color("#ffffff");
  const colorDecl = colorSize === 4 ? "attribute vec4 color;" : colorSize === 3 ? "attribute vec3 color;" : "";
  const colorRead = colorSize === 4 ? "color" : colorSize === 3 ? "vec4(color, 0.6)" : "vec4(1.0, 1.0, 0.0, 0.5)";

  return new THREE.ShaderMaterial({
    toneMapped: false,
    transparent: opacity < 0.99,
    uniforms: {
      uMap: { value: map },
      uHasMap: { value: map ? 1.0 : 0.0 },
      uRampMap: { value: getShadowRampTexture() },
      uBaseColor: { value: baseColor },
      uLightDir: { value: keyLightDir.clone() },
      uHeadCenter: { value: headCenterLocal.clone() },
      uRimColor: { value: new THREE.Color("#eef7ff") },
      uHitFlash: { value: 0.0 },
      uOpacity: { value: opacity },
    },
    vertexShader: `
      #include <common>
      #include <uv_pars_vertex>
      #include <skinning_pars_vertex>
      ${hasSmoothAttr ? "attribute vec3 aSmoothNormal;" : ""}
      ${colorDecl}
      uniform vec3 uHeadCenter;
      varying vec2 vUv;
      varying vec3 vWorldNormal;
      varying vec3 vViewPos;
      varying vec4 vNprCtrl;
      varying float vHeightNorm;
      void main() {
        vUv = uv;
        vNprCtrl = ${colorRead};
        vec3 baseN = ${hasSmoothAttr ? "normalize(aSmoothNormal)" : "normal"};
        vec3 sphereDir = normalize(position - uHeadCenter + vec3(0.0, 0.0, 0.05));
        vec3 objectNormal = normalize(mix(baseN, sphereDir, vNprCtrl.b * 0.72));
        #include <skinbase_vertex>
        #include <skinnormal_vertex>
        #include <begin_vertex>
        #include <skinning_vertex>
        vec4 worldPos = modelMatrix * vec4(transformed, 1.0);
        vHeightNorm = clamp((worldPos.y + 0.6) / 1.5, 0.0, 1.0);
        vec4 mvPosition = viewMatrix * worldPos;
        vViewPos = -mvPosition.xyz;
        vWorldNormal = normalize(mat3(modelMatrix) * objectNormal);
        gl_Position = projectionMatrix * mvPosition;
      }
    `,
    fragmentShader: `
      uniform sampler2D uMap;
      uniform sampler2D uRampMap;
      uniform float uHasMap;
      uniform vec3 uBaseColor;
      uniform vec3 uLightDir;
      uniform vec3 uRimColor;
      uniform float uHitFlash;
      uniform float uOpacity;
      varying vec2 vUv;
      varying vec3 vWorldNormal;
      varying vec3 vViewPos;
      varying vec4 vNprCtrl;
      varying float vHeightNorm;

      vec3 linearToSRGB_fast(vec3 c) {
        return pow(max(c, vec3(0.0)), vec3(1.0 / 2.2));
      }

      void main() {
        vec3 baseCol = uBaseColor;
        if (uHasMap > 0.5) {
          vec4 tex = texture2D(uMap, vUv);
          baseCol *= tex.rgb;
        }
        vec3 col = linearToSRGB_fast(baseCol);

        float luma = dot(col, vec3(0.2126, 0.7152, 0.0722));
        float cMax = max(col.r, max(col.g, col.b));
        float cMin = min(col.r, min(col.g, col.b));
        float chroma = cMax - cMin;
        float darkKeep = smoothstep(0.11, 0.25, luma);
        float eyeSparkle = smoothstep(0.94, 0.985, luma) * smoothstep(0.12, 0.04, chroma);

        float bakedAo = vNprCtrl.r;
        float faceMask = vNprCtrl.b;

        vec3 N = normalize(vWorldNormal);
        vec3 V = normalize(vViewPos);
        vec3 L = normalize(uLightDir);

        vec3 L_eff = normalize(mix(L, normalize(vec3(L.x, 0.14, max(L.z, 0.25))), faceMask * 0.85));
        float rawNdotL = dot(N, L_eff);
        float halfLambert = rawNdotL * 0.5 + 0.5;

        float aoStrength = mix(0.42, 0.05, faceMask);
        float shadeU = clamp(halfLambert * mix(1.0 - aoStrength, 1.0, bakedAo), 0.02, 0.98);

        float isSkin = smoothstep(0.02, 0.09, col.r - col.b) * smoothstep(0.45, 0.65, luma) * smoothstep(0.38, 0.18, chroma);
        float isWhite = smoothstep(0.11, 0.04, chroma) * smoothstep(0.62, 0.78, luma);
        float isDark = smoothstep(0.42, 0.26, luma);

        vec3 rampSkin  = texture2D(uRampMap, vec2(shadeU, 0.125)).rgb;
        vec3 rampHair  = texture2D(uRampMap, vec2(shadeU, 0.375)).rgb;
        vec3 rampWhite = texture2D(uRampMap, vec2(shadeU, 0.625)).rgb;
        vec3 rampDark  = texture2D(uRampMap, vec2(shadeU, 0.875)).rgb;

        vec3 rampTint = rampHair;
        rampTint = mix(rampTint, rampDark, isDark);
        rampTint = mix(rampTint, rampWhite, isWhite);
        rampTint = mix(rampTint, rampSkin, clamp(isSkin + faceMask * 0.65, 0.0, 1.0));

        vec3 shaded = col * rampTint;
        shaded *= mix(vec3(0.96, 0.97, 1.00), vec3(1.01, 1.01, 1.01), vHeightNorm);

        float ndotv = clamp(dot(N, V), 0.0, 1.0);
        float crispRim = smoothstep(0.76, 0.82, 1.0 - ndotv);
        float rimLightSide = smoothstep(0.22, 0.52, rawNdotL) * smoothstep(-0.10, 0.35, N.y);
        vec3 rimCol = mix(col, uRimColor, 0.55);
        shaded += rimCol * crispRim * rimLightSide * bakedAo * (1.0 - 0.80 * faceMask) * 0.13 * darkKeep;

        shaded = mix(col, shaded, 0.18 + 0.82 * darkKeep);
        shaded = mix(shaded, col, eyeSparkle * 0.94);
        shaded = mix(shaded, vec3(1.0, 0.99, 0.95), uHitFlash);

        gl_FragColor = vec4(min(shaded, vec3(1.0)), uOpacity);
      }
    `,
  });
}

function createSmoothOutlineMaterial(
  srcMat: THREE.MeshStandardMaterial | THREE.Material | null,
  outlinePx: number,
  hasSmoothAttr: boolean,
  colorSize: number,
  opacity: number
): THREE.ShaderMaterial {
  const std = srcMat as THREE.MeshStandardMaterial | null;
  const map = std?.map ?? null;
  const baseColor = std?.color ? std.color.clone() : new THREE.Color("#ffffff");
  const colorDecl = colorSize === 4 ? "attribute vec4 color;" : colorSize === 3 ? "attribute vec3 color;" : "";
  const widthRead = colorSize >= 3 ? "color.g" : "1.0";
  const faceRead = colorSize >= 3 ? "color.b" : "0.0";

  return new THREE.ShaderMaterial({
    side: THREE.BackSide,
    toneMapped: false,
    transparent: opacity < 0.99,
    depthWrite: opacity >= 0.99,
    polygonOffset: true,
    polygonOffsetFactor: 3.5,
    polygonOffsetUnits: 3.5,
    uniforms: {
      uMap: { value: map },
      uHasMap: { value: map ? 1.0 : 0.0 },
      uBaseColor: { value: baseColor },
      uOutlineColor: { value: new THREE.Color("#222840") },
      uOutlinePx: { value: outlinePx },
      uResolution: { value: sharedResolution },
      uOpacity: { value: opacity },
    },
    vertexShader: `
      #include <common>
      #include <uv_pars_vertex>
      #include <skinning_pars_vertex>
      uniform float uOutlinePx;
      uniform vec2 uResolution;
      ${hasSmoothAttr ? "attribute vec3 aSmoothNormal; attribute float aConcaveMask;" : ""}
      ${colorDecl}
      varying vec2 vUv;
      void main() {
        vUv = uv;
        float faceMask = ${faceRead};
        float conc = ${hasSmoothAttr ? "aConcaveMask" : "0.0"};
        float widthWeight = ${widthRead} * mix(1.0, 0.30, faceMask) * mix(1.0, 0.04, conc);
        vec3 objectNormal = ${hasSmoothAttr ? "normalize(aSmoothNormal)" : "normal"};
        #include <skinbase_vertex>
        #include <skinnormal_vertex>
        #include <begin_vertex>
        #include <skinning_vertex>

        vec4 mvPos = modelViewMatrix * vec4(transformed, 1.0);
        vec3 viewN = normalize(normalMatrix * objectNormal);
        float viewDist = max(-mvPos.z, 0.5);
        float distFactor = mix(viewDist, pow(viewDist, 0.78) * 1.28, 0.45);
        float worldThickness = uOutlinePx * widthWeight * distFactor * (1.05 / max(uResolution.y, 1.0));
        mvPos.xyz += viewN * worldThickness;
        mvPos.z -= 0.008 + conc * 0.045 + (1.0 - widthWeight) * 0.015 + faceMask * 0.006;
        gl_Position = projectionMatrix * mvPos;
      }
    `,
    fragmentShader: `
      uniform sampler2D uMap;
      uniform float uHasMap;
      uniform vec3 uBaseColor;
      uniform vec3 uOutlineColor;
      uniform float uOpacity;
      varying vec2 vUv;
      void main() {
        vec3 baseCol = uBaseColor;
        if (uHasMap > 0.5) {
          baseCol *= texture2D(uMap, vUv).rgb;
        }
        vec3 srgbAlbedo = pow(max(baseCol, vec3(0.01)), vec3(1.0 / 2.2));
        vec3 globalInk = pow(uOutlineColor, vec3(1.0 / 2.2));
        vec3 localInk = pow(srgbAlbedo, vec3(1.65)) * 0.36;
        vec3 finalInk = mix(localInk, globalInk, 0.48);
        gl_FragColor = vec4(finalInk, uOpacity);
      }
    `,
  });
}

// ── Module-level GLB Asset Cache ────────────────────────────────────────────
const loader = new GLTFLoader();
const glbCache = new Map<string, Promise<LoadedGlb>>();

export function loadActorGlb(url: string): Promise<LoadedGlb> {
  let pending = glbCache.get(url);
  if (!pending) {
    pending = new Promise<LoadedGlb>((resolve, reject) => {
      loader.load(
        url,
        (gltf: GLTF) => {
          const root = gltf.scene;
          root.updateMatrixWorld(true);
          // Pre-compute smooth outline normals ONCE on the cached geometries!
          root.traverse((obj) => {
            const mesh = obj as THREE.Mesh;
            if (mesh.isMesh && mesh.geometry) {
              attachSmoothOutlineNormals(mesh.geometry);
            }
          });
          const box = new THREE.Box3().setFromObject(root);
          const size = box.getSize(new THREE.Vector3());
          const center = box.getCenter(new THREE.Vector3());
          resolve({
            scene: root,
            animations: gltf.animations ?? [],
            bboxSize: size,
            bboxCenter: center,
            bboxMinY: Number.isFinite(box.min.y) ? box.min.y : 0,
          });
        },
        undefined,
        (err) => {
          glbCache.delete(url);
          reject(err);
        }
      );
    });
    glbCache.set(url, pending);
  }
  return pending;
}

/** Clones a cached GLB cleanly (preserving SkinnedMesh skeletons) and applies 2.5-tone NPR + Smooth Outline. */
export function cloneAndStylizeActor(
  loaded: LoadedGlb,
  opts: { outlinePx?: number; opacity?: number } = {}
): StylizedActor {
  const outlinePx = opts.outlinePx ?? 2.6;
  const opacity = opts.opacity ?? 1.0;

  const cloned = SkeletonUtils.clone(loaded.scene) as THREE.Group;
  const toonMaterials: THREE.ShaderMaterial[] = [];
  const outlineMaterials: THREE.ShaderMaterial[] = [];
  const meshes: THREE.Mesh[] = [];

  cloned.traverse((obj) => {
    const mesh = obj as THREE.Mesh;
    if (mesh.isMesh) {
      mesh.raycast = () => {};
      mesh.frustumCulled = false;
      meshes.push(mesh);
    }
  });

  const headCenter = new THREE.Vector3(0, loaded.bboxSize.y * 0.68, 0);

  for (const mesh of meshes) {
    const geo = mesh.geometry;
    const hasSmooth = Boolean(geo.attributes.aSmoothNormal);
    const colorSize = geo.attributes.color ? geo.attributes.color.itemSize : 0;
    const srcMats = Array.isArray(mesh.material) ? mesh.material : [mesh.material];

    const newToon = srcMats.map((m) => {
      const mat = createPastelToonMaterial(m, hasSmooth, colorSize, headCenter, opacity);
      toonMaterials.push(mat);
      return mat;
    });
    mesh.material = newToon.length === 1 ? newToon[0] : newToon;

    // BackSide smooth-normal outline clone (shares geometry & skeleton!)
    const newOut = srcMats.map((m) => {
      const mat = createSmoothOutlineMaterial(m, outlinePx, hasSmooth, colorSize, opacity);
      outlineMaterials.push(mat);
      return mat;
    });
    const outMat = newOut.length === 1 ? newOut[0] : newOut;

    let outlineMesh: THREE.Mesh;
    if ((mesh as THREE.SkinnedMesh).isSkinnedMesh) {
      const sm = mesh as THREE.SkinnedMesh;
      const oSkinned = new THREE.SkinnedMesh(geo, outMat);
      oSkinned.bind(sm.skeleton, sm.bindMatrix);
      outlineMesh = oSkinned;
    } else {
      outlineMesh = new THREE.Mesh(geo, outMat);
    }
    outlineMesh.name = `${mesh.name}_outline`;
    outlineMesh.position.copy(mesh.position);
    outlineMesh.quaternion.copy(mesh.quaternion);
    outlineMesh.scale.copy(mesh.scale);
    outlineMesh.raycast = () => {};
    outlineMesh.frustumCulled = false;
    mesh.parent?.add(outlineMesh);
  }

  const mixer = new THREE.AnimationMixer(cloned);
  const actions: Record<string, THREE.AnimationAction> = {};
  for (const clip of loaded.animations) {
    const key = clip.name.toLowerCase();
    actions[key] = mixer.clipAction(clip);
  }

  return {
    root: cloned,
    mixer,
    actions,
    toonMaterials,
    outlineMaterials,
    dispose: () => {
      mixer.stopAllAction();
      for (const m of toonMaterials) m.dispose();
      for (const m of outlineMaterials) m.dispose();
    },
  };
}
