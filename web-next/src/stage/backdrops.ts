// Curated, artistic non-black color canvases tailored to Combat Type (Normal / Elite / Boss)
// and Act (1 / 2 / 3), harmonized with the Blue Archive pastel 3D actors & 2D comic cards.

import { ENEMY_ASSETS } from "../assets/manifest.js";

export type CombatKind = "normal" | "elite" | "boss";

export interface BackdropTheme {
  readonly id: string;
  readonly label: string;
  /** Top zenith sky color. */
  readonly skyTop: string;
  /** Mid-canvas atmosphere color. */
  readonly skyMid: string;
  /** Lower horizon band color. */
  readonly skyHorizon: string;
  /** Radial ambient sun/moon/nebula glow behind the combatants. */
  readonly glowColor: string;
  /** Subtle geometric silhouette / spire mountain tint along the distant horizon. */
  readonly silhouetteColor: string;
  /** Stylized arena platform center & outer rim. */
  readonly floorCenter: string;
  readonly floorEdge: string;
  readonly ringColor: string;
  readonly ringInnerColor: string;
  /** CSS gradient fallback (shown instantly while WebGL initializes). */
  readonly cssBackground: string;
}

const THEMES: Record<string, BackdropTheme> = {
  // ── Act 1: Exordium (塔底雾蓝 / 琥珀余晖 / 碧潮王座) ──
  "1:normal": {
    id: "act1-normal",
    label: "塔底雾蓝石庭",
    skyTop: "#1f2e45",
    skyMid: "#304766",
    skyHorizon: "#4b6787",
    glowColor: "#7ca5cf",
    silhouetteColor: "#253752",
    floorCenter: "#31445e",
    floorEdge: "#233247",
    ringColor: "#8ecae6",
    ringInnerColor: "#5b82ab",
    cssBackground: "linear-gradient(180deg, #1f2e45 0%, #304766 56%, #233247 100%)",
  },
  "1:elite": {
    id: "act1-elite",
    label: "琥珀余晖古殿",
    skyTop: "#2f1e36",
    skyMid: "#533248",
    skyHorizon: "#7d4953",
    glowColor: "#c9836b",
    silhouetteColor: "#3a2238",
    floorCenter: "#432b3e",
    floorEdge: "#2d1c2c",
    ringColor: "#f4b860",
    ringInnerColor: "#a86b5e",
    cssBackground: "linear-gradient(180deg, #2f1e36 0%, #533248 56%, #2d1c2c 100%)",
  },
  "1:boss": {
    id: "act1-boss",
    label: "碧潮深渊王座",
    skyTop: "#142c38",
    skyMid: "#214b57",
    skyHorizon: "#37747d",
    glowColor: "#69bfb8",
    silhouetteColor: "#173742",
    floorCenter: "#244d59",
    floorEdge: "#18343d",
    ringColor: "#9be4f5",
    ringInnerColor: "#5ea8b5",
    cssBackground: "linear-gradient(180deg, #142c38 0%, #214b57 56%, #18343d 100%)",
  },

  // ── Act 2: The City (暮光琉璃 / 绯红圣堂 / 鎏金王座) ──
  "2:normal": {
    id: "act2-normal",
    label: "暮光琉璃城廓",
    skyTop: "#20274a",
    skyMid: "#393b6b",
    skyHorizon: "#5d558c",
    glowColor: "#9a89cf",
    silhouetteColor: "#282c54",
    floorCenter: "#333861",
    floorEdge: "#232645",
    ringColor: "#b8a9f5",
    ringInnerColor: "#746da8",
    cssBackground: "linear-gradient(180deg, #20274a 0%, #393b6b 56%, #232645 100%)",
  },
  "2:elite": {
    id: "act2-elite",
    label: "绯红圣堂回廊",
    skyTop: "#361b2c",
    skyMid: "#5c2a40",
    skyHorizon: "#8a4256",
    glowColor: "#cf7486",
    silhouetteColor: "#402032",
    floorCenter: "#472537",
    floorEdge: "#2e1724",
    ringColor: "#f59eb0",
    ringInnerColor: "#a8566d",
    cssBackground: "linear-gradient(180deg, #361b2c 0%, #5c2a40 56%, #2e1724 100%)",
  },
  "2:boss": {
    id: "act2-boss",
    label: "鎏金天穹王座",
    skyTop: "#2b1d3d",
    skyMid: "#52355e",
    skyHorizon: "#8a5a68",
    glowColor: "#e6a96e",
    silhouetteColor: "#362347",
    floorCenter: "#452e52",
    floorEdge: "#2d1d38",
    ringColor: "#ffd166",
    ringInnerColor: "#c2875a",
    cssBackground: "linear-gradient(180deg, #2b1d3d 0%, #52355e 56%, #2d1d38 100%)",
  },

  // ── Act 3: The Beyond (星辉秘境 / 紫晶裂隙 / 绯星终局) ──
  "3:normal": {
    id: "act3-normal",
    label: "星辉秘境高塔",
    skyTop: "#162d3d",
    skyMid: "#264e61",
    skyHorizon: "#3c7587",
    glowColor: "#73b8c7",
    silhouetteColor: "#1b3a4a",
    floorCenter: "#244757",
    floorEdge: "#18313d",
    ringColor: "#7ee8e0",
    ringInnerColor: "#4f8d9c",
    cssBackground: "linear-gradient(180deg, #162d3d 0%, #264e61 56%, #18313d 100%)",
  },
  "3:elite": {
    id: "act3-elite",
    label: "紫晶虚空裂隙",
    skyTop: "#241942",
    skyMid: "#432e70",
    skyHorizon: "#6d489c",
    glowColor: "#b282e0",
    silhouetteColor: "#2d2052",
    floorCenter: "#36265c",
    floorEdge: "#241940",
    ringColor: "#d2a6ff",
    ringInnerColor: "#8562b8",
    cssBackground: "linear-gradient(180deg, #241942 0%, #432e70 56%, #241940 100%)",
  },
  "3:boss": {
    id: "act3-boss",
    label: "绯星终局圣殿",
    skyTop: "#291436",
    skyMid: "#522254",
    skyHorizon: "#8c3c6b",
    glowColor: "#e67ca8",
    silhouetteColor: "#331942",
    floorCenter: "#451e4a",
    floorEdge: "#2b1330",
    ringColor: "#ff9ec7",
    ringInnerColor: "#b85685",
    cssBackground: "linear-gradient(180deg, #291436 0%, #522254 56%, #2b1330 100%)",
  },
};

/** Infers combat tier (`boss` / `elite` / `normal`) directly from active enemies when not explicitly provided. */
export function inferCombatKindFromEnemies(defIds: readonly string[]): CombatKind {
  let hasElite = false;
  for (const id of defIds) {
    const meta = ENEMY_ASSETS[id];
    if (!meta) continue;
    if (meta.tier === "boss" || meta.boss) return "boss";
    if (meta.tier === "elite") hasElite = true;
  }
  return hasElite ? "elite" : "normal";
}

/** Resolves the curated designer backdrop theme for `(act, combatKind)`. */
export function resolveCombatBackdrop(act: number, kind: CombatKind): BackdropTheme {
  const clampedAct = act >= 3 ? 3 : act === 2 ? 2 : 1;
  return THEMES[`${clampedAct}:${kind}`] ?? THEMES["1:normal"];
}
