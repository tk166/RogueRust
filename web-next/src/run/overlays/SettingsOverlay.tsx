// 设置/诊断面板：种子、进阶、场景、对账、牌组、遗物、日志。
//
// ## 为什么把诊断放在玩家能看见的地方
//
// 这一版里"对账失败"和"未知相位"是**必须**让玩家看到的事实（否则界面会看起来正常地错下去）。
// 顶栏已经有一条红条，但详情（哪一条不一致、内核给了什么相位）需要一个落脚点。
// 所以设置面板同时也是诊断面板 —— 不是开发菜单，是**这一版的可观测性**。
//
// ## 交互
//
// * Esc / 关闭按钮收起；
// * 不提供"改状态"的按钮（没有隐藏的作弊入口：那会让闸门绕过整个路由）。

import { useState } from "react";
import { SCENE } from "../scene.js";
import type { RunState } from "../RunStore";

export interface SettingsOverlayProps {
  readonly state: RunState;
  readonly onClose: () => void;
  /** 动效偏好：`"on"` / `"off"` / `"auto"`（跟随系统）。 */
  readonly motion: "on" | "off" | "auto";
  readonly onMotionChange: (value: "on" | "off" | "auto") => void;
  /**
   * 导出当前这一局（内核写的档案文本）。
   *
   * §417：`reason` 是内核给的**真实**拒绝原因（`text === null` 时非空）。界面照它显示，
   * 不再把 null 一律猜成「战斗中不能导出」—— §416 之后战斗中**能**导，那句猜是假的。
   */
  readonly onExport: () => { text: string | null; reason: string | null };
  /** 从档案文本回档；返回内核的返回码与人话原因。 */
  readonly onImport: (text: string) => { code: number; message: string };
  /** 导出回放脚本（内核写）；`text === null` 时 `reason` 说明真实原因。 */
  readonly onExportReplay: () => { text: string | null; reason: string | null };
  /** §426：这个构建的 commit（`unknown` = 编译时读不到 git）。 */
  readonly buildCommit: string;
  /** 导入回放脚本并**逐步对拍**。 */
  readonly onImportReplay: (text: string) => { code: number; checked: number; diverged: number; message: string };
}

export function SettingsOverlay({
  state,
  onClose,
  motion,
  onMotionChange,
  onExport,
  onImport,
  onExportReplay,
  onImportReplay,
  buildCommit,
}: SettingsOverlayProps) {
  /** §416：战斗中吗（导出允许、导入会丢掉当前这场 ⇒ 要警告）。 */
  const inFight = state.scene.base === SCENE.combat;
  const [archive, setArchive] = useState("");
  const [importText, setImportText] = useState("");
  const [result, setResult] = useState<string | null>(null);
  const [replayOut, setReplayOut] = useState("");
  const [replayIn, setReplayIn] = useState("");
  const [replayResult, setReplayResult] = useState<string | null>(null);
  const { run, scene, pending } = state;
  return (
    <div className="run-overlay" data-settings>
      <div className="run-overlay-card run-settings">
        <header className="deck-select-head">
          <h3>设置与诊断</h3>
          {/*
            §426：把**构建的 commit** 摆在面板顶部。玩家报障时"你玩的哪个版本"就不用再问 ——
            回放脚本头里也带同一格，两边能对上。
          */}
          <p className="muted">
            Esc 关闭 · 构建 <span data-build-commit>{buildCommit}</span>
          </p>
        </header>

        <dl className="settings-grid">
          <div>
            <dt>种子</dt>
            <dd data-settings-seed>{state.seed}</dd>
          </div>
          <div>
            <dt>进阶</dt>
            <dd data-settings-ascension>{state.ascension}</dd>
          </div>
          <div>
            <dt>场景</dt>
            <dd data-settings-scene>{scene.base}</dd>
          </div>
          <div>
            <dt>相位</dt>
            <dd data-settings-pending>{pending}</dd>
          </div>
          <div>
            <dt>层数</dt>
            <dd>{run?.floor ?? 0}</dd>
          </div>
          <div>
            <dt>生命</dt>
            <dd>
              {run?.health ?? 0} / {run?.healthMax ?? 0}
            </dd>
          </div>
        </dl>

        {/* 动效开关：plan P6 要求"支持减少动态效果选项"。写 localStorage，下一场战斗生效
            （导演在挂载时读一次，中途切换会让正在播的动画突然消失）。 */}
        <section className="settings-section" data-settings-motion={motion}>
          <h4>动效</h4>
          <div className="settings-motion">
            {(["auto", "on", "off"] as const).map((value) => (
              <button
                key={value}
                type="button"
                className={motion === value ? "motion-option is-active" : "motion-option"}
                data-motion-option={value}
                onClick={() => onMotionChange(value)}
              >
                {value === "auto" ? "跟随系统" : value === "on" ? "开" : "关（省电/不晕）"}
              </button>
            ))}
          </div>
          <p className="muted">下一场战斗生效。</p>
        </section>

        <section className="settings-section" data-settings-violations={state.violations.length}>
          <h4>对账（{state.violations.length} 条）</h4>
          {state.violations.length === 0 ? (
            <p className="muted">一致。</p>
          ) : (
            <ul>
              {state.violations.map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          )}
        </section>

        <section className="settings-section" data-settings-relics={state.relics.length}>
          <h4>遗物（{state.relics.length}）</h4>
          <p className="muted">{state.relics.join("、") || "无"}</p>
        </section>

        <section className="settings-section" data-settings-potions={state.potions.length}>
          <h4>药水（{state.potions.length}）</h4>
          <p className="muted">{state.potions.join("、") || "无"}</p>
        </section>

        {/*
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
              两者都不含界面状态（悬停、展开、设置项），也不含内容本身 ——
              只带内容指纹，内容版本不同会被直接拒绝。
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
            恢复是直接写回，不重演历史。<b>战斗中不能存</b>：档案里没有战斗局面，回档会让敌人满血。
          </p>
          <div className="settings-archive-actions">
            <button
              type="button"
              data-archive-export
              onClick={() => {
                const { text, reason } = onExport();
                setArchive(text ?? "");
                setResult(
                  text === null ? (reason ?? "导出被拒绝（内核没给原因）") : `已导出 ${text.length} 字节`,
                );
              }}
            >
              导出这一局
            </button>
            <button
              type="button"
              data-archive-copy
              disabled={archive === ""}
              onClick={() => {
                void navigator.clipboard?.writeText(archive);
                setResult("已复制到剪贴板");
              }}
            >
              复制
            </button>
          </div>
          <textarea
            className="settings-archive-box"
            data-archive-out
            readOnly
            rows={4}
            value={archive}
            placeholder="点「导出这一局」之后，档案会出现在这里"
          />

          <textarea
            className="settings-archive-box"
            data-archive-in
            rows={4}
            value={importText}
            placeholder="把档案粘到这里，再点「回档」"
            onChange={(event) => setImportText(event.target.value)}
          />
          <div className="settings-archive-actions">
            <button
              type="button"
              data-archive-import
              disabled={importText.trim() === ""}
              onClick={() => {
                const outcome = onImport(importText.trim());
                setResult(`${outcome.message}（code ${outcome.code}）`);
              }}
            >
              回档
            </button>
            {result !== null && <span className="muted" data-archive-result>{result}</span>}
          </div>
        </section>

        {/*
          回放（`rd_run_script_*` / `rd_run_replay_*`）：与存档**不同** —— 存档描述"现在这一局"，
          脚本描述"这一局是怎么走到现在的"（每一步都带指纹）。导入时内核**逐步对拍**，
          所以"分叉在第几步"是可说的，不是"看起来不一样"。
        */}
        <section className="settings-section" data-settings-replay>
          <h4>
            回放 <span className="settings-tag">动作日志</span>
          </h4>
          <p className="muted">
            脚本自带 seed / 进阶 / 内容指纹，导入<b>不需要先开一局</b>；内容版本不同会被直接拒绝。
            <b>战斗中也能导</b>：战斗内每一步（出哪张牌、打谁、结束回合）都在日志里。
          </p>
          <div className="settings-archive-actions">
            <button
              type="button"
              data-replay-export
              onClick={async () => {
                const { text, reason } = onExportReplay();
                setReplayOut(text ?? "");
                if (text === null) {
                  // §417：以前这里写死「战斗中不能导出」——§416 起那是假的（战斗中能导）。
                  setReplayResult(reason ?? "导出被拒绝（内核没给原因）");
                  return;
                }
                // "导出（至剪贴板）"：先尝试写剪贴板，失败也把文本留在下面的框里。
                let copied = false;
                try {
                  await navigator.clipboard?.writeText(text);
                  copied = true;
                } catch {
                  copied = false;
                }
                setReplayResult(`已导出 ${text.length} 字节${copied ? "，已复制到剪贴板" : "（剪贴板不可用，请手动复制下面的文本）"}`);
              }}
            >
              导出回放（至剪贴板）
            </button>
            {/*
              §427：**写到文件**。本机开发服务器（`serve.mjs`）的 `POST /__replay` 会把脚本
              落到 `.git/replays/`（天生不被 git 跟踪）。玩家只要把路径贴出来，就不必再复制
              一整段脚本文本 —— 省的是上下文，也是"人工转抄丢字符"这一类错误。
              静态托管没有这个端点 ⇒ 退回剪贴板并说明原因。
            */}
            <button
              type="button"
              data-replay-file
              onClick={async () => {
                const { text, reason } = onExportReplay();
                setReplayOut(text ?? "");
                if (text === null) {
                  setReplayResult(reason ?? "导出被拒绝（内核没给原因）");
                  return;
                }
                try {
                  const response = await fetch("/__replay", { method: "POST", body: text });
                  if (!response.ok) throw new Error(`HTTP ${response.status}`);
                  const body = (await response.json()) as { path?: string; bytes?: number };
                  setReplayResult(`已写入 ${body.path ?? "?"}（${body.bytes ?? text.length} 字节）`);
                } catch (error) {
                  setReplayResult(
                    `写文件失败（${error instanceof Error ? error.message : String(error)}）· ` +
                      "这个部署没有本机服务器，请用左边的剪贴板导出"
                  );
                }
              }}
            >
              导出回放（到文件）
            </button>
            <button
              type="button"
              data-replay-copy
              disabled={replayOut === ""}
              onClick={async () => {
                try {
                  await navigator.clipboard?.writeText(replayOut);
                  setReplayResult("已复制到剪贴板");
                } catch {
                  setReplayResult("剪贴板不可用，请手动复制");
                }
              }}
            >
              再复制一次
            </button>
          </div>
          <textarea
            className="settings-archive-box"
            data-replay-out
            readOnly
            rows={4}
            value={replayOut}
            placeholder="点「导出回放」之后，脚本会出现在这里（头部是 RDR1,S,seed,asc,内容指纹）"
          />

          <textarea
            className="settings-archive-box"
            data-replay-in
            rows={4}
            value={replayIn}
            placeholder="把回放脚本粘到这里，再点「导入回放」——内核会逐步重演并对拍"
            onChange={(event) => setReplayIn(event.target.value)}
          />
          <div className="settings-archive-actions">
            <button
              type="button"
              data-replay-import
              disabled={replayIn.trim() === ""}
              onClick={() => {
                const outcome = onImportReplay(replayIn.trim());
                setReplayResult(outcome.message);
              }}
            >
              导入回放（逐步对拍）
            </button>
            {replayResult !== null && (
              <span className="muted" data-replay-result>
                {replayResult}
              </span>
            )}
          </div>
          {/*
            §416：战斗内的每一步现在也进脚本（`play` / `end_turn` + 战斗哈希），所以
            **战斗中也能导出**——这是复现战斗内 bug 的唯一材料。但**导入**会从开局重跑，
            当前这场会丢掉，所以在这里明确警告一次（不做弹窗，避免"点不动"的模态）。
          */}
          {inFight && (
            <p className="muted" data-replay-midfight>
              ⚠️ 现在在战斗中：<b>导出</b>回放可以，而且正好用来复现战斗内的 bug；
              但<b>导入</b>会从开局重跑，当前这一场会丢掉（战斗中也不能存档）。
            </p>
          )}
        </section>

        <section className="settings-section">
          <h4>最近日志</h4>
          <ul className="settings-log">
            {state.log.slice(-8).map((entry) => (
              <li key={entry.seq} className={`is-${entry.kind}`}>
                {entry.text}
              </li>
            ))}
          </ul>
        </section>

        <button type="button" data-settings-close onClick={onClose}>
          关闭
        </button>
      </div>
    </div>
  );
}
