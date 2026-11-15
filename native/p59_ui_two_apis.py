# -*- coding: utf-8 -*-
"""§417：在 UI 里把「存档 vs 回放」讲清楚，并让拒绝照实说原因。

根因（本轮查出来的）：
  SettingsOverlay 把 `onExportReplay()` 返回的 `null` 一律写成
  「导出被拒绝（战斗中不能导出：一场战斗只有结果进脚本）」——那是 §416 之前的语义。
  实测（native/_dbg_midfight.mjs）：干净局进战斗，内核导出 166 B，能回放 4 步 code 0。
  ⇒ 界面在**说假话**，而且闸门 51 第 7 节断言的也是旧语义（它测到的 null 其实是
    `replayed` 分支，不是战斗）——断言存在 ≠ 断言生效。
"""

import io
import sys

def patch(path, pairs, label):
    src = io.open(path, encoding="utf-8").read()
    for old, new in pairs:
        n = src.count(old)
        assert n == 1, f"{label}: 锚点命中 {n} 次（应为 1）\n---\n{old[:200]}"
        src = src.replace(old, new)
    io.open(path, "w", encoding="utf-8", newline="\n").write(src)
    print(f"ok {label}")

# ── 1. RunStore：记住"最近一次导出被拒的真实原因" ────────────────────────────
patch("web-next/src/run/RunStore.ts", [
    (
        "  private replayed = false;\n",
        """  private replayed = false;
  /**
   * 最近一次「导出被拒」的**真实原因**（`null` = 上一次导出成功）。
   *
   * 为什么需要它：设置面板以前把 `null` 一律写成「战斗中不能导出」，而 §416 之后战斗中
   * **能**导 —— 那句话从那时起就是错的（实测：干净局进战斗导出 166 B、回放 4 步 code 0）。
   * 拒绝只有三种（没有局 / 回放之后 journal 为空 / 脚本缓冲不够），界面必须照实说，不能猜。
   */
  private exportRefusal: string | null = null;
""",
    ),
    (
        """  exportArchive(): string | null {
    const len = this.host.archiveFill();
    if (len <= 0) {
      this.note(`导出失败：${this.host.lastError() || `code ${len}`}`, "warn");
      this.refresh();
      return null;
    }
    const text = this.host.readArchive(len);""",
        """  exportArchive(): string | null {
    const len = this.host.archiveFill();
    if (len <= 0) {
      this.exportRefusal = this.host.lastError() || `内核拒绝（code ${len}）`;
      this.note(`导出失败：${this.exportRefusal}`, "warn");
      this.refresh();
      return null;
    }
    this.exportRefusal = null;
    const text = this.host.readArchive(len);""",
    ),
    (
        """  exportReplay(): string | null {
    if (this.replayed) {
      this.note("回放之后这一局没有脚本（回放期间内核不记账）—— 要留档请用「导出这一局」", "warn");
      this.refresh();
      return null;
    }
    const len = this.host.scriptFill();
    if (len <= 0) {
      this.note(`导出回放失败：${this.host.lastError() || `code ${len}`}`, "warn");
      this.refresh();
      return null;
    }
    const text = this.host.readScript(len);""",
        """  exportReplay(): string | null {
    if (this.replayed) {
      this.exportRefusal =
        "回放之后这一局没有脚本（回放期间内核不记账）—— 要留档请用「导出这一局」";
      this.note(this.exportRefusal, "warn");
      this.refresh();
      return null;
    }
    const len = this.host.scriptFill();
    if (len <= 0) {
      this.exportRefusal = this.host.lastError() || `内核拒绝（code ${len}）`;
      this.note(`导出回放失败：${this.exportRefusal}`, "warn");
      this.refresh();
      return null;
    }
    this.exportRefusal = null;
    const text = this.host.readScript(len);""",
    ),
    (
        """  exportReplay(): string | null {""",
        """  /** 最近一次导出被拒的原因（`null` = 上一次导出成功）。界面照它显示，不再猜。 */
  exportRefusalReason(): string | null {
    return this.exportRefusal;
  }

  exportReplay(): string | null {""",
    ),
    # 旧的重复 doc 注释（两段叠在一起，且第一段还说"战斗中拒绝"）
    (
        """  /**
   * 导出回放脚本；`null` = 内核拒绝（战斗中 / 没有局 / 哈希缓冲不够）。
   *
   * 与存档**不同**：存档描述"现在这一局"，脚本描述"这一局是怎么走到现在的"（每步都带指纹）。
   */
  /**
   * 导出回放脚本（§416 起**战斗中也能导**）。""",
        """  /**
   * 导出回放脚本（§416 起**战斗中也能导**）。""",
    ),
], "RunStore.ts")

# ── 2. RunApp：把原因一起交给面板 ────────────────────────────────────────────
patch("web-next/src/run/RunApp.tsx", [
    (
        "          onExport={() => store.exportArchive()}",
        "          onExport={() => ({ text: store.exportArchive(), reason: store.exportRefusalReason() })}",
    ),
    (
        "          onExportReplay={() => store.exportReplay()}",
        "          onExportReplay={() => ({ text: store.exportReplay(), reason: store.exportRefusalReason() })}",
    ),
], "RunApp.tsx")

print("part 1 done")
