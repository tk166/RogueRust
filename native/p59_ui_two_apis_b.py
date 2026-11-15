# -*- coding: utf-8 -*-
"""§417 第 2 部分：设置面板里把「存档 vs 回放」讲清楚。

⚠️ JSX 文本里的 `**` 不是 markdown，会**原样显示星号**（现存 `<p>…**不需要先开一局**…</p>`
就是这个 bug）。所以这里一律用 <b> 或「」。
"""

import io

def patch(path, pairs, label):
    src = io.open(path, encoding="utf-8").read()
    for old, new in pairs:
        n = src.count(old)
        assert n == 1, f"{label}: 锚点命中 {n} 次（应为 1）\n---\n{old[:240]}"
        src = src.replace(old, new)
    io.open(path, "w", encoding="utf-8", newline="\n").write(src)
    print(f"ok {label}")

# ── 先把 RunStore 里挤歪的 doc 注释归位 ──────────────────────────────────────
patch("web-next/src/run/RunStore.ts", [
    (
        """  /**
   * 导出回放脚本（§416 起**战斗中也能导**）。
   *
   * 以前内核拒绝战斗中导出（"一场战斗只有结果进脚本"），现在 `rd_env_step` 把战斗内的每一步
   * 都写进日志 ⇒ 战斗中的脚本能**原样回放**。玩家报的战斗内 bug 就靠它复现。
   */
  /** 最近一次导出被拒的原因（`null` = 上一次导出成功）。界面照它显示，不再猜。 */
  exportRefusalReason(): string | null {
    return this.exportRefusal;
  }

  exportReplay(): string | null {""",
        """  /** 最近一次导出被拒的原因（`null` = 上一次导出成功）。界面照它显示，不再猜。 */
  exportRefusalReason(): string | null {
    return this.exportRefusal;
  }

  /**
   * 导出回放脚本（§416 起**战斗中也能导**）。
   *
   * 以前内核拒绝战斗中导出（"一场战斗只有结果进脚本"），现在 `rd_env_step` 把战斗内的每一步
   * 都写进日志 ⇒ 战斗中的脚本能**原样回放**。玩家报的战斗内 bug 就靠它复现。
   */
  exportReplay(): string | null {""",
    ),
], "RunStore.ts doc")

# ── 面板 ────────────────────────────────────────────────────────────────────
patch("web-next/src/run/overlays/SettingsOverlay.tsx", [
    # 1) props：导出回调带原因
    (
        """  /** 导出当前这一局（内核写的档案文本）；`null` = 拒绝（战斗中/没有局）。 */
  readonly onExport: () => string | null;""",
        """  /**
   * 导出当前这一局（内核写的档案文本）。
   *
   * §417：`reason` 是内核给的**真实**拒绝原因（`text === null` 时非空）。界面照它显示，
   * 不再把 null 一律猜成「战斗中不能导出」—— §416 之后战斗中**能**导，那句猜是假的。
   */
  readonly onExport: () => { text: string | null; reason: string | null };""",
    ),
    (
        """  /** 导出回放脚本（内核写）；`null` = 拒绝（战斗中/没有局）。 */
  readonly onExportReplay: () => string | null;""",
        """  /** 导出回放脚本（内核写）；`text === null` 时 `reason` 说明真实原因。 */
  readonly onExportReplay: () => { text: string | null; reason: string | null };""",
    ),
    # 2) 新增「该用哪个」一节 + 存档节头
    (
        """        {/* 存档 / 回档（第十五轮 Review §6）：默认入口切到新 UI 之后，这一条从"可以没有"
            变成"必须有"——否则玩家刷新一下就丢局。 */}
        <section className="settings-section" data-settings-archive>
          <h4>存档</h4>""",
        """        {/*
          §417：存档与回放是**两件事**，界面必须当场说清（玩家问过「这两个有什么区别」）。
          这里只解释一次，下面两节各自只留一句定位 —— 两处讲同一件事必然漂。
        */}
        <section className="settings-section" data-settings-which>
          <h4>该用哪个</h4>
          <ul className="settings-which">
            <li>
              <b>存档 = 现在在哪</b>（状态快照）：牌组、遗物、血量、金币、地图、随机数位置。
              恢复是<b>一步写回、不重算</b> —— 快，但发现不了内核 bug。
            </li>
            <li>
              <b>回放 = 怎么走到这的</b>（动作日志）：每一步动作 + 指纹。导入时内核
              <b>逐步重演并对拍</b>，分叉会报在第几步 —— 这是复现问题的材料。
            </li>
            <li>
              <b>想继续玩 / 备份</b> → 导出这一局；<b>想复现问题</b> → 导出回放。
            </li>
            <li className="muted">
              两者都不含界面状态（悬停、展开、设置项），也不含内容本身 —— 只带内容指纹，
              内容版本不同会被直接拒绝。
            </li>
          </ul>
        </section>

        {/* 存档 / 回档（第十五轮 Review §6）：默认入口切到新 UI 之后，这一条从"可以没有"
            变成"必须有"——否则玩家刷新一下就丢局。 */}
        <section className="settings-section" data-settings-archive>
          <h4>
            存档 <span className="settings-tag">状态快照</span>
          </h4>
          <p className="muted">
            恢复是直接写回，不重演历史。<b>战斗中不能存</b>：档案里没有战斗局面，
            回档会让敌人满血。
          </p>""",
    ),
    # 3) 存档导出：用真实原因
    (
        """                const text = onExport();
                setArchive(text ?? "");
                setResult(text === null ? "导出被拒绝（战斗中不能存档）" : `已导出 ${text.length} 字节`);""",
        """                const { text, reason } = onExport();
                setArchive(text ?? "");
                setResult(
                  text === null ? (reason ?? "导出被拒绝（内核没给原因）") : `已导出 ${text.length} 字节`,
                );""",
    ),
    # 4) 回放节头 + 定位说明
    (
        """        <section className="settings-section" data-settings-replay>
          <h4>回放</h4>""",
        """        <section className="settings-section" data-settings-replay>
          <h4>
            回放 <span className="settings-tag">动作日志</span>
          </h4>
          <p className="muted">
            脚本自带 seed / 进阶 / 内容指纹，导入<b>不需要先开一局</b>；内容版本不同会被直接拒绝。
            <b>战斗中也能导</b>：战斗内每一步（出哪张牌、打谁、结束回合）都在日志里。
          </p>""",
    ),
    # 5) 回放导出：用真实原因（这里是本轮查出来的"界面说假话"）
    (
        """                const text = onExportReplay();
                setReplayOut(text ?? "");
                if (text === null) {
                  setReplayResult("导出被拒绝（战斗中不能导出：一场战斗只有结果进脚本）");
                  return;
                }""",
        """                const { text, reason } = onExportReplay();
                setReplayOut(text ?? "");
                if (text === null) {
                  // §417：以前这里写死「战斗中不能导出」——§416 起那是假的（战斗中能导）。
                  setReplayResult(reason ?? "导出被拒绝（内核没给原因）");
                  return;
                }""",
    ),
    # 6) placeholder 里的 markdown 星号
    (
        '            placeholder="把回放脚本粘到这里，再点「导入回放」——内核会**逐步对拍**"',
        '            placeholder="把回放脚本粘到这里，再点「导入回放」——内核会逐步重演并对拍"',
    ),
    # 7) 尾部重复的说明（已移到节头）+ 战斗中的警告改成准确说法
    (
        """          <p className="muted">
            脚本自带 seed / 进阶 / 内容指纹，所以导入**不需要先开一局**；内容版本不同会被直接拒绝。
          </p>
          {/*
            §416：战斗内的每一步现在也进脚本（`play` / `end_turn` + 战斗哈希），所以
            **战斗中也能导出**——这是复现战斗内 bug 的唯一材料。但**导入**会从开局重跑，
            当前这场会丢掉，所以在这里明确警告一次（不做弹窗，避免"点不动"的模态）。
          */}
          {inFight && (
            <p className="muted" data-replay-midfight>
              ⚠️ 现在在战斗中：**导出**回放可以（里面含战斗内每一步，正好用来复现战斗内的 bug）；
              但**导入**会从开局重跑，当前这一场会丢掉。
            </p>
          )}""",
        """          {/*
            §416：战斗内的每一步现在也进脚本（`play` / `end_turn` + 战斗哈希），所以
            **战斗中也能导出**——这是复现战斗内 bug 的唯一材料。但**导入**会从开局重跑，
            当前这场会丢掉，所以在这里明确警告一次（不做弹窗，避免"点不动"的模态）。
          */}
          {inFight && (
            <p className="muted" data-replay-midfight>
              ⚠️ 现在在战斗中：<b>导出</b>回放可以，而且正好用来复现战斗内的 bug；
              但<b>导入</b>会从开局重跑，当前这一场会丢掉（战斗中也不能存档）。
            </p>
          )}""",
    ),
], "SettingsOverlay.tsx")

# ── CSS ─────────────────────────────────────────────────────────────────────
patch("web-next/src/run/run.css", [
    (
        """/* 存档 / 回档（第十五轮 Review §6）：默认入口切到新 UI 之后这一块是必需品 */
.settings-archive-actions {""",
        """/* 设置里「存档 vs 回放」的定位标签（§417）：玩家问过这两个接口的区别，界面要当场说清。 */
.settings-tag {
  display: inline-block;
  margin-left: 6px;
  padding: 1px 6px;
  border-radius: 999px;
  border: 1px solid var(--line);
  background: var(--panel-2);
  color: var(--muted);
  font-size: 10px;
  font-weight: 400;
  vertical-align: middle;
}

/* 「该用哪个」：四行清单，靠间距而不是边框区分（面板里已经全是边框）。 */
.settings-which {
  display: grid;
  gap: 5px;
  margin: 0;
  padding-left: 18px;
  font-size: 12px;
  line-height: 1.5;
}

/* 存档 / 回档（第十五轮 Review §6）：默认入口切到新 UI 之后这一块是必需品 */
.settings-archive-actions {""",
    ),
], "run.css")

print("part 2 done")
