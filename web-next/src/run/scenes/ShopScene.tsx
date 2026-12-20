// 商店（`SC-05`，`pending == 2`）：四类货架 + 一次删卡服务。
// 改动要点：卡牌与无色牌货架直接展示完整的 2D 实体卡面图（含费用、矢量插画、种类/稀有度、规则说明与价格），
// 遗物与药水货架展示清晰的大尺寸 2D SVG 图标与价格。

import { Badge } from "../../assets/Badge.js";
import { FullCardFace } from "../../assets/CardFace.js";
import { badgeLook, type BadgeKind } from "../../assets/registry.js";
import { displayName, displayText } from "../../i18n/index.js";
import { removalUsable, type ShelfRow } from "../models.js";
import { tipHandlers, type TipKind, type TipRequest } from "../overlays/tipStore.js";

export interface ShopShelfView {
  readonly kind: "card" | "relic" | "potion" | "colorless";
  readonly title: string;
  readonly rows: readonly ShelfRow[];
}

export interface ShopSceneProps {
  readonly gold: number;
  readonly shelves: readonly ShopShelfView[];
  readonly removePrice: number;
  readonly removalAvailable: number;
  readonly onBuy: (kind: ShopShelfView["kind"], slot: number) => void;
  readonly onRemove: () => void;
  readonly onLeave: () => void;
  readonly busy?: boolean;
}

function badgeKindOf(kind: ShopShelfView["kind"]): BadgeKind {
  switch (kind) {
    case "card":
    case "colorless":
      return "cards";
    case "relic":
      return "relics";
    default:
      return "potions";
  }
}

function tipKindOf(kind: ShopShelfView["kind"]): TipKind {
  switch (kind) {
    case "card":
    case "colorless":
      return "card";
    case "relic":
      return "relic";
    default:
      return "potion";
  }
}

function shelfName(kind: ShopShelfView["kind"], id: string): string {
  switch (kind) {
    case "card":
    case "colorless":
      return displayName("cards", id);
    case "relic":
      return displayName("relics", id);
    case "potion":
      return displayName("potions", id);
    default:
      return id;
  }
}

export function ShopScene({
  gold,
  shelves,
  removePrice,
  removalAvailable,
  onBuy,
  onRemove,
  onLeave,
  busy = false,
}: ShopSceneProps) {
  const canRemove = removalUsable(removalAvailable, removePrice, gold);
  const tip = (request: TipRequest) => tipHandlers(request);
  return (
    <section className="scene scene-shop" data-scene="SC-05">
      <header className="scene-head">
        <h2>商店</h2>
        <p className="scene-sub">
          金币 {gold}
          {removalAvailable === 0 ? " · 这家店的删卡服务已经用过了" : ""}
        </p>
      </header>

      {shelves.map((shelf) => {
        const isCardShelf = shelf.kind === "card" || shelf.kind === "colorless";
        return (
          <div className="shop-shelf" data-shelf={shelf.kind} key={shelf.kind}>
            <h3 className="shop-shelf-title">{shelf.title}</h3>
            <div className={isCardShelf ? "shop-card-grid" : "shop-item-grid"}>
              {shelf.rows.map((row) => {
                const sold = !row.forSale;
                const blocked = !sold && (!row.room || !row.affordable);
                const why = sold
                  ? "已售出"
                  : !row.room
                    ? "腰带满了"
                    : !row.affordable
                      ? `金币不够（还差 ${row.price - gold}）`
                      : undefined;

                if (isCardShelf) {
                  return (
                    <button
                      key={row.slot}
                      type="button"
                      className={[
                        "shop-card-slot",
                        sold ? "is-sold" : "",
                        blocked ? "is-unaffordable" : "",
                      ]
                        .filter(Boolean)
                        .join(" ")}
                      data-shop-buy={`${shelf.kind}:${row.slot}`}
                      data-price={row.price}
                      data-sold={sold ? "1" : "0"}
                      data-affordable={row.affordable ? "1" : "0"}
                      data-room={row.room ? "1" : "0"}
                      title={why}
                      disabled={busy || sold || !row.room}
                      {...tip({
                        kind: tipKindOf(shelf.kind),
                        id: row.id,
                        note: sold ? "已售出" : `${row.price} ◈`,
                      })}
                      onClick={() => onBuy(shelf.kind, row.slot)}
                    >
                      {sold ? (
                        <div className="shop-card-sold">已售出</div>
                      ) : (
                        <FullCardFace id={row.id} colorless={shelf.kind === "colorless"} />
                      )}
                      <div className="shop-card-footer">
                        <span className="shop-row-price">{sold ? "—" : `${row.price} ◈`}</span>
                        {blocked && <span className="shop-row-why muted">{why}</span>}
                      </div>
                    </button>
                  );
                }

                // 遗物 / 药水货架：大尺寸 2D SVG 图标 + 名称 + 简述 + 价格
                const desc = displayText(badgeKindOf(shelf.kind), row.id) || "";
                return (
                  <button
                    key={row.slot}
                    type="button"
                    className={[
                      "shop-row shop-row--item",
                      sold ? "is-sold" : "",
                      blocked ? "is-unaffordable" : "",
                    ]
                      .filter(Boolean)
                      .join(" ")}
                    data-shop-buy={`${shelf.kind}:${row.slot}`}
                    data-price={row.price}
                    data-sold={sold ? "1" : "0"}
                    data-affordable={row.affordable ? "1" : "0"}
                    data-room={row.room ? "1" : "0"}
                    title={why}
                    disabled={busy || sold || !row.room}
                    {...tip({
                      kind: tipKindOf(shelf.kind),
                      id: row.id,
                      note: sold ? "已售出" : `${row.price} ◈`,
                    })}
                    onClick={() => onBuy(shelf.kind, row.slot)}
                  >
                    <span className="shop-item-main">
                      {!sold && (
                        <Badge look={badgeLook(badgeKindOf(shelf.kind), row.id)} size="md" title={row.id} />
                      )}
                      <span className="shop-item-text">
                        <span className="shop-row-name">
                          {sold ? "已售出" : shelfName(shelf.kind, row.id)}
                        </span>
                        {!sold && desc && <span className="shop-item-desc muted">{desc}</span>}
                      </span>
                    </span>
                    <span className="shop-item-right">
                      <span className="shop-row-price">{sold ? "—" : `${row.price} ◈`}</span>
                      {blocked && <span className="shop-row-why muted">{why}</span>}
                    </span>
                  </button>
                );
              })}
              {shelf.rows.length === 0 && <p className="muted">这一排今天没货。</p>}
            </div>
          </div>
        );
      })}

      <div className="shop-service" data-shop-remove={removalAvailable}>
        <div>
          <h3 className="shop-shelf-title">删卡服务</h3>
          <p className="muted">
            {removalAvailable === 0
              ? "这家店已经用过了（每家店一次）"
              : `把一张牌永久移出牌组 · ${removePrice} 金币`}
          </p>
        </div>
        <button
          type="button"
          data-shop-remove-button
          disabled={busy || !canRemove}
          onClick={onRemove}
        >
          {removalAvailable === 0 ? "不可用" : canRemove ? "删一张牌" : "金币不够"}
        </button>
      </div>

      <button type="button" className="primary" data-shop-leave onClick={onLeave} disabled={busy}>
        离开商店
      </button>
    </section>
  );
}
