// 2D Art Renderer: renders our authored transparent vector SVG artwork for all
// cards (155 base -> 295 incl. upgrades), relics (152), potions (33), and visible statuses (74).
// Falls back cleanly to the 2-letter palette badge ONLY when an internal hidden ID has no SVG.
// Preserves all `data-asset-*` attributes and `.asset-badge__letters` for accessibility & gates.

import { useState } from "react";
import { badgeSvgUrl } from "./artUrls.js";
import type { BadgeLook, BadgeKind } from "./registry";

export interface BadgeProps {
  readonly look: BadgeLook;
  /** Icon size tier: `sm` (24px), `md` (38px), `lg` (64px). Ignored when `variant="card-art"`. */
  readonly size?: "sm" | "md" | "lg";
  /** `icon`: compact square icon for relics/potions/statuses/lists. `card-art`: full framed 2D card artwork. */
  readonly variant?: "icon" | "card-art";
  /** Show bottom-right upgrade `+` badge. */
  readonly upgraded?: boolean;
  readonly title?: string;
}

const KIND_LABEL: Record<BadgeKind, string> = {
  cards: "卡牌",
  relics: "遗物",
  potions: "药水",
  statuses: "状态",
};

export function Badge({
  look,
  size = "sm",
  variant = "icon",
  upgraded = false,
  title,
}: BadgeProps) {
  const svgUrl = badgeSvgUrl(look.kind, look.id);
  const [imgBroken, setImgBroken] = useState(false);
  const useSvg = Boolean(svgUrl) && !imgBroken;
  const px = size === "lg" ? 64 : size === "md" ? 38 : 24;

  if (variant === "card-art" && useSvg && svgUrl) {
    return (
      <span
        className={`asset-badge asset-badge--card-art asset-badge--${size}`}
        data-asset-badge={look.kind}
        data-asset-id={look.id}
        data-asset-letters={look.letters}
        data-asset-svg="1"
        aria-label={`${KIND_LABEL[look.kind]} ${title ?? look.id}（${look.letters}）`}
        title={title ?? look.id}
      >
        <img
          className="asset-badge__img asset-badge__img--card"
          src={svgUrl}
          alt=""
          draggable={false}
          loading="lazy"
          onError={() => setImgBroken(true)}
        />
        <span className="asset-badge__letters sr-only" aria-hidden>
          {look.letters}
        </span>
        {upgraded && (
          <span className="asset-badge__plus" aria-hidden>
            +
          </span>
        )}
      </span>
    );
  }

  if (useSvg && svgUrl) {
    return (
      <span
        className={`asset-badge asset-badge--svg asset-badge--${size}`}
        data-asset-badge={look.kind}
        data-asset-id={look.id}
        data-asset-letters={look.letters}
        data-asset-svg="1"
        aria-label={`${KIND_LABEL[look.kind]} ${title ?? look.id}（${look.letters}）`}
        title={title ?? look.id}
        style={{ width: px, height: px }}
      >
        <img
          className="asset-badge__img"
          src={svgUrl}
          alt=""
          draggable={false}
          loading="lazy"
          onError={() => setImgBroken(true)}
        />
        <span className="asset-badge__letters sr-only" aria-hidden>
          {look.letters}
        </span>
        {upgraded && (
          <span className="asset-badge__plus" aria-hidden>
            +
          </span>
        )}
      </span>
    );
  }

  // Fallback for hidden internal statuses or missing assets
  return (
    <span
      className={`asset-badge asset-badge--${size}`}
      data-asset-badge={look.kind}
      data-asset-id={look.id}
      data-asset-letters={look.letters}
      aria-label={`${KIND_LABEL[look.kind]} ${title ?? look.id}（${look.letters}）`}
      title={title ?? look.id}
      style={{
        width: px,
        height: px,
        background: `linear-gradient(160deg, ${look.palette.body}, ${look.palette.accent})`,
        borderColor: look.palette.eye,
        fontSize: Math.max(11, Math.round(px * 0.42)),
      }}
    >
      <span className="asset-badge__letters" style={{ color: look.palette.eye }}>
        {look.letters}
      </span>
      {upgraded && (
        <span className="asset-badge__plus" aria-hidden>
          +
        </span>
      )}
    </span>
  );
}
