// Syncs verified 2D transparent SVGs (414) and 3D cel-shaded GLBs (62) from
// E:\Vibe\261206-RogueRustArt into web-next/public/assets/ for Vite builds & dev server.

import { cpSync, existsSync, mkdirSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const WEB_NEXT = resolve(HERE, "..");
const ART_ROOT = process.env.ROGUERUST_ART_ROOT || resolve(WEB_NEXT, "..", "..", "261206-RogueRustArt");
const DST_ROOT = join(WEB_NEXT, "public", "assets");

function copyExt(srcDir, dstDir, ext) {
  if (!existsSync(srcDir)) throw new Error(`Missing source art directory: ${srcDir}`);
  mkdirSync(dstDir, { recursive: true });
  let count = 0;
  for (const name of readdirSync(srcDir)) {
    if (!name.toLowerCase().endsWith(ext)) continue;
    cpSync(join(srcDir, name), join(dstDir, name), { force: true });
    count += 1;
  }
  return count;
}

const stats = {
  card: copyExt(join(ART_ROOT, "svg", "card"), join(DST_ROOT, "svg", "card"), ".svg"),
  relic: copyExt(join(ART_ROOT, "svg", "relic"), join(DST_ROOT, "svg", "relic"), ".svg"),
  potion: copyExt(join(ART_ROOT, "svg", "potion"), join(DST_ROOT, "svg", "potion"), ".svg"),
  status: copyExt(join(ART_ROOT, "svg", "status"), join(DST_ROOT, "svg", "status"), ".svg"),
  glb: copyExt(join(ART_ROOT, "3d", "final"), join(DST_ROOT, "3d"), ".glb"),
};

console.log(
  `[sync-art] Synced 2D SVGs (card=${stats.card}, relic=${stats.relic}, potion=${stats.potion}, status=${stats.status}) + 3D GLBs (${stats.glb}) -> ${DST_ROOT}`
);
