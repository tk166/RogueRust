// Maps content IDs (cards / relics / potions / statuses / enemies / hero)
// to exported 2D transparent SVG and 3D cel-shaded GLB URLs under `./assets/`.

import { ENEMY_ASSETS, HIDDEN_STATUSES } from "./manifest.js";
import type { BadgeKind } from "./registry.js";

const HIDDEN_STATUS_SET = new Set<string>(HIDDEN_STATUSES);

/** Hero Whale-Girl V2 cel-shaded GLB with 7 Ironclad battle clips. */
export const HERO_GLB_URL = "./assets/3d/hero_whale_girl.glb";

/** Normalize a card defId (strip upgrade `+` suffix and replace `.` with `_`, e.g. `j.a.x.` -> `j_a_x_`). */
export function normalizeCardAssetId(id: string): string {
  return id.replace(/\++$/, "").replace(/\./g, "_");
}

/** Normalize a status defId (strip `standard.` prefix). */
export function normalizeStatusAssetId(id: string): string {
  return id.replace(/^standard\./, "");
}

/** Returns the 2D transparent SVG path for a badge item, or `null` if none exists (e.g. hidden internal status). */
export function badgeSvgUrl(kind: BadgeKind, id: string): string | null {
  if (!id) return null;
  switch (kind) {
    case "cards":
      return `./assets/svg/card/${normalizeCardAssetId(id)}.svg`;
    case "relics":
      return `./assets/svg/relic/${id}.svg`;
    case "potions":
      return `./assets/svg/potion/${id}.svg`;
    case "statuses":
      if (HIDDEN_STATUS_SET.has(id)) return null;
      return `./assets/svg/status/${normalizeStatusAssetId(id)}.svg`;
  }
}

/** Returns the 3D GLB path for a known enemy content ID, or `null` for abstract archetype previews. */
export function enemyGlbUrl(defId: string): string | null {
  const baseId = defId.replace(/#\d+$/, "");
  if (!baseId || !(baseId in ENEMY_ASSETS)) return null;
  return `./assets/3d/${baseId}.glb`;
}
