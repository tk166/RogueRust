// 战斗卡面与状态覆盖层：3D 牌身负责透视/扇形/拖拽，DOM 层精确贴合 2D 矢量卡面与高清文字。
// 改动要点：
//   1. 不再显示旧版两位字母名称缩略图，直接在卡牌上渲染 2D 透明矢量卡面插画；
//   2. 英雄与敌人状态标签同步显示对应 2D 状态 SVG 图标；
//   3. 保留全部 `data-card` / `data-card-art` / `data-asset-*` 契约与紧凑态收起规则。

import { useEffect, useRef } from "react";
import { Badge } from "../assets/Badge";
import { badgeSvgUrl } from "../assets/artUrls";
import { badgeLook } from "../assets/registry";
import { layout } from "../stage/layout";
import { hideTip, showTip, tipHandlers } from "../run/overlays/tipStore.js";
import type { CombatView, ViewCard, ViewStatus } from "../view/combatView";

/** 纯开关类状态（层数恒为 1 时无数字意义，不画角标；若 > 1 仍照常画）。 */
const STACKLESS_STATUSES = new Set([
  "barricade",
  "corruption",
  "confusion",
  "entangled",
  "no_draw",
  "split",
  "split_acid_l",
  "split_spike_l",
  "minion",
  "lagavulin_asleep",
  "unawakened",
  "no_block",
  "surrounded",
  "back_attack",
]);

function shouldShowStatusCount(status: ViewStatus): boolean {
  if (status.stacks === 0) return false;
  const bare = status.id.replace(/^standard\./, "");
  if (STACKLESS_STATUSES.has(bare) && status.stacks === 1) return false;
  return true;
}

function StatusIconChip({ status }: { status: ViewStatus }) {
  const iconUrl = badgeSvgUrl("statuses", status.id);
  const showCount = shouldShowStatusCount(status);
  return (
    <span
      className="status-chip"
      data-status-id={status.id}
      data-status-stacks={status.stacks}
      title={`${status.name}${showCount ? ` ${status.stacks}` : ""}`}
      {...tipHandlers({ kind: "status", id: status.id })}
    >
      {/* 保留无障碍与 DOM 读出契约（闸门 55），视觉上仅呈现无底大图标 + 右下角数字圆标 */}
      <span className="sr-only">
        {status.name}
        {showCount ? ` ${status.stacks}` : ""}
      </span>
      {iconUrl ? (
        <img className="status-chip__icon" src={iconUrl} alt="" draggable={false} />
      ) : (
        <span className="status-chip__fallback">{status.name.slice(0, 2)}</span>
      )}
      {showCount && (
        <span
          className={`status-chip__badge${status.stacks < 0 ? " is-negative" : ""}`}
          data-status-count
          aria-hidden="true"
        >
          {status.stacks}
        </span>
      )}
    </span>
  );
}

export const TYPE_SCALE = {
  hand: { title: 11, rules: 0 },
  selected: { title: 15, rules: 12 },
  detail: { title: 20, rules: 14 },
} as const;

export const COMPACT_BELOW_PX = 44;

export interface TextOverlayProps {
  scene: CombatView;
  liftedSlot: number;
  hoverCardSlot: number;
  detailSlot: number;
  modalOpen: boolean;
  onCloseDetail: () => void;
}

export function TextOverlay({
  scene,
  liftedSlot,
  hoverCardSlot,
  detailSlot,
  modalOpen,
  onCloseDetail,
}: TextOverlayProps) {
  const layerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const slot = detailSlot >= 0 ? detailSlot : liftedSlot >= 0 ? liftedSlot : hoverCardSlot;
    const card = slot >= 0 ? scene.hand[slot] : undefined;
    if (card) showTip({ kind: "card", id: card.defId });
    else hideTip();
  }, [detailSlot, liftedSlot, hoverCardSlot, scene.hand]);

  useEffect(() => () => hideTip(), []);

  useEffect(() => {
    let raf = 0;
    const tick = () => {
      raf = requestAnimationFrame(tick);
      const layer = layerRef.current;
      if (!layer) return;
      const bySlot = new Map(layout.cards.map((card) => [card.slot, card]));
      for (const node of Array.from(layer.querySelectorAll<HTMLElement>("[data-card]"))) {
        const slot = Number(node.dataset.card);
        const screen = bySlot.get(slot);
        if (!screen) continue;
        const compact = screen.visibleW < COMPACT_BELOW_PX && !screen.lifted;
        const anchorX = compact ? screen.hitX : screen.x;
        const rotRad = compact ? 0 : -(screen.angle ?? 0);
        node.style.transform = `translate3d(${anchorX}px, ${screen.y}px, 0) translate(-50%, -50%) rotate(${rotRad}rad)`;
        node.style.width = `${Math.min(screen.faceW, screen.visibleW)}px`;
        node.style.height = `${compact ? screen.h : (screen.faceH ?? screen.h)}px`;
        node.style.zIndex = String(screen.lifted ? 30 : slot === hoverCardSlot ? 25 : 10 + slot);
        node.classList.toggle("is-compact", compact);
      }
      if (layout.regions) {
        document.documentElement.style.setProperty(
          "--hint-top",
          `${Math.round(layout.regions.hudBottom + 6)}px`
        );
      }
      const heroNode = layer.querySelector<HTMLElement>("[data-hero-status]");
      if (heroNode && layout.hero) {
        heroNode.style.transform = `translate3d(${layout.hero.x}px, ${layout.hero.y - 114}px, 0) translate(-50%, -100%)`;
      }
      for (const node of Array.from(layer.querySelectorAll<HTMLElement>("[data-enemy]"))) {
        const slot = Number(node.dataset.enemy);
        const enemy = layout.enemies.find((candidate) => candidate.slot === slot);
        if (!enemy) continue;
        node.style.transform = `translate3d(${enemy.x}px, ${enemy.y - enemy.r - 24}px, 0) translate(-50%, -50%)`;
      }
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, []);

  return (
    <div className="text-layer" ref={layerRef} aria-hidden={modalOpen}>
      {scene.hand.map((card, index) => {
        const selected = index === liftedSlot;
        const hovered = index === hoverCardSlot;
        const showRules = selected && detailSlot < 0;
        return (
          <div
            key={`${card.id}-${index}`}
            className={`card-text${selected ? " is-selected" : ""}${hovered ? " is-hovered" : ""}`}
            data-card={index}
            data-kind={card.kind}
          >
            <div
              className={`card-text__cost${card.costState && card.costState !== "normal" ? ` is-${card.costState}` : ""}`}
              style={{ fontSize: `${selected ? 13 : 11}px` }}
            >
              {card.cost === "-" ? "—" : card.cost}
            </div>
            {/* 直接渲染 2D 矢量卡面插画（不再画旧版字母缩略方块） */}
            <div className="card-text__art" data-card-art>
              <Badge
                look={badgeLook("cards", card.defId)}
                variant="card-art"
                size={selected ? "lg" : "md"}
                upgraded={card.defId.endsWith("+")}
                title={card.defId}
              />
            </div>
            <div
              className="card-text__title"
              data-title
              style={{ fontSize: `${selected ? TYPE_SCALE.selected.title : TYPE_SCALE.hand.title}px` }}
            >
              {card.name}
            </div>
            {showRules && (
              <div
                className="card-text__rules"
                data-rules
                style={{ fontSize: `${TYPE_SCALE.selected.rules}px` }}
              >
                {card.rules}
              </div>
            )}
          </div>
        );
      })}

      {scene.enemies.map((enemy) => (
        <div key={enemy.id} className="enemy-label" data-enemy={enemy.slot}>
          <span className="enemy-label__name">{enemy.name}</span>
          <span className="enemy-label__hp">
            {enemy.hp}/{enemy.hpMax}
          </span>
          {enemy.block > 0 && (
            <span className="enemy-label__block" data-enemy-block={enemy.slot}>
              {`🛡 ${enemy.block}`}
            </span>
          )}
          <span className="enemy-label__intent">{enemy.intent}</span>
          {enemy.statuses.length > 0 && (
            <span className="enemy-label__status" data-enemy-status={enemy.slot}>
              {enemy.statuses.map((status) => (
                <StatusIconChip key={status.id} status={status} />
              ))}
            </span>
          )}
        </div>
      ))}

      {scene.hero.statuses.length > 0 && (
        <div className="hero-status" data-hero-status={scene.hero.statuses.length}>
          {scene.hero.statuses.map((status) => (
            <StatusIconChip key={status.id} status={status} />
          ))}
        </div>
      )}

      {detailSlot >= 0 && <DetailCard card={scene.hand[detailSlot]} onClose={onCloseDetail} />}
    </div>
  );
}

function DetailCard({ card, onClose }: { card: ViewCard; onClose: () => void }) {
  return (
    <div className="detail-card" data-kind={card.kind}>
      <button type="button" className="detail-card__close" onClick={onClose} aria-label="关闭卡牌详情">
        ×
      </button>
      <div className="detail-card__art" data-detail-art>
        <Badge
          look={badgeLook("cards", card.defId)}
          variant="card-art"
          size="lg"
          upgraded={card.defId.endsWith("+")}
          title={card.defId}
        />
      </div>
      <div className="detail-card__title" style={{ fontSize: `${TYPE_SCALE.detail.title}px` }} data-detail-title>
        {card.name}
      </div>
      <div className="detail-card__cost">
        {card.cost === "-" ? "不可打出" : `费用 ${card.cost}`}
      </div>
      <div className="detail-card__rules" style={{ fontSize: `${TYPE_SCALE.detail.rules}px` }} data-detail-rules>
        {card.rules}
      </div>
    </div>
  );
}
