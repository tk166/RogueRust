#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""把 README 的 §2 整段（含 §2.1/§2.2 时间线、缺口细节）搬到 `docs/sts-wiki-gap.md`，
README 只留"当下一句话 + 真没做的条目"。
"""

import io

readme = 'README.md'
gap = 'docs/sts-wiki-gap.md'

s = io.open(readme, encoding='utf-8').read()
a = s.index('## 2. 现在能玩到什么')
b = s.index('## 3. 目录')
moved = s[a:b]

LEAN = '''## 2. 现在能玩到什么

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

'''
s = s[:a] + LEAN + s[b:]
io.open(readme, 'w', encoding='utf-8', newline='\n').write(s)

# ── 把搬出来的那一段写进 gap 文档（作为"变更史"，不是缺口）
g = io.open(gap, encoding='utf-8').read()
# 去掉 README 的二级标题，改成一节
body = moved.replace('## 2. 现在能玩到什么', '', 1).lstrip('\n')
body = body.replace('### 2.1 ', '### 5.1 ') .replace('### 2.2 ', '### 5.2 ')
SECTION = ('\n## 5. 变更史与现状细节（从 `README.md` 挪来）\n\n'
           '> README 只留"当下一句话 + 真没做的条目"。**已经做完的、每次修订的账、被推翻的结论**都在这一节。\n'
           '> 读法：想知道"现在有什么"看 §1；想知道"为什么变成这样 / 上一版写错了什么"看这里。\n\n'
           + body)
anchor = '## 4. 这份文档怎么保持不烂'
idx = g.index(anchor)
g = g[:idx] + SECTION + '\n---\n\n' + g[idx:]
io.open(gap, 'w', encoding='utf-8', newline='\n').write(g)
print('README 精简 %d 字节 → 搬进 gap 文档' % len(moved))
