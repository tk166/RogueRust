#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""README 修订：口径收窄到铁甲战士 + 数字换成当下（§438 / 62 道闸门）。"""

import io

P = 'README.md'
s = io.open(P, encoding='utf-8').read()


def sub(old, new):
    global s
    assert s.count(old) == 1, (s.count(old), old[:80])
    s = s.replace(old, new)


# ── ① 开头：口径 + 闸门数
sub('一个 Slay the Spire 式的卡牌 Roguelike 工程：**战斗内核 + 运行层 + 内容编译器 + 浏览器前端 + 二十一道聚合闸门**。',
    '一个 Slay the Spire 式的卡牌 Roguelike 工程：**战斗内核 + 运行层 + 内容编译器 + 浏览器前端 + 62 道聚合闸门**。\n'
    '\n'
    '> **口径**：**只做铁甲战士（Ironclad）一个角色** —— 75 张红卡 + 无色 / 诅咒 / 状态 + 三幕骨架 +\n'
    '> Ascension A0–A20。其他角色（静默猎手 / 故障机器人 / 观者）的专属内容**不做**，也**不列进缺口**\n'
    '> （口径写在 `docs/sts-wiki-gap.md` §0；他们缺的牌/遗物只在审计脚本里计数，不算待办）。')

# ── ② 主计划区间
sub('> 主计划在 `docs/port-plan.md`（§1–§306，每一轮都留数字、记下被推翻的结论）。',
    '> 主计划在 `docs/port-plan.md`（**§1–§438**，每一轮都留数字、记下被推翻的结论）。\n'
    '> 数字（怪 / 遭遇 / 卡行 / 状态 / 遗物 / 药水 / 事件 / 镜像字节数 / 闸门清单）**只有一个来源**：\n'
    '> `python -X utf8 native/gap_check.py` 的最后两段。**别把数字抄进文档** —— 抄了就会过期。')

# ── ③ §1.3：产品路径在前，旧入口退到"回退"
sub('''### 1.3 起服务、打开浏览器

**必须走 HTTP**（`file://` 会被浏览器拦掉 `fetch` 与 wasm 的 MIME，页面会白屏）。

```bash
# 仓库根目录
python -m http.server 8000
```

然后打开：

<http://127.0.0.1:8000/web/index.html>

地图页（第 17 道闸门的对象，只走图、不结算）：<http://127.0.0.1:8000/web/map.html>''',
'''### 1.3 起服务、打开浏览器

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
# http://127.0.0.1:8000/web/map.html     （只走图、不结算）''')

# ── ④ §1.5 调试面板：标明只属于旧入口
sub('### 1.5 调试面板（`?debug`）\n\n<http://127.0.0.1:8000/web/index.html?debug> 会在页面上暴露一个 `RD_DEBUG` 对象（**只在这个查询串下**）：',
    '### 1.5 调试面板（`?debug`，**只属于旧入口**）\n\n'
    '`RD_DEBUG` 只存在于 `web/index.html`（旧入口）；**产品入口 `run.html` 没有这个对象**，它自己的\n'
    '`?debug` 钩子在 `web-next/src/run/runProbe.ts` / `RunStore.ts`（给夹具用的，不是作弊命令）。\n\n'
    '<http://127.0.0.1:8000/web/index.html?debug> 会在页面上暴露一个 `RD_DEBUG` 对象（**只在这个查询串下**）：')

# ── ⑤ §2 的层表：行数 / 文件数 / 观察向量格数
sub('| **战斗内核** | `rd-core` **22** 个源文件、约 **75k** 行。',
    '| **战斗内核** | `rd-core` **22** 个源文件、约 **77.8k** 行。')
sub('| **运行层** | `rd-run` 约 **16.3k** 行。',
    '| **运行层** | `rd-run` **5** 个源文件、约 **18.7k** 行；ABI 层 `rd-wasm` **2** 个源文件、约 **27.5k** 行。')
sub('`wasm32` + **122** 个 `i32` 的战斗观察向量（另有 19 个 slot 的运行层观察）',
    '`wasm32` + **148** 个 `i32` 的战斗观察向量（`OFF_RESERVED + 8`；另有 19 个 slot 的运行层观察）')

# ── ⑥ 内容数字（状态 148→149、动作 166→167、镜像字节）
sub('**61 怪 / 64 遭遇 / 295 条卡行（155 张基础 + 140 条升级行）/ 148 状态 / 166 敌人动作 / 152 遗物 / 33 药水（满池）/ **36 个事件**（三幕池 13+16+10 = 39 条，跨幕复用 3 条；111 个 `EVND` 段）/ 10 张起始牌**；**107 个动作有升阶变体**（128 个变体）。编译成 189,024 B 的 `rdcf` 镜像（core 镜像 151,460 B）。',
    '**61 怪 / 64 遭遇 / 295 条卡行（155 张基础 + 140 条升级行）/ 149 状态 / 167 敌人动作 / 152 遗物 / 33 药水（满池）/ **36 个事件**（三幕池 13+16+10 = 39 条，跨幕复用 3 条；111 个 `EVND` 段）/ 10 张起始牌**；**107 个动作有升阶变体**（128 个变体；**60 个动作 wiki 没有出处**）。编译成 190,560 B 的 `rdcf` 镜像（core 镜像 152,752 B）。')

# ── ⑦ 诚实清单：卡牌 / 遗物 / 状态 / 机制
sub('''* **卡牌数量**：口径内 **147 / 220**（`audit_card_gap.py --offline` 的 `in-scope missing: 73`）。
  铁甲战士 **75 / 75（齐）**、无色 **70 / 70（齐）**、诅咒与状态齐 —— **缺的 73 张全是观者（紫）**
  （攻击 27 / 技能 34 / 能力 12）。观者的缺口成堆地挂在**姿态系统**（`calm`/`wrath`/`divinity`，
  约 30 张）、**Mantra/Divinity**、**Scry**、**Retain + `Establishment`**、**`Alpha`→`Beta`→`Omega`** 上，
  所以下一批应该按"基建"聚类做，而不是一张张补。''',
'''* **卡牌**：**铁甲战士口径 0 缺** —— 红卡 **75 / 75（齐）**、无色 **70 / 70（齐）**、诅咒与状态齐。
  `native/audit_card_gap.py --offline` 现在打印 `in-scope missing: 73`，但那 73 张**全是观者（紫）**：
  口径外，**不算缺口**（口径见 `docs/sts-wiki-gap.md` §0；脚本的 `in-scope` = Red+Colorless+Curse+Status，
  比本项目的口径宽一档）。''')

sub('''* **遗物**：**152 / 193**（`native/audit_relic_gap.py` 的账：`MISSING: 41`、
  `METADATA（两边都有但写错）: 0`、`IMPLEMENTED: … 内核不认识: 0`；逐条清单在
  `docs/relic-inventory.md`，193 行、标明"有/缺"）。**缺的 41 件按稀有度分**：
  Common 2 / Uncommon 7 / Rare 4 / Boss 7 / Shop 3 / Starter 2 / Event 1 / Special 2 /
  **Blight 13**（无尽模式，不做）。其中 **20 件是别的角色的球/姿态/Scry**（Defect 9 / Silent 4 /
  Watcher 7）、3 件是 `bottled_*`（拾取时绑牌）、`necronomicon` 明确不做、`circlet` 两件是无尽模式；
  铁甲战士这条线上真正的缺口只剩 `tingsha` / `tough_bandages`（缺 `CardDiscarded` 事实）与
  `golden_eye`（缺 `Scry`）。
  分档、载体决策树与已实现规则清单见 **`docs/sts-wiki-gap.md` §D.2**；
  方法论见 **`docs/function_scaling_up_for_relics.md`**。''',
'''* **遗物**：按**归属**算 —— wiki 的 Ironclad 专属 11 件 + Shared 153 件 = **口径内 164 件，我们有 144**。
  真正的**功能缺口只有 3 件**：`bottled_flame` / `bottled_lightning` / `bottled_tornado`（拾取时把一张牌
  **绑进开场手**，缺这个载体）。其余 17 件是**明确不做**：`prismatic_shard`（会引入别的角色的牌）、
  `necronomicon`（不做）、`circlet` 两件 + **Blight 13**（无尽模式）。**29 件别的角色专属遗物不算缺口**
  （Defect 9 / Silent 5 / Watcher 7 还缺，另有 8 件我们已经做了、口径外）。
  账由 `native/audit_relic_gap.py`（`MISSING: 41` / `METADATA: 0` / `内核不认识: 0`）**现算**，
  逐条（含**归属**列）在 `docs/relic-inventory.md`（生成物，`--write` 重写）。
  ⚠️ 上一版写着"铁甲战士缺口只剩 `tingsha`/`tough_bandages`/`golden_eye`" —— **错的**：那三件是
  Silent / Watcher 专属，口径外；真正的口径内缺口是 `bottled_*` 三件。''')

sub('''* **状态**：缺"下一回合**多**抽 / **多**能量"（`Draw` / `Energized`）—— 现在只有本回合的
  `combat_draw` / `combat_energy`，以及"下一回合**少**抽"的 `standard.draw_reduction`。''',
'''* **状态**：**铁甲战士口径没有缺口**。上一版这里写着"缺下一回合多抽 / 多能量" —— **已过期**：
  `standard.energized` / `standard.draw_card_next_turn` 的**一次性**语义在 §333 落地了
  （内容一行 `PassiveModifiers` + 内核在**抽牌之后**摘掉，`one_shot_turn_start`）。
  口径外的是 Poison / Focus / Orbs / Stance / Scry（别的角色的语言）。''')

# ---- ⑦b 仍缺的机制：按**文件里实际的那一段**切片替换（避免转义坑）
_SEG_START = '* **仍缺的机制**（不是内容行，是载体）'
_SEG_END = '* **第四幕与钥匙**'
_a = s.index(_SEG_START)
_b = s.index(_SEG_END)
s = s[:_a] + """* **仍缺的机制**（不是内容行，是载体）：口径内**只剩一条** —— **第四幕与红钥匙的用处**
  （`Recall` 有实现，但 §383 起**故意不提供**：钥匙的唯一用途是第四幕）。
  上一版列的另外四条**都已经做完**，逐条给判据：
  * **事件级条件**（"这条事件出不出现"）：事件池的行上带 `MinFloor` / `MaxFloor` / `MinGold` /
    `Requires` / `RequiresAny`（读 `EventTables` 的键即可见，见 `docs/event-gaps.md`）；
  * **"任选一件遗物失去"**：`nloth` 节点是 `RelicOffer: 2` + `relic_lose:@0|@1` 两个选项；
  * **"下一回合多抽 / 多能量"**：`standard.energized` / `standard.draw_card_next_turn`（§333）；
  * **敌人侧逃跑**：内核的 `CombatantLifecycleState::Escaped` + "主人死则随从逃"
    （`exec.rs` 的 `Escaped` 分支与 `Escaped` beat）。
  Boss 分裂/相位与 A17/18/19 的招式表**已收口**（§327–§329，`[7b]` 每次验收重比 wiki 的档位）。
  逐条见 `docs/sts-wiki-gap.md` §2。
""" + s[_b:]

# ── ⑧ §3 目录：文件数 / 闸门数 / 计划区间
sub('| `kernel/rd-core/` | **战斗内核本体**（`no_std`，21 个源文件）。',
    '| `kernel/rd-core/` | **战斗内核本体**（`no_std`，**22** 个源文件）。')
sub('| `tools/acceptance.ps1` | **聚合验收**：57 道闸门（含',
    '| `tools/acceptance.ps1` | **聚合验收**：**62** 道闸门（清单由 `native/gap_check.py` 的 `== gates ==` 段打印；含')
sub('`docs/` | `port-plan.md`（主计划 §1–§306）、`spec/`（19 份规格书）',
    '`docs/` | `port-plan.md`（主计划 **§1–§438**）、`spec/`（19 份规格书）')

# ── ⑨ §5.1 闸门数与耗时
sub('& .\\tools\\acceptance.ps1                                               # 22 道闸门，约 5 分钟',
    '& .\\tools\\acceptance.ps1                                               # 62 道闸门，约 8 分钟')
sub('& .\\tools\\acceptance.ps1 -SkipSlow                                     # 跳过 soak / 浏览器',
    '& .\\tools\\acceptance.ps1 -SkipSlow                                     # 跳过 soak / 浏览器/真机仿真')

# ── ⑩ §10.3 闸门数
sub('powershell -File tools/acceptance.ps1     # 42 道闸门（约 10 分钟）',
    'powershell -File tools/acceptance.ps1     # 62 道闸门（约 8 分钟；清单见 `native/gap_check.py`）')

io.open(P, 'w', encoding='utf-8', newline='\n').write(s)
print('README ok')
