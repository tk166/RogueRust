# -*- coding: utf-8 -*-
"""§419 追加到 port-plan.md。"""

import io

SECTION = '''
## §419 复盘落成两件工具：改动影响面 + 出生血量上限

§418 的复盘结论有两条可执行的，这一节把它们做出来。

### 419.1 `tools/impact.py`：改一个地方，还要重跑什么

§418 里修 bug 只占 1/3 时间，2/3 花在**改动的半径**上：改了一个内容字段的语义入口，
连带要重跑 `build_assets.py` / `coverage_matrix.py` / `zh.ts`，还要重编 wasm、重跑 5 条 UI 闸门。
这些边只记在脑子里，于是验收在最后一分钟**同时红 5 条**。

现在它们是一张可执行的表：

```
python -X utf8 tools/impact.py            # 工作区改了什么 ⇒ 按顺序要跑什么
python -X utf8 tools/impact.py --path <p> # 只问一个路径
python -X utf8 tools/impact.py --check    # 表没烂吗（验收的第 59 道闸门跑这个）
```

每个**区域**（内容 / 内容编译器 / 内核 / 前端源码 / 闸门脚本 / py 环境 / 文档）声明三样东西：
`regen`（可直接粘贴的命令，顺序有意义）、`hand`（生成器管不到、必须人看的地方，例如
`INV_*` 表和 `zh.ts`）、`gates`（最可能抓到的闸门），外加 `generated`（属于它但**别手改**的产物）。

三条不许省的性质：

1. **`--check` 要求验收里的每一道闸门都被某个区域认领**。新加一道闸门忘了登记就红 ——
   否则这张表会像别的文档一样烂掉，而且烂得没有声音。
2. **改了没人认领的路径 ⇒ 退出码 3**，并逐条列出来。"我不知道这算哪个区域"必须是可观察的
   失败；空计划看起来和"不用重跑"一模一样。
3. **`--selftest` 是负控**：改内容必须命中 `content-sts` 且计划里有 `build_assets.py`；
   未登记路径必须没有区域；生成物必须被认出来；每道闸门必须有归属。

⚠️ 它自己立刻抓到一次同形状的 bug：第一版 `main()` 写成 `if args.check: return check()`，
于是 `--check --selftest` **只跑了 check**，验收按 `IMPACT SELFTEST PASS` 找不到证据而红 ——
证据串**从来没被打印过**。这正是 §418 复盘里说的"断言存在 ≠ 断言生效"的另一种面孔：
这次是**证据存在 ≠ 证据被输出**。

### 419.2 `createCombatant` 的出生血量上限

复盘里点名的第二个洞：`node.createCombatant` 只给 `Health`（当前血），内核把它**同时**当上限
（`Combatant::new(.., health, health)`）。于是 Boss 分裂出来的 L 是 `60/60`，而
`Monsters[spike_slime_l].MaxHealth` 是 **64** —— 半血阈值按 60 算（≤30）而不是 64（≤32），
`hpMax` 从此不再等于定义。

**先写闸门，看它红**：`sts_content_check [7c] spawn_health` 一次点出 **20 处**出生点，
不止史莱姆（`bronze_orb` / `dagger` / `torch_head` / gremlin 一家都在里面）。

修法：

* 节点多一个可选 `MaxHealth`（常量表达式）→ `Combatant::new(current, max)`；
* 内容在每个出生点写 `MaxHealth = Monsters[def].MaxHealth`；
* 闸门要求它**等于**定义，且 `Health` 是常量时落在 `HpMin..HpMax` 之间
  （出生血**可以高于基础上限** —— 遭遇里滚出来的实例也是这样，`dagger` 就是 20..25 里出 22）。

闸门顺带抓到两处**内容错值**，都改了：`standard.split` 造 10 血的 M（定义 28..32）、
Gremlin Leader 召唤 20 血的 wizard（定义 21..25）。两处都改成下界，并在 `INV_*` 的事实表里同步。

**新语义**（链测试现在钉死，`60/65 → 32/28 → 14/8`）：上限来自定义，当前血来自父体那一刻，
所以**当前血可以超过上限**。这是 StS 的分裂语义（wiki 的原话就是 "with its current HP"），
`hp/hpMax` 会显示成 `32/28` 这种形状。

### 419.3 数字

闸门 **59**（+1 `impact-check`）；状态 151；内容 full **190644 B** / core **152836 B**；
wasm **1,380,987 B**；内核测试 819 + 233 + 209；`coverage-matrix` 959 行。

### 419.4 还欠

* `MaxHealthAsc`（A7+ 的升档上限）在出生点表达不了：内容只能写基础值，A7 之后分裂出来的 L
  是 64 而不是 67。闸门会 `note` 一行，不假装没有。
* `impact.py` 的 `gates` 是"最可能抓到"的人工判断，不是依赖分析；真正的依赖图要从
  `acceptance.ps1` 的 `-ArgLine` 里解析出来才算机器事实。
'''

path = "docs/port-plan.md"
src = io.open(path, encoding="utf-8").read()
assert "## §419" not in src
if not src.endswith("\n"):
    src += "\n"
io.open(path, "w", encoding="utf-8", newline="\n").write(src + SECTION)
print("ok §419")
