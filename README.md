# RogueRust

一个基于 **Rust (`no_std` → WebAssembly)** 与 **Three.js / React Three Fiber** 构建的《杀戮尖塔》风格卡牌 Roguelike 工程 Showcase：**确定性战斗内核 + 三幕运行层 + 内容编译器 + 三渲二 3D/2D 完整美术前端 + 62 道聚合验证闸门**。

### 🎮 在线试玩（GitHub Pages 纯静态部署）

> **👉 [https://tk166.github.io/RogueRust/](https://tk166.github.io/RogueRust/)**
>
> 纯静态网页（HTML/JS/CSS + 仅 **1.32 MB** 单线程 WASM 内核 + 2D/3D 美术资产），无需后端、打开浏览器即玩；由 [.github/workflows/pages.yml](.github/workflows/pages.yml) 自动发布 `web-next/dist/`。

---

## ✨ Showcase 特性一览

* **完整铁甲战士（Ironclad）三幕玩法**：75 张红卡 + 无色 / 诅咒 / 状态（295 张含升级卡行）、61 种怪物、64 场遭遇、152 件遗物、33 种药水、36 个事件、Ascension A0–A20、塔底祝福 / 地图 / 战斗 / 奖励 / 商店 / 篝火 / 宝箱 / Boss 换幕全流程打通。
* **嵌入式风格确定性 Rust 内核（`rd-core` + `rd-run` → `rd_wasm.wasm` 仅 1.32 MB）**：内核延续嵌入式开发约束——`no_std`、零堆分配、纯整数定点运算、`forbid(unsafe_code)`、命名随机流与状态指纹，将完整三幕规则与内容镜像直接打包进 **1.32 MB**（1,383,757 B）的单体 WASM；同一种子 + 同一串操作逐字节复现，支持单行存档导入/导出与 `RDR1` 回放校验，同时兼容 RISC-V 裸机编译与 Python RL 环境（`ctypes`）。
* **定制 2D + 3D 美术全量接入**：
  * **3D 三渲二角色**：鲸鱼娘主角（`hero_whale_girl.glb`，7 套战斗动画）与全部 **61 种敌人 GLB**，统一采用 2.5 阶粉彩赛璐璐着色器 + 平滑法线描边 + 24fps 漫画定格动画。
  * **2D 透明矢量资产**：全量 **414 张透明 SVG**（卡牌、遗物、药水、可见状态图标），无底色直接贴合于全站统一的低饱和粉彩牌面（攻击 / 技能 / 能力 / 无色 / 诅咒）。
  * **风格化战斗画布**：按幕数（1–3 幕）× 战斗类型（普通 / 精英 / Boss）提供 9 套预制色彩渐变画布与竞技场地台。
  * **清晰战斗交互**：无底大号状态图标 + 右下角圆圈层数角标、独立防误触大号 `END TURN` 按钮、全量 61 怪中文译名与悬浮卡牌/遗物/药水/状态详情。

> **口径说明**：本工程仅聚焦**铁甲战士（Ironclad）单角色三幕骨架**；其他角色（静默猎手 / 故障机器人 / 观者）专属内容不在范围内。参考实现 `RogueDeck-Core`（C#，MIT）按 commit `fd43e68ab91f40b475b745725abb17134b951c51` 冻结。

---

## 1. 本地运行

`web-next/dist/`（含 `rd_wasm.wasm`、`wasm.json` 以及全部 2D/3D 美术资产）已随仓库打包，克隆后**无需 Rust 或 `npm install`** 即可在本地启动：

```powershell
# 推荐（Windows PowerShell）：自动检测端口冲突并打印真实访问地址
pwsh tools/play.ps1              # 默认 http://127.0.0.1:8080/
pwsh tools/play.ps1 -Port 8090   # 指定端口（避开本机 8080 占用）
```

或者直接用 Node 启动内置静态服务（自动校验 `.wasm` MIME 与 `sha256`）：

```bash
node web-next/scripts/serve.mjs --port 8080 --entry run
# 如需查看旧版回归夹具入口：
node web-next/scripts/serve.mjs --port 8080 --entry legacy
# 如需浏览素材库与 16 种程序化原型回归页：
# 打开 http://127.0.0.1:8080/assets.html
```

### 玩法速览

1. **开局**：可选填随机种子与进阶等级（A0–A20），点击开始并选择塔底祝福。
2. **爬塔地图**：第 1 层在底部向上攀爬，点击高亮节点进入普通战 / 精英战 / Boss / 篝火 / 商店 / 未知事件 / 宝箱。
3. **战斗操作**：点击或拖拽手牌释放（定向牌指向目标敌人）；悬浮任意卡牌、状态图标、遗物或药水查看完整中文规则；右侧独立 `END TURN` 按钮结束回合。
4. **存档与回放**：顶部「设置」支持单行存档（含 CRC 校验）与 `RDR1` 回放脚本导出/导入。

---

## 2. 从源码构建（仅在修改内核、内容或前端时需要）

### 环境要求

| 工具 | 用途 |
|---|---|
| **Rust (stable)** + `wasm32-unknown-unknown` | 修改 `kernel/**` 后编译 `rd_wasm.wasm`（`rustup target add wasm32-unknown-unknown`） |
| **Python 3.10+** | 编译内容镜像（`tools/contentc/`）与运行内容/审计闸门 |
| **Node.js 18+** | 构建 `web-next/` 前端与运行浏览器验收闸门 |

### 构建步骤

```powershell
# 1.（如修改了内容 JSON）重新编译内容二进制镜像
python tools/contentc/build.py --package sts

# 2.（如修改了 Rust 内核或内容镜像）重新编译并同步 WASM
cd kernel
cargo build -p rd-wasm --release --target wasm32-unknown-unknown
Copy-Item .\target\wasm32-unknown-unknown\release\rd_wasm.wasm ..\web\rd_wasm.wasm -Force
cd ..

# 3. 构建前端产物（自动执行 sync-wasm + tsc + vite build → web-next/dist/）
cd web-next
npm ci
npm run build
```

也可以直接使用一键重编脚本：

```powershell
pwsh tools/play.ps1 -Rebuild
```

---

## 3. 仓库结构

| 路径 | 说明 |
|---|---|
| `kernel/rd-core/` | 战斗内核本体（`no_std`、零分配、纯整数、`forbid(unsafe_code)`），语义冻结于 `docs/spec/SEMANTICS-v1.md` |
| `kernel/rd-run/` | 运行层（地图 / 幕 / 牌组 / 遗物 / 药水 / 商店 / 篝火 / 事件 / A0–A20 / 存档与指纹） |
| `kernel/rd-wasm/` | WebAssembly ABI 导出层（`rd_env_*` / `rd_run_*` + 148 格战斗观察向量） |
| `kernel/rd-firmware/` | RISC-V (`riscv32imac`) 裸机链接验证壳 |
| `tools/contentc/` | Python 内容编译器：将 `sts.roguedeck.json` 编译为二进制镜像 `content.sts*.rdcf` |
| `web-next/` | 产品前端（Three.js + React Three Fiber + TypeScript + Vite）；`public/assets/` 与 `dist/` 包含完整 2D/3D 资产与静态构建产物 |
| `web/` | 早期零构建前端与 CDP 浏览器测试驱动（保留作回归夹具） |
| `native/` | 内容校对、UI 浏览器自动化与聚合闸门脚本（`sts_content_check.py`、`ui_*_check.mjs`、`gap_check.py` 等） |
| `py/roguedeck_env/` | 强化学习环境 Python `ctypes` 封装 |
| `corpus/` | 跨语言对拍语料（`golden_v1.jsonl`、`hash_cases/`、`coverage.json`） |
| `docs/` | 设计与演进记录（`port-plan.md`、`sts-wiki-gap.md`、`coverage-matrix.md`、`spec/` 等） |
| `.github/workflows/pages.yml` | GitHub Pages 静态站点自动部署工作流 |

---

## 4. 验证与闸门

工程的核心指标与 62 道闸门清单统一由脚本实时计算（不手抄进文档）：

```powershell
# 查看当前全量实体统计与闸门清单
python -X utf8 native/gap_check.py

# 内容完整性与 Wiki 事实核对
python native/sts_content_check.py

# 内核与运行层单测（注：rd-wasm 需单线程）
cargo test -p rd-core --release
cargo test -p rd-wasm --release -- --test-threads=1

# 前端核心自动化闸门（资产 / 部署 / 卡面 / 读出 / 布局 / 选牌）
node native/ui_assets_check.mjs
node native/ui_deploy_check.mjs
node native/ui_cardface_check.mjs
node native/ui_assets_render_check.mjs
node native/ui_readout_check.mjs
node native/ui_readout2_check.mjs
node native/ui_layout_words_check.mjs
node native/ui_wasm_choice_check.mjs

# 完整 62 道聚合验收
pwsh tools/acceptance.ps1
pwsh tools/acceptance.ps1 -SkipSlow
```

---

## 5. 已知边界（Showcase 阶段诚实清单）

* **第四幕与红钥匙**：未实现（聚焦前 3 幕完整流程）。
* **3 件瓶装遗物**：`bottled_flame` / `bottled_lightning` / `bottled_tornado` 暂未提供拾取绑牌载体。
* **音频**：暂无音效与 BGM。
* **文案与回放**：部分事件子节点正文保留英文原文；回放导入采用确定性快进逐拍验真而非慢放演出。
* **移动端**：窄屏适配已通过 CDP 390×844 仿真测试，真机触控体验未做实机专项调优。

---

## 6. 致谢与许可证

* 战斗状态机参考实现源自 `RogueDeck-Core`（C#，MIT）。
* 前端核心依赖：`three`（MIT）、`@react-three/fiber`（MIT）、`@react-three/uikit`（MIT）、`vite`（MIT）、`typescript`（Apache-2.0）。
* 数值与中文数据参考自 `slaythespire.wiki.gg` 与 `spire-archive.com`。**《杀戮尖塔》（Slay the Spire）原作及其内容版权归 Mega Crit 所有**，本仓库仅作个人技术学习与作品展示（Showcase）用途。
