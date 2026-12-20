// Reusable Full 2D Illustrated Card Component for Shop, Rewards, and Pickers.
// Displays complete TCG layout: energy orb, card kind/rarity pill, full 4:3 2D SVG card artwork,
// Chinese card title, and full rules text.

import { Badge } from "./Badge.js";
import { badgeLook } from "./registry.js";
import { displayName, displayText } from "../i18n/index.js";
import cardMeta from "../view/cardMeta.js";

const KIND_LABEL: Record<string, string> = {
  attack: "攻击",
  skill: "技能",
  power: "能力",
  status: "状态",
  curse: "诅咒",
};

const RARITY_LABEL: Record<string, string> = {
  Basic: "基础",
  Common: "普通",
  Uncommon: "罕见",
  Rare: "稀有",
  Special: "特殊",
  Event: "事件",
  Curse: "诅咒",
  Status: "状态",
};

export interface FullCardFaceProps {
  readonly id: string;
  /** Optional fallback title if i18n is absent. */
  readonly fallbackTitle?: string;
  /** Whether this card is a colorless card (gives subtle silver-indigo card frame). */
  readonly colorless?: boolean;
  /** Compact density for tight grids. */
  readonly compact?: boolean;
}

export function FullCardFace({ id, fallbackTitle, colorless = false, compact = false }: FullCardFaceProps) {
  const table = cardMeta as Record<string, { kind?: string; cost?: number | string; rarity?: string }>;
  const meta = table[id] ?? table[id.replace(/\++$/, "")] ?? null;
  const kind = meta?.kind ?? "skill";
  const kindLabel = KIND_LABEL[kind] ?? "卡牌";
  const rarityLabel = meta?.rarity ? (RARITY_LABEL[meta.rarity] ?? meta.rarity) : "";
  const costText =
    meta?.cost === undefined
      ? ""
      : meta.cost === "-"
        ? "—"
        : String(meta.cost);
  const upgraded = id.endsWith("+");
  const title = displayName("cards", id) || fallbackTitle || id;
  const rules = displayText("cards", id) || "";

  return (
    <div
      className={[
        "full-card",
        `full-card--${colorless ? "colorless" : kind}`,
        upgraded ? "is-upgraded" : "",
        compact ? "is-compact" : "",
      ]
        .filter(Boolean)
        .join(" ")}
      data-full-card={id}
    >
      <div className="full-card__head">
        {costText && (
          <span className="full-card__cost" aria-label={`费用 ${costText}`}>
            {costText}
          </span>
        )}
        <span className="full-card__title">{title}</span>
      </div>
      <div className="full-card__art">
        <Badge look={badgeLook("cards", id)} variant="card-art" size="lg" upgraded={upgraded} title={id} />
      </div>
      <div className="full-card__type">
        {kindLabel}
        {rarityLabel ? ` · ${rarityLabel}` : ""}
      </div>
      <div className="full-card__rules">{rules || "（无额外规则描述）"}</div>
    </div>
  );
}
