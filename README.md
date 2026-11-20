# RogueRust

一个 Slay the Spire 式的卡牌 Roguelike 工程：**战斗内核 + 运行层 + 内容编译器 + 浏览器前端 + 62 道聚合闸门**。

> **口径**：**只做铁甲战士（Ironclad）一个角色** —— 75 张红卡 + 无色 / 诅咒 / 状态 + 三幕骨架 +
> Ascension A0–A20。其他角色（静默猎手 / 故障机器人 / 观者）的专属内容**不做**，也**不列进缺口**
> （口径写在 `docs/sts-wiki-gap.md` §0；他们缺的牌/遗物只在审计脚本里计数，不算待办）。

参考实现是 `RogueDeck-Core`（C#，MIT；仓库 `ref/RogueDeck-Core` 是只读浅克隆），按 commit
`fd43e68ab91f40b475b745725abb17134b951c51` 冻结。
移植的硬约束是三条：**能在 ESP32-P4 裸机上跑**（`no_std`、零分配、纯整数、`forbid(unsafe_code)`）、
**能多开当强化学习训练环境**（确定性、可快照、可回放）、**与参考实现逐字节一致的状态指纹**（对拍可证）。

> 主计划在 `docs/port-plan.md`（**§1–§438**，每一轮都留数字、记下被推翻的结论）。
> 数字（怪 / 遭遇 / 卡行 / 状态 / 遗物 / 药水 / 事件 / 镜像字节数 / 闸门清单）**只有一个来源**：
> `python -X utf8 native/gap_check.py` 的最后两段。**别把数字抄进文档** —— 抄了就会过期。
> 这份 README 只交代**仓库现在是什么样、以及怎么把它跑起来玩**；为什么变成这样，在计划里。

---

## 1. 五分钟跑起来（第一次玩请看这一节）

游戏本体是**一个静态网页 + 一个 `.wasm`**，没有服务端、没有数据库、没有 `npm install`。

**最快的一条路**（不需要 Rust、不需要 Node 依赖）：

```bash
pwsh tools/play.ps1          # 默认 8080；被占用会自动换端口并打印**真实**地址
pwsh tools/play.ps1 -Port 8090   # 想要固定地址就自己挑一个（避开 Steam 的 8080/8081）
```

> **地图**：第 1 层在**底部**，往上爬；开局会自动滚到你脚下那一排。
> **状态**：英雄头顶与敌人名牌上各有一排状态（力量/易伤/束缚…），层数写在名字后面。
> **遗物/药水**：顶栏下面那一排是**常驻**的（战斗里、商店里都看得见）。
> **卡牌详情**：奖励屏/商店/**战斗中的选牌弹窗**（武装、头击…）/**牌组选择器**（删卡、锻造）里
> 把鼠标移到牌上（触屏是按住）
> 就显示 种类 · 费用 · 稀有度 · 规则；选牌弹窗里每张牌都是"二维卡面 + 中文名"。
>
> ⚠️ **Windows 上 8080/8081 常被 Steam 的 CEF 调试端口占着**。如果浏览器打开看到的是 Steam，
> 说明端口没抢到 —— 现在的服务器会自己换端口、并把真地址打印出来（§375）。
> 它还会**自检**"这个端口答的是不是我"，所以"启动成功但看到别人的页面"不会再发生。

`web-next/dist/` 是**入库的构建产物**（含 `rd_wasm.wasm` 与它的 sha 清单），所以 `git clone`
之后直接就能玩。改了 `kernel/**` 或 `web-next/src/**` 才需要 `-Rebuild`：

```bash
pwsh tools/play.ps1 -Rebuild   # 重编 wasm + 重建前端 + 起服务（要 Rust 与 npm ci）
```

### 1.1 需要装什么

| 工具 | 版本 | 用途 | 安装 |
|---|---|---|---|
| *（可选）PowerShell 7 / 5.1* | 任意 | 跑 `tools/play.ps1` | 系统自带 |
| **Rust**（rustup） | stable | **只在改内核时**需要（`-Rebuild`） | <https://rustup.rs> |
| **wasm 目标** | `wasm32-unknown-unknown` | 同上 | `rustup target add wasm32-unknown-unknown` |
| **Python** | 3.10+ | 起静态服务（也用于内容编译/闸门） | <https://www.python.org> |
| *（可选）Node.js* | 18+ | 只有闸门里的浏览器/页面测试需要 | <https://nodejs.org> |
| *（可选）Chrome / Edge* | 任意近期版本 | 同上 | 系统自带即可 |

> 只要**玩**，装 Rust + Python 就够；Node 与浏览器只在你要跑验收脚本时才需要。

### 1.2 编 wasm

```bash
# 仓库根目录
cd kernel
cargo build -p rd-wasm --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/rd_wasm.wasm ../web/rd_wasm.wasm
```

PowerShell 写法：

```powershell
cd kernel
cargo build -p rd-wasm --release --target wasm32-unknown-unknown
Copy-Item .\target\wasm32-unknown-unknown\release\rd_wasm.wasm ..\web\rd_wasm.wasm -Force
```

> **内容镜像已经编进 wasm**（`include_bytes!` 指向 `tools/contentc/packages/sts/out/content.sts.rdcf`），
> 所以你**不需要**另外准备数据文件；只要镜像在仓库里（它在，且入库）。
> 改了 `kernel/**` 或内容 JSON 之后**必须重编 wasm 并覆盖 `web/rd_wasm.wasm`** ——
> 第 14 道闸门会比对它的 sha，陈旧就直接红。

### 1.3 起服务、打开浏览器

**产品路径是 `web-next/`**（三维战场 + 运行层 + 存档/回放），由 `tools/play.ps1` 起的
`web-next/scripts/serve.mjs` 提供（`DEFAULT_ENTRY = "run"`）：

```powershell
pwsh tools/play.ps1              # → http://127.0.0.1:8080/   （run.html，产品入口）
pwsh tools/play.ps1 -Entry legacy # → /legacy/*            （旧入口 `web/`，回归夹具）
```

不想用 play.ps1 也可以直接起：

```bash
node web-next/scripts/serve.mjs --port 8080 --entry run   # 需要 Node；dist 已入库
```

它做三件事：**`.wasm` 的 MIME** 是 `application/wasm`、装载**校验 `wasm.json` 的 sha256**
（不一致拒绝启动）、端口被占时**自检**"答的是不是我"（Windows 上 8080/8081 常被 Steam 占）。

**旧入口（回归夹具，不是产品）**：`web/index.html` 与 `web/map.html` 是**零构建**的单页，
用任意静态服务器即可（必须走 HTTP —— `file://` 会被拦掉 `fetch` 与 wasm 的 MIME）：

```bash
python -m http.server 8000
# http://127.0.0.1:8000/web/index.html   （旧战斗页）
# http://127.0.0.1:8000/web/map.html     （只走图、不结算）
```

> **为什么旧入口要从仓库根目录起服务**：页面先找 `./rd_wasm.wasm`，找不到再退回
> `../kernel/target/wasm32-unknown-unknown/release/rd_wasm.wasm`。仓库根目录同时满足这两条，
> 也是 `web/cdp.mjs` 在闸门里用的路径。
>
> 也可以用别的静态服务器（`npx serve`、VS Code 的 Live Server、Caddy…），
> 只要保证 `.wasm` 的 Content-Type 是 `application/wasm` —— 大多数现代服务器默认就对。

### 1.4 怎么玩

1. **输入种子**（可选，留空则用默认种子），点 **「开始 / 重开」**。
   同一个种子 + 同一串操作 ⇒ 完全相同的局面（这是工程的硬约束，不是巧合）。
2. **塔底祝福**：从几个选项里挑一个（可能是"删一张牌 / 升一张牌 / 换金币 / 加最大生命"等）。
3. **地图**：点亮的是当前可走的节点，点一个走过去。六种节点：
   **⚔ 普通战斗 / ☠ 精英 / 👑 Boss / 🔥 篝火 / 🛒 商店 / ❓ 事件 / 📦 宝箱**。
4. **战斗**：
   * 点手牌 → 需要目标时再点敌人 → 结算；
   * 右下 **「结束回合」**；
   * 敌人头顶的**意图**图标是它下一步要做什么（攻击数值、格挡、上状态…）；
   * 药水在顶部腰带里，点 **「用」**（有的药水要先点敌人选目标）。
5. **奖励屏**：赢下战斗后挑金币 / 卡 / 药水 / 遗物，然后继续走图。
6. **篝火**：休息（回 30% 血）或打铁（升一张牌）；**商店**：买卡/遗物/药水，或花钱删牌。
   （wiki 的篝火另有三件遗物开启的 **Lift / Toke / Dig** 与 **Recall**（红钥匙）—— 见 §2 的诚实清单）
7. 打穿第 16 层的 **Boss** 就进入下一幕（共三幕骨架）；中途死了可以「开始 / 重开」。

**顶部的几个按钮**：存档 / 回档（单行文本 + CRC）、导出 / 导入回放脚本（`RDR1` 格式，
动作序列 + 每步哈希，用来证明"同一串操作得到同一局面"）。

### 1.5 调试面板（`?debug`，**只属于旧入口**）

`RD_DEBUG` 只存在于 `web/index.html`（旧入口）；**产品入口 `run.html` 没有这个对象**，它自己的
`?debug` 钩子在 `web-next/src/run/runProbe.ts` / `RunStore.ts`（给夹具用的，不是作弊命令）。

<http://127.0.0.1:8000/web/index.html?debug> 会在页面上暴露一个 `RD_DEBUG` 对象（**只在这个查询串下**）：

| 调用 | 作用 |
|---|---|
| `RD_DEBUG.startWithSeed(seed, ascension)` | 直接开局（跳过祝福流程），`ascension` 0–20 |
| `RD_DEBUG.settle()` | 把当前节点一次性结算掉（调试用） |
| `RD_DEBUG.view()` | 把页面看到的整份状态打成对象（对照观察向量） |
| `RD_DEBUG.givePotion("fire_potion")` | 往腰带里塞一瓶指定药水（测试掉落抽签太慢时的替代） |
| `RD_DEBUG.giveRelic("runic_pyramid")` | 按 id 塞一件遗物（有的遗物只在商人/事件里有，靠种子碰不到） |
| `RD_DEBUG.startAnEvent("forgotten_altar")` | 直接打开一条事件（同上；面板的写者是 `renderNode`） |
| `RD_DEBUG.dropPotions()` | 清空腰带 |

这些入口**只存在于 `?debug`**：它们是给闸门和排查用的，不是作弊命令。

### 1.6 常见坑

| 现象 | 原因 | 解决 |
|---|---|---|
| 白屏 / 控制台报 `WebAssembly` 或 MIME 错 | 用了 `file://` 或服务器没给 `.wasm` 正确的 Content-Type | 用 §1.3 的 HTTP 服务 |
| 页面还是旧逻辑 | `ui_render.js` / `ui_panels.js` 是独立缓存资源 | **Ctrl+F5** 强刷 |
| 改了内核但游戏没变 | `web/rd_wasm.wasm` 是构建产物，需要手动覆盖 | 重跑 §1.2 的两条命令 |
| `cargo build` 报 `can't find crate for core` | 没装 wasm 目标 | `rustup target add wasm32-unknown-unknown` |
| 内容改了但战斗还是旧的 | 镜像没重编 | `python tools/contentc/build.py --package sts`，再重编 wasm |

---

## 2. 现在能玩到什么

一局完整的路径是通的：**出发 → 塔底祝福 → 地图 → 战斗 / 篝火 / 商店 / `?` 房 / 宝箱 → Boss → 下一幕**，
三幕骨架，前端驱动（产品入口 `web-next/run.html`）。

| 层 | 现状（一句话） |
|---|---|
| 战斗内核 | 出牌 / 结算 / 状态 / 意图 / 修饰器管线 / 效果程序 IR / 选择与目标 / 两个指纹；`no_std`、零分配、纯整数、`forbid(unsafe_code)` |
| 运行层 + ABI | 地图 / 幕 / 牌组 / 金币 / 遗物 / 药水 / 奖励 / 商店 / 事件 / 篝火 / A0–A20 / 存档 / 回放；`rd_env_*` / `rd_run_*` 导出 + **148** 格战斗观察向量 |
| 内容 | **铁甲战士口径 0 缺**：61 怪 / 64 遭遇 / 295 卡行 / 149 状态 / 167 敌人动作 / 152 遗物 / 33 药水 / 36 事件 |
| 前端 | 产品 `web-next/`（三维战场 + 运行层 + 存档 / 回放；`dist/` 入库）；旧 `web/` 保留作回归夹具 |
| 裸机 / RL | `riscv32imac` 真链接成 ELF（镜像占用有闸门）；`rd_env_*` ABI + Python `ctypes` 封装 |

> 数字与闸门清单**只有一个来源**：`python -X utf8 native/gap_check.py`。
> 每一条"已经对上了什么"、每一次修订与被推翻的结论，都在 **`docs/sts-wiki-gap.md`**。

**还不行的**（完整清单、判据与历史见 `docs/sts-wiki-gap.md`）：

* **第四幕与红钥匙**：没有（`Recall` 的实现存在，但故意不提供 —— 钥匙只对第四幕有用）。
* **遗物 3 件**：`bottled_flame` / `bottled_lightning` / `bottled_tornado`（缺"拾取时把一张牌绑进开场手"的载体）。
* **资产与平台**：GLB 资产管线没有（只有程序化几何）；移动端结论全部来自 CDP 仿真（**真机未验证**）；**无音频**。
* **文案**：事件子节点正文仍是英文（没有官方中文来源）。

## 3. 目录

| 路径 | 内容 |
|---|---|
| `kernel/rd-core/` | **战斗内核本体**（`no_std`，**22** 个源文件）。语义冻结在 `docs/spec/SEMANTICS-v1.md` |
| `kernel/rd-run/` | **运行层**：地图/幕/牌组/金币/遗物/药水/商店/事件/篝火/Ascension/存档/指纹 |
| `kernel/rd-wasm/` | **ABI 层**：把内核 + 运行层变成 `rd_env_*` / `rd_run_*` 导出，编到 `wasm32` |
| `kernel/rd-firmware/` | 裸机启动壳（独立的 `[workspace]`，只在 riscv 目标上存在）——**只为证明链接得过** |
| `kernel/rd-hashdump` `rd-rngdump` `rd-sizeprobe` `rd-fightdump` | 诊断二进制：哈希对拍、洗牌序列对拍、RISC-V 代码体积、把一局战斗逐步打出来 |
| `tools/contentc/` | **Python 内容编译器**：JSON 源 → `rdcf` 二进制镜像（段目录 + 字符串池 + 效果程序 IR） |
| `tools/acceptance.ps1` | **聚合验收**：**62** 道闸门（清单由 `native/gap_check.py` 的 `== gates ==` 段打印；含 `coverage-matrix`、`state-fields`、`ui-state`、`ui-abi`、`ui-next`、`ui-pointer`、`ui-pure`、`ui-wasm`、`ui-wasm-ui`、`ui-wasm-choice`、`ui-wasm-fixtures`、`ui-wasm-xcost`、`ui-scene`、`ui-next-loop`、`ui-p4-models`、`ui-next-p4`、`ui-beats`、`ui-next-p5`、`ui-mobile` 与 `ui-soak-p6`），一道红就整体红 |
| `tools/rdcf_verify.py` `rdcf_terms.py` | 内容镜像的**独立**字节级校验（段目录 / count×stride / term 表形状） |
| `web/` | 前端（零构建、零 CDN）：`index.html` + `ui_render.js`（战斗语义）+ `ui_panels.js`（14 个节点状态）+ `map.html` + `pixels.mjs`（像素度量）+ 门 13–20 的脚本 |
| `native/RogueDeck.Oracle` `RogueDeck.Native` | C# 侧：对拍导出（NativeAOT）与 RL 环境 ABI |
| `native/*.py` | 三类：**对拍/校验驱动**（`fight_diff.py`、`gap_check.py`、`sts_content_check.py`…）、**`doc_*.py`**（每一节往 `port-plan.md` 追加章节的脚本，与正文一一对应）、**`patch_*.py` / `negctl_*.py`**（那一节改动源码与**反证**的脚本，留作记录） |
| `py/roguedeck_env/` | RL 环境的 Python 封装（`ctypes`，多进程 + 批量观察 + 吞吐基准） |
| `corpus/` | 对拍语料：`golden_v1.jsonl`、`hash_cases/*.txt`、`coverage.json`（份数以闸门输出为准） |
| `docs/` | `port-plan.md`（主计划 **§1–§438**）、`spec/`（19 份规格书）、`sts-wiki-gap.md`（**缺口清单 + 现状细节 + 变更史**：口径 §0、现状 §1、逐条缺口 §2、已对上/被推翻的结论 §5；数字由 `native/gap_check.py` / `audit_card_gap.py` / `audit_relic_gap.py` 现算）、`coverage-matrix.md`（**生成物**：每个实体的 Implemented / TestNamed / HarnessOnly / SourceTie / DeclaredDeviation / Evidence，闸门 21；带 `--selftest` 的五个对抗性夹具）、`event-gaps.md`（事件侧缺口，§306 全面核对）、`mechanism-gaps-analysis.md`（两个机制缺口的分析记录与**关闭状态**）、**`ui-abi-audit.md`**（**新 UI 的 P0 契约基线**：52 个导出的实测行为、11 个真实场景的原始 dump、未验证清单；闸门 24 由 `native/ui_abi_dump.mjs --check` 守）、**`ui-p2-adapter.md`**（**P2 第一步：WASM 适配器**：四个角色的职责边界、148 格观察向量布局、"空槽 -1 vs 计数 0"两条坑、`_into` 参数顺序不统一等三个坑、闸门 28 的 10 条断言；单一构建产物由 `scripts/sync-wasm.mjs` 复制并记 sha256）、**`ui-next-p1.md`**（**P1 的 R3F PoC 实测**（§353 起为左右阵营布局 + 完整手势反馈）：中文可读性三档与不变量、字形图集体积（156 字形 / 微软雅黑 64 KB woff2 / DOM 覆盖层 0 字节）、1.85 MB→692 KB gzip 的体积账、闸门 25 抓到的五处"看起来对"与三处假绿；闸门 25 由 `native/ui_next_check.mjs` 守，`web-next/dist/` 入库所以不需要 npm）、**`ui-state-model.md`**（**场景 × 层 × 字段 × 接口**：每个 UI 字段的取值域、何时变、从哪个导出读，以及 15 条"3D 重写会撞上"的缺口；闸门 23 钉住"文档点名的导出都存在、每个导出都被登记"） |
| `ref/` | 参考实现的浅克隆位置（**不在本仓库**，见 §9） |
| `sts/` | **早期 Python 原型**，已被 Rust 内核取代，保留作参照（不参与任何闸门） |

---

## 4. 内核的三条不变量

`rd-core` 里每一条代码都要满足：

1. **零分配**：没有 `Vec`/`String`/`Box`，所有容器是定长数组 + 计数；容量溢出是**错误**，不是截断。
2. **纯整数**：没有浮点。伤害/格挡/百分比全部走定点，因为裸机上 F/D 单元不可用。
3. **确定性**：所有随机走**命名随机流**，状态指纹覆盖全部字段；`forbid(unsafe_code)`。

运行层是 `std` 的，但同样保持"拒绝 ⇒ 一个字节都不改"（判据是整个结构体相等）。

---

## 5. 构建与验收

### 5.1 两条路：自己的 shell，还是包装脚本

如果本机 shell 是完整的，直接 `cargo` / `python` 就行。**本仓库的开发者机器 shell 被剥空**
（`LOCALAPPDATA`/`ProgramFiles(x86)`/`PATH` 不完整，`PATHEXT` 只有 `.CPL`），所以仓库里备了包装脚本：

```powershell
& .\tools\cargo.ps1 test -p rd-core -p rd-run -p rd-wasm --release      # 单元测试
& .\tools\cargo.ps1 clippy --all-targets -p rd-core -p rd-run -p rd-wasm # 零告警是硬要求
& .\tools\acceptance.ps1                                               # 62 道闸门，约 8 分钟
& .\tools\acceptance.ps1 -SkipSlow                                     # 跳过 soak / 浏览器/真机仿真
python tools/contentc/build.py --package sts                           # 改内容 JSON 之后
```

`acceptance.ps1` 有**真参数块**（`-SkipSlow`、`-UnitsFloor`），不是位置参数。
`cargo test -p rd-wasm` **必须**带 `--test-threads=1`：它的测试共享一份全局 session（裸指针
写进去），并行跑会以 `STATUS_HEAP_CORRUPTION` / `STATUS_STACK_BUFFER_OVERRUN` 退出。
`acceptance.ps1` 就是这么跑的 —— 手工复现时别漏了它。

### 5.2 62 道闸门（按类分组）

**清单与"证据串"的唯一来源**是 `python -X utf8 native/gap_check.py` 的 `== gates ==` 段 ——
62 个名字，一个不多一个不少。README 只记**分类**与每类的必打印证据，不抄数字（抄了会过期）：

| 类 | 闸门（举例） | 必须打印的证据 |
|---|---|---|
| 内核 / 对拍 | `rust-units` `corpus-roundtrip` `golden-baseline` `rust-clippy` `coverage-gate` | `N passed`（不低于 `-UnitsFloor`）、`N case(s) reproduced byte-for-byte`、golden 与基线 **SHA-256 相等**、`Finished` 零告警、`19/19` |
| 裸机 | `rust-baremetal` `firmware-link` `firmware-size` | `Finished`（riscv32imac 真链接成 ELF）+ 镜像占用 + 陈旧守卫 |
| 内容 | `contentc-bytes` `rdcf-verify` `sts-content` `impact-check` | `N/N images`、`count×stride` + term 形状、内容自洽与交叉引用、生成物链条与闸门认领完整 |
| 内容审计 | `coverage-matrix` `mechanics-audit` `state-fields` | `COVERAGE_MATRIX PASS (rows=N, tests=N, fresh)` + `SELFTEST PASS (5 fixtures)`、机制审计四张表、`STATE_FIELDS PASS (63 fields, …)` |
| 旧前端（`web/`） | `wasm-rebuild` `web-package` `web-ui` `web-map` `web-browser` `web-soak` `web-slice` `web-pixel` | wasm 是当前树的新构建、产物字节同一 + 只调真导出 + 偏移铺满、每格数字 == 观察向量、`BROWSER_TEST/ SOAK_TEST/ ACT1_SLICE PASS`、`PIXEL_TEST PASS` |
| 产品前端（`web-next/`） | `ui-wasm` `ui-state` `ui-abi` `ui-scene` `ui-next-loop` `ui-beats` `ui-mobile` `ui-archive` `ui-replay` `ui-freeze` | 装载/导出/哨兵、每字段的取值域与来源、场景是算出来的（无 mode 变量）、冻结是粘性的（24 个入口）、存档/回放逐字节、移动端仿真 |
| 部署 / 分发 | `ui-deploy` `ui-distributable` `ui-serve-port` `ui-assets` | MIME / 缓存 / 版本一致 / 入口可切换、离线可分发包、端口自检、素材清单与内容 id 穷尽 |

> `Invoke-Gate -MustMatch` 的判据是"**证据串必须出现**" —— 一个 `exit 0` 的闸门可能什么都没跑，
> 所以只看退出码不算数。每道闸门存在的理由写在 `tools/acceptance.ps1` 的注释里，逐条来历在
> `docs/port-plan.md`；**当前数字**只看 `gap_check.py` 与 `ACCEPTANCE_RESULT` 那一行。

## 6. 四条对拍（不在验收里）

与 C# 参考实现逐字节比状态。它们**不进聚合验收**（`tools/acceptance.ps1`），因为需要那份约 111 MB 的第三方克隆和一份 NativeAOT 构建：

```powershell
python native/fight_diff.py      # 一场一场比：FIGHT_DIFF n/n
python native/hash_diff.py       # 规范文本 + 哈希
python native/rng_diff.py        # 洗牌序列
python native/env_check.py       # RL ABI
```

---

## 7. 二进制镜像与行尾

`tools/contentc/out/content.rdcf` 与 `tools/contentc/packages/sts/out/content.sts*.rdcf`
是内容编译器的**产物**，同时是**测试夹具**（`rd-core` 的测试直接读，缺了就 panic 并提示重编译），
所以它们入库。同目录的 `layout.txt` / `report.md` / `validate*.json` 是给人看的派生报告，**不入库**。

`.gitattributes` 里是 `* -text`：全部验收都是**逐字节**的（规范文本、哈希语料、内容镜像），
任何行尾转换都会让它们失去可比性。

---

## 8. 关于 `web/rd_wasm.wasm`

它是**构建产物**，但 `web-package` 闸门要它"就是当前树的新构建"（比对 sha256），所以工作区里它必须存在；
`.gitignore` 里忽略它、由 §1.2 的命令生成。忘了重编的症状是第 13 道闸门红，
而游戏里表现为"改了内核但行为没变"。

---

## 9. `ref/` 不在仓库里

`ref/RogueDeck-Core` 是约 111 MB 的第三方浅克隆（带它自己的 `.git`），按 commit 冻结：

```powershell
& 'C:\Program Files\Git\cmd\git.exe' clone --filter=blob:none --no-checkout <上游地址> ref/RogueDeck-Core
& 'C:\Program Files\Git\cmd\git.exe' -C ref/RogueDeck-Core fetch --depth 1 origin fd43e68ab91f40b475b745725abb17134b951c51
& 'C:\Program Files\Git\cmd\git.exe' -C ref/RogueDeck-Core checkout fd43e68ab91f40b475b745725abb17134b951c51
```

**只读**，不要在里面跑 `dotnet`（它自己的构建会污染工作树）。

---

## 10. 新前端 `web-next/`（P1–P7 的产物）

旧入口 `web/` 仍然保留（它是回归夹具，也是**存档/回放**的落点），但产品路径在 `web-next/`。

### 10.1 构建

```bash
cd web-next
npm ci                      # 只装前端依赖（three / r3f / vite / typescript）
node scripts/sync-wasm.mjs  # 把 web/rd_wasm.wasm 复制进 public/ 并记 sha256（**不重编**）
npm run build               # → dist/（产物入库，闸门不需要 npm 也能跑）
```

### 10.2 运行

```bash
node web-next/scripts/serve.mjs --port 8080                 # 新 UI（默认）
node web-next/scripts/serve.mjs --port 8080 --entry legacy   # 旧 UI（回退）
```

* `/`            → **新 UI**（`DEFAULT_ENTRY = "run"`；改成 `"legacy"` 即回退，单行 revert）
* `/legacy/*`    → 旧入口（永远可达）
* 这台服务器会校验 `wasm.json` 的 sha256 与磁盘 wasm 一致，不一致**拒绝启动**；
  `.wasm` 的 MIME 是 `application/wasm`（`instantiateStreaming` 的前提）。

### 10.3 测试

```bash
powershell -File tools/acceptance.ps1     # 62 道闸门（约 8 分钟；清单见 `native/gap_check.py`）
node native/ui_parity_check.mjs           # 新旧入口同一内核（8 检查点 × 8 字段）
node native/ui_deploy_check.mjs           # MIME / 缓存 / 版本一致性 / 入口可切换
node native/ui_mobile_check.mjs           # 390×844 触控 + 安全区 + DPR 上限
node native/ui_soak_p6_check.mjs          # 重开/长局/重载/context lost/动效偏好
```

### 10.3b 素材库（`assets.html`）

```bash
python native/build_assets.py     # 内容变了就重跑：生成 web-next/src/assets/manifest.ts
npm run build && node web-next/scripts/serve.mjs --port 8080
# 打开 http://127.0.0.1:8080/assets.html
```

* **三维敌人**：16 种立体几何排列组合（`assets/geometry.ts`，纯数据），61 个敌人按清单分配原型；
* **二维元素**：卡/遗物/药水/状态各两位大写字母 + 调色板（`assets/registry.ts`）；
* 产品界面（奖励/商店/牌组/药水）已经在用这些徽章；三维敌人也已经在战斗里用上了。

### 10.4 已知缺口（产品前端这一侧）

* **GLB 角色资产**：没有资产管线，只有程序化外观表 + 降级（`docs/ui-p5-beats.md` §6）。
* **回放是"只验不播"**：导入脚本后直接跳到末尾并逐步对拍（分叉会报在第几步），没有逐步重放演出。
* **真机**：移动端结论全部来自 CDP 仿真（`docs/ui-p6-devices.md` §1）。
* **幕间的真路径 E2E**：自动策略打不过第 16 层的 Boss，所以"打赢 → 换幕 → Boss 遗物三选一"
  这条链只有夹具覆盖，没有真跑过一次的录像。
* 事件的**子节点正文**仍是英文（没有官方中文来源，已计数）。

### 10.5 许可证

* 本仓库的参考实现是 `RogueDeck-Core`（C#，**MIT**），按 commit `fd43e68…` 冻结，
  `ref/` 是只读浅克隆且**不入库**。
* 前端依赖：`three`（MIT）、`@react-three/fiber`（MIT）、`@react-three/uikit`（MIT）、
  `vite`（MIT）、`typescript`（Apache-2.0）。
* 中文文案来自 `spire-archive.com/api/sts1`（从游戏文件解析的社区数据）与
  `slaythespire.wiki.gg`；**游戏内容本身的版权属于 Mega Crit**，本仓库只用于学习与研究。
